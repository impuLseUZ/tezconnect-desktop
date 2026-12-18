import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useNow } from "@/hooks/useNow";
import { appVersion, HELLO_WAIT_MS, versionNotice } from "@/lib/version";

/**
 * Once per session, warns when the two sides run different Tez Connect versions: the
 * older side is asked to update, the newer side learns that some things may not work.
 * `peerVersion` comes from the other side's hello on the input channel; when none has
 * arrived a few seconds after connecting, the other side is older than 0.2.0.
 */
export function usePeerVersionNotice(sessionId: string | null, connectedAtMs: number | null, peerVersion: string | null) {
  const { t } = useTranslation();
  const [mine, setMine] = useState<string | null>(null);
  const shownFor = useRef<string | null>(null);
  const waiting = !!sessionId && !!connectedAtMs && peerVersion === null && shownFor.current !== sessionId;
  const now = useNow(1000, waiting);

  useEffect(() => {
    void appVersion().then(setMine);
  }, []);

  useEffect(() => {
    if (!sessionId || !connectedAtMs || !mine || shownFor.current === sessionId) return;
    const waited = now - connectedAtMs >= HELLO_WAIT_MS;
    if (peerVersion === null && !waited) return;
    shownFor.current = sessionId;
    const notice = versionNotice(mine, peerVersion, waited);
    if (!notice) return;
    const text =
      notice.kind === "theirsUnknown"
        ? t("session.version.theirsUnknown")
        : t(`session.version.${notice.kind}`, { mine: notice.mine, theirs: notice.theirs });
    toast.warning(text, { id: `version-${sessionId}`, duration: 15_000 });
  }, [sessionId, connectedAtMs, peerVersion, mine, now, t]);
}
