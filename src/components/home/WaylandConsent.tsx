import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { MonitorUp } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";

/**
 * On a Wayland desktop: lets the person answer its "share your screen" window now, while
 * they are here, instead of when someone connects. Hidden once the desktop remembers.
 */
export function WaylandConsent() {
  const { t } = useTranslation();
  const [consent, setConsent] = useState<boolean | null>(null);
  const [asking, setAsking] = useState(false);

  useEffect(() => {
    // Nothing to show on failure; the desktop asks when someone connects.
    appService.screenConsent().then(setConsent, () => {});
  }, []);

  if (consent !== false) return null;

  const ask = async () => {
    setAsking(true);
    try {
      const answer = await appService.askScreenConsent();
      if (answer === "remembered") {
        setConsent(true);
        toast.success(t("home.waylandConsent.done"));
      } else if (answer === "once") {
        toast.info(t("home.waylandConsent.everyTime"));
      }
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setAsking(false);
    }
  };

  return (
    <div className="mt-4 flex max-w-[52ch] items-center justify-between gap-3 rounded-md border border-border bg-surface-2 px-3.5 py-3 text-[13px] leading-relaxed">
      <p className="flex min-w-0 gap-2.5">
        <MonitorUp className="mt-0.5 size-4 shrink-0 text-accent-text" aria-hidden />
        <span>
          <span className="block font-medium">{t("home.waylandConsent.title")}</span>
          <span className="block text-muted">{t("home.waylandConsent.help")}</span>
        </span>
      </p>
      <Button variant="secondary" size="sm" className="shrink-0" disabled={asking} onClick={() => void ask()}>
        {t("home.waylandConsent.allow")}
      </Button>
    </div>
  );
}
