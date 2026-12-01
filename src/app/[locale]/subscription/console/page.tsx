import type { Metadata } from "next";
import { getTranslations, setRequestLocale } from "next-intl/server";
import { requireUser } from "@/lib/auth";
import { AppPageShell } from "@/components/AppPageShell";
import { SalesConsole } from "@/components/sales/SalesConsole";

type Props = { params: Promise<{ locale: string }> };

/**
 * The sales manager's console (v6.1 role system) — payment reconciliation
 * for psychologist appointments and the custom subscription package
 * request queue. Only the sales_manager role enters; everyone else gets
 * a no-access notice. The full member UI stays available — the console
 * is an ADDITIONAL management surface (the rail link), exactly like the
 * psychologist/hall consoles.
 */
export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const { locale } = await params;
  const t = await getTranslations({ locale, namespace: "salesApp" });
  return { title: t("title") };
}

export default async function SalesConsolePage({ params }: Props) {
  const { locale } = await params;
  setRequestLocale(locale);
  const user = await requireUser(locale, "/subscription/console");
  const t = await getTranslations({ locale, namespace: "salesApp" });

  return (
    <AppPageShell locale={locale}>
      {user.role === "sales_manager" ? (
        <SalesConsole locale={locale} />
      ) : (
        <div className="wrap">
          <header className="page-head">
            <h1 className="display sm">{t("title")}</h1>
          </header>
          <p className="lede">{t("noAccess")}</p>
        </div>
      )}
    </AppPageShell>
  );
}
