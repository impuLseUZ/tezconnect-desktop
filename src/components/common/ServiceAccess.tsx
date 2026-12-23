import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";
import type { ServiceState } from "@/types";

/**
 * Settings: the Windows service for administrator windows, UAC prompts and the lock
 * screen. Shown only where this copy of the program can have it.
 */
export function ServiceAccess() {
  const { t } = useTranslation();
  const [state, setState] = useState<ServiceState>("unavailable");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    appService.serviceState().then(setState, () => undefined);
  }, []);

  if (state === "unavailable") return null;

  const change = async (on: boolean) => {
    setBusy(true);
    try {
      setState(await appService.setService(on));
      toast.success(t(on ? "settings.service.turnedOn" : "settings.service.turnedOff"));
    } catch (e) {
      toast.error(errorMessage(e));
      appService.serviceState().then(setState, () => undefined);
    } finally {
      setBusy(false);
    }
  };
  const help = { on: "settings.service.helpOn", off: "settings.service.helpOff", repair: "settings.service.helpRepair" }[state];

  return (
    <div className="flex flex-col gap-3 py-4 @2xl:flex-row @2xl:items-center @2xl:justify-between @2xl:gap-10">
      <div className="min-w-0">
        <p className="text-[13.5px] font-medium">{t("settings.service.title")}</p>
        <p className="mt-0.5 max-w-[56ch] text-[12.5px] leading-relaxed text-muted">{t(help)}</p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {busy && <Loader2 className="size-4 animate-spin text-muted" aria-hidden />}
        {state === "repair" ? (
          <>
            <Button variant="secondary" size="sm" disabled={busy} onClick={() => void change(true)}>
              {t("settings.service.repair")}
            </Button>
            <Button variant="secondary" size="sm" disabled={busy} onClick={() => void change(false)}>
              {t("settings.service.turnOff")}
            </Button>
          </>
        ) : (
          <Switch
            checked={state === "on"}
            disabled={busy}
            onCheckedChange={(on) => void change(on)}
            aria-label={t("settings.service.title")}
          />
        )}
      </div>
    </div>
  );
}
