//! The auth routes — ports of src/app/api/auth/* (the v4.3–v4.7
//! account-first decision trees, the OAuth PKCE dance, verification).
//!
//! v5.5 (Google-login round, user report): the provider callback CHECKS
//! whether an account for the returned identity already exists and opens
//! it — a still-unconfirmed mail registration is confirmed on the spot
//! (the provider verified the very address that pending row belongs
//! to), and a brand-new identity is provisioned directly, exactly like
//! the signup button always did. The v4.6 login-mode mail hand-off and
//! the v4.5 "unconfirmed" bounce are gone: the provider path never
//! sends another mail.

use super::{json_ok, json_status, read_json};
use crate::error::{ApiError, DomainError};
use crate::session::{self, gateway_url, origin_from, redirect_with_cookies};
use crate::state::St;
use crate::supa::Supa;
use crate::util::*;
use crate::verification as vf;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

fn err(status: u16, code: &str) -> DomainError {
    DomainError::Api(ApiError::json(status, code))
}

/// v5.2 (security round 2): a conservative RFC-5321-ish shape — an
/// explicit charset allowlist for the local part and the domain. The old
/// whitespace-only check accepted parens/commas/quotes (junk that
/// PostgREST treats as filter syntax — double-encoded downstream, but
/// rejected at the door now) and homoglyph/control garbage.
pub fn email_shape_ok(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    if local.is_empty() || domain.is_empty() || local.len() > 64 || domain.len() > 190 || email.len() > 254 {
        return false;
    }
    let local_ok = local.chars().all(|c| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c));
    let domain_ok = domain
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && domain.contains('.')
        && domain.split('.').all(|seg| !seg.is_empty())
        && !domain.starts_with('-')
        && !domain.ends_with('-');
    local_ok && domain_ok
}

/// v5.2 (security round 2): control characters (\u0000-\u001f, \u007f) in
/// display names — trim() only strips whitespace, so they used to survive
/// into stored profiles verbatim.
fn name_chars_ok(name: &str) -> bool {
    crate::util::name_chars_ok(name)
}

fn is_secure(st: &St, headers: &HeaderMap) -> bool {
    session::is_secure(st.cfg.production, headers)
}

/* ── POST /api/auth/login ─────────────────────────────────────────────── */

