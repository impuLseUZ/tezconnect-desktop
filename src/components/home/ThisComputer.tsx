import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { ArrowRight } from "lucide-react";
import { formatBytes } from "@/lib/format";
import { VideoRenderer } from "@/lib/videoRenderer";
import type { DeviceOverview } from "@/types";

/** Secondary facts about this computer, in one compact row. */
export function ThisComputer({ overview }: { overview: DeviceOverview }) {
  const { t } = useTranslation();
  const { system, network } = overview;
  const facts: { label: string; value: string; tech?: boolean }[] = [
    { label: t("device.computerName"), value: overview.computerName },
    { label: t("device.os"), value: system.osVersion },
    { label: t("device.cpu"), value: `${system.cpu} · ${t("device.cpuCores", { count: system.cpuCores })}` },
    { label: t("device.memory"), value: formatBytes(system.totalMemoryBytes) },
    { label: t("device.lanAddress"), value: network.lanAddresses.join(", ") || t("device.noLanAddress"), tech: network.lanAddresses.length > 0 },
  ];

  return (
    <section aria-labelledby="this-computer" className="border-t border-border pt-5">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 pb-3">
        <h2 id="this-computer" className="text-[13px] font-semibold text-muted">
          {t("device.infoTitle")}
        </h2>
        {/* WebKitGTK has no decoder for it. */}
        {overview.canHost && VideoRenderer.isSupported() && (
          <Link
            to="/preview"
            className="inline-flex items-center gap-1 text-[13px] font-medium text-accent-text hover:underline [&_svg]:size-3.5"
          >
            {t("home.checkSharing")}
            <ArrowRight />
          </Link>
        )}
      </div>
      <dl className="grid grid-cols-2 gap-x-6 gap-y-3 @3xl:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1.6fr)_minmax(0,0.6fr)_minmax(0,1fr)]">
        {facts.map((f) => (
          <div key={f.label} className="min-w-0">
            <dt className="text-[12px] text-subtle">{f.label}</dt>
            <dd className={`mt-0.5 truncate text-[13px] ${f.tech ? "tech" : ""}`} title={f.value} data-selectable>
              {f.value}
            </dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
