//! /api/sales/console — the sales manager's console (v6.1 role system).
//!
//! Two working surfaces, both role-guarded server-side on every call:
//!   • payment reconciliation for psychologist appointments — the
//!     confirmed-but-unpaid queue, settled history and revenue totals
//!   • the custom subscription package request queue — every user-built
//!     package lands here as "requested" and nobody could process it
//!     before; the sales manager now approves or declines
//!
//! Guards: session + sales_manager role on GET and POST, strict input
//! validation, per-manager rate limits, and list caps (50). Client
//! e-mails resolve through the same batched GoTrue/profiles pass the
//! psychologist console uses — only the rows already in the lists.

use super::{json_ok, read_json};
use crate::error::{ApiError, DomainError};
use crate::session;
use crate::state::St;
use crate::util::*;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};

fn err(status: u16, code: &str) -> DomainError {
    DomainError::Api(ApiError::json(status, code))
}

/// The sales console's list + stats payload — GET answers it directly and
/// every POST action answers with the fresh copy (the panels apply it).
async fn console_payload(st: &St) -> Result<Value, DomainError> {
    // The actionable payment queue: confirmed by the psychologist, still
    // unpaid. Order: soonest session first.
    let unpaid = st
        .supa
        .select(
            "appointments",
            &vec![
                ("select".into(), "*".into()),
                ("status".into(), "eq.confirmed".into()),
                ("payment".into(), "eq.unpaid".into()),
                ("order".into(), "start_at.asc".into()),
                ("limit".into(), "50".into()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;

    // Recently settled — the manager's own audit trail (newest first).
    let settled = st
        .supa
        .select(
            "appointments",
            &vec![
                ("select".into(), "*".into()),
                ("payment".into(), "eq.paid".into()),
                ("order".into(), "start_at.desc".into()),
                ("limit".into(), "10".into()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;

    // The custom package request queue: user-built packages nobody could
    // process until this console existed.
    let packages = st
        .supa
        .select(
            "custom_packages",
            &vec![
                ("select".into(), "*".into()),
                ("status".into(), "eq.requested".into()),
                ("order".into(), "created_at.desc".into()),
                ("limit".into(), "50".into()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;

    // Stats — projected columns, capped scans (same contract as the
    // admin console: counts and sums, never raw rows).
    let appt_stats = st
        .supa
        .select(
            "appointments",
            &vec![
                ("select".into(), "status,payment,price".into()),
                ("limit".into(), "10000".into()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;
    let mut requested = 0i64;
    let mut confirmed = 0i64;
    let mut upcoming = 0i64;
    let mut cancelled = 0i64;
    let mut paid_count = 0i64;
    let mut unpaid_count = 0i64;
    let mut paid_total = 0f64;
    let mut pending_total = 0f64;
    for r in &appt_stats {
        let rv = Value::Object(r.clone());
        let status = s(&rv, "status");
        let payment = s(&rv, "payment");
        let price = n_opt(&rv, "price").unwrap_or(0.0);
        match status.as_str() {
            "requested" => requested += 1,
            "confirmed" => confirmed += 1,
            "upcoming" => upcoming += 1,
            "cancelled" => {
                cancelled += 1;
                continue;
            }
            _ => {}
        }
        if payment == "paid" {
            paid_count += 1;
            paid_total += price;
        } else if status == "confirmed" {
            unpaid_count += 1;
            pending_total += price;
        }
    }

    let pkg_stats = st
        .supa
        .select(
            "custom_packages",
            &vec![
                ("select".into(), "status,total_price".into()),
                ("limit".into(), "10000".into()),
            ],
        )
        .await
        .map_err(DomainError::from_supa)?;
    let mut pkg_requested = 0i64;
    let mut pkg_approved = 0i64;
    let mut pkg_declined = 0i64;
    let mut pkg_value = 0f64;
    for r in &pkg_stats {
        let rv = Value::Object(r.clone());
        match s(&rv, "status").as_str() {
            "requested" => {
                pkg_requested += 1;
                pkg_value += n_opt(&rv, "total_price").unwrap_or(0.0);
            }
            "approved" => pkg_approved += 1,
            "declined" => pkg_declined += 1,
            _ => {}
        }
    }

    // Client identity (name from profiles, e-mail from GoTrue) — batched,
    // and ONLY for the rows already listed above.
    let ids: Vec<String> = unpaid
        .iter()
        .chain(&settled)
        .map(|r| s(&Value::Object(r.clone()), "user_id"))
        .chain(packages.iter().map(|r| s(&Value::Object(r.clone()), "user_id")))
        .collect();
    let clients = crate::psych::clients_of(st, &ids).await;

    let payment_view = |r: &serde_json::Map<String, Value>| -> Value {
        let rv = Value::Object(r.clone());
        let uid = s(&rv, "user_id");
        let (name, email) = clients.get(&uid).cloned().unwrap_or((None, None));
        json!({
            "id": s(&rv, "id"),
            "client": { "name": name, "email": email },
            "psychologistSlug": s(&rv, "psychologist_slug"),
            "startAt": s(&rv, "start_at"),
            "mode": s(&rv, "mode"),
            "price": rv.get("price").cloned().unwrap_or(Value::Null),
            "status": s(&rv, "status"),
            "payment": s(&rv, "payment"),
        })
    };
    let package_view = |r: &serde_json::Map<String, Value>| -> Value {
        let rv = Value::Object(r.clone());
        let uid = s(&rv, "user_id");
        let (name, email) = clients.get(&uid).cloned().unwrap_or((None, None));
        json!({
            "id": s(&rv, "id"),
            "client": { "name": name, "email": email },
            "features": rv.get("features").and_then(|f| f.as_array().cloned()).unwrap_or_default(),
            "months": i64_opt(&rv, "months").unwrap_or(1),
            "totalPrice": n_opt(&rv, "total_price").unwrap_or(0.0),
            "status": s(&rv, "status"),
            "createdAt": s(&rv, "created_at"),
        })
    };

    Ok(json!({
        "stats": {
            "appointments": {
                "requested": requested,
                "confirmed": confirmed,
                "upcoming": upcoming,
                "cancelled": cancelled,
                "paid": paid_count,
                "unpaid": unpaid_count,
            },
            "revenue": {
                "paidTotal": (paid_total * 100.0).round() / 100.0,
                "pendingTotal": (pending_total * 100.0).round() / 100.0,
            },
            "packages": {
                "total": pkg_requested + pkg_approved + pkg_declined,
                "requested": pkg_requested,
                "approved": pkg_approved,
                "declined": pkg_declined,
                "requestedValue": (pkg_value * 100.0).round() / 100.0,
            },
        },
        "payments": unpaid.iter().map(|r| payment_view(r)).collect::<Vec<_>>(),
        "settled": settled.iter().map(|r| payment_view(r)).collect::<Vec<_>>(),
        "packages": packages.iter().map(|r| package_view(r)).collect::<Vec<_>>(),
    }))
}

/// GET /api/sales/console — the sales_manager role only (admins have
/// their own overview; no other role sees any of this).
pub async fn console_get(State(st): State<St>, headers: HeaderMap) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = session::current_session(&st, &headers)
        .await
        .ok_or_else(|| err(401, "unauthorized"))?;
    if s(&cs.user, "role") != "sales_manager" {
        return Err(err(403, "forbidden"));
    }
    Ok(json_ok(console_payload(&st).await?))
}

/// POST /api/sales/console — the console's actions. Role-checked first,
/// rate-limited (60/min — a human reconciliation rhythm), inputs
/// validated, every action answers with the fresh payload.
pub async fn console_post(
    State(st): State<St>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, DomainError> {
    if !st.cfg.db_ready() {
        return Err(err(503, "supabase_unconfigured"));
    }
    let cs = session::current_session(&st, &headers)
        .await
        .ok_or_else(|| err(401, "unauthorized"))?;
    let uid = s(&cs.user, "id");
    if s(&cs.user, "role") != "sales_manager" {
        return Err(err(403, "forbidden"));
    }
    if !st.rate_allow(&format!("sales:console:{uid}"), 60, std::time::Duration::from_secs(60)) {
        return Err(err(429, "rate_limited"));
    }

    let body = read_json(&body);
    let action = s(&body, "action");

    match action.as_str() {
        // Reconciliation: mark a psychologist-confirmed session as paid.
        // Mirrors the client's own /api/psych/pay semantics — only a
        // "confirmed" appointment can be settled (it becomes "upcoming").
        "mark_paid" => {
            let appointment_id = s(&body, "appointmentId");
            if appointment_id.is_empty() || appointment_id.len() > 64 {
                return Err(err(400, "invalid"));
            }
            let row = st
                .supa
                .select_one("appointments", &vec![
                    ("select".into(), "id,status,payment".into()),
                    ("id".into(), format!("eq.{appointment_id}")),
                ])
                .await
                .map_err(DomainError::from_supa)?;
            let Some(row) = row else { return Err(err(404, "not_found")) };
            let rv = Value::Object(row);
            if s(&rv, "payment") == "paid" {
                return Err(err(409, "already_paid"));
            }
            if s(&rv, "status") != "confirmed" {
                return Err(err(409, "not_confirmed"));
            }
            st.supa
                .update(
                    "appointments",
                    &vec![("id".to_string(), format!("eq.{appointment_id}"))],
                    &json!({ "payment": "paid", "status": "upcoming" }),
                )
                .await
                .map_err(DomainError::from_supa)?;
            eprintln!(
                "[sales] {} marked appointment {} paid",
                s(&cs.user, "email"),
                appointment_id
            );
        }
        // The custom package queue: requested → approved | declined.
        "package_status" => {
            let package_id = s(&body, "packageId");
            let new_status = s(&body, "status");
            if package_id.is_empty() || package_id.len() > 64
                || (new_status != "approved" && new_status != "declined")
            {
                return Err(err(400, "invalid"));
            }
            let row = st
                .supa
                .select_one("custom_packages", &vec![
                    ("select".into(), "id,status".into()),
                    ("id".into(), format!("eq.{package_id}")),
                ])
                .await
                .map_err(DomainError::from_supa)?;
            let Some(row) = row else { return Err(err(404, "not_found")) };
            let rv = Value::Object(row);
            if s(&rv, "status") != "requested" {
                return Err(err(409, "already_processed"));
            }
            st.supa
                .update(
                    "custom_packages",
                    &vec![("id".to_string(), format!("eq.{package_id}"))],
                    &json!({ "status": new_status }),
                )
                .await
                .map_err(DomainError::from_supa)?;
            eprintln!(
                "[sales] {} set package {} -> {}",
                s(&cs.user, "email"),
                package_id,
                new_status
            );
        }
        _ => return Err(err(400, "invalid")),
    }

    Ok(json_ok(console_payload(&st).await?))
}
