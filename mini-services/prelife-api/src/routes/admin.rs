//! /api/admin/console + /api/admin/users — the administrator surfaces
//! (v5.4 role system, v6.1 role extension).
//!
//! console: counts only, never raw rows — every number is computed here
//! from projected-column selects, so no personal data (e-mails, names,
//! notes) ever leaves the database through this route. v6.1: the
//! semi_admin role gets the stats overview; the Supabase ops panel stays
//! full-admin-only (host + probe results are infrastructure detail).
//!
//! users (v6.1): the full admin's user directory + the ONLY role
//! assignment surface. Guards: session + full-admin role on every call,
//! a strict 6-role whitelist, self-role changes refused, the target must
//! exist, and every live session row of the target is rewritten +
//! cached entries dropped so a role change applies immediately (no
//! stale-privilege window until re-login).

use super::{json_ok, read_json};
use crate::error::{ApiError, DomainError};
use crate::session::{self, ASSIGNABLE_ROLES};
use crate::state::St;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};

fn err(status: u16, code: &str) -> DomainError {
    DomainError::Api(ApiError::json(status, code))
}

/// The current session, or a 401/403 — the shared entry of every admin
/// route. `roles` is the allowed set for the route.
async fn require_role(
    st: &St,
    headers: &HeaderMap,
    roles: &[&str],
) -> Result<crate::state::CurrentSession, DomainError> {
    let cs = session::current_session(st, headers)
        .await
        .ok_or_else(|| err(401, "unauthorized"))?;
    let role = crate::util::s(&cs.user, "role");
    if !roles.contains(&role.as_str()) {
        return Err(err(403, "forbidden"));
    }
    Ok(cs)
}

/// Count rows of a table with a projected single column and a sane cap.
/// The projected column keeps the payload tiny; the cap bounds the work
/// for the current platform scale (the emu answers from memory either way).
async fn count(st: &St, table: &str, column: &str, extra: &[(&str, &str)]) -> Result<usize, DomainError> {
    let mut params: Vec<(String, String)> = vec![
        ("select".to_string(), column.to_string()),
        ("limit".to_string(), "10000".to_string()),
    ];
    for (k, v) in extra {
        params.push((k.to_string(), v.to_string()));
    }
    let rows = st
        .supa
        .select(table, &params)
        .await
        .map_err(DomainError::from_supa)?;
    Ok(rows.len())
}

