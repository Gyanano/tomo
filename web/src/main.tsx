import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { I18nProvider } from "./lib/i18n";
import { App } from "./App";
import { CallWindow } from "./components/CallWindow";
import { startAccent } from "./lib/accent";
import { isWindows } from "./lib/desktop";

startAccent();

if (isWindows) {
  document.documentElement.dataset.os = "windows";
  // The menu of the browser would offer to reload or print the app.
  document.addEventListener("contextmenu", (e) => {
    const editable = (e.target as Element | null)?.closest?.("input, textarea, [contenteditable]");
    if (!editable && !window.getSelection()?.toString()) e.preventDefault();
  });
}

/** The desktop app opens a small window of its own for a call. */
const calling = /^#call=(.+)$/.exec(window.location.hash)?.[1];

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <I18nProvider>
        {calling ? <CallWindow botId={decodeURIComponent(calling)} /> : <App />}
      </I18nProvider>
    </StrictMode>,
  );
}
