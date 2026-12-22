import { appService } from "@/services/app";

/** What this build supports on the `input` channel (mirrors src-tauri/src/input/protocol.rs). */
export const FEATURES = ["control", "verificationCode", "inputRefused", "clipboard"];

/**
 * After the connection is up, how long to wait for the other side's hello before
 * concluding it runs a version that sends none (before 0.2.0).
 */
export const HELLO_WAIT_MS = 8000;

let cached: Promise<string> | null = null;

/** This build's version ("0.2.0"), from the Rust core. */
export function appVersion(): Promise<string> {
  cached ??= appService
    .info()
    .then((info) => info.version)
    .catch(() => {
      cached = null;
      return "0.0.0";
    });
  return cached;
}

/**
 * Compares two versions like "0.2.0" or "1.4.0-beta.2" by their numeric parts; a
 * pre-release ("-beta") sorts before the release. Negative when `a` is older.
 */
export function compareVersions(a: string, b: string): number {
  const split = (v: string) => {
    const [core = "", pre] = v.split("+")[0]!.split("-", 2) as [string, string | undefined];
    return { parts: core.split(".").map((n) => Number.parseInt(n, 10) || 0), pre };
  };
  const x = split(a);
  const y = split(b);
  for (let i = 0; i < Math.max(x.parts.length, y.parts.length); i++) {
    const d = (x.parts[i] ?? 0) - (y.parts[i] ?? 0);
    if (d !== 0) return d;
  }
  if (x.pre && !y.pre) return -1;
  if (!x.pre && y.pre) return 1;
  return (x.pre ?? "").localeCompare(y.pre ?? "");
}

export type VersionNotice =
  | { kind: "mineOlder"; mine: string; theirs: string }
  | { kind: "theirsOlder"; mine: string; theirs: string }
  | { kind: "theirsUnknown" }
  | null;

/**
 * What to tell the person about the two versions. `theirs` is null until the other
 * side's hello arrives; `waited` says the wait for it is over.
 */
export function versionNotice(mine: string, theirs: string | null, waited: boolean): VersionNotice {
  if (theirs === null) return waited ? { kind: "theirsUnknown" } : null;
  const order = compareVersions(mine, theirs);
  if (order < 0) return { kind: "mineOlder", mine, theirs };
  if (order > 0) return { kind: "theirsOlder", mine, theirs };
  return null;
}
