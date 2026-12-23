import { useEffect, useRef, useState } from "react";
import { NavLink, Outlet, useLocation } from "react-router";
import { useTranslation } from "react-i18next";
import { History, House, ScrollText, Settings2, type LucideIcon } from "lucide-react";
import { Logo } from "@/components/common/Logo";
import { StatusDot } from "@/components/common/StatusDot";
import { HostSessionBanner } from "@/components/session/HostSessionBanner";
import { RequiredUpdateBar, UpdateFailureToast, UpdateSidebarNotice } from "@/components/common/UpdateNotice";
import { Tooltip } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { appService } from "@/services/app";
import { useAvailability } from "@/hooks/useAvailability";

const NAV: { to: string; key: string; end: boolean; icon: LucideIcon }[] = [
  { to: "/", key: "nav.home", end: true, icon: House },
  { to: "/history", key: "nav.history", end: false, icon: History },
  { to: "/logs", key: "nav.logs", end: false, icon: ScrollText },
  { to: "/settings", key: "nav.settings", end: false, icon: Settings2 },
];

/**
 * Window frame: a quiet sidebar on the neutral canvas (places of the app, readiness and
 * version) and one white working surface for the current page.
 */
export function AppShell() {
  const { t } = useTranslation();
  const location = useLocation();
  const mainRef = useRef<HTMLElement>(null);

  // Each page starts at the top, like a fresh screen.
  useEffect(() => {
    mainRef.current?.scrollTo({ top: 0 });
  }, [location.pathname]);

  return (
    <div className="flex h-full flex-col">
      <HostSessionBanner />
      <RequiredUpdateBar />
      <UpdateFailureToast />
      <div className="flex min-h-0 flex-1">
        <aside className="flex w-[208px] shrink-0 flex-col px-3 pt-4 pb-3" aria-label={t("nav.primary")}>
          <div className="px-2 pb-5">
            <Logo />
          </div>

          <nav className="flex flex-col gap-0.5">
            {NAV.map(({ to, key, end, icon: Icon }) => (
              <NavLink
                key={to}
                to={to}
                end={end}
                className={({ isActive }) =>
                  cn(
                    "group flex h-8 items-center gap-2.5 rounded-md px-2.5 text-[13.5px] font-medium transition-colors duration-120",
                    isActive ? "bg-surface text-foreground shadow-[0_0_0_1px_var(--border)]" : "text-muted hover:bg-surface-3 hover:text-foreground",
                  )
                }
              >
                {({ isActive }) => (
                  <>
                    <Icon className={cn("size-4 shrink-0", isActive ? "text-accent-text" : "text-subtle group-hover:text-muted")} />
                    {t(key)}
                  </>
                )}
              </NavLink>
            ))}
          </nav>

          <SidebarFooter />
        </aside>

        <main
          ref={mainRef}
          className="@container my-2 mr-2 min-w-0 flex-1 overflow-y-auto rounded-lg border border-border bg-surface"
        >
          <Outlet />
        </main>
      </div>
    </div>
  );
}

/** Whether this computer can receive requests right now, and the app version. */
function SidebarFooter() {
  const { t } = useTranslation();
  const availability = useAvailability();
  const [version, setVersion] = useState<string | null>(null);

  useEffect(() => {
    appService
      .info()
      .then((info) => setVersion(info.version))
      .catch(() => undefined);
  }, []);

  return (
    <div className="mt-auto space-y-2 px-2.5">
      {availability && (
        <Tooltip content={availability.hint} side="right">
          <p className="flex w-fit items-center gap-2 text-[12.5px] font-medium text-muted" tabIndex={0} role="status">
            <StatusDot tone={availability.tone} />
            {availability.label}
          </p>
        </Tooltip>
      )}
      {version && <p className="text-[12px] text-subtle tabular">{t("app.version", { version })}</p>}
      <UpdateSidebarNotice />
    </div>
  );
}
