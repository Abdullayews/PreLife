#!/usr/bin/env bash
# seed-role-users.sh — the six-role test fixtures for the LOCAL emu store.
#
# Creates the v6.1 role-system test accounts through the REAL public APIs
# (signup → e-mail verification → login), bootstraps the first admin via
# the emu store file (the operator-SQL equivalent), then dogfoods the
# production path for every other role: POST /api/admin/users — including
# the live-session-rewrite check (sales logs in as a plain user, gets the
# role, and /api/auth/me flips WITHOUT a re-login).
#
# Also injects the sales console's working data (a confirmed-unpaid
# appointment + a settled one) through the store file — the only way to
# reach that state without a linked psychologist account in the emu.
#
# Usage:  bash scripts/seed-role-users.sh   (backend must be RUNNING first)
set -u
API="http://127.0.0.1:3030"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STORE="$ROOT/db/emu-store.json"
PW="PreLife-Test-2026"
APIPID=""

health() { curl -s -m 3 "$API/api/health" >/dev/null 2>&1; }

stop_api() {
  APIPID="$(pgrep -f 'target/debug/prelife-api' | head -1)"
  if [ -n "$APIPID" ]; then
    kill "$APIPID" 2>/dev/null
    for _ in $(seq 1 40); do pgrep -f 'target/debug/prelife-api' >/dev/null 2>&1 || break; sleep 0.25; done
    pkill -9 -f 'target/debug/prelife-api' 2>/dev/null
  fi
}
start_api() {
  ( cd "$ROOT/mini-services/prelife-api" && setsid ./target/debug/prelife-api >> /tmp/prelife-api.log 2>&1 < /dev/null & )
  for _ in $(seq 1 120); do health && return 0; sleep 0.5; done
  echo "backend did not come up"; exit 1
}

