"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslations } from "next-intl";
import {
  BadgeCheck, Banknote, CalendarDays, Check, LoaderCircle, Package, UserRound, X,
} from "lucide-react";
import { apiUrl } from "@/lib/api-url";
import { toast } from "@/components/Toaster";
import { ConfirmDialog } from "@/components/ConfirmDialog";

/**
 * The sales manager's console (v6.1 role system): GET /api/sales/console
 * on mount → stats + the actionable lists; every action POSTs the same
 * endpoint and answers with the FRESH payload (applied in place, the
 * same contract as the hall console). Two working surfaces:
 *
 *  • payments — psychologist-confirmed sessions still unpaid; the
 *    manager reconciles them ("mark paid", the same status semantics as
 *    the client's own pay: confirmed → paid+upcoming)
 *  • packages — the custom subscription request queue; nobody could
 *    process these before v6.1 — the manager approves or declines
 *
 * Client e-mails travel ONLY for the rows already in these lists (the
 * backend resolves them through the batched GoTrue/profiles pass the
 * psychologist console uses).
 */

type Client = { name: string | null; email: string | null };

type PaymentRow = {
  id: string;
  client: Client;
  psychologistSlug: string;
  startAt: string;
  mode: string;
  price: number | null;
  status: string;
  payment: string;
};

type PackageRow = {
  id: string;
  client: Client;
  features: string[];
  months: number;
  totalPrice: number;
  status: string;
  createdAt: string;
};

type ConsoleData = {
  stats: {
    appointments: {
      requested: number; confirmed: number; upcoming: number; cancelled: number;
      paid: number; unpaid: number;
    };
    revenue: { paidTotal: number; pendingTotal: number };
    packages: {
      total: number; requested: number; approved: number; declined: number;
      requestedValue: number;
    };
  };
  payments: PaymentRow[];
  settled: PaymentRow[];
  packages: PackageRow[];
};

