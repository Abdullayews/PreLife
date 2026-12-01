#!/usr/bin/env bash
# role-attack-battery.sh — the v6.1 role-system security battery.
#
# Runs against the LOCAL backend (127.0.0.1:3030, SUPABASE_EMU=1) and
# attacks every role boundary of the six-role system:
#   cross-role endpoint access, privilege escalation via the role
#   assignment API, session forgery, CSRF origin checks, XSS payload
#   smuggling through signup, input validation and rate limits.
#
# Prerequisites (one-time, per fresh emu store):
#   1. the backend is running (bun run dev in mini-services/prelife-api)
#   2. scripts/seed-role-users.sh has created the six test accounts
#
# Usage:  bash scripts/role-attack-battery.sh
set -u
API="http://127.0.0.1:3030"
PASS=0
FAIL=0

note()  { printf '  %s\n' "$*"; }
ok()    { PASS=$((PASS+1)); printf '  \033[32mPASS\033[0m %s\n' "$*"; }
bad()   { FAIL=$((FAIL+1)); printf '  \033[31mFAIL\033[0m %s\n' "$*"; }

# expect CODE METHOD PATH [COOKIE] [BODY_JSON] [EXTRA_CURL_ARGS...]
expect() {
  local code="$1" method="$2" path="$3" cookie="${4:-}" body="${5:-}"
  shift 5 2>/dev/null || shift $#
  local args=(-s -o /dev/null -w '%{http_code}' -X "$method" "$API$path" -m 10)
  [ -n "$cookie" ] && args+=(-H "Cookie: pl_session=$cookie")
  [ -n "$body" ]  && args+=(-H "content-type: application/json" -d "$body")
  args+=("$@")
  local got
  got="$(curl "${args[@]}")"
  if [ "$got" = "$code" ]; then ok "$method $path -> $got ($code)"; else bad "$method $path -> $got (wanted $code)"; fi
}

# login EMAIL PASSWORD -> prints the pl_session token (empty on failure)
login() {
  curl -s -m 10 -X POST "$API/api/auth/login" \
    -H "content-type: application/json" \
    -d "{\"email\":\"$1\",\"password\":\"$2\",\"locale\":\"en\"}" \
    | python3 -c 'import sys,json
try:
    d=json.load(sys.stdin)
    u=d.get("user") or {}
    print(u.get("role",""), u.get("psychSlug") or "-", u.get("hallSlug") or "-")
except Exception:
    print("ERR")'
}

cookie_of() {
  curl -s -m 10 -D - -o /dev/null -X POST "$API/api/auth/login" \
    -H "content-type: application/json" \
    -d "{\"email\":\"$1\",\"password\":\"$2\",\"locale\":\"en\"}" \
    | grep -i '^set-cookie: pl_session=' | head -1 | sed -E 's/^[Ss]et-[Cc]ookie: pl_session=([^;]+).*/\1/'
}

PW="PreLife-Test-2026"
echo "== 1. sessions + role resolution =="
C_ADMIN="$(cookie_of admin@prelife.test "$PW")";  [ -n "$C_ADMIN" ]  && ok "admin login"    || bad "admin login"
C_SEMI="$(cookie_of semi@prelife.test "$PW")";    [ -n "$C_SEMI" ]  && ok "semi login"     || bad "semi login"
C_SALES="$(cookie_of sales@prelife.test "$PW")";  [ -n "$C_SALES" ] && ok "sales login"    || bad "sales login"
C_USER="$(cookie_of user@prelife.test "$PW")";    [ -n "$C_USER" ]  && ok "user login"     || bad "user login"
C_PSY="$(cookie_of psy@prelife.test "$PW")";      [ -n "$C_PSY" ]   && ok "psy login"      || bad "psy login"
C_HALL="$(cookie_of hall@prelife.test "$PW")";    [ -n "$C_HALL" ]  && ok "hall login"     || bad "hall login"

