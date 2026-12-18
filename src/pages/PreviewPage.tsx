import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Maximize2, Minimize2, MonitorPlay, Play, ScanLine, Square } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Page, PageHeader } from "@/components/common/PageHeader";
import { VideoRenderer } from "@/lib/videoRenderer";
import { cn } from "@/lib/utils";
import { errorMessage } from "@/services/ipc";
import { previewService } from "@/services/preview";
import type { EndReason, MonitorInfo, PipelineStats, StreamInfo } from "@/types";

type Phase = "idle" | "starting" | "live" | "ended";
type Scale = "fit" | "actual";

function Stat({ label, value, hint }: { label: string; value: ReactNode; hint?: string }) {
  return (
    <div className="flex items-baseline justify-between gap-3 py-1.5 text-[13px]" title={hint}>
      <dt className="text-muted">{label}</dt>
      <dd className="text-[13px] font-medium tabular">{value}</dd>
    </div>
  );
}

export function PreviewPage() {
  const { t } = useTranslation();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rendererRef = useRef<VideoRenderer | null>(null);
  const [monitors, setMonitors] = useState<MonitorInfo[]>([]);
  const [monitorId, setMonitorId] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const [stream, setStream] = useState<StreamInfo | null>(null);
  const [stats, setStats] = useState<PipelineStats | null>(null);
  const [renderedFps, setRenderedFps] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  const [scale, setScale] = useState<Scale>("fit");
  const [fullscreen, setFullscreen] = useState(false);
  const supported = VideoRenderer.isSupported();

  useEffect(() => {
    previewService
      .monitors()
      .then((list) => {
        setMonitors(list);
        setMonitorId((current) => current ?? list.find((m) => m.isPrimary)?.id ?? list[0]?.id ?? null);
      })
      .catch((e) => setProblem(errorMessage(e)));
  }, []);

  const describeEnd = useCallback(
    (reason: EndReason): string | null => {
      switch (reason.kind) {
        case "stopped":
        case "sinkClosed":
          return null;
        case "monitorDisconnected":
          return t("preview.monitorDisconnected");
        case "error":
          return reason.message;
      }
    },
    [t],
  );

  const stop = useCallback(async () => {
    try {
      await previewService.stop();
    } catch (e) {
      setProblem(errorMessage(e));
    }
    rendererRef.current?.close();
    rendererRef.current = null;
    setPhase((p) => (p === "idle" ? p : "ended"));
  }, []);

  const start = async () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    setProblem(null);
    setStats(null);
    setStream(null);
    setPhase("starting");
    const renderer = new VideoRenderer(
      canvas,
      (message) => setProblem(t("preview.decodeError", { message })),
      () => void previewService.requestKeyframe().catch(() => undefined),
    );
    rendererRef.current = renderer;
    try {
      await previewService.start(
        monitorId,
        (packet) => renderer.push(packet),
        (event) => {
          if (event.type === "stream") {
            setStream(event.info);
            renderer
              .configure(event.info)
              .then(() => setPhase("live"))
              .catch((e) => setProblem(errorMessage(e)));
          } else if (event.type === "stats") {
            setStats(event.stats);
            setRenderedFps(renderer.takeRendered());
          } else {
            const message = describeEnd(event.reason);
            if (message) setProblem(message);
            renderer.close();
            setPhase("ended");
          }
        },
      );
    } catch (e) {
      setProblem(errorMessage(e));
      setPhase("ended");
    }
  };

  // Stop capturing when leaving the page.
  useEffect(
    () => () => {
      void previewService.stop().catch(() => undefined);
      rendererRef.current?.close();
    },
    [],
  );

  const toggleFullscreen = useCallback(async (on: boolean) => {
    setFullscreen(on);
    try {
      await getCurrentWindow().setFullscreen(on);
    } catch {
      // The viewer still fills the window if the OS refuses fullscreen.
    }
  }, []);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void toggleFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen, toggleFullscreen]);

  const running = phase === "starting" || phase === "live";
  const monitorOptions = monitors.map((m) => ({
    value: m.id,
    label: `${m.name} · ${m.width}×${m.height}${m.isPrimary ? ` · ${t("preview.primary")}` : ""}`,
  }));

  return (
    <Page wide>
      <PageHeader
        title={t("preview.title")}
        subtitle={t("preview.subtitle")}
        actions={
          <>
            {monitorOptions.length > 1 && monitorId && (
              <Select
                ariaLabel={t("preview.display")}
                value={monitorId}
                options={monitorOptions}
                onChange={setMonitorId}
                className="min-w-56"
              />
            )}
            {running ? (
              <Button variant="secondary" onClick={() => void stop()}>
                <Square />
                {t("preview.stop")}
              </Button>
            ) : (
              <Button onClick={() => void start()} disabled={!supported || monitors.length === 0}>
                <Play />
                {t("preview.start")}
              </Button>
            )}
          </>
        }
      />

      {!supported && <p className="mb-4 text-[13px] text-danger">{t("preview.unsupported")}</p>}
      {problem && (
        <p role="alert" className="mb-4 rounded-md bg-danger-soft px-3 py-2 text-[13px] text-danger">
          {problem}
        </p>
      )}

      <div className="grid grid-cols-1 gap-4 @4xl:grid-cols-[1fr_280px]">
        <div className="flex flex-col overflow-hidden rounded-lg border border-border">
          <div
            className={cn(
              "relative bg-stage",
              fullscreen ? "fixed inset-0 z-50" : "min-h-[300px] flex-1 @4xl:min-h-[420px]",
              scale === "actual" ? "overflow-auto" : "overflow-hidden",
            )}
          >
            <canvas
              ref={canvasRef}
              className={cn(
                phase === "live" ? "block" : "hidden",
                // Fit: letterbox the picture inside the viewer, keeping its aspect ratio.
                scale === "fit" && "absolute inset-0 h-full w-full object-contain",
              )}
              style={
                scale === "actual" && stream
                  ? // 1 video pixel = 1 physical screen pixel.
                    { width: stream.width / window.devicePixelRatio, height: stream.height / window.devicePixelRatio }
                  : undefined
              }
            />
            {phase !== "live" && (
              <div className="absolute inset-0 grid place-items-center text-white/55">
                {phase === "starting" ? (
                  <p className="flex items-center gap-2 text-[13px]">
                    <ScanLine className="size-4 animate-pulse" />
                    {t("preview.starting")}
                  </p>
                ) : (
                  <div className="max-w-sm px-6 text-center">
                    <MonitorPlay className="mx-auto size-6 text-white/40" />
                    <p className="mt-3 text-[15px] font-semibold text-white/85">{t("preview.emptyTitle")}</p>
                    <p className="mt-1 text-[13px] text-white/55">{t("preview.emptyHint")}</p>
                  </div>
                )}
              </div>
            )}
            {phase === "live" && (
              <div className="absolute top-3 right-3 flex items-center gap-1.5 rounded-lg bg-black/60 p-1">
                <Segmented
                  tone="stage"
                  ariaLabel={t("preview.scale")}
                  value={scale}
                  onChange={setScale}
                  options={[
                    { value: "fit", label: t("preview.fit") },
                    { value: "actual", label: "100%" },
                  ]}
                />
                <Button
                  variant="ghost"
                  size="icon"
                  className="text-white hover:bg-white/10 hover:text-white"
                  aria-label={fullscreen ? t("preview.exitFullscreen") : t("preview.fullscreen")}
                  onClick={() => void toggleFullscreen(!fullscreen)}
                >
                  {fullscreen ? <Minimize2 /> : <Maximize2 />}
                </Button>
              </div>
            )}
          </div>
        </div>

        <div className="@4xl:border-l @4xl:border-border @4xl:pl-5">
          <h2 className="text-[15px] font-semibold">{t("preview.statsTitle")}</h2>
          {stream ? (
            <>
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <Badge tone={stream.encoder.hardware ? "signal" : "warning"}>
                  {stream.encoder.hardware ? t("preview.hardware") : t("preview.software")}
                </Badge>
                <span className="truncate text-[12px] text-muted" title={stream.encoder.name}>
                  {stream.encoder.name}
                </span>
              </div>
              <dl className="mt-3 divide-y divide-border">
                <Stat label={t("preview.resolution")} value={`${stream.width}×${stream.height}`} />
                <Stat label={t("preview.codec")} value={stream.codec} />
                <Stat label={t("preview.captureFps")} value={stats ? stats.captureFps.toFixed(0) : "—"} hint={t("preview.captureFpsHint")} />
                <Stat label={t("preview.encodeFps")} value={stats ? stats.encodeFps.toFixed(0) : "—"} />
                <Stat label={t("preview.shownFps")} value={stats ? String(renderedFps) : "—"} />
                <Stat label={t("preview.bitrate")} value={stats ? `${(stats.bitrateKbps / 1000).toFixed(1)} Mbit/s` : "—"} />
                <Stat
                  label={t("preview.latency")}
                  value={stats ? `${stats.latencyAvgMs.toFixed(1)} ms` : "—"}
                  hint={t("preview.latencyHint")}
                />
                <Stat label={t("preview.cpu")} value={stats ? `${stats.cpuPercent.toFixed(1)} %` : "—"} />
                <Stat label={t("preview.memory")} value={stats ? `${stats.memoryMb} MB` : "—"} />
              </dl>
              <p className="mt-3 text-[12px] text-muted" data-selectable>{stream.gpu}</p>
            </>
          ) : (
            <p className="mt-2 text-[13px] text-muted">{t("preview.statsEmpty")}</p>
          )}
        </div>
      </div>
      <p className="mt-4 text-[12.5px] text-muted">{t("preview.mirrorNote")}</p>
    </Page>
  );
}
