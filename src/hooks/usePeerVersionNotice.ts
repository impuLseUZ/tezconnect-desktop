import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { appVersion, versionNotice } from "@/lib/version";

/**
 * Once per session, warns when the two sides run different Tez Connect versions: the
 * older side is asked to update, the newer side learns that some things may not work.
 * `peerVersion` comes from the other side's hello on the input channel; until it
 * arrives nothing is shown.
 */
export function usePeerVersionNotice(sessionId: string | null, connectedAtMs: number | null, peerVersion: string | null) {
  const { t } = useTranslation();
  const [mine, setMine] = useState<string | null>(null);
  const shownFor = useRef<string | null>(null);

  useEffect(() => {
    void appVersion().then(setMine);
  }, []);

  useEffect(() => {
    if (!sessionId || !connectedAtMs || !mine || peerVersion === null || shownFor.current === sessionId) return;
    shownFor.current = sessionId;
    const notice = versionNotice(mine, peerVersion);
    if (!notice) return;
    const text = t(`session.version.${notice.kind}`, { mine: notice.mine, theirs: notice.theirs });
    toast.warning(text, { id: `version-${sessionId}`, duration: 15_000 });
  }, [sessionId, connectedAtMs, peerVersion, mine, t]);
}