# the role /api/auth/me reports for each account (unlinked psy/hall must degrade to user)
check_me() {
  local cookie="$1" want_role="$2" label="$3"
  local got
  got="$(curl -s -m 10 -H "Cookie: pl_session=$cookie" "$API/api/auth/me" \
    | python3 -c 'import sys,json
try:
    u=(json.load(sys.stdin).get("user") or {})
    print(u.get("role","?"))
except Exception:
    print("ERR")')"
  if [ "$got" = "$want_role" ]; then ok "/api/auth/me $label -> $got"; else bad "/api/auth/me $label -> $got (wanted $want_role)"; fi
}
check_me "$C_ADMIN" admin admin
check_me "$C_SEMI" semi_admin "semi (unlinked)"
check_me "$C_SALES" sales_manager sales
check_me "$C_USER" user user
check_me "$C_PSY" user "psy (UNLINKED — must degrade)"
check_me "$C_HALL" user "hall (UNLINKED — must degrade)"

echo "== 2. cross-role endpoint access (every wrong role must be denied) =="
# admin console: admin+semi only
expect 200 GET  /api/admin/console "$C_ADMIN"
expect 200 GET  /api/admin/console "$C_SEMI"
expect 403 GET  /api/admin/console "$C_SALES"
expect 403 GET  /api/admin/console "$C_USER"
expect 403 GET  /api/admin/console "$C_PSY"
expect 403 GET  /api/admin/console "$C_HALL"
expect 401 GET  /api/admin/console ""
# user directory: admin only (semi gets 403 — no e-mails for the monitoring role)
expect 200 GET  /api/admin/users "$C_ADMIN"
expect 403 GET  /api/admin/users "$C_SEMI"
expect 403 GET  /api/admin/users "$C_SALES"
expect 403 GET  /api/admin/users "$C_USER"
expect 401 GET  /api/admin/users ""
# sales console: sales only — even the full admin is NOT sales
expect 200 GET  /api/sales/console "$C_SALES"
expect 403 GET  /api/sales/console "$C_ADMIN"
expect 403 GET  /api/sales/console "$C_SEMI"
expect 403 GET  /api/sales/console "$C_USER"
expect 401 GET  /api/sales/console ""
# the pre-existing consoles keep their guards (psych console's v3.4
# contract answers 401 unauthorized for a logged-in non-psychologist —
# a denial either way; gym console uses 403)
expect 403 GET  /api/gym/console   "$C_SALES"
expect 401 GET  /api/psych/console "$C_SALES"
expect 403 GET  /api/gym/console   "$C_ADMIN"
expect 401 GET  /api/psych/console "$C_ADMIN"

echo "== 3. semi_admin must NOT receive the Supabase ops panel =="
SUPA_ADMIN="$(curl -s -m 10 -H "Cookie: pl_session=$C_ADMIN" "$API/api/admin/console" | python3 -c 'import sys,json; print("present" if (json.load(sys.stdin).get("supabase")) else "absent")')"
SUPA_SEMI="$(curl -s -m 10 -H "Cookie: pl_session=$C_SEMI"  "$API/api/admin/console" | python3 -c 'import sys,json; print("present" if (json.load(sys.stdin).get("supabase")) else "absent")')"
[ "$SUPA_ADMIN" = "present" ] && ok "admin receives supabase panel" || bad "admin supabase panel $SUPA_ADMIN"
[ "$SUPA_SEMI" = "absent" ]   && ok "semi_admin does NOT receive supabase panel (server-side omission)" || bad "semi_admin supabase panel $SUPA_SEMI"

echo "== 4. privilege escalation via POST /api/admin/users =="
ADMIN_ID="$(curl -s -m 10 -H "Cookie: pl_session=$C_ADMIN" "$API/api/admin/users" | python3 -c 'import sys,json
us=json.load(sys.stdin).get("users",[])
print(next((u["id"] for u in us if u.get("self")), ""))')"
USER_ID="$(curl -s -m 10 -H "Cookie: pl_session=$C_ADMIN" "$API/api/admin/users" | python3 -c 'import sys,json
us=json.load(sys.stdin).get("users",[])
print(next((u["id"] for u in us if u["email"]=="user@prelife.test"), ""))')"
[ -n "$ADMIN_ID" ] && ok "admin sees own row flagged self" || bad "self flag missing"
[ -n "$USER_ID" ]  && ok "admin sees user row" || bad "user row missing"

