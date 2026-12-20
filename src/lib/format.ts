import i18n from "i18next";

/** Groups up to nine digits as "839 245 761" while typing; drops anything else. */
export function groupRemoteIdInput(raw: string): string {
  const digits = raw.replace(/\D/g, "").slice(0, 9);
  return digits.replace(/(\d{3})(?=\d)/g, "$1 ");
}

export function digitCount(raw: string): number {
  return raw.replace(/\D/g, "").length;
}

/** "1 h 04 min", "3 min 12 s", "42 s" — units in the interface language. */
export function formatDuration(ms: number, lng: string = i18n.language || "en"): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  if (h > 0) return i18n.t("time.hoursMinutes", { lng, h, m: pad(m) });
  if (m > 0) return i18n.t("time.minutesSeconds", { lng, m, s: pad(s) });
  return i18n.t("time.seconds", { lng, s });
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "—";
  const gb = bytes / 1024 ** 3;
  return gb >= 1 ? `${gb.toFixed(gb >= 10 ? 0 : 1)} GB` : `${Math.round(bytes / 1024 ** 2)} MB`;
}

/** A file size: "820 B", "14.2 KB", "3.4 MB", "1.2 GB". */
export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${Math.max(0, Math.round(bytes))} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[unit]}`;
}

/** Formats in the UI language (not the OS locale) so dates match the rest of the interface. */
export function formatDateTime(ms: number, locale: string = i18n.language || "en"): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
}

/** Running time as a clock: "4:07", "1:02:45". */
export function formatClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** "839245761" → "839 245 761". */
export function formatRemoteId(id: string | null | undefined): string {
  return id ? groupRemoteIdInput(id) : "";
}

/** Kilobits per second as "4.2 Mbit/s" or "640 kbit/s". */
export function formatBitrate(kbps: number): string {
  return kbps >= 1000 ? `${(kbps / 1000).toFixed(1)} Mbit/s` : `${Math.round(kbps)} kbit/s`;
}

function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

/** "today" / "yesterday" / null (older), relative to `now`. */
export function relativeDay(ms: number, now: number = Date.now()): "today" | "yesterday" | null {
  const d = new Date(ms);
  if (sameDay(d, new Date(now))) return "today";
  const y = new Date(now);
  y.setDate(y.getDate() - 1);
  return sameDay(d, y) ? "yesterday" : null;
}

/** Local calendar day, used to group history: "2026-12-03". */
export function dayKey(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

export function formatTime(ms: number, locale: string = i18n.language || "en"): string {
  // Uzbekistan uses the 24-hour clock; "uz" may be missing from ICU, so format it directly.
  if (locale.startsWith("uz")) {
    const d = new Date(ms);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  }
  return new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(new Date(ms));
}

/** Uzbek (Latin) month names: WebView ICU data may lack them and print "2026 M12 3". */
const UZ_MONTHS = ["yanvar", "fevral", "mart", "aprel", "may", "iyun", "iyul", "avgust", "sentabr", "oktabr", "noyabr", "dekabr"];

/** "3 December 2026", "3 декабря 2026 г.", "3-dekabr, 2026"; `short` gives "Dec 3, 2026" for list rows. */
export function formatDate(ms: number, locale: string = i18n.language || "en", short = false): string {
  const d = new Date(ms);
  if (locale.startsWith("uz")) return `${d.getDate()}-${UZ_MONTHS[d.getMonth()]}, ${d.getFullYear()}`;
  return new Intl.DateTimeFormat(locale, { day: "numeric", month: short ? "short" : "long", year: "numeric" }).format(d);
}