pub async fn login(State(st): State<St>, headers: HeaderMap, body: Bytes) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let body = read_json(&body);
    // v5.3 (security round 7): strict types — a non-string password used to
    // coerce to "" and silently fall into the e-mail-only registration path
    // (a probe like {"password":123} fired a verification mail). Reject it.
    let email = match body.get("email") {
        Some(Value::String(e)) => e.trim().to_lowercase(),
        Some(_) => return Err(err(400, "invalid_fields")),
        None => String::new(),
    };
    let password = match body.get("password") {
        Some(Value::String(p)) => p.clone(),
        Some(_) => return Err(err(400, "invalid_fields")),
        None => String::new(),
    };
    let locale = match body.get("locale") {
        Some(Value::String(l)) => l.clone(),
        _ => "az".to_string(),
    };
    if email.is_empty() {
        return Err(err(400, "missing_fields"));
    }
    // v5.2 (security round 2): same shape gate as signup — malformed
    // addresses never reach the account lookup or the rate-limit buckets.
    if !email_shape_ok(&email) {
        return Err(err(400, "invalid_email"));
    }

    // v4.7 brute-force ceiling — both buckets checked together, so a
    // rejected request consumes neither.
    let ip = crate::state::AppState::client_ip(&headers);
    if !st.rate_allow_all(&[
        (format!("login:ip:{ip}"), 40, std::time::Duration::from_secs(15 * 60)),
        (format!("login:em:{email}"), 20, std::time::Duration::from_secs(15 * 60)),
    ]) {
        return Err(err(429, "too_many_requests"));
    }

    // Does an account exist for this e-mail?
    let account = st.supa.admin_find_user_by_email(&email).await;

    if let Some(acc) = account.as_ref() {
        let accv = Value::Object(acc.clone());
        let user_id = s(&accv, "id");
        let confirmed = Supa::is_confirmed_user(&accv);

        if !confirmed {
            let pending = vf::pending_verification_for_user(&st, &user_id).await;
            if !vf::verification_expired(pending.as_ref()) {
                return Err(err(403, "email_unverified"));
            }
            vf::purge_registration(&st, &user_id).await;
            // (fall through to the no-account path)
        } else {
            if password.is_empty() {
                return Err(err(401, "password_required"));
            }
            let granted = st.supa.password_login(&email, &password).await;
            let granted = match granted {
                Ok(g) => g,
                Err(e) => {
                    let msg = e.message();
                    if msg.contains("Email not confirmed") {
                        return Err(err(403, "email_unverified"));
                    }
                    if msg.contains("invalid_grant") || msg.contains("Invalid login credentials") {
                        // Completion step skipped: send a magic completion link.
                        let needs = accv.pointer("/user_metadata/needs_completion") == Some(&json!(true));
                        if needs {
                            if !st.mail_send_allowed(&ip, &email) {
                                return Err(err(429, "too_many_requests"));
                            }
                            let origin = origin_from(&st, &headers);
                            if let Ok((_t, dev_link)) =
                                vf::create_verification(&st, &user_id, &email, &locale, &origin).await
                            {
                                return Ok(json_ok(json!({
                                    "action": "check_inbox",
                                    "email": email,
                                    "devLink": dev_link,
                                })));
                            }
                        }
                        return Err(err(401, "invalid_credentials"));
                    }
                    eprintln!("[auth:login] {msg}");
                    return Err(err(500, "generic"));
                }
            };
            let Some((uid, uemail, uname)) = Supa::user_from_auth(granted.get("user").unwrap_or(&Value::Null)) else {
                return Err(err(500, "generic"));
            };
            let user = json!({ "id": uid, "email": uemail, "name": uname });
            let (token, session_user) = match session::create_session(&st, &user, headers.get("user-agent").and_then(|v| v.to_str().ok())).await {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("[auth:login session] {e}");
                    return Err(err(500, "generic"));
                }
            };
            let mut res = json_ok(json!({ "user": session::user_view(&session_user) })).into_response();
            res.headers_mut().append(
                "set-cookie",
                session::session_cookie(&token, is_secure(&st, &headers)).parse().unwrap(),
            );
            return Ok(res);
        }
    }

    // No account (never existed, or the pending one was just purged).
    if !password.is_empty() {
        return Ok(json_ok(json!({ "action": "signup_prefill", "email": email })));
    }

    // E-mail only: start the registration right here (v4.6).
    if !st.mail_send_allowed(&ip, &email) {
        return Err(err(429, "too_many_requests"));
    }
    let origin = origin_from(&st, &headers);
    match vf::start_mail_registration(&st, &email, &locale, &origin).await {
        Ok((_uid, dev_link)) => Ok(json_ok(json!({ "action": "check_inbox", "email": email, "devLink": dev_link }))),
        Err(e) => {
            let msg = e.message();
            if msg.contains("422") {
                return Err(err(403, "email_unverified"));
            }
            eprintln!("[auth:login register] {msg}");
            Err(err(500, "generic"))
        }
    }
}

/* ── POST /api/auth/signup ────────────────────────────────────────────── */

