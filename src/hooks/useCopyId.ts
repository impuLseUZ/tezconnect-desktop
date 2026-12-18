import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { copyText } from "@/services/clipboard";
import { useDeviceStore } from "@/stores/device";

const CONFIRM_MS = 1600;

/** Copies this computer's ID. `copied` stays true briefly so the button can confirm in place. */
export function useCopyId() {
  const { t } = useTranslation();
  const remoteId = useDeviceStore((s) => s.overview?.remoteId);
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current);
  }, []);

  const copy = useCallback(async () => {
    if (!remoteId) return;
    try {
      await copyText(remoteId);
      setCopied(true);
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), CONFIRM_MS);
    } catch {
      toast.error(t("device.copyFailed"));
    }
  }, [remoteId, t]);

  return { copy, copied };
}
