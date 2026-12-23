import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { accessService } from "@/services/access";
import { errorMessage } from "@/services/ipc";

const MIN = 8;

/** Settings: the access password of this computer. `on` is null until it is known. */
export function PasswordAccess({ on, onChange }: { on: boolean | null; onChange: (on: boolean) => void }) {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const longEnough = Array.from(password).length >= MIN;
  const differs = repeat !== "" && repeat !== password;

  const close = () => {
    setEditing(false);
    setPassword("");
    setRepeat("");
  };
  const run = async (work: () => Promise<void>, nowOn: boolean, done: string) => {
    setBusy(true);
    try {
      await work();
      onChange(nowOn);
      close();
      toast.success(done);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="py-4">
      <div className="flex flex-col gap-3 @2xl:flex-row @2xl:items-center @2xl:justify-between @2xl:gap-10">
        <div className="min-w-0">
          <p className="text-[13.5px] font-medium">{t("settings.access.title")}</p>
          <p className="mt-0.5 max-w-[56ch] text-[12.5px] leading-relaxed text-muted">{t(on ? "settings.access.helpOn" : "settings.access.helpOff")}</p>
        </div>
        {!editing && on !== null && (
          <div className="flex shrink-0 gap-2">
            <Button variant="secondary" size="sm" disabled={busy} onClick={() => setEditing(true)}>
              {t(on ? "settings.access.change" : "settings.access.set")}
            </Button>
            {on && (
              <Button
                variant="secondary"
                size="sm"
                disabled={busy}
                onClick={() => void run(accessService.turnOff, false, t("settings.access.turnedOff"))}
              >
                {t("settings.access.turnOff")}
              </Button>
            )}
          </div>
        )}
      </div>
      {editing && (
        <form
          className="mt-4 max-w-[340px] space-y-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (!longEnough || repeat !== password || busy) return;
            void run(() => accessService.setPassword(password), true, t("settings.access.saved"));
          }}
        >
          <label className="block text-[12.5px] font-medium">
            {t("settings.access.password")}
            <Input
              autoFocus
              type="password"
              autoComplete="new-password"
              maxLength={128}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              aria-describedby="access-password-rule"
              className="mt-1 font-normal"
            />
          </label>
          <p id="access-password-rule" className="text-[12.5px] leading-relaxed text-muted">
            {t("settings.access.rule")}
          </p>
          <label className="block text-[12.5px] font-medium">
            {t("settings.access.repeat")}
            <Input
              type="password"
              autoComplete="new-password"
              maxLength={128}
              value={repeat}
              onChange={(e) => setRepeat(e.target.value)}
              aria-invalid={differs || undefined}
              className="mt-1 font-normal"
            />
          </label>
          {differs && (
            <p role="alert" className="text-[12.5px] text-danger">
              {t("settings.access.differs")}
            </p>
          )}
          <div className="flex gap-2 pt-1">
            <Button type="submit" size="sm" disabled={!longEnough || repeat !== password || busy}>
              {busy && <Loader2 className="animate-spin" />}
              {t("settings.general.save")}
            </Button>
            <Button type="button" size="sm" variant="secondary" disabled={busy} onClick={close}>
              {t("session.viewer.cancel")}
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}