pub async fn signup(State(st): State<St>, headers: HeaderMap, body: Bytes) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let body = read_json(&body);
    let name = match body.get("name") {
        Some(Value::String(n)) => n.trim().to_string(),
        _ => String::new(),
    };
    let email = match body.get("email") {
        Some(Value::String(e)) => e.trim().to_lowercase(),
        _ => String::new(),
    };
    let password = match body.get("password") {
        Some(Value::String(p)) => p.clone(),
        _ => String::new(),
    };
    let locale = match body.get("locale") {
        Some(Value::String(l)) => l.clone(),
        _ => "az".to_string(),
    };

    if name.is_empty() || email.is_empty() || password.is_empty() {
        return Err(err(400, "missing_fields"));
    }
    if char_len(&name) < 2 || char_len(&name) > 100 || !name_chars_ok(&name) {
        return Err(err(400, "missing_fields"));
    }
    // The email shape check (v5.2: charset allowlist — see email_shape_ok).
    if !email_shape_ok(&email) {
        return Err(err(400, "invalid_email"));
    }
    // v5.2 (security round 3): 72 chars is bcrypt's hard boundary —
    // longer inputs are silently truncated by every bcrypt impl, so a
    // 5000-char "password" would really auth on its first 72 bytes.
    if char_len(&password) < 8 || char_len(&password) > 72 {
        return Err(err(400, "short_password"));
    }

    let lang = match locale.as_str() {
        "en" => "en".to_string(),
        "ru" => "ru".to_string(),
        _ => "az".to_string(),
    };
    let origin = origin_from(&st, &headers);

    if !st.mail_send_allowed(&crate::state::AppState::client_ip(&headers), &email) {
        return Err(err(429, "too_many_requests"));
    }

    // Fresh create.
    let created = match st.supa.admin_create_user(&email, &password, &name, false, &json!({})).await {
        Ok(c) => c,
        Err(e) => {
            let msg = e.message();
            if msg.contains("422") {
                // Taken — by a pending registration or a real account?
                let existing = st.supa.admin_find_user_by_email(&email).await;
                let Some(existing) = existing else {
                    return Err(err(409, "email_taken"));
                };
                if existing.get("id").and_then(|i| i.as_str()).is_none() {
                    return Err(err(409, "email_taken"));
                }
                if Supa::is_confirmed_user(&Value::Object(existing.clone())) {
                    return Err(err(409, "email_taken"));
                }
                let existing_id = s(&Value::Object(existing.clone()), "id");
                let pending = vf::pending_verification_for_user(&st, &existing_id).await;
                if vf::verification_expired(pending.as_ref()) {
                    // The old registration lapsed — cancel and start clean.
                    vf::purge_registration(&st, &existing_id).await;
                    match st.supa.admin_create_user(&email, &password, &name, false, &json!({})).await {
                        Ok(c) => c,
                        Err(e2) => {
                            eprintln!("[auth:signup retry] {e2}");
                            return Err(err(500, "generic"));
                        }
                    }
                } else {
                    // Adopt the pending user. v5.2 (loop iter 3): security —
                    // the password and display name are NOT written before
                    // the e-mail link proves ownership. The old behaviour
                    // (overwriting the password with whatever the current
                    // caller chose) let anyone take over a pending account:
                    // the victim clicks the fresh link → the account is
                    // confirmed with a password only the attacker knows.
                    // Now a fresh verification mail is simply sent; if the
                    // account still needs completion the owner sets name +
                    // password on /complete after the link. Only the
                    // language preference carries over (harmless).
                    let id = existing_id;
                    if lang != "en" {
                        let _ = st
                            .supa
                            .update("profiles", &vec![("id".into(), format!("eq.{id}"))], &json!({ "lang": lang }))
                            .await;
                    }
                    match vf::create_verification(&st, &id, &email, &locale, &origin).await {
                        Ok((_t, dev_link)) => {
                            return Ok(json_status(json!({ "ok": true, "email": email, "devLink": dev_link }), StatusCode::CREATED));
                        }
                        Err(e2) => {
                            eprintln!("[auth:signup verification] {e2}");
                            return Err(err(500, "generic"));
                        }
                    }
                }
            } else if msg.contains("gotrue 400") {
                return Err(err(400, "invalid_email"));
            } else {
                eprintln!("[auth:signup] {msg}");
                return Err(err(500, "generic"));
            }
        }
    };

    let Some((user_id, _e, _n)) = Supa::user_from_auth(&created) else {
        return Err(err(500, "generic"));
    };

    if lang != "en" {
        let _ = st
            .supa
            .update("profiles", &vec![("id".into(), format!("eq.{user_id}"))], &json!({ "lang": lang }))
            .await;
    }

    match vf::create_verification(&st, &user_id, &email, &locale, &origin).await {
        Ok((_t, dev_link)) => Ok(json_status(json!({ "ok": true, "email": email, "devLink": dev_link }), StatusCode::CREATED)),
        Err(e) => {
            eprintln!("[auth:signup verification] {e}");
            Err(err(500, "generic"))
        }
    }
}

