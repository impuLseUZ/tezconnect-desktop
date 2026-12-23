// Mirrors of the Rust IPC types (src-tauri/src). Keep field names in sync (camelCase).

export interface SystemInfo {
  hostName: string;
  osVersion: string;
  cpu: string;
  cpuCores: number;
  totalMemoryBytes: number;
}

export interface NetworkStatus {
  online: boolean;
  lanAddresses: string[];
}

/** LAN listener and discovery state for incoming connections. */
export interface LanService {
  port: number | null;
  discoverable: boolean;
  error: string | null;
  /** Addresses of other computers on the LAN that use this computer's ID. */
  duplicateIdAt: string[];
}

export interface DeviceOverview {
  /** Nine digits without separators. */
  remoteId: string;
  /** Grouped for display: "839 245 761". */
  remoteIdFormatted: string;
  /** `server` once the Tez Connect server assigned the permanent ID; `local` before that. */
  remoteIdSource: "local" | "server";
  computerName: string;
  system: SystemInfo;
  network: NetworkStatus;
  lan: LanService;
  /** This computer can share its screen (Windows, macOS); otherwise it can only connect to others. */
  canHost: boolean;
}

export type Theme = "system" | "light" | "dark";
export type Language = "uz" | "ru" | "en";
export type VideoQuality = "auto" | "speed" | "balanced" | "quality";

export interface Settings {
  computerName: string;
  launchAtStartup: boolean;
  startMinimized: boolean;
  closeToTray: boolean;
  videoQuality: VideoQuality;
  maxFps: number;
  theme: Theme;
  language: Language;
  logDir: string | null;
  /** TCP port for connection requests (applies after restart). */
  lanPort: number;
  /** Tez Connect server, e.g. "https://go.tezconnect.uz:3477". */
  serverUrl: string;
  /** Whether other computers may ask to connect to this one. */
  allowIncoming: boolean;
  /** Whether "allow mouse and keyboard" starts ticked on an incoming request. */
  allowControl: boolean;
  /** Viewer on a Mac: Cmd acts as Ctrl on the remote computer. */
  macCmdAsCtrl: boolean;
  /** Viewer on Windows: Win, Alt+Tab and the like go to the remote computer. */
  sendSystemKeys: boolean;
  /** While control is allowed, copied text is shared with the other computer (both ways). */
  shareClipboard: boolean;
  /** While control is allowed, files can be sent both ways (received ones go to Downloads). */
  shareFiles: boolean;
  /** Ask tezconnect.uz for a newer version on its own (at start, then once a day). */
  checkUpdates: boolean;
  /** Install updates without asking while the window is closed and no session runs. */
  installUpdates: boolean;
}

export type ServerState = "connecting" | "online" | "retrying" | "stopped";

export type ServerProblem =
  | "network"
  | "certificate"
  | "rateLimited"
  | "rejected"
  | "blocked"
  | "enrollmentKey"
  | "superseded"
  | "deleted"
  | "storage"
  | "invalidAddress"
  | "clientOutdated";

/** Connection to the Tez Connect server (`server://status`). */
export interface ServerStatus {
  state: ServerState;
  /** "host:port". */
  address: string;
  problem: ServerProblem | null;
  retryAtMs: number | null;
}

export type SessionDirection = "outgoing" | "incoming";
export type SessionOutcome = "completed" | "rejected" | "failed" | "cancelled" | "interrupted";

export interface HistoryEntry {
  id: string;
  remoteId: string;
  remoteName: string | null;
  direction: SessionDirection;
  startedAtMs: number;
  endedAtMs: number;
  outcome: SessionOutcome;
  error: string | null;
}

/** macOS privacy permissions a Mac needs before it can be shared. */
export interface HostPermissions {
  screenRecording: boolean;
  accessibility: boolean;
}

export type HostPermission = keyof HostPermissions;

