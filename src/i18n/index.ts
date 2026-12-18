import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/locales/en.json";
import ru from "@/locales/ru.json";
import uz from "@/locales/uz.json";
import type { Language } from "@/types";

/** Interface languages, each named in its own language. Uzbek (Latin script) is the default. */
export const LANGUAGES: { code: Language; label: string }[] = [
  { code: "uz", label: "Oʻzbekcha" },
  { code: "ru", label: "Русский" },
  { code: "en", label: "English" },
];
export const DEFAULT_LANGUAGE: Language = "uz";

void i18n.use(initReactI18next).init({
  resources: { uz: { translation: uz }, ru: { translation: ru }, en: { translation: en } },
  lng: DEFAULT_LANGUAGE,
  fallbackLng: "en",
  interpolation: { escapeValue: false },
  returnNull: false,
});
document.documentElement.lang = DEFAULT_LANGUAGE;

/** Switches the UI language; `<html lang>` selects the font for Cyrillic (see globals.css). */
export function applyLanguage(language: Language) {
  if (i18n.language !== language) void i18n.changeLanguage(language);
  document.documentElement.lang = language;
}

export default i18n;