/* ── POST /api/auth/resend ────────────────────────────────────────────── */

pub async fn resend(State(st): State<St>, headers: HeaderMap, body: Bytes) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let body = read_json(&body);
    let email = match body.get("email") {
        Some(Value::String(e)) => e.trim().to_lowercase(),
        _ => String::new(),
    };
    let locale = match body.get("locale") {
        Some(Value::String(l)) => l.clone(),
        _ => "az".to_string(),
    };
    if email.is_empty() {
        return Err(err(400, "missing_fields"));
    }
    // v5.2 (security round 2): shape gate — junk addresses burn no
    // mail_send_allowed budget.
    if !email_shape_ok(&email) {
        return Err(err(400, "invalid_email"));
    }

    if !st.mail_send_allowed(&crate::state::AppState::client_ip(&headers), &email) {
        return Err(err(429, "too_many_requests"));
    }

    let pending = st
        .supa
        .select_one(
            "email_verifications",
            &vec![
                ("email".into(), format!("eq.{email}")),
                ("consumed_at".into(), "is.null".into()),
                ("expires_at".into(), format!("gt.{}", now_iso())),
                ("order".into(), "created_at.desc".into()),
            ],
        )
        .await
        .map_err(|e| {
            eprintln!("[auth:resend lookup] {e}");
            err(500, "generic")
        })?;

    let user_id = pending
        .as_ref()
        .map(|p| s(&Value::Object(p.clone()), "user_id"))
        .unwrap_or_default();
    // v5.2 (security round 4): anti-enumeration parity — an unknown (or
    // already-completed) email gets the exact same 200 {"ok":true,
    // "devLink":null} shape as a known one. In production dev_link is
    // always null, so the two responses are byte-identical and neither
    // leaks whether an address is registered; the mail budget for the
    // (ip, email) pair was already burned above, so probing stays
    // rate-limited. The emulator's dev capture string remains a dev-only
    // surface.
    if user_id.is_empty() {
        return Ok(json_ok(
            json!({ "ok": true, "devLink": Option::<String>::None }),
        ));
    }

    let origin = origin_from(&st, &headers);
    match vf::create_verification(&st, &user_id, &email, &locale, &origin).await {
        Ok((_t, dev_link)) => Ok(json_ok(json!({ "ok": true, "devLink": dev_link }))),
        Err(e) => {
            eprintln!("[auth:resend] {e}");
            Err(err(500, "generic"))
        }
    }
}

/* ── POST /api/auth/logout ────────────────────────────────────────────── */

pub async fn logout(State(st): State<St>, headers: HeaderMap) -> Result<Response, DomainError> {
    let cookies = parse_cookies(headers.get("cookie").and_then(|v| v.to_str().ok()));
    if let Some(token) = cookie_get(&cookies, session::SESSION_COOKIE) {
        session::revoke_token_session(&st, token).await;
    }
    let mut res = json_ok(json!({ "ok": true })).into_response();
    res.headers_mut()
        .append("set-cookie", session::cleared_session_cookie(is_secure(&st, &headers)).parse().unwrap());
    Ok(res)
}

/* ── POST /api/auth/complete ──────────────────────────────────────────── */

