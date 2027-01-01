import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "../index.css";
import "./phone.css";
import { I18nProvider } from "../lib/i18n";
import { Toaster } from "../components/ui/sonner";
import { PhoneApp } from "./PhoneApp";
import { askPhone, follow, grant } from "./link";

// The phone decides between light and dark.
const dark = window.matchMedia("(prefers-color-scheme: dark)");
const paint = () => {
  document.documentElement.classList.toggle("dark", dark.matches);
  document.documentElement.classList.toggle("light", !dark.matches);
};
paint();
dark.addEventListener("change", paint);

const wake = () => void grant({ do: "wake", awake: document.visibilityState === "visible" }).catch(() => undefined);
wake();
document.addEventListener("visibilitychange", wake);
void follow();

// The bars of the system lie over the page. The keyboard takes the place of the lower one.
const clear = async () => {
  const bars = await askPhone<{ top: number; bottom: number }>("bars");
  if (!bars) return;
  document.documentElement.style.setProperty("--bar-top", `${bars.top}px`);
  document.documentElement.style.setProperty("--bar-bottom", `${bars.bottom}px`);
};
void clear();
window.addEventListener("resize", () => void clear());

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <I18nProvider>
        <PhoneApp />
        <Toaster position="top-center" />
      </I18nProvider>
    </StrictMode>,
  );
}