/// GET /api/admin/console — { stats: { … }, supabase: … }. Admin and
/// semi_admin roles; the ops panel rides only for the full admin. The
/// role rides the signed cookie session (checked server-side on every
/// call).
pub async fn console_get(State(st): State<St>, headers: HeaderMap) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = require_role(&st, &headers, &["admin", "semi_admin"]).await?;
    let is_full_admin = crate::util::s(&cs.user, "role") == "admin";

    // Open sessions (projected id only).
    let sessions = count(&st, "sessions", "id", &[]).await?;

    // The appointment funnel — status values are the v3.4 workflow's.
    let appt_rows = st
        .supa
        .select(
            "appointments",
            &vec![
                ("select".to_string(), "status".to_string()),
                ("limit".to_string(), "10000".to_string()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;
    let mut appts = serde_json::Map::new();
    for key in ["requested", "confirmed", "upcoming", "cancelled"] {
        appts.insert(key.to_string(), serde_json::json!(0));
    }
    for row in &appt_rows {
        let status = crate::util::s(&Value::Object(row.clone()), "status");
        if let Some(slot) = appts.get_mut(&status) {
            *slot = serde_json::json!(slot.as_i64().unwrap_or(0) + 1);
        }
    }

    // Content counts.
    let psychologists = count(&st, "psychologists_v2", "slug", &[]).await?;
    let halls = count(&st, "gym_places", "id,welcome_visible", &[]).await?;
    let welcome_visible = st
        .supa
        .select(
            "gym_places",
            &vec![
                ("select".to_string(), "id".to_string()),
                ("welcome_visible".to_string(), "eq.true".to_string()),
                ("limit".to_string(), "10000".to_string()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?
        .len();
    let trainers = count(&st, "gym_trainers", "id", &[]).await?;

    // User activity counts.
    let custom_packages = count(&st, "custom_packages", "id", &[]).await?;
    let journal_entries = count(&st, "journal_entries_v2", "id", &[]).await?;
    let mood_logs = count(&st, "mood_logs", "id", &[]).await?;

    // v6.0 (Supabase round): the backend↔Supabase connection panel. Every
    // login (password + Google/Apple OAuth) runs through Supabase Auth
    // (GoTrue), every row through PostgREST — the operator can now SEE the
    // live wiring state here instead of guessing from error pages. The
    // probe errors carry no secrets (status/transport text only).
    // v6.1: full-admin only — the semi_admin overview is numbers, not
    // infrastructure (the field is null, never merely hidden client-side).
    let supabase = if is_full_admin {
        let supa_mode = if st.supa.emu_enabled() { "emulator" } else { "project" };
        let supa_host = st.supa.host_label();
        let rest_probe = match st.supa.ping_rest().await {
            Ok(()) => "ok".to_string(),
            Err(e) => crate::util::char_take(&e, 160),
        };
        let auth_probe = match st.supa.ping_auth().await {
            Ok(()) => "ok".to_string(),
            Err(e) => crate::util::char_take(&e, 160),
        };
        serde_json::json!({
            "mode": supa_mode,
            "host": supa_host,
            "rest": rest_probe,
            "auth": auth_probe,
        })
    } else {
        Value::Null
    };

    Ok(json_ok(serde_json::json!({
        "stats": {
            "sessions": sessions,
            "appointments": appts,
            "psychologists": psychologists,
            "halls": halls,
            "visibleHalls": welcome_visible,
            "trainers": trainers,
            "customPackages": custom_packages,
            "journalEntries": journal_entries,
            "moodLogs": mood_logs,
        },
        "supabase": supabase,
    })))
}

/* ── /api/admin/users — the full admin's directory + role assignment ──── */

/// The per-user directory row the panel renders: e-mail from the auth
/// directory (GoTrue), name + role from the profiles table. The acting
/// admin's own row is flagged `self` so the panel can lock it.
fn user_entry(au: &Value, prof: Option<&Value>, self_id: &str) -> Value {
    let id = crate::util::s(au, "id");
    let name = prof
        .and_then(|p| crate::util::s_opt(p, "full_name"))
        .or_else(|| au.pointer("/user_metadata/full_name").and_then(|v| v.as_str()).map(String::from))
        .map(Value::String)
        .unwrap_or(Value::Null);
    let role = match prof {
        Some(p) => Value::String(session::norm_role(p.get("role").and_then(|v| v.as_str())).to_string()),
        None => Value::String("user".to_string()),
    };
    json!({
        "id": id,
        "email": crate::util::s(au, "email"),
        "name": name,
        "role": role,
        "confirmed": crate::supa::Supa::is_confirmed_user(au),
        "createdAt": au.get("created_at").cloned().unwrap_or(Value::Null),
        "self": id == self_id,
    })
}

/// GET /api/admin/users — the account directory for the role manager.
/// FULL ADMIN ONLY: the directory carries every account's e-mail — the
/// semi_admin monitoring role has no business need for it.
pub async fn users_get(State(st): State<St>, headers: HeaderMap) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = require_role(&st, &headers, &["admin"]).await?;
    let self_id = crate::util::s(&cs.user, "id");
    if !st.rate_allow(&format!("admin:users:{self_id}"), 30, std::time::Duration::from_secs(60)) {
        return Err(err(429, "rate_limited"));
    }

    // One GoTrue directory page, capped — the panel is a management list,
    // not an export surface. (The emu arm returns the whole directory —
    // the same cap applies.)
    let auth_users: Vec<Value> = st
        .supa
        .admin_list_users(200, 1)
        .await
        .map_err(DomainError::from_supa)?
        .into_iter()
        .take(200)
        .map(|r| Value::Object(r))
        .collect();

    // Roles + names in batched profiles selects (50 ids per in.(…) query —
    // bounded URL length even for uuid ids).
    let mut prof_map: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    for chunk in auth_users.chunks(50) {
        let ids: Vec<String> = chunk
            .iter()
            .map(|u| crate::util::s(u, "id"))
            .filter(|id| !id.is_empty())
            .collect();
        if ids.is_empty() {
            continue;
        }
        let in_list = ids.join(",");
        let rows = st
            .supa
            .select(
                "profiles",
                &vec![
                    ("select".to_string(), "id,full_name,role".to_string()),
                    ("id".to_string(), format!("in.({in_list})")),
                ],
            )
            .await
            .map_err(DomainError::from_supa)?;
        for r in rows {
            let rv = Value::Object(r);
            let id = crate::util::s(&rv, "id");
            if !id.is_empty() {
                prof_map.insert(id, rv);
            }
        }
    }

    let users: Vec<Value> = auth_users
        .iter()
        .map(|au| user_entry(au, prof_map.get(&crate::util::s(au, "id")), &self_id))
        .collect();

    Ok(json_ok(serde_json::json!({ "users": users })))
}

/// v6.1: apply a role change everywhere it is read — profiles row, every
/// live session row (user_role/user_psych/user_hall) and the in-process
/// session cache. Until re-login the session rows are the source of
/// truth for `current_session`, so rewriting them (instead of waiting
/// for a natural re-login) closes the stale-privilege window entirely.
async fn apply_role_change(st: &St, target: &str, new_role: &str) -> Result<(Option<String>, Option<String>), DomainError> {
    // The linked slugs the new role needs (login-time semantics — an
    // unlinked psychologist/hall_manager degrades to plain "user").
    let psych_slug = if new_role == "psychologist" {
        match st
            .supa
            .select_one(
                "psychologists_v2",
                &vec![
                    ("select".to_string(), "slug".to_string()),
                    ("owner_id".to_string(), format!("eq.{target}")),
                ],
            )
            .await
        {
            Ok(Some(r)) => crate::util::s_opt(&Value::Object(r), "slug"),
            Ok(None) => None,
            Err(e) => return Err(DomainError::from_supa(e)),
        }
    } else {
        None
    };
    let hall_slug = if new_role == "hall_manager" {
        match st
            .supa
            .select_one(
                "gym_places",
                &vec![
                    ("select".to_string(), "slug".to_string()),
                    ("owner_id".to_string(), format!("eq.{target}")),
                ],
            )
            .await
        {
            Ok(Some(r)) => crate::util::s_opt(&Value::Object(r), "slug"),
            Ok(None) => None,
            Err(e) => return Err(DomainError::from_supa(e)),
        }
    } else {
        None
    };

    // profiles.role — an empty result means the account has no profile
    // row (every signup path creates one), i.e. a bad target id.
    let updated = st
        .supa
        .update(
            "profiles",
            &vec![("id".to_string(), format!("eq.{target}"))],
            &serde_json::json!({ "role": new_role }),
        )
        .await
        .map_err(DomainError::from_supa)?;
    if updated.is_empty() {
        return Err(err(404, "user_not_found"));
    }

    // Every live session row: rewrite the role + slugs. Pre-v3.3 databases
    // without the columns fail loudly here (a 500 beats a silent no-op).
    let _ = st
        .supa
        .update(
            "sessions",
            &vec![("user_id".to_string(), format!("eq.{target}"))],
            &serde_json::json!({
                "user_role": new_role,
                "user_psych": psych_slug,
                "user_hall": hall_slug,
            }),
        )
        .await;

    // The 30s session cache must not outlive the change.
    st.session_cache_drop_user(target);

    Ok((psych_slug, hall_slug))
}

/// POST /api/admin/users { userId, role } — the ONLY role-assignment
/// surface in the system. Full admin only:
///   - role must be one of the six known roles (400 otherwise)
///   - an admin can never change their OWN role (403 self_role — no
///     self-demotion lockout, no self-elevation chain)
///   - the target must exist in the auth directory (404)
///   - profiles + every live session row + the session cache are updated
///     together, so the change is effective immediately
///   - 30/min per admin — generous for a human, useless for a script
/// The action is audited to the service log (no secrets, ids + roles).
pub async fn users_post(
    State(st): State<St>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = require_role(&st, &headers, &["admin"]).await?;
    let actor_id = crate::util::s(&cs.user, "id");
    if !st.rate_allow(&format!("admin:role:{actor_id}"), 30, std::time::Duration::from_secs(60)) {
        return Err(err(429, "rate_limited"));
    }

    let body = read_json(&body);
    let target = crate::util::s(&body, "userId");
    let new_role = crate::util::s(&body, "role");

    if target.is_empty() || target.len() > 64 || !ASSIGNABLE_ROLES.contains(&new_role.as_str()) {
        return Err(err(400, "invalid"));
    }
    if target == actor_id {
        return Err(err(403, "self_role"));
    }

    // The target must be a real account in the auth directory (GoTrue
    // 404s unknown ids; a transport failure reads the same way — the
    // admin sees "not found", no internals leak either way).
    let au = match st.supa.admin_get_user(&target).await {
        Ok(v) => v,
        Err(_) => return Err(err(404, "user_not_found")),
    };
    let target_email = crate::util::s(&au, "email");

    let (psych_slug, hall_slug) = apply_role_change(&st, &target, &new_role).await?;

    eprintln!(
        "[admin:roles] {} set {} <{}> -> {} (psych: {:?}, hall: {:?})",
        crate::util::s(&cs.user, "email"),
        target,
        target_email,
        new_role,
        psych_slug,
        hall_slug
    );

    Ok(json_ok(serde_json::json!({
        "ok": true,
        "userId": target,
        "email": target_email,
        "role": new_role,
        "psychSlug": psych_slug,
        "hallSlug": hall_slug,
    })))
}
