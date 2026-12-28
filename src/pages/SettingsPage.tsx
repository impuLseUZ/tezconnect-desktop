import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";
import { ChevronDown, FolderOpen, Globe, Lock, MonitorPlay, RotateCw, Send } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { canSendSystemKeys, isMacViewer } from "@/lib/remoteInput";
import { PasswordAccess } from "@/components/common/PasswordAccess";
import { ServiceAccess } from "@/components/common/ServiceAccess";
import { UpdateSettingsStatus } from "@/components/common/UpdateNotice";
import { LANGUAGES } from "@/i18n";
import { cn } from "@/lib/utils";
import { accessService } from "@/services/access";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";
import { serverService } from "@/services/server";
import { useDeviceStore } from "@/stores/device";
import { useSettingsStore } from "@/stores/settings";
import type { AppInfo, Settings, Theme, VideoQuality } from "@/types";

const SECTIONS = ["general", "security", "connection", "about"] as const;
type SectionId = (typeof SECTIONS)[number];
const FPS_OPTIONS = [15, 30, 45, 60];

function Row({ label, help, control, htmlFor }: { label: ReactNode; help?: ReactNode; control: ReactNode; htmlFor?: string }) {
  return (
    <div className="flex flex-col gap-3 py-4 @2xl:flex-row @2xl:items-center @2xl:justify-between @2xl:gap-10">
      <div className="min-w-0">
        <label htmlFor={htmlFor} className="text-[13.5px] font-medium">
          {label}
        </label>
        {help && <div className="mt-0.5 max-w-[56ch] text-[12.5px] leading-relaxed text-muted">{help}</div>}
      </div>
      <div className="shrink-0">{control}</div>
    </div>
  );
}

const openLink = (link: "website" | "feedback") => void appService.openLink(link).catch((e) => toast.error(errorMessage(e)));

function Section({ id, title, children }: { id: SectionId; title: string; children: ReactNode }) {
  return (
    <section id={`settings-${id}`} data-section={id} aria-labelledby={`settings-${id}-title`} className="scroll-mt-6">
      <h2 id={`settings-${id}-title`} className="text-[15px] font-semibold">
        {title}
      </h2>
      <div className="mt-1 divide-y divide-border border-y border-border">{children}</div>
    </section>
  );
}

/** Rows few people need, folded away so they are not changed by accident. */
function Advanced({ title, help, children }: { title: string; help: string; children: ReactNode }) {
  return (
    <details className="group">
      <summary className="flex cursor-pointer list-none items-center justify-between gap-6 rounded-md py-4 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring [&::-webkit-details-marker]:hidden">
        <div className="min-w-0">
          <div className="text-[13.5px] font-medium">{title}</div>
          <div className="mt-0.5 max-w-[56ch] text-[12.5px] leading-relaxed text-muted">{help}</div>
        </div>
        <ChevronDown
          className="size-4 shrink-0 text-muted transition-transform duration-120 group-open:rotate-180 motion-reduce:transition-none"
          aria-hidden
        />
      </summary>
      <div className="divide-y divide-border border-t border-border pl-4">{children}</div>
    </details>
  );
}

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="grid grid-cols-[minmax(120px,180px)_1fr] gap-x-6 gap-y-2 py-4 text-[13px]">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-muted">{k}</dt>
          <dd className="min-w-0 break-words" data-selectable>
            {v}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** Settings grouped as people look for them; changes apply as they are made. */
