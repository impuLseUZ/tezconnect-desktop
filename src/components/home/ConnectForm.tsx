import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { digitCount, groupRemoteIdInput } from "@/lib/format";
import { cn } from "@/lib/utils";
import { useDial } from "@/hooks/useDial";
import { useDeviceStore } from "@/stores/device";

type Mode = "id" | "address";
const IPV4 = /^((25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(25[0-5]|2[0-4]\d|1?\d?\d)(:\d{1,5})?$/;

/** The second key action: reach another computer by its ID or, as a fallback, by IP address. */
export function ConnectForm() {
  const { t } = useTranslation();
  const ownId = useDeviceStore((s) => s.overview?.remoteId);
  const inputRef = useRef<HTMLInputElement>(null);
  const [mode, setMode] = useState<Mode>("id");
  const [value, setValue] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const { dial, starting, busy } = useDial();
  const digits = digitCount(value);

  /** Checks the input before asking the core, so mistakes are explained right here. */
  const validate = (): string | null => {
    const raw = value.trim();
    if (mode === "address") return IPV4.test(raw) ? null : t("home.errors.address");
    if (digits !== 9) return t("home.errors.digits", { count: digits });
    const id = raw.replace(/\D/g, "");
    if (id.startsWith("0")) return t("errors.keys.remoteIdLeadingZero");
    if (id === ownId) return t("errors.keys.ownId");
    return null;
  };

  const submit = async () => {
    if (busy || starting) return;
    const invalid = validate();
    if (invalid) {
      setProblem(invalid);
      inputRef.current?.focus();
      return;
    }
    setProblem(null);
    const failed = await dial(value.trim());
    if (failed) setProblem(failed);
  };

  const switchMode = () => {
    setMode((m) => (m === "id" ? "address" : "id"));
    setValue("");
    setProblem(null);
    inputRef.current?.focus();
  };

  const hint = problem ?? (busy ? t("home.busy") : mode === "id" ? t("home.connectHelp") : t("home.addressHelp"));

  return (
    <section aria-labelledby="connect-title" className="min-w-0">
      <h2 id="connect-title" className="text-[13px] font-semibold text-muted">
        {t("home.connectTitle")}
      </h2>

      <form
        className="mt-3 flex gap-2"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div className="relative min-w-0 flex-1">
          <input
            ref={inputRef}
            id="connect-input"
            inputMode={mode === "id" ? "numeric" : "decimal"}
            autoComplete="off"
            spellCheck={false}
            placeholder={mode === "id" ? t("home.placeholder") : t("home.addressPlaceholder")}
            aria-label={mode === "id" ? t("home.inputLabel") : t("home.addressLabel")}
            aria-invalid={problem ? true : undefined}
            aria-describedby="connect-hint"
            value={value}
            disabled={busy}
            onChange={(e) => {
              setValue(mode === "id" ? groupRemoteIdInput(e.target.value) : e.target.value.replace(/[^\d.:]/g, ""));
              if (problem) setProblem(null);
            }}
            className={cn(
              "h-11 w-full rounded-md border border-border-strong/80 bg-surface pr-14 pl-3.5 text-[18px] font-semibold text-foreground",
              "shadow-[inset_0_1px_1px_rgb(16_18_24/0.04)] transition-[border-color,box-shadow] duration-120",
              "placeholder:font-normal placeholder:text-subtle/70 hover:border-border-strong",
              "focus-visible:border-accent focus-visible:outline-none focus-visible:ring-3 focus-visible:ring-accent/18",
              "disabled:opacity-60 aria-invalid:border-danger aria-invalid:focus-visible:ring-danger/15",
              mode === "id" ? "digits tracking-[0.02em]" : "tech",
            )}
          />
          {mode === "id" && value && (
            <span
              className={cn(
                "pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-[12px] font-medium tabular",
                digits === 9 ? "text-signal" : "text-subtle",
              )}
              aria-hidden
            >
              {digits}/9
            </span>
          )}
        </div>
        <Button type="submit" size="lg" disabled={busy || starting || !value.trim()} className="min-w-[124px]">
          {starting ? <Loader2 className="animate-spin" /> : null}
          {starting ? t("home.connecting") : t("home.connect")}
          {!starting && <ArrowRight />}
        </Button>
      </form>

      <div className="mt-2 flex flex-wrap items-start justify-between gap-x-4 gap-y-1">
        <p
          id="connect-hint"
          className={cn("max-w-[48ch] text-[13px] leading-relaxed", problem ? "text-danger" : "text-muted")}
          role={problem ? "alert" : undefined}
        >
          {hint}
        </p>
        <Button variant="link" size="sm" onClick={switchMode} disabled={busy}>
          {mode === "id" ? t("home.byAddress") : t("home.byNumber")}
        </Button>
      </div>
    </section>
  );
}