export function SalesConsole({ locale }: { locale: string }) {
  const t = useTranslations("salesApp");

  const [data, setData] = useState<ConsoleData | null>(null);
  const [state, setState] = useState<"loading" | "error" | "ready">("loading");

  const [askPaid, setAskPaid] = useState<PaymentRow | null>(null);
  const [askDecline, setAskDecline] = useState<PackageRow | null>(null);
  const [busy, setBusy] = useState(false);

  const apply = useCallback((d: ConsoleData) => {
    setData(d);
    setState("ready");
  }, []);

  const load = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/sales/console"), { cache: "no-store" });
      if (!res.ok) throw new Error(String(res.status));
      apply((await res.json()) as ConsoleData);
    } catch {
      setState("error");
    }
  }, [apply]);

  useEffect(() => {
    void load();
  }, [load]);

  /* Every POST answers with the fresh payload — one helper for both
   * actions, the same contract as the hall console. */
  const act = useCallback(
    async (body: Record<string, unknown>) => {
      setBusy(true);
      try {
        const res = await fetch(apiUrl("/api/sales/console"), {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        });
        if (!res.ok) throw new Error(String(res.status));
        apply((await res.json()) as ConsoleData);
        return true;
      } catch {
        toast(t("errorAction"), "error");
        return false;
      } finally {
        setBusy(false);
      }
    },
    [apply, t],
  );

  const markPaid = async (row: PaymentRow) => {
    if (await act({ action: "mark_paid", appointmentId: row.id })) {
      toast(t("paidDone"), "success");
    }
  };

  const setPackageStatus = async (row: PackageRow, status: "approved" | "declined") => {
    if (await act({ action: "package_status", packageId: row.id, status })) {
      toast(status === "approved" ? t("approvedDone") : t("declinedDone"), "success");
    }
  };

  /* "12 dekabr 2026, 15:00" — Baku wall clock (the platform's timezone). */
  const when = useMemo(() => {
    const fmt = (iso: string) => {
      try {
        return new Intl.DateTimeFormat(locale, {
          dateStyle: "medium",
          timeStyle: "short",
          timeZone: "Asia/Baku",
        }).format(new Date(iso));
      } catch {
        return iso;
      }
    };
    return fmt;
  }, [locale]);

  const clientLabel = (c: Client) => c.name || c.email || t("client");

  const stat = (value: number | undefined, label: string) => (
    <div>
      <b>{value ?? "—"}</b>
      <span>{label}</span>
    </div>
  );

  const price = (v: number | null) => (v === null ? "—" : `${v} ₼`);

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

      {state === "ready" && data && (
        <>
          {/* 01 — the numbers */}
          <section aria-labelledby="sales-stats" className="blk">
            <h2 id="sales-stats" className="eyebrow"><b>01</b>{t("statsTitle")}</h2>
            <div className="stats" aria-label={t("statsTitle")}>
              {stat(data.stats.appointments.unpaid, t("unpaidTitle"))}
              {stat(data.stats.appointments.paid, t("paidTitle"))}
              {stat(data.stats.revenue.paidTotal, t("revenuePaid"))}
              {stat(data.stats.revenue.pendingTotal, t("revenuePending"))}
              {stat(data.stats.packages.requested, t("pkgRequested"))}
              {stat(data.stats.packages.requestedValue, t("pkgValue"))}
            </div>
            <p className="set-note">{t("statsNote")}</p>
          </section>

          {/* 02 — the payment queue */}
          <section aria-labelledby="sales-payments" className="blk">
            <h2 id="sales-payments" className="eyebrow"><b>02</b>{t("paymentsTitle")}</h2>

            {data.payments.length === 0 ? (
              <p className="lede">{t("paymentsEmpty")}</p>
            ) : (
              <ul className="jrnl" style={{ maxWidth: "46rem" }}>
                {data.payments.map((row) => (
                  <li key={row.id} className="jrnl-entry">
                    <div className="row" style={{ flexWrap: "wrap", gap: ".6rem", alignItems: "center" }}>
                      <span className="chip-ico tinted" aria-hidden><UserRound size={18} /></span>
                      <div style={{ minWidth: "11rem" }}>
                        <b>{clientLabel(row.client)}</b>
                        <span style={{ display: "block", fontSize: ".8125rem", color: "var(--muted)" }}>
                          {row.client.email}
                        </span>
                      </div>
                      <span className="tag">{row.psychologistSlug}</span>
                      <span className="tag" style={{ display: "inline-flex", gap: ".3rem", alignItems: "center" }}>
                        <CalendarDays size={13} aria-hidden />
                        {when(row.startAt)}
                      </span>
                      <b>{price(row.price)}</b>
                      <button
                        type="button"
                        className="btn btn-sm"
                        style={{ marginLeft: "auto" }}
                        onClick={() => setAskPaid(row)}
                        disabled={busy}
                      >
                        {busy ? <LoaderCircle size={14} className="spin" aria-hidden /> : <Banknote size={14} aria-hidden />}
                        {t("markPaid")}
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>

          {/* 03 — the custom package request queue */}
          <section aria-labelledby="sales-packages" className="blk">
            <h2 id="sales-packages" className="eyebrow"><b>03</b>{t("packagesTitle")}</h2>

            {data.packages.length === 0 ? (
              <p className="lede">{t("packagesEmpty")}</p>
            ) : (
              <ul className="jrnl" style={{ maxWidth: "46rem" }}>
                {data.packages.map((row) => (
                  <li key={row.id} className="jrnl-entry">
                    <div className="row" style={{ flexWrap: "wrap", gap: ".6rem", alignItems: "center" }}>
                      <span className="chip-ico tinted" aria-hidden><Package size={18} /></span>
                      <div style={{ minWidth: "11rem" }}>
                        <b>{clientLabel(row.client)}</b>
                        <span style={{ display: "block", fontSize: ".8125rem", color: "var(--muted)" }}>
                          {row.client.email}
                        </span>
                      </div>
                      <span className="tag">{row.features.join(" + ")}</span>
                      <span className="tag">{t("monthsCount", { count: row.months })}</span>
                      <b>{price(row.totalPrice)}</b>
                      <span style={{ marginLeft: "auto", display: "flex", gap: ".5rem" }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void setPackageStatus(row, "approved")}
                          disabled={busy}
                        >
                          <Check size={14} aria-hidden />
                          {t("approve")}
                        </button>
                        <button
                          type="button"
                          className="icon-btn"
                          onClick={() => setAskDecline(row)}
                          disabled={busy}
                          aria-label={t("decline")}
                        >
                          <X size={16} aria-hidden />
                        </button>
                      </span>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>

          {/* 04 — the manager's own audit trail */}
          <section aria-labelledby="sales-settled" className="blk">
            <h2 id="sales-settled" className="eyebrow"><b>04</b>{t("settledTitle")}</h2>

            {data.settled.length === 0 ? (
              <p className="lede">{t("settledEmpty")}</p>
            ) : (
              <ul className="jrnl" style={{ maxWidth: "46rem" }}>
                {data.settled.map((row) => (
                  <li key={row.id} className="jrnl-entry">
                    <div className="row" style={{ flexWrap: "wrap", gap: ".6rem", alignItems: "center" }}>
                      <span className="chip-ico tinted" aria-hidden><BadgeCheck size={18} /></span>
                      <b>{clientLabel(row.client)}</b>
                      <span className="tag">{row.psychologistSlug}</span>
                      <span className="tag" style={{ display: "inline-flex", gap: ".3rem", alignItems: "center" }}>
                        <CalendarDays size={13} aria-hidden />
                        {when(row.startAt)}
                      </span>
                      <b style={{ marginLeft: "auto" }}>{price(row.price)}</b>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </>
      )}

      <ConfirmDialog
        open={askPaid !== null}
        onClose={() => setAskPaid(null)}
        onConfirm={() => {
          const row = askPaid;
          setAskPaid(null);
          if (row) void markPaid(row);
        }}
        message={askPaid
          ? t("markPaidConfirm", { client: clientLabel(askPaid.client), price: price(askPaid.price) })
          : ""}
        confirmLabel={t("markPaid")}
        busy={busy}
      />

      <ConfirmDialog
        open={askDecline !== null}
        onClose={() => setAskDecline(null)}
        onConfirm={() => {
          const row = askDecline;
          setAskDecline(null);
          if (row) void setPackageStatus(row, "declined");
        }}
        message={askDecline
          ? t("declineConfirm", { client: clientLabel(askDecline.client) })
          : ""}
        confirmLabel={t("decline")}
        busy={busy}
      />
    </div>
  );
}
