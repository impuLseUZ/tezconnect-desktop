import { useCallback, useEffect, useRef, useState, type DragEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Navigate, useNavigate } from "react-router";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity,
  ArrowLeft,
  Check,
  Eye,
  Loader2,
  Maximize2,
  Minimize2,
  MousePointer2,
  Paperclip,
  RotateCcw,
  Unplug,
  X,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { KeysMenu } from "@/components/session/KeysMenu";
import { MonitorPicker } from "@/components/session/MonitorPicker";
import { PasswordPrompt } from "@/components/session/PasswordPrompt";
import { TransfersPanel } from "@/components/session/TransfersPanel";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { Tooltip } from "@/components/ui/tooltip";
import { useNow } from "@/hooks/useNow";
import { usePeerVersionNotice } from "@/hooks/usePeerVersionNotice";
import { formatBitrate, formatClock, formatDuration, formatRemoteId } from "@/lib/format";
import { NativePicture } from "@/lib/nativePeer";
import { canSendSystemKeys, isMacViewer, keyMode, RemoteInput, shortcutMessages, type PictureElement } from "@/lib/remoteInput";
import { viewerConnection } from "@/lib/viewerConnection";
import type { ViewerStats } from "@/lib/viewerPeer";
import { cn } from "@/lib/utils";
import { appService } from "@/services/app";
import { filesService } from "@/services/files";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import { useSessionStore, useViewerConnection } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { SessionEnd, SessionPhase, SessionSnapshot } from "@/types";

type Scale = "fit" | "actual";
const STEPS: SessionPhase[] = ["resolving", "connecting", "awaitingApproval", "negotiating"];
const TOOLBAR_HIDE_MS = 2500;
/** Full screen while controlling: the toolbar reappears with the pointer this close to the top. */
const TOOLBAR_REVEAL_EDGE_PX = 48;
/** The host's first "control allowed" arrives right after connecting; no toast for it. */
const CONTROL_TOAST_QUIET_MS = 5000;

/** Outgoing session: progress while connecting, the remote screen while live, the outcome afterwards. */
export function SessionPage() {
  const snapshot = useSessionStore((s) => s.snapshot);
  if (!snapshot || snapshot.role !== "viewer") return <Navigate to="/" replace />;
  return snapshot.phase === "active" ? <LiveView snapshot={snapshot} /> : <StatusView snapshot={snapshot} />;
}

function peerLabel(s: SessionSnapshot): string {
  return s.peer.name ?? (formatRemoteId(s.peer.remoteId) || s.peer.address || "");
}

// ---------------------------------------------------------------- before and after

/** Endings that are not failures: someone simply ended or withdrew. */
const NORMAL_ENDS: SessionEnd["kind"][] = ["localEnded", "remoteEnded", "cancelled"];

