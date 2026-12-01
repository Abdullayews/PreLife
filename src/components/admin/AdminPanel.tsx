"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslations } from "next-intl";
import { LoaderCircle, ShieldHalf, UserRound, Users } from "lucide-react";
import { apiUrl } from "@/lib/api-url";
import { toast } from "@/components/Toaster";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import type { AccountRole } from "@/lib/auth";

/**
 * The administrator's console (v5.4 role system, v6.1 extension): a
 * read-only platform overview — open sessions, the appointment funnel,
 * content counts and user activity. Loads GET /api/admin/console on
 * mount; the numbers are counts computed by the backend (never raw
 * rows).
 *
 * v6.0 (Supabase round): section 04 — the live backend↔Supabase
 * connection panel (mode, project host, GoTrue/PostgREST reachability)
 * so the wiring behind every login is visible instead of guessed from
 * error pages. (v6.1 also fixed the response shape: `supabase` is a
 * SIBLING of `stats`, not inside it — the panel used to read it from
 * the wrong place and the section never rendered.)
 *
 * v6.1 (role extension): the semi_admin role enters the same page and
 * gets sections 01–03 plus an explicit "limited view" notice — the ops
 * panel AND the user manager are full-admin-only, enforced SERVER-SIDE
 * (the backend omits the supabase object entirely for semi_admin and
 * 403s /api/admin/users). Section 05 — Users & roles — is the platform's
 * only role-assignment surface: pick an account, pick one of the six
 * roles, POST /api/admin/users; the backend rewrites profiles, every
 * live session row and the session cache, so the change is effective
 * immediately.
 */

type AdminStats = {
  sessions: number;
  appointments: { requested: number; confirmed: number; upcoming: number; cancelled: number };
  psychologists: number;
  halls: number;
  visibleHalls: number;
  trainers: number;
  customPackages: number;
  journalEntries: number;
  moodLogs: number;
};

type SupaPanel = {
  mode: "emulator" | "project";
  host: string;
  rest: string;
  auth: string;
};

/** One directory row from GET /api/admin/users. */
type AdminUser = {
  id: string;
  email: string;
  name: string | null;
  role: AccountRole;
  confirmed: boolean;
  createdAt: string | null;
  self: boolean;
};

const ROLE_KEYS: AccountRole[] = [
  "user", "psychologist", "hall_manager", "sales_manager", "semi_admin", "admin",
];

