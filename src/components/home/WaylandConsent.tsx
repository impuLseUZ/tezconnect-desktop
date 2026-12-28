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
        toast.success(t("home.waylandConsent.done"));
      } else if (answer === "once") {
        toast.info(t("home.waylandConsent.everyTime"));
      }
      // Asking again would change nothing on a desktop that remembers no answer.
      if (answer !== "declined") setConsent(true);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setAsking(false);
    }
  };

  return (
    <div className="mt-4 flex max-w-[52ch] gap-2.5 rounded-md border border-border bg-surface-2 px-3.5 py-3 text-[13px] leading-relaxed">
      <MonitorUp className="mt-0.5 size-4 shrink-0 text-accent-text" aria-hidden />
      <div className="min-w-0">
        <p className="font-medium">{t("home.waylandConsent.title")}</p>
        <p className="text-muted">{t("home.waylandConsent.help")}</p>
        <Button variant="secondary" size="sm" className="mt-2.5" disabled={asking} onClick={() => void ask()}>
          {t("home.waylandConsent.allow")}
        </Button>
      </div>
    </div>
  );
}