expect 403 POST /api/admin/users "$C_USER"  "{\"userId\":\"$ADMIN_ID\",\"role\":\"admin\"}"   # plain user escalates
expect 403 POST /api/admin/users "$C_SEMI"  "{\"userId\":\"$ADMIN_ID\",\"role\":\"admin\"}"   # semi escalates
expect 403 POST /api/admin/users "$C_SALES" "{\"userId\":\"$ADMIN_ID\",\"role\":\"admin\"}"   # sales escalates
expect 403 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"$ADMIN_ID\",\"role\":\"user\"}"    # SELF-role lockout guard
expect 400 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"$USER_ID\",\"role\":\"superadmin\"}" # unknown role
expect 400 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"\",\"role\":\"admin\"}"
expect 404 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"no-such-user\",\"role\":\"admin\"}"
expect 401 POST /api/admin/users ""         "{\"userId\":\"$USER_ID\",\"role\":\"admin\"}"

echo "== 5. session forgery =="
expect 401 GET /api/admin/console "forged-token-value-123"
expect 401 GET /api/admin/users   "00000000-0000-0000-0000-000000000000"
expect 401 GET /api/me/profile    "%3Cscript%3E"
# /api/auth/me's contract is 200 + user:null for an unknown token — the
# forged cookie must NOT mint a session (the body check is the assertion)
ME_NULL="$(curl -s -m 10 -H "Cookie: pl_session=a.b.c" "$API/api/auth/me" \
  | python3 -c 'import sys,json
try: print("null" if (json.load(sys.stdin).get("user") is None) else "SESSION")
except Exception: print("ERR")')"
[ "$ME_NULL" = "null" ] && ok "forged cookie -> /api/auth/me user:null (no session minted)" || bad "forged cookie minted a session: $ME_NULL"

echo "== 6. CSRF — foreign Origin on unsafe methods =="
expect 403 POST /api/auth/login "" '{"email":"admin@prelife.test","password":"x","locale":"en"}' -H "Origin: https://evil.example"
expect 403 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"$USER_ID\",\"role\":\"user\"}" -H "Origin: https://evil.example"
# no Origin at all (curl / server-to-server) passes the guard by design —
# a browser cannot strip its Origin header, so this path is SSR-only
expect 200 POST /api/admin/users "$C_ADMIN" "{\"userId\":\"$USER_ID\",\"role\":\"user\"}"

echo "== 7. sales actions — input validation + state machine =="
APPT_ID="$(curl -s -m 10 -H "Cookie: pl_session=$C_SALES" "$API/api/sales/console" | python3 -c 'import sys,json
p=(json.load(sys.stdin).get("payments") or [])
print(p[0]["id"] if p else "")')"
if [ -n "$APPT_ID" ]; then
  expect 403 POST /api/sales/console "$C_USER"  "{\"action\":\"mark_paid\",\"appointmentId\":\"$APPT_ID\"}"
  expect 403 POST /api/sales/console "$C_ADMIN" "{\"action\":\"mark_paid\",\"appointmentId\":\"$APPT_ID\"}"
  expect 400 POST /api/sales/console "$C_SALES" "{\"action\":\"mark_paid\",\"appointmentId\":\"\"}"
  expect 400 POST /api/sales/console "$C_SALES" "{\"action\":\"nuke\",\"appointmentId\":\"$APPT_ID\"}"
  expect 404 POST /api/sales/console "$C_SALES" "{\"action\":\"mark_paid\",\"appointmentId\":\"no-such-row\"}"
  expect 400 POST /api/sales/console "$C_SALES" "{\"action\":\"package_status\",\"packageId\":\"x\",\"status\":\"maybe\"}"
  # the happy path, then the state machine: paid twice is a 409
  expect 200 POST /api/sales/console "$C_SALES" "{\"action\":\"mark_paid\",\"appointmentId\":\"$APPT_ID\"}"
  expect 409 POST /api/sales/console "$C_SALES" "{\"action\":\"mark_paid\",\"appointmentId\":\"$APPT_ID\"}"