function StatusView({ snapshot }: { snapshot: SessionSnapshot }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const dismiss = useSessionStore((s) => s.dismiss);
  const [busy, setBusy] = useState(false);
  const ended = snapshot.phase === "ended";

  const cancel = async () => {
    setBusy(true);
    try {
      await sessionService.end(snapshot.id);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const home = () => {
    dismiss();
    navigate("/");
  };
  const retry = async () => {
    const target = snapshot.peer.remoteId ?? snapshot.peer.address;
    if (!target) return;
    setBusy(true);
    try {
      useSessionStore.getState().apply(await sessionService.connect(target));
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  // Esc goes back once it's over, or cancels while connecting.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || busy) return;
      if (ended) home();
      else void cancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  return (
    <div className="flex h-full flex-col overflow-y-auto bg-background">
      <div className="m-auto w-[min(440px,100%)] px-6 py-12">
        <div className="rounded-lg border border-border bg-surface shadow-[0_1px_2px_rgb(16_18_24/0.04)]">
          <div className="px-6 pt-6 pb-5">
            <p className="text-[12.5px] font-semibold text-muted">
              {t(ended ? "session.viewer.endedEyebrow" : "session.viewer.eyebrow")}
            </p>
            <p className="mt-1.5 text-[20px] leading-tight font-semibold" data-selectable>
              {snapshot.peer.remoteId ? (
                <span className="digits">{formatRemoteId(snapshot.peer.remoteId)}</span>
              ) : (
                <span className="tech">{snapshot.peer.address}</span>
              )}
            </p>
            {snapshot.peer.name && <p className="mt-0.5 truncate text-[13px] text-muted">{snapshot.peer.name}</p>}
          </div>

          <div className="border-t border-border px-6 py-5">
            {ended && snapshot.end ? <EndSummary end={snapshot.end} snapshot={snapshot} /> : <Steps snapshot={snapshot} />}
          </div>

          <div className="flex justify-end gap-2 border-t border-border bg-surface-2 px-6 py-3.5">
            {ended ? (
              <>
                <Button variant="secondary" onClick={home}>
                  <ArrowLeft />
                  {t("session.viewer.home")}
                </Button>
                {snapshot.end && canRetry(snapshot.end) && (
                  <Button onClick={() => void retry()} disabled={busy}>
                    <RotateCcw />
                    {t("session.viewer.retry")}
                  </Button>
                )}
              </>
            ) : (
              <Button variant="secondary" onClick={() => void cancel()} disabled={busy}>
                <X />
                {t("session.viewer.cancel")}
              </Button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * The stages of reaching another computer; each says what is happening in plain words.
 * Through the server there is no lookup on the local network.
 */
function Steps({ snapshot }: { snapshot: SessionSnapshot }) {
  const { t } = useTranslation();
  const steps = snapshot.viaServer ? STEPS.filter((s) => s !== "resolving") : STEPS;
  const current = Math.max(0, steps.indexOf(snapshot.phase));
  return (
    <ol className="space-y-3.5" aria-label={t("session.viewer.progress")}>
      {steps.map((step, i) => {
        const state = i < current ? "done" : i === current ? "current" : "pending";
        return (
          <li key={step} className="flex gap-3" aria-current={state === "current" ? "step" : undefined}>
            <span
              className={cn(
                "mt-px grid size-5 shrink-0 place-items-center rounded-full [&_svg]:size-3",
                state === "done" && "bg-signal-soft text-signal",
                state === "current" && "text-accent-text",
                state === "pending" && "border border-border-strong",
              )}
              aria-hidden
            >
              {state === "done" && <Check strokeWidth={3} />}
              {state === "current" && <Loader2 className="!size-4 animate-spin" />}
            </span>
            <div className="min-w-0">
              <p className={cn("text-[13.5px]", state === "pending" ? "text-subtle" : "font-medium", state === "done" && "text-muted")}>
                {t(`session.viewer.step.${step}`)}
              </p>
              {state === "current" && (
                <p className="mt-0.5 text-[12.5px] leading-relaxed text-muted" aria-live="polite">
                  {t(`session.viewer.stepHint.${step === "connecting" && snapshot.viaServer ? "connectingServer" : step}`, {
                    name: peerLabel(snapshot),
                  })}
                </p>
              )}
            </div>
          </li>
        );
      })}
    </ol>
  );
}

function canRetry(end: SessionEnd): boolean {
  return !["localEnded", "remoteEnded", "wrongId", "incompatible"].includes(end.kind);
}

function EndSummary({ end, snapshot }: { end: SessionEnd; snapshot: SessionSnapshot }) {
  const { t } = useTranslation();
  const lasted = snapshot.connectedAtMs ? Date.now() - snapshot.connectedAtMs : null;
  const failure = !NORMAL_ENDS.includes(end.kind);
  return (
    <div className="flex gap-3" role={failure ? "alert" : "status"}>
      <span
        className={cn(
          "grid size-8 shrink-0 place-items-center rounded-full [&_svg]:size-4",
          failure ? "bg-danger-soft text-danger" : "bg-surface-3 text-muted",
        )}
        aria-hidden
      >
        {failure ? <XCircle /> : <Unplug />}
      </span>
      <div className="min-w-0">
        <p className="text-[14.5px] font-semibold">{t(`session.end.${end.kind}.title`)}</p>
        <p className="mt-1 text-[13px] leading-relaxed text-muted" data-selectable>
          {end.kind === "error" ? end.message : t(`session.end.${end.kind}.hint`)}
        </p>
        {lasted != null && <p className="mt-2 text-[12.5px] text-subtle">{t("session.viewer.lasted", { duration: formatDuration(lasted) })}</p>}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- live

type Quality = "good" | "fair" | "poor" | "unknown";

/** Connection quality from round trip and loss, as people read it: bars. */
function quality(stats: ViewerStats | null): Quality {
  if (!stats || stats.rttMs == null) return "unknown";
  if (stats.rttMs < 80 && stats.lossPercent < 2) return "good";
  if (stats.rttMs < 200 && stats.lossPercent < 6) return "fair";
  return "poor";
}

function SignalBars({ level }: { level: Quality }) {
  const filled = { good: 3, fair: 2, poor: 1, unknown: 0 }[level];
  const color = { good: "bg-signal", fair: "bg-warning", poor: "bg-danger", unknown: "bg-white/25" }[level];
  return (
    <span className="flex h-3.5 items-end gap-[2px]" aria-hidden>
      {[0.45, 0.72, 1].map((h, i) => (
        <span key={i} className={cn("w-[3px] rounded-[1px]", i < filled ? color : "bg-white/20")} style={{ height: `${h * 100}%` }} />
      ))}
    </span>
  );
}

function LiveView({ snapshot }: { snapshot: SessionSnapshot }) {
  const { t } = useTranslation();
  const { stream, stats, controlAllowed, inputRefused, peerVersion, peerMac, clipboardTooLarge, filesAllowed, transfers, lastSaved, monitors, monitor, password, passwordChecking } =
    useViewerConnection();
  const peerMacRef = useRef(peerMac);
  peerMacRef.current = peerMac;
  usePeerVersionNotice(snapshot.id, snapshot.connectedAtMs, peerVersion);
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  /** Pictures decoded by the program itself (no WebRTC in this WebView), drawn on a canvas. */
  const native = stream instanceof NativePicture ? stream : null;
  const stageRef = useRef<HTMLDivElement>(null);
  const mountedAt = useRef(Date.now());
  const previousControl = useRef(controlAllowed);
  const [hasPicture, setHasPicture] = useState(false);
  const [scale, setScale] = useState<Scale>("fit");
  const [fullscreen, setFullscreen] = useState(false);
  const [showStats, setShowStats] = useState(false);
  const [showFiles, setShowFiles] = useState(false);
  const [dragging, setDragging] = useState(false);
  const dragDepth = useRef(0);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [toolbarVisible, setToolbarVisible] = useState(true);
  const [ending, setEnding] = useState(false);
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const now = useNow(1000);
  const level = quality(stats);

  useEffect(() => {
    if (stream instanceof NativePicture) {
      setHasPicture(false);
      return canvasRef.current ? stream.attach(canvasRef.current, () => setHasPicture(true)) : undefined;
    }
    const video = videoRef.current;
    if (video && video.srcObject !== stream) {
      video.srcObject = stream;
      setHasPicture(false);
    }
  }, [stream]);

  const scaleRef = useRef(scale);
  scaleRef.current = scale;

  // Windows only: elsewhere the setting has no effect and the system keeps its keys.
  const systemKeys = useSettingsStore((s) => s.settings?.sendSystemKeys ?? true) && canSendSystemKeys();

  // Remote control: while the host allows it, mouse and keyboard over the picture go to it.
  useEffect(() => {
    const stage = stageRef.current;
    const video: PictureElement | null = native ?? videoRef.current;
    if (!controlAllowed || !stage || !video) return;
    const mac = isMacViewer();
    const input = new RemoteInput(
      {
        stage,
        video,
        contain: () => scaleRef.current === "fit",
        keyMode: () =>
          keyMode(mac, peerMacRef.current, useSettingsStore.getState().settings?.macCmdAsCtrl ?? true),
        capture: (on) => {
          if (!systemKeys) return;
          void sessionService.setKeyCapture(on).catch((e: unknown) => {
            void appService.logEvent(`viewer UI: cannot take the keyboard: ${errorMessage(e)}`);
          });
        },
      },
      viewerConnection.sendInput,
    );
    let stop: (() => void) | null = null;
    let gone = false;
    if (systemKeys) {
      void sessionService
        .onKeyCaptured((key) => input.captured(key.code, key.down))
        .then((unlisten) => {
          if (gone) unlisten();
          else stop = unlisten;
        })
        .catch(() => undefined);
    }
    stage.focus({ preventScroll: true });
    return () => {
      gone = true;
      input.dispose();
      stop?.();
    };
  }, [controlAllowed, systemKeys, native]);

  useEffect(() => {
    if (previousControl.current === controlAllowed) return;
    previousControl.current = controlAllowed;
    if (controlAllowed && Date.now() - mountedAt.current < CONTROL_TOAST_QUIET_MS) return;
    toast(t(controlAllowed ? "session.viewer.controlGranted" : "session.viewer.controlRevoked"));
  }, [controlAllowed, t]);

  useEffect(() => {
    if (inputRefused > 0)
      toast.warning(t(peerMacRef.current ? "session.viewer.inputRefusedMac" : "session.viewer.inputRefused"), { id: "input-refused", duration: 8000 });
  }, [inputRefused, t]);

  useEffect(() => {
    if (clipboardTooLarge > 0) toast.warning(t("session.viewer.clipboardTooLarge"), { id: "clipboard-too-large" });
  }, [clipboardTooLarge, t]);

  useEffect(() => {
    if (!lastSaved?.path) return;
    const path = lastSaved.path;
    toast.success(t("session.files.received", { name: lastSaved.name }), {
      id: `file-${lastSaved.key}`,
      action: { label: t("session.files.show"), onClick: () => void revealFile(path) },
    });
  }, [lastSaved, t]);

  const sending = transfers.some((x) => x.state === "active" || x.state === "queued");
  const showFilesButton = filesAllowed || transfers.length > 0;

  const sendPicked = (list: FileList | null) => {
    const files = list ? Array.from(list) : [];
    if (files.length) {
      viewerConnection.sendFiles(files);
      setShowFiles(true);
      setShowStats(false);
    }
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    dragDepth.current = 0;
    setDragging(false);
    if (!filesAllowed) return;
    const files: File[] = [];
    let folders = 0;
    for (const item of Array.from(e.dataTransfer.items)) {
      if (item.kind !== "file") continue;
      if (item.webkitGetAsEntry?.()?.isDirectory) {
        folders += 1;
        continue;
      }
      const file = item.getAsFile();
      if (file) files.push(file);
    }
    if (folders > 0) toast.warning(t("session.files.folders"), { id: "files-folders" });
    if (files.length) {
      viewerConnection.sendFiles(files);
      setShowFiles(true);
      setShowStats(false);
    }
  };
  const hasFiles = (e: DragEvent) => Array.from(e.dataTransfer.types).includes("Files");

  const toggleFullscreen = useCallback(async (on: boolean) => {
    setFullscreen(on);
    try {
      await getCurrentWindow().setFullscreen(on);
    } catch {
      // Still fills the window if the OS refuses.
    }
  }, []);

  // Leave fullscreen when the session view goes away.
  useEffect(() => () => void getCurrentWindow().setFullscreen(false).catch(() => undefined), []);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void toggleFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen, toggleFullscreen]);

  // In fullscreen the toolbar steps aside until the mouse moves or focus enters it.
  const reveal = useCallback(() => {
    setToolbarVisible(true);
    if (hideTimer.current) clearTimeout(hideTimer.current);
    if (fullscreen) hideTimer.current = setTimeout(() => setToolbarVisible(false), TOOLBAR_HIDE_MS);
  }, [fullscreen]);
  useEffect(() => {
    reveal();
    return () => {
      if (hideTimer.current) clearTimeout(hideTimer.current);
    };
  }, [reveal]);

  const end = async () => {
    setEnding(true);
    try {
      await sessionService.end(snapshot.id);
    } catch (e) {
      toast.error(errorMessage(e));
      setEnding(false);
    }
  };

  const videoW = stats?.width || (native ?? videoRef.current)?.videoWidth || 0;
  const videoH = stats?.height || (native ?? videoRef.current)?.videoHeight || 0;
  const pictureClass = scale === "fit" ? "absolute inset-0 h-full w-full object-contain" : "block max-w-none";
  const pictureStyle =
    scale === "actual" && videoW
      ? { width: videoW / window.devicePixelRatio, height: videoH / window.devicePixelRatio }
      : undefined;
  const qualityText =
    level === "unknown"
      ? t("session.quality.unknown")
      : `${t(`session.quality.${level}`)} · ${stats?.rttMs?.toFixed(0)} ms · ${stats?.lossPercent.toFixed(1)} %`;

  return (
    <div
      className="relative flex h-full flex-col bg-stage"
      onMouseMove={(e) => {
        // While controlling, the pointer belongs to the remote screen: in full screen the
        // toolbar comes back only at the top edge, not on every movement.
        if (!controlAllowed || !fullscreen || e.clientY < TOOLBAR_REVEAL_EDGE_PX) reveal();
      }}
    >
      <header
        onFocus={reveal}
        className={cn(
          "z-20 flex h-11 shrink-0 items-center gap-1.5 border-b border-white/8 bg-[#121317] pr-2 pl-3 text-[13px] text-white/80 transition-opacity duration-200",
          fullscreen && "absolute inset-x-0 top-0",
          fullscreen && !toolbarVisible && "pointer-events-none opacity-0",
        )}
      >
        <Tooltip content={qualityText} side="bottom">
          <span className="grid size-8 place-items-center rounded-md" tabIndex={0} aria-label={qualityText}>
            <SignalBars level={level} />
          </span>
        </Tooltip>
        <div className="flex min-w-0 flex-1 items-baseline gap-2 truncate">
          <span className="truncate font-medium text-white">{peerLabel(snapshot)}</span>
          {snapshot.peer.name && snapshot.peer.remoteId && (
            <span className="digits hidden text-[12.5px] text-white/50 sm:inline">{formatRemoteId(snapshot.peer.remoteId)}</span>
          )}
          <span className="text-[12.5px] text-white/50 tabular">{snapshot.connectedAtMs ? formatClock(now - snapshot.connectedAtMs) : ""}</span>
        </div>

        {snapshot.verificationCode && (
          <Tooltip content={t("session.verify.hint")} side="bottom">
            <span
              tabIndex={0}
              className="mr-1 hidden h-7 items-baseline gap-1.5 rounded-md px-2 pt-[5px] text-[12.5px] text-white/55 lg:inline-flex"
            >
              {t("session.verify.label")}
              <span className="digits text-[13px] font-semibold tracking-[0.04em] text-white">{snapshot.verificationCode}</span>
            </span>
          </Tooltip>
        )}
        <Tooltip content={t(!controlAllowed ? "session.viewer.viewOnlyHint" : systemKeys ? "session.viewer.controlHintAll" : "session.viewer.controlHint")} side="bottom">
          <span
            tabIndex={0}
            className={cn(
              "mr-1 hidden h-7 items-center gap-1.5 rounded-md px-2 text-[12.5px] md:inline-flex [&_svg]:size-3.5",
              controlAllowed ? "text-white/85" : "text-white/60",
            )}
          >
            {controlAllowed ? <MousePointer2 /> : <Eye />}
            {t(controlAllowed ? "session.viewer.control" : "session.viewer.viewOnly")}
          </span>
        </Tooltip>
        {controlAllowed && (
          <MonitorPicker
            monitors={monitors}
            current={monitor}
            onChange={(index) => {
              viewerConnection.showMonitor(index);
              // The keyboard goes back to the remote computer.
              stageRef.current?.focus({ preventScroll: true });
            }}
          />
        )}
        {controlAllowed && (
          <KeysMenu
            macHost={peerMac}
            onSend={(shortcut) => shortcutMessages(shortcut).forEach(viewerConnection.sendInput)}
            onClosed={() => stageRef.current?.focus({ preventScroll: true })}
          />
        )}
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
        {showFilesButton && (
          <ToolButton
            label={t("session.files.title")}
            pressed={showFiles}
            onClick={() => {
              setShowFiles((v) => !v);
              setShowStats(false);
            }}
          >
            <span className="relative">
              <Paperclip />
              {sending && <span className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full bg-accent" aria-hidden />}
            </span>
          </ToolButton>
        )}
        <ToolButton
          label={t("session.viewer.stats")}
          pressed={showStats}
          onClick={() => {
            setShowStats((v) => !v);
            setShowFiles(false);
          }}
        >
          <Activity />
        </ToolButton>
        <ToolButton
          label={
            fullscreen
              ? controlAllowed
                ? t("session.viewer.exitFullscreen")
                : t("preview.exitFullscreen")
              : t("preview.fullscreen")
          }
          onClick={() => void toggleFullscreen(!fullscreen)}
        >
          {fullscreen ? <Minimize2 /> : <Maximize2 />}
        </ToolButton>
        <span className="mx-1 h-5 w-px bg-white/12" aria-hidden />
        <Button size="sm" variant="danger" disabled={ending} onClick={() => void end()}>
          {t("session.viewer.end")}
        </Button>
      </header>

      <div
        ref={stageRef}
        tabIndex={controlAllowed ? 0 : -1}
        aria-label={controlAllowed ? t(systemKeys ? "session.viewer.controlHintAll" : "session.viewer.controlHint") : undefined}
        className={cn(
          "relative min-h-0 flex-1 outline-none",
          scale === "actual" ? "overflow-auto" : "overflow-hidden",
          controlAllowed && "cursor-default touch-none select-none",
        )}
        onDragEnter={(e) => {
          if (!hasFiles(e)) return;
          e.preventDefault();
          dragDepth.current += 1;
          setDragging(true);
        }}
        onDragOver={(e) => {
          if (!hasFiles(e)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = filesAllowed ? "copy" : "none";
        }}
        onDragLeave={(e) => {
          if (!hasFiles(e)) return;
          dragDepth.current = Math.max(0, dragDepth.current - 1);
          if (dragDepth.current === 0) setDragging(false);
        }}
        onDrop={onDrop}
      >
        {native ? (
          <canvas ref={canvasRef} className={pictureClass} style={pictureStyle} />
        ) : (
          <video
            ref={videoRef}
            autoPlay
            muted
            playsInline
            disablePictureInPicture
            onLoadedData={() => setHasPicture(true)}
            className={pictureClass}
            style={pictureStyle}
          />
        )}
        {password && (
          <div className="absolute inset-0 z-10 grid place-items-center bg-stage">
            <PasswordPrompt
              question={password}
              checking={passwordChecking}
              onSubmit={(value) =>
                void viewerConnection.submitPassword(value).catch((e: unknown) => toast.error(errorMessage(e)))
              }
              onCancel={() => void end()}
            />
          </div>
        )}
        {!hasPicture && !password && (
          <div className="absolute inset-0 grid place-items-center text-center">
            <div>
              <p className="flex items-center justify-center gap-2 text-[13.5px] font-medium text-white/85">
                <Check className="size-4 text-signal" />
                {t("session.viewer.connected")}
              </p>
              <p className="mt-1.5 flex items-center justify-center gap-2 text-[12.5px] text-white/50">
                <Loader2 className="size-3.5 animate-spin" />
                {t("session.viewer.firstPicture")}
              </p>
            </div>
          </div>
        )}
        {showStats && (
          <StatsPanel code={snapshot.verificationCode} peerVersion={peerVersion} onClose={() => setShowStats(false)} />
        )}
        {showFiles && (
          <TransfersPanel
            className="absolute top-3 right-3"
            transfers={transfers}
            canSend={filesAllowed}
            onSend={() => fileInputRef.current?.click()}
            onCancel={viewerConnection.cancelFile}
            onReveal={(path) => void revealFile(path)}
            onClose={() => setShowFiles(false)}
            sendHint={t("session.files.dropHint")}
          />
        )}
        {dragging && (
          <div className="pointer-events-none absolute inset-3 z-40 grid place-items-center rounded-xl border-2 border-dashed border-white/40 bg-[#121317]/80 text-center">
            <div className="max-w-sm px-6">
              {filesAllowed ? (
                <>
                  <p className="text-[15px] font-semibold text-white">{t("session.files.dropTitle", { who: peerLabel(snapshot) })}</p>
                  <p className="mt-1.5 text-[12.5px] text-white/60">{t("session.files.dropSaved")}</p>
                </>
              ) : (
                <p className="text-[13.5px] leading-relaxed text-white/75">{t("session.files.off")}</p>
              )}
            </div>
          </div>
        )}
        <input
          ref={fileInputRef}
          type="file"
          multiple
          hidden
          tabIndex={-1}
          onChange={(e) => {
            sendPicked(e.currentTarget.files);
            e.currentTarget.value = "";
          }}
        />
      </div>
    </div>
  );
}

async function revealFile(path: string) {
  try {
    await filesService.reveal(path);
  } catch (e) {
    toast.error(errorMessage(e));
  }
}

function ToolButton({ label, pressed, onClick, children }: { label: string; pressed?: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <Tooltip content={label} side="bottom">
      <Button
        variant="ghost"
        size="icon"
        aria-label={label}
        aria-pressed={pressed}
        onClick={onClick}
        className={cn("text-white/70 hover:bg-white/10 hover:text-white active:bg-white/15", pressed && "bg-white/12 text-white")}
      >
        {children}
      </Button>
    </Tooltip>
  );
}

function StatsPanel({ code, peerVersion, onClose }: { code: string | null; peerVersion: string | null; onClose: () => void }) {
  const { t } = useTranslation();
  const { stats } = useViewerConnection();
  const rows: [string, string][] = stats
    ? [
        [t("preview.resolution"), stats.width ? `${stats.width}×${stats.height}` : "—"],
        [t("session.stats.fps"), stats.fps.toFixed(0)],
        [t("preview.bitrate"), formatBitrate(stats.bitrateKbps)],
        [t("session.stats.rtt"), stats.rttMs != null ? `${stats.rttMs.toFixed(0)} ms` : "—"],
        [t("session.stats.loss"), `${stats.lossPercent.toFixed(1)} %`],
        [t("session.stats.buffer"), stats.bufferMs != null ? `${stats.bufferMs.toFixed(0)} ms` : "—"],
        [t("session.stats.dropped"), String(stats.framesDropped)],
        [t("session.stats.decoder"), stats.decoder ?? "—"],
        ...(code ? ([[t("session.verify.label"), code]] as [string, string][]) : []),
        [t("session.version.peer"), peerVersion ?? "—"],
      ]
    : [];
  return (
    <aside
      aria-label={t("session.viewer.stats")}
      className="animate-enter absolute top-3 right-3 z-10 w-64 rounded-lg border border-white/10 bg-[#16171c]/95 text-[12.5px] text-white/80 shadow-xl"
    >
      <div className="flex items-center justify-between border-b border-white/8 py-1.5 pr-1.5 pl-3">
        <h2 className="text-[12.5px] font-semibold text-white">{t("session.viewer.stats")}</h2>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("session.viewer.closeStats")}
          onClick={onClose}
          className="text-white/60 hover:bg-white/10 hover:text-white"
        >
          <X />
        </Button>
      </div>
      {stats ? (
        <dl className="px-3 py-1.5">
          {rows.map(([k, v]) => (
            <div key={k} className="flex justify-between gap-3 py-1">
              <dt className="text-white/50">{k}</dt>
              <dd className="truncate tabular">{v}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <p className="px-3 py-2.5 text-white/50">{t("session.viewer.statsEmpty")}</p>
      )}
    </aside>
  );
}
