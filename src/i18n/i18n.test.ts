import { describe, expect, it } from "vitest";
import i18n, { DEFAULT_LANGUAGE, LANGUAGES } from "@/i18n";
import en from "@/locales/en.json";
import ru from "@/locales/ru.json";
import uz from "@/locales/uz.json";

const PLURAL = /_(one|few|many|other)$/;

function leafKeys(obj: object, prefix = ""): string[] {
  return Object.entries(obj).flatMap(([k, v]) =>
    v && typeof v === "object" ? leafKeys(v as object, `${prefix}${k}.`) : [`${prefix}${k}`],
  );
}

const baseKeys = (obj: object) => [...new Set(leafKeys(obj).map((k) => k.replace(PLURAL, "")))].sort();

describe("i18n", () => {
  it("defaults to Uzbek and offers three languages", () => {
    expect(DEFAULT_LANGUAGE).toBe("uz");
    expect(LANGUAGES.map((l) => l.code)).toEqual(["uz", "ru", "en"]);
  });

  it("has the same keys in every language", () => {
    expect(baseKeys(uz)).toEqual(baseKeys(en));
    expect(baseKeys(ru)).toEqual(baseKeys(en));
  });

  it.each(["uz", "ru", "en"])("resolves every key to a non-empty string in %s", (lng) => {
    for (const key of baseKeys(en)) {
      for (const count of [1, 2, 5]) {
        const value = i18n.t(key, { lng, count, name: "X", who: "X", id: "X", n: 1, total: 4 });
        expect(value, `${lng}:${key}`).not.toBe(key);
        expect(value.length, `${lng}:${key}`).toBeGreaterThan(0);
      }
    }
  });

  it("uses the Uzbek Latin apostrophes, not ASCII quotes", () => {
    const text = JSON.stringify(uz);
    expect(text).toContain("ʻ"); // oʻ, gʻ (U+02BB)
    expect(text).not.toMatch(/[og]'/i);
    expect(text).not.toMatch(/[og]‘/i);
  });

  it("pluralizes Russian and English counts", () => {
    expect(i18n.t("device.cpuCores", { lng: "ru", count: 1 })).toBe("1 ядро");
    expect(i18n.t("device.cpuCores", { lng: "ru", count: 4 })).toBe("4 ядра");
    expect(i18n.t("device.cpuCores", { lng: "ru", count: 16 })).toBe("16 ядер");
    expect(i18n.t("device.cpuCores", { lng: "en", count: 1 })).toBe("1 core");
    expect(i18n.t("device.cpuCores", { lng: "en", count: 8 })).toBe("8 cores");
  });
});
