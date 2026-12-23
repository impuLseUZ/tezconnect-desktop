import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@/styles/globals.css";
import "@/i18n";
import { App } from "@/App";
import { installPageGuards } from "@/lib/pageGuards";

// The WebView handles file drops itself (Tauri's own drop handling is off so a drop
// carries the files): one outside a drop zone must not open the file in place of the app.
for (const type of ["dragover", "drop"] as const) {
  window.addEventListener(type, (e) => {
    if (e.defaultPrevented) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
  });
}

// During development reloading is useful.
if (!import.meta.env.DEV) installPageGuards();

const root = document.getElementById("root");
if (!root) throw new Error("#root element is missing from index.html");

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