pub async fn complete(State(st): State<St>, headers: HeaderMap, body: Bytes) -> Result<Response, DomainError> {
    let cs = session::current_session(&st, &headers)
        .await
        .ok_or_else(|| err(401, "unauthorized"))?;

    let body = read_json(&body);
    let name = match body.get("name") {
        Some(Value::String(n)) => n.trim().to_string(),
        _ => String::new(),
    };
    let password = match body.get("password") {
        Some(Value::String(p)) => p.clone(),
        _ => String::new(),
    };

    if char_len(&name) < 2 || char_len(&name) > 100 || !name_chars_ok(&name) {
        return Err(err(400, "missing_fields"));
    }
    // v5.2 (security round 3): same 72-char bcrypt ceiling as signup.
    if char_len(&password) < 8 || char_len(&password) > 72 {
        return Err(err(400, "short_password"));
    }

    let user_id = s(&cs.user, "id");
    st.supa
        .admin_update_user(&user_id, &json!({ "password": password, "user_metadata": { "full_name": name, "needs_completion": false } }))
        .await
        .map_err(|e| {
            eprintln!("[auth:complete user] {e}");
            err(500, "generic")
        })?;

    let _ = st
        .supa
        .update("profiles", &vec![("id".into(), format!("eq.{user_id}"))], &json!({ "full_name": name }))
        .await;
    st.session_cache_drop_user(&user_id);
    let _ = st
        .supa
        .update("sessions", &vec![("user_id".into(), format!("eq.{user_id}"))], &json!({ "user_name": name }))
        .await;

    Ok(json_ok(json!({ "ok": true })))
}

/* ── GET /api/auth/me ─────────────────────────────────────────────────── */

pub async fn me(State(st): State<St>, headers: HeaderMap) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = session::current_session(&st, &headers).await;
    let user = match cs {
        None => None,
        Some(c) => {
            let mut u = session::user_view(&c.user);
            // Premium badge: any active custom package → the sidebar chip.
            // A missing/failed lookup is a plain false — cosmetic only.
            let uid = s(&c.user, "id");
            if !uid.is_empty() {
                let active = st
                    .supa
                    .select_one(
                        "custom_packages",
                        &vec![
                            ("select".into(), "id".into()),
                            ("user_id".into(), format!("eq.{uid}")),
                            ("status".into(), "eq.active".into()),
                        ],
                    )
                    .await
                    .ok()
                    .flatten();
                if let Some(obj) = u.as_object_mut() {
                    obj.insert("premium".into(), json!(active.is_some()));
                }
            }
            Some(u)
        }
    };
    Ok(json_ok(json!({ "user": user })))
}

/* ── GET /api/auth/verify ─────────────────────────────────────────────── */

pub async fn verify(State(st): State<St>, headers: HeaderMap, RawQuery(raw): RawQuery) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let q = parse_query(raw.as_deref());
    let token = query_get(&q, "token").unwrap_or("").to_string();
    let locale = vf::norm_locale(query_get(&q, "locale"));
    let origin = origin_from(&st, &headers);
    let secure = is_secure(&st, &headers);

    let bounce = |path: String| -> Response {
        redirect_with_cookies(&format!("{origin}{path}"), StatusCode::SEE_OTHER, &[])
    };

    if token.is_empty() {
        return Ok(bounce(format!("/{locale}/verify?status=invalid")));
    }

    let result = match vf::consume_verification(&st, &token).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[auth:verify] {e}");
            return Ok(bounce(format!("/{locale}/verify?status=invalid")));
        }
    };

    let (user_id, email) = match result {
        vf::ConsumeResult::Invalid => return Ok(bounce(format!("/{locale}/verify?status=invalid"))),
        vf::ConsumeResult::Expired { user_id, email } => {
            vf::purge_registration(&st, &user_id).await;
            return Ok(bounce(format!(
                "/{locale}/verify?status=expired&email={}",
                uri_encode(&email)
            )));
        }
        vf::ConsumeResult::Ok { user_id, email } => (user_id, email),
    };

    if let Err(e) = st.supa.admin_update_user(&user_id, &json!({ "email_confirm": true })).await {
        eprintln!("[auth:verify confirm] {e}");
        return Ok(bounce(format!("/{locale}/verify?status=invalid")));
    }

    // Accounts started from the login page hold a random password.
    let mut needs_completion = false;
    if let Ok(full) = st.supa.admin_get_user(&user_id).await {
        needs_completion = full.pointer("/user_metadata/needs_completion") == Some(&json!(true));
    }

    let name = st
        .supa
        .select_one("profiles", &vec![("select".into(), "full_name".into()), ("id".into(), format!("eq.{user_id}"))])
        .await
        .ok()
        .flatten()
        .and_then(|p| s_opt(&Value::Object(p), "full_name"));

    let user = json!({ "id": user_id, "email": email, "name": name });
    match session::create_session(&st, &user, headers.get("user-agent").and_then(|v| v.to_str().ok())).await {
        Ok((token, _)) => {
            let complete = if needs_completion { "&complete=1" } else { "" };
            let res = redirect_with_cookies(
                &format!("{origin}/{locale}/verify?status=ok{complete}"),
                StatusCode::SEE_OTHER,
                &[session::session_cookie(&token, secure)],
            );
            Ok(res)
        }
        Err(e) => {
            eprintln!("[auth:verify session] {e}");
            Ok(bounce(format!("/{locale}/verify?status=invalid")))
        }
    }
}