/** The optional Windows service; `repair`: installed, but stopped or set up for another copy. */
export type ServiceState = "unavailable" | "off" | "on" | "repair";

export interface AppInfo {
  name: string;
  version: string;
  identifier: string;
  tauriVersion: string;
  platform: string;
  profile: string | null;
  dataDir: string;
  activeLogDir: string;
  configuredLogDir: string;
  defaultLogDir: string;
  /** Installed from the Microsoft Store: the Store delivers updates. */
  packaged: boolean;
  /** This copy can install updates itself (installed on Windows). */
  selfUpdate: boolean;
}

/** The end of the current log file (`read_log`). */
export interface LogTail {
  /** File name; null while the folder has no log yet. */
  file: string | null;
  lines: string[];
  /** Earlier lines of the file were left out. */
  truncated: boolean;
}

export interface MonitorInfo {
  id: string;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  isPrimary: boolean;
  scale: number;
}

export interface EncoderInfo {
  name: string;
  hardware: boolean;
}

export interface StreamInfo {
  codec: string;
  width: number;
  height: number;
  fps: number;
  bitrateBps: number;
  encoder: EncoderInfo;
  monitor: MonitorInfo;
  gpu: string;
}

export interface PipelineStats {
  captureFps: number;
  encodeFps: number;
  bitrateKbps: number;
  latencyAvgMs: number;
  latencyMaxMs: number;
  keyframes: number;
  cpuPercent: number;
  memoryMb: number;
  width: number;
  height: number;
  bitrateTargetKbps: number;
}

export type EndReason =
  | { kind: "stopped" }
  | { kind: "monitorDisconnected" }
  | { kind: "sinkClosed" }
  | { kind: "error"; message: string };

export type PreviewEvent =
  | { type: "stream"; info: StreamInfo }
  | { type: "stats"; stats: PipelineStats }
  | { type: "ended"; reason: EndReason };

// ---- Remote sessions (src-tauri/src/session) ----

export type SessionRole = "host" | "viewer";
export type SessionPhase = "resolving" | "connecting" | "awaitingApproval" | "negotiating" | "active" | "ended";

export interface PeerInfo {
  remoteId: string | null;
  name: string | null;
  address: string | null;
}

export type SessionEnd =
  | { kind: "localEnded" }
  | { kind: "remoteEnded" }
  | { kind: "declined" }
  | { kind: "wrongPassword" }
  | { kind: "timeout" }
  | { kind: "busy" }
  | { kind: "wrongId" }
  | { kind: "incompatible" }
  | { kind: "peerOutdated" }
  | { kind: "cancelled" }
  | { kind: "notFound" }
  | { kind: "unreachable" }
  | { kind: "connectionLost" }
  | { kind: "noDirectPath" }
  | { kind: "viewerNoResponse" }
  | { kind: "noOffer" }
  | { kind: "hostStartFailed" }
  | { kind: "answerFailed" }
  | { kind: "displayDisconnected" }
  | { kind: "discoveryUnavailable" }
  | { kind: "offline" }
  | { kind: "incomingDisabled" }
  | { kind: "rateLimited" }
  | { kind: "tooManySessions" }
  | { kind: "terminated" }
  | { kind: "error"; message: string };

/** An ICE candidate as `RTCIceCandidateInit` names it. */
export interface WebCandidate {
  candidate: string;
  sdpMid?: string | null;
  sdpMLineIndex?: number | null;
  usernameFragment?: string | null;
}

/** A candidate the host trickled through the server. */
export interface RemoteCandidate {
  sessionId: string;
  candidate: WebCandidate;
}

/** STUN/TURN server as `RTCIceServer` expects it. */
export interface IceServer {
  urls: string[];
  username?: string;
  credential?: string;
}

/** One of the shared computer's monitors (src-tauri/src/input/protocol.rs). */
export interface SharedMonitor {
  width: number;
  height: number;
  primary: boolean;
}

