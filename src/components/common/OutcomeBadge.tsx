import { useTranslation } from "react-i18next";
import { Badge, type BadgeProps } from "@/components/ui/badge";
import type { SessionOutcome } from "@/types";

const TONE: Record<SessionOutcome, BadgeProps["tone"]> = {
  completed: "signal",
  rejected: "warning",
  failed: "danger",
  cancelled: "neutral",
  interrupted: "warning",
};

export function OutcomeBadge({ outcome }: { outcome: SessionOutcome }) {
  const { t } = useTranslation();
  return <Badge tone={TONE[outcome]}>{t(`history.outcome.${outcome}`)}</Badge>;
}