export function AdminPanel({ role }: { role: "admin" | "semi_admin" }) {
  const t = useTranslations("adminApp");
  const tacc = useTranslations("settingsPage.account");

  const [stats, setStats] = useState<AdminStats | null>(null);
  const [supa, setSupa] = useState<SupaPanel | null>(null);
  const [state, setState] = useState<"loading" | "error" | "ready">("loading");

  /* Section 05 state — the full admin's user & role manager. */
  const [users, setUsers] = useState<AdminUser[] | null>(null);
  const [usersState, setUsersState] = useState<"idle" | "loading" | "error" | "ready">("idle");
  const [search, setSearch] = useState("");
  const [drafts, setDrafts] = useState<Record<string, AccountRole>>({});
  const [askRole, setAskRole] = useState<AdminUser | null>(null);
  const [roleBusy, setRoleBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/admin/console"), { cache: "no-store" });
      if (!res.ok) throw new Error(String(res.status));
      const body = (await res.json()) as { stats: AdminStats; supabase: SupaPanel | null };
      setStats(body.stats);
      setSupa(body.supabase ?? null);
      setState("ready");
    } catch {
      setState("error");
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const loadUsers = useCallback(async () => {
    setUsersState("loading");
    try {
      const res = await fetch(apiUrl("/api/admin/users"), { cache: "no-store" });
      if (!res.ok) throw new Error(String(res.status));
      const body = (await res.json()) as { users: AdminUser[] };
      setUsers(body.users);
      setDrafts({});
      setUsersState("ready");
    } catch {
      setUsersState("error");
    }
  }, []);

  /* The section loads on demand — a directory of e-mails has no reason
   * to travel to the browser until the admin opens the manager. */
  useEffect(() => {
    if (role === "admin" && usersState === "idle") void loadUsers();
  }, [role, usersState, loadUsers]);

  const roleLabel = (r: AccountRole) =>
    tacc.has(`role_${r}`) ? tacc(`role_${r}`) : tacc("role_user");

  const visibleUsers = useMemo(() => {
    if (!users) return [];
    const q = search.trim().toLowerCase();
    if (!q) return users;
    return users.filter(
      (u) => u.email.toLowerCase().includes(q) || (u.name ?? "").toLowerCase().includes(q),
    );
  }, [users, search]);

  const applyRole = async (user: AdminUser) => {
    const newRole = drafts[user.id];
    if (!newRole || newRole === user.role || roleBusy) return;
    setRoleBusy(true);
    try {
      const res = await fetch(apiUrl("/api/admin/users"), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ userId: user.id, role: newRole }),
      });
      if (!res.ok) throw new Error(String(res.status));
      setUsers((prev) =>
        prev ? prev.map((u) => (u.id === user.id ? { ...u, role: newRole } : u)) : prev,
      );
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[user.id];
        return next;
      });
      toast(t("roleSaved"), "success");
    } catch {
      toast(t("roleSaveFailed"), "error");
    } finally {
      setRoleBusy(false);
    }
  };

  const stat = (value: number | undefined, label: string) => (
    <div>
      <b>{value ?? "—"}</b>
      <span>{label}</span>
    </div>
  );

  return (
    <div className="wrap">
      <header className="page-head">
        <h1 className="display sm">{t("title")}</h1>
        <p className="lede">{t("subtitle")}</p>
      </header>

      {state === "loading" && (
        <p className="lede" style={{ display: "flex", alignItems: "center", gap: ".55rem" }} aria-busy="true">
          <LoaderCircle size={18} className="spin" aria-hidden />
          {t("loading")}
        </p>
      )}

      {state === "error" && (
        <div className="psy-filters">
          <p className="field-error" style={{ margin: 0 }}>{t("errorGeneric")}</p>
          <div className="psy-filter-row">
            <button type="button" className="btn btn-sm" onClick={() => void load()}>
              <LoaderCircle size={14} aria-hidden />
              {t("retry")}
            </button>
          </div>
        </div>
      )}

      {state === "ready" && stats && (
        <>
          <section aria-labelledby="admin-overview" className="blk">
            <h2 id="admin-overview" className="eyebrow"><b>01</b>{t("statsTitle")}</h2>
            <div className="stats" aria-label={t("statsTitle")}>
              {stat(stats.sessions, t("sessionsTitle"))}
              {stat(stats.customPackages, t("packagesTitle"))}
              {stat(stats.journalEntries, t("journalsTitle"))}
              {stat(stats.moodLogs, t("moodTitle"))}
            </div>
            <p className="set-note">
              {t("sessionsDesc")}
            </p>
          </section>

          <section aria-labelledby="admin-appts" className="blk">
            <h2 id="admin-appts" className="eyebrow"><b>02</b>{t("appointmentsTitle")}</h2>
            <div className="stats" aria-label={t("appointmentsTitle")}>
              {stat(stats.appointments.requested, t("appt_requested"))}
              {stat(stats.appointments.confirmed, t("appt_confirmed"))}
              {stat(stats.appointments.upcoming, t("appt_upcoming"))}
              {stat(stats.appointments.cancelled, t("appt_cancelled"))}
            </div>
          </section>

          <section aria-labelledby="admin-content" className="blk">
            <h2 id="admin-content" className="eyebrow"><b>03</b>{t("contentTitle")}</h2>
            <div className="stats" aria-label={t("contentTitle")}>
              {stat(stats.psychologists, t("psychologists"))}
              {stat(stats.halls, t("halls"))}
              {stat(stats.visibleHalls, t("visibleHalls"))}
              {stat(stats.trainers, t("trainers"))}
            </div>
          </section>

          {/* 04 — the ops panel: full admin only. The backend omits the
           * `supabase` object entirely for semi_admin (server-side field
           * gating — this check is the second line, not the only one). */}
          {role === "admin" && supa && (
            <section aria-labelledby="admin-supa" className="blk">
              <h2 id="admin-supa" className="eyebrow"><b>04</b>{t("supabaseTitle")}</h2>
              <dl className="supa-check">
                <div>
                  <dt>{t("supaMode")}</dt>
                  <dd>{supa.mode === "project" ? t("supaModeProject") : t("supaModeEmu")}</dd>
                </div>
                <div>
                  <dt>{t("supaHost")}</dt>
                  <dd className="supa-host">{supa.host}</dd>
                </div>
                <div>
                  <dt>{t("supaRest")}</dt>
                  <dd data-ok={supa.rest === "ok" ? "true" : "false"}>
                    {supa.rest === "ok" ? t("supaOk") : supa.rest || t("supaFail")}
                  </dd>
                </div>
                <div>
                  <dt>{t("supaAuth")}</dt>
                  <dd data-ok={supa.auth === "ok" ? "true" : "false"}>
                    {supa.auth === "ok" ? t("supaOk") : supa.auth || t("supaFail")}
                  </dd>
                </div>
              </dl>
              <p className="set-note">{t("supabaseDesc")}</p>
            </section>
          )}

          {/* 05 — Users & roles: the ONLY role-assignment surface. */}
          {role === "admin" && (
            <section aria-labelledby="admin-users" className="blk">
              <h2 id="admin-users" className="eyebrow"><b>05</b>{t("usersTitle")}</h2>
              <p className="lede" style={{ marginBottom: ".8rem" }}>{t("usersDesc")}</p>

              {usersState === "loading" && (
                <p className="lede" style={{ display: "flex", alignItems: "center", gap: ".55rem" }} aria-busy="true">
                  <LoaderCircle size={18} className="spin" aria-hidden />
                  {t("usersLoading")}
                </p>
              )}

              {usersState === "error" && (
                <div className="psy-filters">
                  <p className="field-error" style={{ margin: 0 }}>{t("usersError")}</p>
                  <div className="psy-filter-row">
                    <button type="button" className="btn btn-sm" onClick={() => void loadUsers()}>
                      <LoaderCircle size={14} aria-hidden />
                      {t("retry")}
                    </button>
                  </div>
                </div>
              )}

              {usersState === "ready" && users && (
                <>
                  <div className="field" style={{ maxWidth: "22rem", marginBottom: ".8rem" }}>
                    <input
                      type="search"
                      value={search}
                      maxLength={80}
                      placeholder={t("usersSearch")}
                      aria-label={t("usersSearch")}
                      onChange={(e) => setSearch(e.target.value)}
                    />
                  </div>

                  {visibleUsers.length === 0 ? (
                    <p className="lede">{t("usersEmpty")}</p>
                  ) : (
                    <ul className="jrnl" style={{ maxWidth: "46rem" }}>
                      {visibleUsers.map((u) => {
                        const draft = drafts[u.id] ?? u.role;
                        const changed = draft !== u.role;
                        return (
                          <li key={u.id} className="jrnl-entry">
                            <div className="row" style={{ flexWrap: "wrap", gap: ".6rem", alignItems: "center" }}>
                              <span className="chip-ico tinted" aria-hidden><UserRound size={18} /></span>
                              <div style={{ minWidth: "12rem" }}>
                                <b>{u.name || u.email.split("@")[0]}</b>
                                <span style={{ display: "block", fontSize: ".8125rem", color: "var(--muted)" }}>
                                  {u.email}
                                  {!u.confirmed && <> · <span className="tag">{t("userUnconfirmed")}</span></>}
                                  {u.self && <> · <span className="tag">{t("selfRow")}</span></>}
                                </span>
                              </div>
                              <div className="field" style={{ width: "11.5rem", marginLeft: "auto" }}>
                                <select
                                  value={draft}
                                  disabled={u.self || roleBusy}
                                  aria-label={t("roleLabel")}
                                  onChange={(e) =>
                                    setDrafts((prev) => ({ ...prev, [u.id]: e.target.value as AccountRole }))}
                                >
                                  {ROLE_KEYS.map((r) => (
                                    <option key={r} value={r}>{roleLabel(r)}</option>
                                  ))}
                                </select>
                              </div>
                              {changed && !u.self && (
                                <button
                                  type="button"
                                  className="btn btn-sm"
                                  onClick={() => setAskRole(u)}
                                  disabled={roleBusy}
                                >
                                  {t("saveRole")}
                                </button>
                              )}
                              {u.self && (
                                <span style={{ fontSize: ".75rem", color: "var(--muted)", maxWidth: "10rem" }}>
                                  {t("selfHint")}
                                </span>
                              )}
                            </div>
                          </li>
                        );
                      })}
                    </ul>
                  )}

                  <p className="set-note" style={{ maxWidth: "46rem", marginTop: ".8rem" }}>
                    <Users size={15} aria-hidden />
                    <span>{t("hintLink")}</span>
                  </p>
                </>
              )}
            </section>
          )}

          {/* The semi admin's explicit boundary — the ops panel and the
           * user manager are omitted server-side, this says so plainly. */}
          {role === "semi_admin" && (
            <section aria-labelledby="admin-limited" className="blk">
              <h2 id="admin-limited" className="eyebrow"><b>04</b>{t("limitedTitle")}</h2>
              <div className="set-panel" style={{ maxWidth: "44rem" }}>
                <div className="set-head" style={{ display: "flex", gap: ".9rem", alignItems: "center" }}>
                  <span className="chip-ico tinted" aria-hidden><ShieldHalf size={22} /></span>
                  <p style={{ margin: 0 }} className="lede">{t("limitedNotice")}</p>
                </div>
              </div>
            </section>
          )}
        </>
      )}

      <ConfirmDialog
        open={askRole !== null}
        onClose={() => setAskRole(null)}
        onConfirm={() => {
          const u = askRole;
          setAskRole(null);
          if (u) void applyRole(u);
        }}
        message={askRole ? t("roleChangeConfirm", { email: askRole.email, role: roleLabel(drafts[askRole.id] ?? askRole.role) }) : ""}
        confirmLabel={t("saveRole")}
        busy={roleBusy}
      />
    </div>
  );
}