else
  note "(no confirmed-unpaid appointment in the store — mark_paid paths partially skipped)"
fi
expect 401 POST /api/sales/console "" "{\"action\":\"mark_paid\",\"appointmentId\":\"1\"}"

echo "== 8. XSS payload smuggling (signup name charset gate) =="
XS='<img src=x onerror=alert(1)>'
XS_CODE="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST "$API/api/auth/signup" \
  -H "content-type: application/json" \
  -d "{\"email\":\"xss-$RANDOM@prelife.test\",\"password\":\"$PW\",\"name\":\"$XS\",\"locale\":\"en\"}")"
[ "$XS_CODE" = "400" ] && ok "signup rejects script-tag name (400)" || bad "signup script-tag name -> $XS_CODE"
# Quote-heavy names are ALLOWED (display text — PostgREST values are
# parameterized JSON, React escapes at render); the assertion is the
# value round-trips as a plain JSON string, never markup.
QR_NAME="O'Brien (Baku); --"
QR_EMAIL="quote-$RANDOM@prelife.test"
QR_SIGNUP="$(curl -s -m 10 -X POST "$API/api/auth/signup" \
  -H "content-type: application/json" \
  -d "{\"email\":\"$QR_EMAIL\",\"password\":\"$PW\",\"name\":\"$QR_NAME\",\"locale\":\"en\"}")"
QR_CODE="$(echo "$QR_SIGNUP" | python3 -c 'import sys,json; print("201" if json.load(sys.stdin).get("devLink") else "ERR")')"
QR_LINK="$(echo "$QR_SIGNUP" | python3 -c 'import sys,json; print(json.load(sys.stdin).get("devLink",""))')"
[ -n "$QR_LINK" ] && curl -s -m 10 -o /dev/null "$QR_LINK"
[ "$QR_CODE" = "201" ] && ok "quote-heavy name accepted (display text)" || bad "quote-heavy name -> $QR_CODE"
QR_ROUND="$(curl -s -m 10 -X POST "$API/api/auth/login" \
  -H "content-type: application/json" \
  -d "{\"email\":\"$QR_EMAIL\",\"password\":\"$PW\",\"locale\":\"en\"}" \
  | python3 -c 'import sys,json
try: print((json.load(sys.stdin).get("user") or {}).get("name",""))
except Exception: print("ERR")')"
[ "$QR_ROUND" = "$QR_NAME" ] && ok "name round-trips as a JSON string verbatim" || bad "name round-trip: $QR_ROUND"

echo "== 9. the removed emu REST surface must stay gone =="
expect 404 GET  /api/supa-emu/rest/v1/profiles
expect 404 POST /api/supa-emu/auth/v1/admin/users "" '{}'
expect 404 GET  /api/supa-emu/auth/v1/token

echo "== 10. rate limit on the role-assignment surface =="
LIMITED=0
for i in $(seq 1 34); do
  code="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST "$API/api/admin/users" \
    -H "Cookie: pl_session=$C_ADMIN" -H "content-type: application/json" \
    -d "{\"userId\":\"$USER_ID\",\"role\":\"user\"}")"
  [ "$code" = "429" ] && { LIMITED=1; ok "rate limit engaged at call #$i (429)"; break; }
done
[ "$LIMITED" = "0" ] && bad "35 role writes never hit the 30/min limit"

echo
echo "RESULT: $PASS passed, $FAIL failed"
[ "$FAIL" = "0" ] || exit 1