# signup EMAIL -> verifies via the returned devLink -> prints nothing
signup() {
  local email="$1" name="$2"
  local link
  link="$(curl -s -m 10 -X POST "$API/api/auth/signup" \
    -H "content-type: application/json" \
    -d "{\"email\":\"$email\",\"password\":\"$PW\",\"name\":\"$name\",\"locale\":\"en\"}" \
    | python3 -c 'import sys,json
try: print(json.load(sys.stdin).get("devLink",""))
except Exception: print("")')"
  [ -n "$link" ] || { echo "signup $email failed"; exit 1; }
  curl -s -m 10 -o /dev/null "$link"
}

echo "== health =="
health || { echo "backend not running on :3030"; exit 1; }

echo "== 1. six accounts through the real signup + verification flow =="
signup user@prelife.test  "Test User"
signup admin@prelife.test "Test Admin"
signup semi@prelife.test  "Test Semi"
signup sales@prelife.test "Test Sales"
signup psy@prelife.test   "Test Psych"
signup hall@prelife.test  "Test Hall"

echo "== 2. bootstrap the first admin through the store file =="
stop_api
python3 - "$STORE" <<'PYEOF'
import json, sys, uuid
path = sys.argv[1]
d = json.load(open(path, encoding="utf-8"))
profiles = d.setdefault("tables", {}).setdefault("profiles", [])
def find(email):
    for r in profiles:
        if r.get("id"):
            auth = {u.get("id"): u for u in d.get("authUsers", [])}
            if auth.get(r["id"], {}).get("email") == email:
                return r
    return None
admin = find("admin@prelife.test")
assert admin, "admin profile row missing"
admin["role"] = "admin"

# The sales console's working data: a psychologist-confirmed, unpaid
# appointment and an already-settled one for user@prelife.test. These
# states are normally reached through the psychologist console (which
# needs a linked psychologist account — impossible in the emu without
# a seeded owner link), so the fixture writes them directly.
user = find("user@prelife.test")
assert user, "user profile row missing"
appts = d["tables"].setdefault("appointments", [])
slug = appts[0].get("psychologist_slug") if appts else "aygun-eliyeva"
def appt(status, payment):
    return {
        "id": str(uuid.uuid4()), "user_id": user["id"],
        "psychologist_slug": slug, "start_at": "2026-12-24T10:00:00+00:00",
        "mode": "online", "price": 40, "status": status, "payment": payment,
        "message": "attack-battery fixture", "created_at": "2026-11-29T09:00:00+00:00",
    }
appts = [a for a in appts if a.get("message") != "attack-battery fixture"]
appts.append(appt("confirmed", "unpaid"))
appts.append(appt("upcoming", "paid"))
d["tables"]["appointments"] = appts
json.dump(d, open(path, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
print("store updated: admin role + 2 fixture appointments (slug:", slug, ")")
PYEOF
start_api

echo "== 3. dogfood: roles through the production path (admin panel API) =="
# sales logs in FIRST as a plain user — the live-rewrite check below
# depends on this session existing before the change.
C_SALES="$(curl -s -D - -o /dev/null -m 10 -X POST "$API/api/auth/login" \
  -H "content-type: application/json" \
  -d '{"email":"sales@prelife.test","password":"'"$PW"'","locale":"en"}' \
  | grep -i '^set-cookie: pl_session=' | head -1 | sed -E 's/^[Ss]et-[Cc]ookie: pl_session=([^;]+).*/\1/')"

C_ADMIN="$(curl -s -D - -o /dev/null -m 10 -X POST "$API/api/auth/login" \
  -H "content-type: application/json" \
  -d '{"email":"admin@prelife.test","password":"'"$PW"'","locale":"en"}' \
  | grep -i '^set-cookie: pl_session=' | head -1 | sed -E 's/^[Ss]et-[Cc]ookie: pl_session=([^;]+).*/\1/')"
[ -n "$C_ADMIN" ] || { echo "admin login failed"; exit 1; }

uid_of() {
  curl -s -m 10 -H "Cookie: pl_session=$C_ADMIN" "$API/api/admin/users" \
    | python3 -c 'import sys,json
us=json.load(sys.stdin).get("users",[])
print(next((u["id"] for u in us if u["email"]=="'$1'"), "")'
}
assign() { # EMAIL ROLE
  local code
  code="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST "$API/api/admin/users" \
    -H "Cookie: pl_session=$C_ADMIN" -H "content-type: application/json" \
    -d "{\"userId\":\"$(uid_of "$1")\",\"role\":\"$2\"}")"
  echo "  assign $1 -> $2 : HTTP $code"
}

assign sales@prelife.test sales_manager
assign semi@prelife.test   semi_admin
assign psy@prelife.test    psychologist
assign hall@prelife.test   hall_manager

echo "== 4. live rewrite check — sales session flips without re-login =="
sleep 1  # session cache drop is immediate; 1s just lets stdout settle
ROLE="$(curl -s -m 10 -H "Cookie: pl_session=$C_SALES" "$API/api/auth/me" \
  | python3 -c 'import sys,json
try: print((json.load(sys.stdin).get("user") or {}).get("role","?"))
except Exception: print("ERR")')"
echo "  sales /api/auth/me role: $ROLE (session minted BEFORE the change)"
[ "$ROLE" = "sales_manager" ] && echo "  LIVE REWRITE OK" || { echo "  LIVE REWRITE FAILED"; exit 1; }

echo "== 5. working data for the sales queue (real APIs) =="
# a custom package request from the plain user
PKG_CODE="$(curl -s -m 10 -H "Cookie: pl_session=$(curl -s -D - -o /dev/null -m 10 -X POST "$API/api/auth/login" -H 'content-type: application/json' -d '{"email":"user@prelife.test","password":"'"$PW"'","locale":"en"}' | grep -i '^set-cookie: pl_session=' | head -1 | sed -E 's/^[Ss]et-[Cc]ookie: pl_session=([^;]+).*/\1/')" \
  "$API/api/content/subscription" >/dev/null 2>&1; echo done)"
C_USER="$(curl -s -D - -o /dev/null -m 10 -X POST "$API/api/auth/login" \
  -H "content-type: application/json" \
  -d '{"email":"user@prelife.test","password":"'"$PW"'","locale":"en"}' \
  | grep -i '^set-cookie: pl_session=' | head -1 | sed -E 's/^[Ss]et-[Cc]ookie: pl_session=([^;]+).*/\1/')"
PKG="$(curl -s -m 10 -X POST "$API/api/subscription/custom" \
  -H "Cookie: pl_session=$C_USER" -H "content-type: application/json" \
  -d '{"features":["gym","meditation"],"months":3}')"
echo "  custom package: $(echo "$PKG" | head -c 160)"

echo "SEED DONE — run: bash scripts/role-attack-battery.sh"