export interface SessionSnapshot {
  id: string;
  role: SessionRole;
  phase: SessionPhase;
  peer: PeerInfo;
  createdAtMs: number;
  connectedAtMs: number | null;
  /** Host, awaiting approval: when the request is declined automatically. */
  decisionDeadlineMs: number | null;
  /** Viewer, negotiating: the host's WebRTC offer. */
  offerSdp: string | null;
  /** Viewer: counts the host's offers; a higher number (ICE restart) needs a new answer. */
  offerRevision: number;
  /** Viewer, hidden test switch: relayed paths only. */
  relayOnly: boolean;
  /** The session runs through the Tez Connect server (otherwise the LAN). */
  viaServer: boolean;
  /** Viewer, through the server: STUN/TURN servers for the connection. */
  iceServers: IceServer[] | null;
  /** Host: whether the viewer may use this computer's mouse and keyboard. */
  controlAllowed: boolean;
  /** Six digits both people compare ("482 913"), once the offer was answered. */
  verificationCode: string | null;
  /** Host: the request is shown in its own always-on-top window (not in the main one). */
  approvalInWindow: boolean;
  /** Host, awaiting approval: the viewer can also enter the access password. */
  passwordPossible: boolean;
  /** Host: the access password opened this session; nobody here accepted it. */
  byPassword: boolean;
  /** Host: the viewer's Tez Connect version from its hello; null until it arrives. */
  peerAppVersion: string | null;
  /** Host: files can go both ways while control is allowed (setting on, the viewer takes files). */
  filesAvailable: boolean;
  /** Host: the monitors here, while the screen is shared. */
  monitors: SharedMonitor[];
  /** Host: which of `monitors` is shown. */
  monitor: number | null;
  end: SessionEnd | null;
}

/** Where a file being sent or received stands (src-tauri/src/files `TransferState`). */
export type TransferState = "queued" | "active" | "done" | "cancelled" | "stopped" | "refused" | "failed";

/** One file sent or received in the current session. */
export interface Transfer {
  /** Unique in the session. */
  key: string;
  incoming: boolean;
  name: string;
  size: number;
  /** Bytes sent or received so far. */
  done: number;
  state: TransferState;
  /** Received and saved: where it is. */
  path: string | null;
}

/** The host's list of files of one session (event `files://transfers`). */
export interface TransfersUpdate {
  sessionId: string;
  transfers: Transfer[];
}

export interface HostStats {
  sessionId: string;
  fps: number;
  bitrateKbps: number;
  targetKbps: number;
  estimateKbps: number | null;
  rttMs: number | null;
  lossPercent: number | null;
  width: number;
  height: number;
  encoder: string;
  hardware: boolean;
  cpuPercent: number;
  path: string | null;
}

export type ViewerFailure = "noDirectPath" | "connectionLost" | "setup" | AccessRefusal;
/** Why the host refused an open request (src-tauri/src/input/protocol.rs `Refusal`). */
export type AccessRefusal = "declined" | "timeout" | "wrongPassword";
export type ConnectionType = "direct" | "relay" | "unknown";
export type ViewerReport =
  | { state: "connected"; connectionType: ConnectionType }
  | { state: "failed"; reason: ViewerFailure; message: string };

/** "A new version is available", from the website's latest.json (`get_update_status`). */
export interface UpdateStatus {
  current: string;
  latest: string | null;
  minimum: string | null;
  url: string | null;
  /** What is new, by language: `ru`, `uz`, `en`. */
  notes: Record<string, string>;
  available: boolean;
  /** This version is below the minimum: the person must update. */
  required: boolean;
  /** When the manifest was last read; null while the website has none. */
  checkedAtMs: number | null;
  /** This copy can install the newer version itself (installed on Windows, signed update). */
  installable: boolean;
  install: InstallState;
}

export type InstallState =
  | { state: "idle" }
  | { state: "downloading"; percent: number }
  | { state: "installing" }
  | { state: "failed"; message: string };