export function SettingsPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const settings = useSettingsStore((s) => s.settings);
  const update = useSettingsStore((s) => s.update);
  const overview = useDeviceStore((s) => s.overview);
  // Without hosting (macOS for now) the settings about incoming connections and the
  // shared picture do not apply.
  const canHost = overview?.canHost ?? true;
  const server = useDeviceStore((s) => s.server);
  const reloadDevice = useDeviceStore((s) => s.load);
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [passwordOn, setPasswordOn] = useState<boolean | null>(null);
  const [name, setName] = useState(settings?.computerName ?? "");
  const [port, setPort] = useState(String(settings?.lanPort ?? 47800));
  const [serverUrl, setServerUrl] = useState(settings?.serverUrl ?? "");
  const [active, setActive] = useState<SectionId>("general");
  const contentRef = useRef<HTMLDivElement>(null);

  const refreshInfo = () => appService.info().then(setInfo).catch(() => undefined);
  useEffect(() => {
    void refreshInfo();
    accessService.isOn().then(setPasswordOn).catch(() => undefined);
  }, []);
  useEffect(() => setName(settings?.computerName ?? ""), [settings?.computerName]);
  useEffect(() => setPort(String(settings?.lanPort ?? 47800)), [settings?.lanPort]);
  useEffect(() => setServerUrl(settings?.serverUrl ?? ""), [settings?.serverUrl]);

  // Highlight the section being read in the side index.
  useEffect(() => {
    const nodes = contentRef.current?.querySelectorAll<HTMLElement>("[data-section]");
    if (!nodes?.length) return;
    const io = new IntersectionObserver(
      (items) => {
        const top = items.filter((i) => i.isIntersecting).sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top)[0];
        if (top) setActive(top.target.getAttribute("data-section") as SectionId);
      },
      { rootMargin: "0px 0px -65% 0px" },
    );
    nodes.forEach((n) => io.observe(n));
    return () => io.disconnect();
  }, [settings === null]);

  if (!settings) return null;

  const save = async (patch: Partial<Settings>) => {
    try {
      await update(patch);
      return true;
    } catch (e) {
      toast.error(t("settings.saveFailed"), { description: errorMessage(e) });
      return false;
    }
  };

  const saveName = async () => {
    if (await save({ computerName: name })) {
      await reloadDevice();
      toast.success(t("settings.saved"));
    }
  };

  const savePort = async () => {
    if (await save({ lanPort: Number(port) })) toast.success(t("settings.network.portSaved"));
  };

  const saveServerUrl = async () => {
    if (await save({ serverUrl })) toast.success(t("settings.server.addressSaved"));
  };

  const reconnect = () => serverService.reconnect().catch((e) => toast.error(errorMessage(e)));

  const changeLogDir = async (dir: string | null) => {
    if (await save({ logDir: dir })) await refreshInfo();
  };

  const pickLogDir = async () => {
    try {
      const dir = await appService.pickLogDir();
      if (dir) await changeLogDir(dir);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const qualityOptions: { value: VideoQuality; label: string }[] = (["auto", "speed", "balanced", "quality"] as const).map(
    (q) => ({ value: q, label: t(`settings.video.q.${q}`) }),
  );
  const themeOptions: { value: Theme; label: string }[] = (["system", "light", "dark"] as const).map((v) => ({
    value: v,
    label: t(`settings.appearance.t.${v}`),
  }));
  const languageOptions = LANGUAGES.map((l) => ({ value: l.code, label: l.label }));
  const nameDirty = name.trim() !== settings.computerName;
  const portValue = Number(port);
  const portValid = Number.isInteger(portValue) && portValue >= 1024 && portValue <= 65535;
  const lan = overview?.lan;
  const serverHelp = !server
    ? t("settings.server.connecting")
    : server.state === "online"
      ? t("settings.server.online")
      : server.state === "connecting"
        ? t("settings.server.connecting")
        : t(`server.problem.${server.problem ?? "network"}`);
  const serverDirty = serverUrl.trim().replace(/\/+$/, "") !== settings.serverUrl;
  const logRestartPending = info !== null && info.configuredLogDir !== info.activeLogDir;

  const jump = (id: SectionId) => {
    setActive(id);
    document.getElementById(`settings-${id}`)?.scrollIntoView({ behavior: "smooth", block: "start" });
  };

  return (
    <div className="mx-auto flex w-full max-w-[1000px] gap-10 px-8 pt-8 pb-16">
      {/* Section index, only when there is room for it. */}
      <nav aria-label={t("settings.title")} className="sticky top-8 hidden h-fit w-40 shrink-0 @4xl:block">
        <h1 className="px-2.5 pb-4 font-display text-[22px] leading-tight font-semibold tracking-[-0.01em]">{t("settings.title")}</h1>
        <ul className="space-y-0.5">
          {SECTIONS.filter((id) => canHost || id !== "security").map((id) => (
            <li key={id}>
              <button
                type="button"
                onClick={() => jump(id)}
                aria-current={active === id ? "true" : undefined}
                className={cn(
                  "flex h-8 w-full items-center rounded-md px-2.5 text-left text-[13.5px] font-medium transition-colors duration-120",
                  active === id ? "bg-surface-3 text-foreground" : "text-muted hover:bg-surface-2 hover:text-foreground",
                )}
              >
                {t(`settings.${id}.title`)}
              </button>
            </li>
          ))}
        </ul>
      </nav>

      <div ref={contentRef} className="min-w-0 flex-1 space-y-10">
        <header className="@4xl:hidden">
          <h1 className="font-display text-[22px] leading-tight font-semibold tracking-[-0.01em]">{t("settings.title")}</h1>
          <p className="mt-1 text-[13.5px] text-muted">{t("settings.subtitle")}</p>
        </header>
        <p className="hidden text-[13px] text-muted @4xl:block">{t("settings.subtitle")}</p>

        <Section id="general" title={t("settings.general.title")}>
          <Row
            label={t("settings.appearance.language")}
            control={
              <Select
                ariaLabel={t("settings.appearance.language")}
                value={settings.language}
                options={languageOptions}
                onChange={(v) => void save({ language: v })}
              />
            }
          />
          <Row
            label={t("settings.appearance.theme")}
            control={
              <Segmented
                ariaLabel={t("settings.appearance.theme")}
                value={settings.theme}
                options={themeOptions}
                onChange={(v) => void save({ theme: v })}
              />
            }
          />
          <Row
            label={t("settings.general.computerName")}
            htmlFor="computer-name"
            help={t("settings.general.computerNameHelp", { name: overview?.system.hostName ?? "" })}
            control={
              <form
                className="flex gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  void saveName();
                }}
              >
                <Input
                  id="computer-name"
                  value={name}
                  maxLength={64}
                  placeholder={overview?.system.hostName}
                  onChange={(e) => setName(e.target.value)}
                  className="w-52"
                />
                <Button type="submit" variant="secondary" disabled={!nameDirty}>
                  {t("settings.general.save")}
                </Button>
              </form>
            }
          />
          <Row
            label={t("settings.general.launchAtStartup")}
            help={t("settings.general.launchAtStartupHelp")}
            control={
              <Switch
                checked={settings.launchAtStartup}
                onCheckedChange={(v) => void save({ launchAtStartup: v })}
                aria-label={t("settings.general.launchAtStartup")}
              />
            }
          />
          <Row
            label={t("settings.general.startMinimized")}
            help={t("settings.general.startMinimizedHelp")}
            control={
              <Switch
                checked={settings.startMinimized}
                disabled={!settings.launchAtStartup}
                onCheckedChange={(v) => void save({ startMinimized: v })}
                aria-label={t("settings.general.startMinimized")}
              />
            }
          />
          {canSendSystemKeys() && (
            <Row
              label={t("settings.general.sendSystemKeys")}
              help={t("settings.general.sendSystemKeysHelp")}
              control={
                <Switch
                  checked={settings.sendSystemKeys}
                  onCheckedChange={(v) => void save({ sendSystemKeys: v })}
                  aria-label={t("settings.general.sendSystemKeys")}
                />
              }
            />
          )}
          {isMacViewer() && (
            <Row
              label={t("settings.general.macCmdAsCtrl")}
              help={t("settings.general.macCmdAsCtrlHelp")}
              control={
                <Switch
                  checked={settings.macCmdAsCtrl}
                  onCheckedChange={(v) => void save({ macCmdAsCtrl: v })}
                  aria-label={t("settings.general.macCmdAsCtrl")}
                />
              }
            />
          )}
          <Row
            label={t("settings.general.closeToTray")}
            help={t("settings.general.closeToTrayHelp")}
            control={
              <Switch
                checked={settings.closeToTray}
                onCheckedChange={(v) => void save({ closeToTray: v })}
                aria-label={t("settings.general.closeToTray")}
              />
            }
          />
        </Section>

        {canHost && (
          <Section id="security" title={t("settings.security.title")}>
            <Row
              label={t("settings.security.allowIncoming")}
              help={t("settings.security.allowIncomingHelp")}
              control={
                <Switch
                  checked={settings.allowIncoming}
                  onCheckedChange={(v) => void save({ allowIncoming: v })}
                  aria-label={t("settings.security.allowIncoming")}
                />
              }
            />
            <Row
              label={t("settings.security.confirm")}
              help={t(passwordOn ? "settings.security.confirmHelpPassword" : "settings.security.confirmHelp")}
              control={
                <span className="inline-flex items-center gap-1.5 text-[12.5px] font-medium text-muted">
                  <Lock className="size-3.5" aria-hidden />
                  {t(passwordOn ? "settings.security.exceptPassword" : "settings.security.alwaysOn")}
                </span>
              }
            />
            <PasswordAccess on={passwordOn} onChange={setPasswordOn} />
            <ServiceAccess />
            <Row
              label={t("settings.security.allowControl")}
              help={t("settings.security.allowControlHelp")}
              control={
                <Switch
                  checked={settings.allowControl}
                  onCheckedChange={(v) => void save({ allowControl: v })}
                  aria-label={t("settings.security.allowControl")}
                />
              }
            />
            <Row
              label={t("settings.security.shareClipboard")}
              help={t("settings.security.shareClipboardHelp")}
              control={
                <Switch
                  checked={settings.shareClipboard}
                  onCheckedChange={(v) => void save({ shareClipboard: v })}
                  aria-label={t("settings.security.shareClipboard")}
                />
              }
            />
            <Row
              label={t("settings.security.shareFiles")}
              help={t("settings.security.shareFilesHelp")}
              control={
                <Switch
                  checked={settings.shareFiles}
                  onCheckedChange={(v) => void save({ shareFiles: v })}
                  aria-label={t("settings.security.shareFiles")}
                />
              }
            />
            <Row
              label={t("settings.network.incoming")}
              help={
                lan?.port != null
                  ? t(lan.discoverable ? "settings.network.listening" : "settings.network.listeningHidden", { port: lan.port })
                  : (lan?.error ?? t("settings.network.starting"))
              }
              control={
                !settings.allowIncoming ? (
                  <Badge tone="warning">{t("settings.network.off")}</Badge>
                ) : lan?.port != null ? (
                  <Badge tone="signal">{t("settings.network.ready")}</Badge>
                ) : (
                  <Badge tone={lan?.error ? "danger" : "warning"}>
                    {t(lan?.error ? "settings.network.unavailable" : "settings.network.startingShort")}
                  </Badge>
                )
              }
            />
          </Section>
        )}

        <Section id="connection" title={t("settings.connection.title")}>
          <Row
            label={t("settings.server.title")}
            help={<span role="status">{serverHelp}</span>}
            control={
              <div className="flex items-center gap-2">
                {server?.state === "online" ? (
                  <Badge tone="signal">{t("settings.server.badgeOnline")}</Badge>
                ) : server?.state === "connecting" || !server ? (
                  <Badge tone="warning">{t("settings.server.badgeConnecting")}</Badge>
                ) : (
                  <>
                    <Badge tone={server.state === "stopped" ? "danger" : "warning"}>{t("settings.server.badgeOffline")}</Badge>
                    <Button variant="secondary" size="sm" onClick={() => void reconnect()}>
                      <RotateCw />
                      {t("settings.server.reconnect")}
                    </Button>
                  </>
                )}
              </div>
            }
          />
          {canHost && (
            <>
              <Row
                label={t("settings.video.quality")}
                help={t("settings.video.qualityHelp")}
                control={
                  <Select
                    ariaLabel={t("settings.video.quality")}
                    value={settings.videoQuality}
                    options={qualityOptions}
                    onChange={(v) => void save({ videoQuality: v })}
                  />
                }
              />
              <Row
                label={t("settings.video.fps")}
                help={t("settings.video.fpsHelp")}
                control={
                  <Segmented
                    ariaLabel={t("settings.video.fps")}
                    value={settings.maxFps}
                    options={FPS_OPTIONS.map((f) => ({ value: f, label: String(f) }))}
                    onChange={(v) => void save({ maxFps: v })}
                  />
                }
              />
              <Row
                label={t("settings.video.check")}
                help={t("settings.video.checkHelp")}
                control={
                  <Button variant="secondary" size="sm" onClick={() => void navigate("/preview")}>
                    <MonitorPlay />
                    {t("settings.video.checkOpen")}
                  </Button>
                }
              />
            </>
          )}
          <Advanced title={t("settings.connection.advanced")} help={t("settings.connection.advancedHelp")}>
            <Row
              label={t("settings.server.address")}
              htmlFor="server-url"
              help={t("settings.server.addressHelp")}
              control={
                <div className="flex gap-2">
                  <Input
                    id="server-url"
                    className="tech w-[260px]"
                    value={serverUrl}
                    spellCheck={false}
                    autoComplete="off"
                    onChange={(e) => setServerUrl(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && serverDirty) void saveServerUrl();
                    }}
                  />
                  <Button variant="secondary" disabled={!serverDirty || !serverUrl.trim()} onClick={() => void saveServerUrl()}>
                    {t("settings.general.save")}
                  </Button>
                </div>
              }
            />
            {canHost && (
              <Row
                label={t("settings.network.port")}
                htmlFor="lan-port"
                help={t("settings.network.portHelp")}
                control={
                  <div className="flex gap-2">
                    <Input
                      id="lan-port"
                      inputMode="numeric"
                      className="tech w-24"
                      value={port}
                      aria-invalid={!portValid || undefined}
                      onChange={(e) => setPort(e.target.value.replace(/\D/g, "").slice(0, 5))}
                    />
                    <Button variant="secondary" disabled={!portValid || portValue === settings.lanPort} onClick={() => void savePort()}>
                      {t("settings.general.save")}
                    </Button>
                  </div>
                }
              />
            )}
          </Advanced>
        </Section>

        <Section id="about" title={t("settings.about.title")}>
          {info && (
            <Facts
              rows={[
                [t("settings.about.version"), <span className="tabular">{info.version}</span>],
                [t("settings.about.runtime"), <span className="tabular">{info.tauriVersion}</span>],
                [t("settings.about.platform"), info.platform],
                [t("settings.about.dataFolder"), <span className="tech">{info.dataDir}</span>],
                ...(info.profile ? ([[t("settings.about.profile"), info.profile]] as [string, ReactNode][]) : []),
              ]}
            />
          )}
          <Row
            label={t("settings.about.website")}
            help={<span data-selectable>tezconnect.uz</span>}
            control={
              <Button variant="secondary" size="sm" onClick={() => openLink("website")}>
                <Globe />
                {t("settings.about.websiteOpen")}
              </Button>
            }
          />
          <Row
            label={t("settings.about.feedback")}
            help={t("settings.about.feedbackHelp")}
            control={
              <Button variant="secondary" size="sm" onClick={() => openLink("feedback")}>
                <Send />
                {t("settings.about.feedbackOpen")}
              </Button>
            }
          />
          {info && !info.packaged && (
            <Row
              label={t("update.auto")}
              help={t("update.autoHelp")}
              control={
                <Switch
                  checked={settings.checkUpdates}
                  onCheckedChange={(v) => void save({ checkUpdates: v })}
                  aria-label={t("update.auto")}
                />
              }
            />
          )}
          {info?.selfUpdate && (
            <Row
              label={t("update.autoInstall")}
              help={t("update.autoInstallHelp")}
              control={
                <Switch
                  checked={settings.installUpdates}
                  disabled={!settings.checkUpdates}
                  onCheckedChange={(v) => void save({ installUpdates: v })}
                  aria-label={t("update.autoInstall")}
                />
              }
            />
          )}
          <UpdateSettingsStatus manualOnly={Boolean(info && !info.packaged && !settings.checkUpdates)} />
          <Row
            label={t("settings.logs.folder")}
            help={
              <>
                <span className="tech break-all" data-selectable>
                  {info?.configuredLogDir ?? "…"}
                </span>
                {logRestartPending && <span className="mt-1 block text-warning">{t("settings.logs.restart")}</span>}
              </>
            }
            control={
              <div className="flex flex-wrap gap-2">
                <Button variant="secondary" size="sm" onClick={() => appService.openLogDir().catch((e) => toast.error(errorMessage(e)))}>
                  <FolderOpen />
                  {t("settings.logs.open")}
                </Button>
                <Button variant="secondary" size="sm" onClick={() => void pickLogDir()}>
                  {t("settings.logs.change")}
                </Button>
                {settings.logDir && (
                  <Button variant="ghost" size="sm" onClick={() => void changeLogDir(null)}>
                    {t("settings.logs.reset")}
                  </Button>
                )}
              </div>
            }
          />
        </Section>
      </div>
    </div>
  );
}
