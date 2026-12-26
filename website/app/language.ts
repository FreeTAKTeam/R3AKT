import { useEffect, useState } from "react";
import type { Language } from "./features";

// Pages render in English; ?lang=it carries the visitor's choice from one page to the next.
export function useLanguage() {
  const [language, setLanguage] = useState<Language>("en");
  useEffect(() => {
    if (new URLSearchParams(location.search).get("lang") === "it") setLanguage("it");
  }, []);
  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);
  return [language, setLanguage] as const;
}

export const pageLink = (path: string, language: Language) => {
  const [page, anchor] = path.split("#");
  return `${import.meta.env.BASE_URL}${page}${language === "it" ? "?lang=it" : ""}${anchor ? `#${anchor}` : ""}`;
};
