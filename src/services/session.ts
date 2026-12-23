import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call } from "./ipc";
import type { HostStats, RemoteCandidate, SessionSnapshot, ViewerReport, WebCandidate } from "@/types";

export const sessionService = {
  current: () => call<SessionSnapshot | null>("get_session"),
  /** Starts connecting to a Remote ID or IPv4 address; resolves with the first snapshot. */
  connect: (target: string) => call<SessionSnapshot>("connect_to_device", { target }),
  respond: (sessionId: string, accept: boolean, allowControl: boolean) =>
    call<void>("respond_to_request", { sessionId, accept, allowControl }),
  /** Host: allow or withdraw mouse and keyboard control during the session. */
  setControl: (sessionId: string, allowed: boolean) => call<void>("set_remote_control", { sessionId, allowed }),
  /** Host: share another monitor (its place in the snapshot's `monitors`). */
  shareMonitor: (sessionId: string, index: number) => call<void>("share_monitor", { sessionId, index }),
  /** Viewer: take the whole keyboard, system shortcuts included; resolves to whether it is taken. */
  setKeyCapture: (on: boolean) => call<boolean>("set_key_capture", { on }),
  onKeyCaptured: (handler: (key: { code: string; down: boolean }) => void): Promise<UnlistenFn> =>
    listen<{ code: string; down: boolean }>("keys://captured", (e) => handler(e.payload)),
  sendAnswer: (sessionId: string, sdp: string) => call<void>("send_session_answer", { sessionId, sdp }),
  sendCandidate: (sessionId: string, candidate: WebCandidate) =>
    call<void>("send_session_candidate", { sessionId, candidate }),
  sendCandidatesDone: (sessionId: string) => call<void>("send_session_candidates_done", { sessionId }),
  reportViewer: (sessionId: string, report: ViewerReport) => call<void>("report_viewer_state", { sessionId, report }),
  end: (sessionId: string) => call<void>("end_session", { sessionId }),
  onChanged: (handler: (s: SessionSnapshot) => void): Promise<UnlistenFn> =>
    listen<SessionSnapshot>("session://changed", (e) => handler(e.payload)),
  onRemoteCandidate: (handler: (c: RemoteCandidate) => void): Promise<UnlistenFn> =>
    listen<RemoteCandidate>("session://remote-candidate", (e) => handler(e.payload)),
  onHostStats: (handler: (s: HostStats) => void): Promise<UnlistenFn> =>
    listen<HostStats>("session://host-stats", (e) => handler(e.payload)),
};