/* ── GET /api/auth/callback ───────────────────────────────────────────── */

const OAUTH_SKEW_MS: i64 = 15 * 1000;

fn fail(st: &St, headers: &HeaderMap) -> Response {
    fail_code(st, headers, "oauth")
}

/// v6.0 (Supabase round): the bounce-back carries a distinct error code so
/// the login form can tell "Supabase refused the provider/redirect"
/// (oauth_provider — a dashboard configuration gap) apart from "the
/// one-time code exchange failed" (oauth_exchange — expired/invalid code).
fn fail_code(st: &St, headers: &HeaderMap, code: &str) -> Response {
    let origin = origin_from(st, headers);
    redirect_with_cookies(
        &format!("{origin}/login?error={code}"),
        StatusCode::FOUND,
        &[session::cleared_oauth_cookie(session::is_secure(st.cfg.production, headers))],
    )
}

pub async fn callback(
    State(st): State<St>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Ok(fail(&st, &headers));
    }
    let q = parse_query(raw.as_deref());
    let code = query_get(&q, "code").unwrap_or("").to_string();
    if code.is_empty() || query_get(&q, "error").is_some() {
        return Ok(fail(&st, &headers));
    }
    let cookies = parse_cookies(headers.get("cookie").and_then(|v| v.to_str().ok()));
    let parsed = session::parse_oauth_cookie(&cookies);
    let Some(verifier) = parsed.verifier else {
        return Ok(fail(&st, &headers));
    };

    let secure = session::is_secure(st.cfg.production, &headers);

    // The PKCE exchange: through the in-process emu code map or GoTrue.
    let exchanged = if st.cfg.supabase_emu {
        crate::routes::emu::pkce_exchange(&st, &code, &verifier).await
    } else {
        st.supa.pkce_exchange(&code, &verifier).await.map_err(DomainError::from_supa)
    };
    let exchanged = match exchanged {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[auth:callback] {e}");
            return Ok(fail_code(&st, &headers, "oauth_exchange"));
        }
    };
    let raw = exchanged.get("user").cloned().unwrap_or(Value::Null);
    let Some((user_id, user_email, user_name)) = Supa::user_from_auth(&raw) else {
        return Ok(fail_code(&st, &headers, "oauth_exchange"));
    };

    let origin = origin_from(&st, &headers);
    let user = json!({ "id": user_id, "email": user_email, "name": user_name });

    // v5.5 (Google-login round, user report): pressing the Google/Apple
    // button must CHECK whether an account for this identity already
    // exists — and open it. Never delete it, never send another mail:
    //   • the account predates this dance (a provider signup from minutes
    //     ago, a pending mail registration, a confirmed e-mail account) →
    //     it is the visitor's real account: open it. A still-unconfirmed
    //     mail registration is confirmed on the spot — the provider has
    //     verified the very address that pending row belongs to.
    //   • the row was auto-provisioned DURING this dance (GoTrue / the
    //     emulator created it at the consent screen because none existed)
    //     → the provider vouches for the address: open it as a new
    //     account — the same rule the signup button always followed.
    //   • the timing is unknowable (legacy cookie shape, no mint stamp)
    //     → assume a real account. The safe direction: a phantom merely
    //     gets opened; a real account is never destroyed.
    // The old v4.6 login-mode hand-off (delete the fresh row + re-send
    // the registration mail) mailed the visitor on every first provider
    // login and could destroy a just-created real account through its
    // 5-minute fallback window; the v4.5 "unconfirmed" bounce blocked
    // the owner from opening their own pending registration with the
    // provider button.
    let created_ms = raw
        .get("created_at")
        .and_then(|c| c.as_str())
        .and_then(parse_iso_ms);
    let preexisting = match created_ms {
        Some(created) if parsed.minted > 0 => created < parsed.minted - OAUTH_SKEW_MS,
        _ => true,
    };

    if preexisting {
        // Open the existing account — one authoritative lookup carries
        // both flags (confirmed / needs_completion).
        let account = st.supa.admin_find_user_by_email(&user_email).await;
        let authoritative = account
            .as_ref()
            .map(|acc| Value::Object(acc.clone()))
            .unwrap_or_else(|| raw.clone());
        let needs_completion = authoritative.pointer("/user_metadata/needs_completion") == Some(&json!(true));

        if !Supa::is_confirmed_user(&authoritative) {
            // The provider verified this e-mail address — finish the
            // pending registration right here (no mail, no bounce).
            if let Err(e) = st.supa.admin_update_user(&user_id, &json!({ "email_confirm": true })).await {
                eprintln!("[auth:callback confirm] {e}");
                return Ok(fail(&st, &headers));
            }
        }

        let (token, _) = session::create_session(&st, &user, headers.get("user-agent").and_then(|v| v.to_str().ok()))
            .await
            .map_err(|e| {
                eprintln!("[auth:callback session] {e}");
                e
            })?;
        // A pending registration lands on the same completion form the
        // mail-link verify serves (name + password); everyone else on /home.
        let dest = if needs_completion {
            format!("{origin}/{}/verify?status=ok&complete=1", parsed.locale)
        } else {
            format!("{origin}/home")
        };
        return Ok(redirect_with_cookies(
            &dest,
            StatusCode::FOUND,
            &[session::session_cookie(&token, secure), session::cleared_oauth_cookie(secure)],
        ));
    }

    // A brand-new identity (the row was created at the consent screen of
    // this dance): the signup AND the login button open it directly — the
    // provider vouches for the e-mail, the account is created confirmed.
    if parsed.locale != "en" {
        let _ = st
            .supa
            .update("profiles", &vec![("id".into(), format!("eq.{user_id}"))], &json!({ "lang": parsed.locale }))
            .await;
    }
    let (token, _) = session::create_session(&st, &user, headers.get("user-agent").and_then(|v| v.to_str().ok()))
        .await
        .map_err(|e| {
            eprintln!("[auth:callback session] {e}");
            e
        })?;
    Ok(redirect_with_cookies(
        &format!("{origin}/home"),
        StatusCode::FOUND,
        &[session::session_cookie(&token, secure), session::cleared_oauth_cookie(secure)],
    ))
}

