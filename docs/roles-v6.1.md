# PreLife role system — v6.1 (six roles)

> **STATUS (2026-11-29): canlı sənəd.** The role model shipped in v3.4/v3.5
> (psychologist), v3.6 (hall_manager + admin) and v6.1 (semi_admin +
> sales_manager). This file is the operator's map: what each role sees,
> which API surfaces exist, how role assignment works, and the security
> invariants the backend enforces.

## 1. The six roles

| Role (profiles.role) | AZ label | Management surface | Extra link needed |
|---|---|---|---|
| `user` | İstifadəçi | — (the member app only) | — |
| `psychologist` | Psixoloq | `/meditation/console` — own bookings: confirm/decline | `psychologists_v2.owner_id` → the linked profile card; **without the link the account degrades to a plain user at login** |
| `hall_manager` | Zal idarəçisi | `/gym/console` — the owned hall's details + trainer roster | `gym_places.owner_id`; same degrade rule |
| `sales_manager` | Satış idarəçisi | `/subscription/console` — payment reconciliation + the custom package request queue | — |
| `semi_admin` | Yarı admin | `/admin` — the stats-only view (sections 01–03 + a boundary notice) | — |
| `admin` | Administrator | `/admin` — full: stats + the Supabase ops panel + **Users & roles** | — |

**Design rule (the owner's v6.1 requirement):** every role except the
admins keeps the FULL normal member UI (Home, Gym, Diet, Meditation,
Library, Subscription) and receives its management surface as an
ADDITIONAL rail entry — `sidePanel.console / hallConsole /
salesConsole / semiAdminConsole / adminConsole`. The two admin variants
enter the same `/admin` page but see different sections; the rail label
differs per role.

## 2. API surfaces and their server-side guards

| Endpoint | Who | Notes |
|---|---|---|
| `GET /api/admin/console` | `admin`, `semi_admin` | Counts only, never raw rows. The `supabase` ops object is **omitted for semi_admin** (server-side field gating — the number stays out of the payload, not merely hidden in the UI). |
| `GET /api/admin/users` | `admin` ONLY | The account directory: id, e-mail, name, role, confirmed, createdAt, `self` flag. One GoTrue page, capped at 200 rows, 30/min. Semi admin gets a clean 403. |
| `POST /api/admin/users` | `admin` ONLY | The ONLY role-assignment surface — see §3. |
| `GET/POST /api/sales/console` | `sales_manager` ONLY | GET: stats + payments + settled + packages. POST actions: `mark_paid` (appointmentId), `package_status` (packageId, approved/declined). 60/min, list caps 50. |
| `GET/POST /api/psych/console` | `psychologist` (+ linked slug) | v3.4/v5.4 behavior unchanged. |
| `GET/POST /api/gym/console` | `hall_manager` (+ owned hall) | Ownership = authority; unchanged. |

Every guard is **session-role based, checked server-side on every
call** — the role rides the `pl_session` cookie (HttpOnly, SameSite=Lax,
sha256-hashed token in `public.sessions`), never a client-supplied
field. The router-level `origin_guard` (CSRF) and `security_headers`
apply to all of them; the body limit is 1 MiB.

## 3. Role assignment — how it works

**The panel (production path):** `/admin` → Users & roles (section 05)
→ pick an account, pick one of the six roles → confirm →
`POST /api/admin/users {userId, role}`.

The endpoint, in order:

1. session + `admin` role (401/403 otherwise)
2. rate limit 30/min per admin
3. `role` must be one of the six known roles — `session.rs::ASSIGNABLE_ROLES` (400 otherwise)
4. **self-role changes are refused** (`403 self_role`) — an admin can
   never demote/elevate themselves: no self-lockout, no self-elevation
   chain, and at least one admin (the actor) always remains
5. the target must exist in the auth directory (404 `user_not_found`)
6. `profiles.role` is updated (empty match → 404 — every signup creates
   the row)
7. the linked slugs for psychologist/hall_manager are resolved from
   `psychologists_v2.owner_id` / `gym_places.owner_id`
8. **every live session row of the target is rewritten**
   (`user_role`, `user_psych`, `user_hall`) and the 30s session cache
   entry is dropped → the change is effective immediately; there is no
   stale-privilege window until re-login
9. the action is audited to the service log (`[admin:roles] …`)

**Operator SQL (the bootstrap fallback)** — e.g. promoting the FIRST
admin before the panel exists, or the psychologist/hall links which the
panel deliberately does NOT manage:

```sql
UPDATE public.profiles         SET role = 'admin'         WHERE id = '<auth.users uuid>';
UPDATE public.profiles         SET role = 'sales_manager' WHERE id = '<auth.users uuid>';
UPDATE public.psychologists_v2 SET owner_id = '<auth.users uuid>' WHERE slug = '<slug>';
UPDATE public.gym_places       SET owner_id = '<auth.users uuid>' WHERE slug = '<slug>';
```

After manual SQL the account picks the role up on its next login (or on
the next panel-driven change, which rewrites live sessions).

## 4. Deployment steps for v6.1 (owner)

1. **DB migration (required before the panel can assign the new roles):**
   `node scripts/apply-db.mjs v3.9`
   (needs `SUPABASE_ACCESS_TOKEN` + `SUPABASE_PROJECT_REF`; widens the
   `profiles_role_check` to all six roles — `db/schema-v3.9.sql`.)
2. Deploy the code (Render build compiles the Rust service).
3. Promote the first admin via operator SQL (§3) or keep using the
   existing admin account; every later change goes through the panel.
4. Verify: `/api/auth/me` shows the role; the rail shows the console
   link; cross-role access attempts return 403 (see §5).

## 5. Security invariants (attack-tested 2026-11-29)

- **The role never rides the request** — it is read from the session
  row server-side; no client field can influence it.
- **Unknown roles degrade to `user`** (`session.rs::norm_role`) — a
  tampered/legacy session row can never mint a new privilege.
- **Linked roles degrade without their link** — a psychologist without
  an owned `psychologists_v2` row is a plain user at login; a
  hall_manager without an owned `gym_places` row likewise. The consoles
  re-verify ownership on every action (IDOR-proof: the payload comes
  from `owner_id`, never from a client-supplied slug).
- **Semi admin sees no e-mails and no infrastructure** — the directory
  route 403s and the ops panel is omitted server-side.
- **Sales manager actions are state-machine-checked** — `mark_paid`
  only on `confirmed`+`unpaid` (409 otherwise), `package_status` only
  on `requested` (409 otherwise); both answer with the fresh payload.
- **Rate limits**: 30/min (admin directory, role writes), 60/min (sales
  actions) — human-generous, script-hostile.
- The full attack battery run and its results live in the commit message
  of the v6.1 role-system commit.
