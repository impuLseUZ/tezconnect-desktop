import { invoke } from "@tauri-apps/api/core";
import i18n from "@/i18n";

/**
 * Error returned by a Rust command: `{ code, message, key }` (see src-tauri/src/error.rs).
 * `key` names a translated message for errors caused by user input.
 */
export class AppError extends Error {
  readonly code: string;
  readonly key: string | null;
  constructor(code: string, message: string, key: string | null = null) {
    super(message);
    this.name = "AppError";
    this.code = code;
    this.key = key;
  }
}

function toAppError(raw: unknown): AppError {
  if (raw && typeof raw === "object" && "code" in raw && "message" in raw) {
    const { code, message, key } = raw as { code: unknown; message: unknown; key?: unknown };
    return new AppError(String(code), String(message), typeof key === "string" ? key : null);
  }
  if (typeof raw === "string") return new AppError("unknown", raw);
  if (raw instanceof Error) return new AppError("unknown", raw.message);
  return new AppError("unknown", "Unexpected error");
}

/** The only place the frontend talks to Rust commands. */
export async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (raw) {
    throw toAppError(raw);
  }
}

/** Text for showing an error to the user, in the interface language where possible. */
export function errorMessage(err: unknown): string {
  if (err instanceof AppError) {
    if (err.key && i18n.exists(`errors.keys.${err.key}`)) return i18n.t(`errors.keys.${err.key}`);
    if (err.code === "validation" || err.code === "unknown") return err.message;
    // System errors carry technical English detail; lead with a translated summary.
    return `${i18n.t(`errors.${err.code}`, { defaultValue: i18n.t("errors.unknown") })} ${err.message}`;
  }
  return err instanceof Error ? err.message : String(err);
}
