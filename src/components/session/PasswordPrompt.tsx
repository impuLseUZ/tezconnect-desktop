import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { KeyRound, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { PasswordQuestion } from "@/lib/viewerPeer";

/**
 * Viewer: the other computer is connected but shows nothing yet. Its access password
 * opens it; so does the person there pressing "Allow", hence the second line.
 */
export function PasswordPrompt({
  question,
  checking,
  onSubmit,
  onCancel,
}: {
  question: PasswordQuestion;
  checking: boolean;
  onSubmit: (password: string) => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  // Each question is new: the previous password was wrong.
  useEffect(() => {
    setPassword("");
    inputRef.current?.focus();
  }, [question.nonce]);

  const wrong = question.wrong && !checking;
  return (
    <form
      aria-labelledby="password-prompt-title"
      className="w-[min(380px,calc(100vw-32px))] overflow-hidden rounded-lg border border-border bg-surface text-left text-foreground shadow-pop"
      onSubmit={(e) => {
        e.preventDefault();
        if (password && !checking) onSubmit(password);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") onCancel();
      }}
    >
      <div className="px-6 pt-5 pb-5">
        <h2 id="password-prompt-title" className="flex items-center gap-2 text-[15px] font-semibold">
          <KeyRound className="size-4 text-accent-text" aria-hidden />
          {t("session.password.title")}
        </h2>
        <p className="mt-1.5 text-[13px] leading-relaxed text-muted">{t("session.password.hint")}</p>
        <Input
          ref={inputRef}
          type="password"
          className="mt-4"
          autoComplete="off"
          maxLength={128}
          aria-label={t("session.password.title")}
          aria-invalid={wrong || undefined}
          aria-describedby={wrong ? "password-prompt-error" : undefined}
          disabled={checking}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
        {wrong && (
          <p id="password-prompt-error" role="alert" className="mt-2 text-[12.5px] text-danger">
            {t("session.password.wrong", { count: question.left })}
          </p>
        )}
      </div>
      <div className="flex justify-end gap-2 border-t border-border bg-surface-2 px-6 py-3.5">
        <Button type="button" variant="secondary" onClick={onCancel}>
          {t("session.viewer.cancel")}
        </Button>
        <Button type="submit" disabled={!password || checking}>
          {checking && <Loader2 className="animate-spin" />}
          {t("session.password.submit")}
        </Button>
      </div>
    </form>
  );
}