/* ── GET /api/auth/oauth/{provider} ───────────────────────────────────── */

/// v6.0 (Supabase round): the outcome of the authorize preflight.
enum Preflight {
    Ok,
    /// Supabase itself answered 4xx — the provider or the callback URL is
    /// not configured in the project dashboard (the browser would land on
    /// Supabase's raw JSON error page and the login would just look dead).
    Refused { status: u16, body: String },
    /// 5xx / transport failure — Supabase unreachable, retry later.
    Down { status: u16, why: String },
}

/// One no-redirect GET of the authorize URL (AppState::http_probe). A
/// CONFIGURED provider answers the 302 that the browser would follow; a
/// misconfigured project answers 4xx JSON; an unreachable one errors out.
async fn authorize_preflight(st: &St, url: &str) -> Preflight {
    match st.http_probe.get(url).send().await {
        Ok(res) => {
            let status = res.status().as_u16();
            if (200..400).contains(&status) {
                Preflight::Ok
            } else if (400..500).contains(&status) {
                Preflight::Refused { status, body: res.text().await.unwrap_or_default() }
            } else {
                Preflight::Down { status, why: String::new() }
            }
        }
        Err(e) => Preflight::Down { status: 0, why: e.to_string() },
    }
}

pub async fn oauth_start(
    State(st): State<St>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    if provider != "google" && provider != "apple" {
        return Err(err(404, "unknown_provider"));
    }

    let origin = origin_from(&st, &headers);
    let redirect_to = gateway_url(&st, &format!("{origin}/api/auth/callback"));
    let q = parse_query(raw.as_deref());
    let locale_raw = query_get(&q, "locale").unwrap_or("az");
    let locale = if locale_raw == "en" || locale_raw == "ru" { locale_raw.to_string() } else { "az".to_string() };
    let mode = if query_get(&q, "mode") == Some("signup") { "signup" } else { "login" };

    let verifier = random_token(48); // 64 chars — inside 43..128
    let challenge = sha256_b64url(&verifier);

    let authorize_base = st.cfg.browser_auth_base(&origin);
    let authorize_url = format!(
        "{authorize_base}/authorize?provider={provider}&redirect_to={}&code_challenge={challenge}&code_challenge_method=S256",
        uri_encode(&redirect_to)
    );

    // v6.0 (Supabase round): the authorize preflight — production only (the
    // emulator serves its own in-process consent page). One no-redirect GET
    // of the EXACT URL the browser is about to follow, verdict cached for
    // 60s (the stateless /authorize is re-hit by the browser right after,
    // so a duplicate probe is harmless):
    //   • 2xx/3xx  → the provider + redirect_to are configured → proceed;
    //   • 4xx      → dashboard gap (provider off / callback URL not
    //                allowlisted) → bounce with the actionable
    //                oauth_provider error instead of a dead JSON page;
    //   • 5xx/Err  → Supabase unavailable → the generic oauth bounce.
    if !st.cfg.supabase_emu {
        let cache_key = format!("oauth:probe:{provider}");
        let cached = st.ttl_get(&cache_key).and_then(|v| v.as_str().map(String::from));
        let verdict = if cached.as_deref() == Some("ok") {
            "ok"
        } else if cached.as_deref() == Some("refused") {
            "refused"
        } else if cached.as_deref() == Some("down") {
            "down"
        } else {
            let v = match authorize_preflight(&st, &authorize_url).await {
                Preflight::Ok => "ok",
                Preflight::Refused { status, body } => {
                    eprintln!(
                        "[auth:oauth] Supabase refused the {provider} authorize ({status}): {}",
                        char_take(&body, 300)
                    );
                    "refused"
                }
                Preflight::Down { status, why } => {
                    eprintln!("[auth:oauth] {provider} authorize unavailable ({status}): {why}");
                    "down"
                }
            };
            st.ttl_put(&cache_key, json!(v));
            v
        };
        if verdict == "refused" {
            return Ok(redirect_with_cookies(
                &format!("{origin}/{locale}/login?error=oauth_provider"),
                StatusCode::FOUND,
                &[],
            ));
        }
        if verdict == "down" {
            return Ok(redirect_with_cookies(
                &format!("{origin}/{locale}/login?error=oauth"),
                StatusCode::FOUND,
                &[],
            ));
        }
    }

    // Browser-facing /api/* navigation — the sandbox gateway routes it.
    let url = gateway_url(&st, &authorize_url);

    let secure = is_secure(&st, &headers);
    Ok(redirect_with_cookies(
        &url,
        StatusCode::FOUND,
        &[session::oauth_cookie(&verifier, secure, &locale, mode)],
    ))
}
