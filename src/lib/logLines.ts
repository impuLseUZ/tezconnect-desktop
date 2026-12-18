/** One line of the Rust log, split for display. */
export interface LogLine {
  /** Index in the file tail; stable key while the tail only grows. */
  index: number;
  raw: string;
  /** Local wall-clock time "HH:MM:SS", or null for continuation lines. */
  time: string | null;
  level: LogLevel | null;
  /** Code area without the crate prefix, e.g. "session::host". */
  area: string | null;
  message: string;
}

export type LogLevel = "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR";

// 2026-12-05T11:33:38.503774Z  INFO nexdesk_lib::webrtc::host: host candidates host=[…]
const LINE = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+([\w:]+):\s?(.*)$/;

function localTime(iso: string): string | null {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return null;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function parseLogLine(raw: string, index: number): LogLine {
  const m = LINE.exec(raw);
  if (!m) return { index, raw, time: null, level: null, area: null, message: raw };
  const [, iso = "", level, target = "", message = ""] = m;
  return {
    index,
    raw,
    time: localTime(iso),
    level: level as LogLevel,
    area: target.replace(/^nexdesk_lib::/, ""),
    message,
  };
}

/** Warnings and errors: what is worth reading first. */
export function isImportant(line: LogLine): boolean {
  return line.level === "WARN" || line.level === "ERROR";
}

export function matchesQuery(line: LogLine, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || line.raw.toLowerCase().includes(q);
}
