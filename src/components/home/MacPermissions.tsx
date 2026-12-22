import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, ShieldAlert } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";
import type { HostPermission, HostPermissions } from "@/types";

/** How often to look again while something is missing (the person is in System Settings). */
const RECHECK_MS = 2000;

/** Polls the macOS permissions while any is missing; null on platforms without them. */
function useHostPermissions(): HostPermissions | null {
  const [permissions, setPermissions] = useState<HostPermissions | null>(null);
  useEffect(() => {
    let alive = true;
    let timer = 0;
    const check = async () => {
      try {
        const next = await appService.hostPermissions();
        if (!alive) return;
        setPermissions(next);
        if (next && (!next.screenRecording || !next.accessibility)) timer = window.setTimeout(() => void check(), RECHECK_MS);
      } catch {
        // Nothing to show; the session itself reports what macOS refused.
      }
    };
    void check();
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, []);
  return permissions;
}

/**
 * On a Mac: what still has to be allowed in System Settings before others can see and
 * control this computer. Hidden once both are allowed, and on Windows.
 */
export function MacPermissions() {
  const { t } = useTranslation();
  const permissions = useHostPermissions();
  if (!permissions || (permissions.screenRecording && permissions.accessibility)) return null;

  const request = async (permission: HostPermission) => {
    try {
      await appService.requestHostPermission(permission);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const rows: { id: HostPermission; label: string; help: string }[] = [
    { id: "screenRecording", label: t("home.macPermissions.screen"), help: t("home.macPermissions.screenHelp") },
    { id: "accessibility", label: t("home.macPermissions.accessibility"), help: t("home.macPermissions.accessibilityHelp") },
  ];

  return (
    <div role="alert" className="mt-4 max-w-[52ch] rounded-md border border-warning/40 bg-warning-soft px-3.5 py-3 text-[13px] leading-relaxed">
      <p className="flex items-center gap-2 font-semibold text-warning">
        <ShieldAlert className="size-4 shrink-0" aria-hidden />
        {t("home.macPermissions.title")}
      </p>
      <ul className="mt-2 space-y-2">
        {rows.map((row) => {
          const granted = permissions[row.id];
          return (
            <li key={row.id} className="flex items-center justify-between gap-3">
              <span className="min-w-0">
                <span className="font-medium text-foreground">{row.label}</span>
                <span className="block text-foreground/75">{row.help}</span>
              </span>
              {granted ? (
                <span className="flex shrink-0 items-center gap-1 text-signal">
                  <Check className="size-3.5" aria-hidden />
                  {t("home.macPermissions.granted")}
                </span>
              ) : (
                <Button variant="secondary" size="sm" className="shrink-0" onClick={() => void request(row.id)}>
                  {t("home.macPermissions.allow")}
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      <p className="mt-2 text-foreground/75">{t("home.macPermissions.note")}</p>
    </div>
  );
}
