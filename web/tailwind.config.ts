import type { Config } from "tailwindcss";

const config: Config = {
  darkMode: ["class"],
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      fontFamily: {
        sans: [
          "ui-sans-serif",
          "system-ui",
          "-apple-system",
          "BlinkMacSystemFont",
          "Segoe UI",
          "sans-serif",
        ],
        mono: [
          "ui-monospace",
          "SFMono-Regular",
          "Menlo",
          "Monaco",
          "Consolas",
          "monospace",
        ],
      },
      colors: {
        bg: {
          base: "hsl(var(--bg-base-hsl) / <alpha-value>)",
          surface: "hsl(var(--bg-surface-hsl) / <alpha-value>)",
          elevated: "hsl(var(--bg-elevated-hsl) / <alpha-value>)",
          hover: "hsl(var(--bg-hover-hsl) / <alpha-value>)",
        },
        border: {
          DEFAULT: "hsl(var(--border-hsl) / <alpha-value>)",
          strong: "hsl(var(--border-strong-hsl) / <alpha-value>)",
        },
        fg: {
          DEFAULT: "hsl(var(--fg-hsl) / <alpha-value>)",
          muted: "hsl(var(--fg-muted-hsl) / <alpha-value>)",
          subtle: "hsl(var(--fg-subtle-hsl) / <alpha-value>)",
        },
        accent: {
          DEFAULT: "hsl(var(--accent-hsl) / <alpha-value>)",
          hover: "hsl(var(--accent-hover-hsl) / <alpha-value>)",
          soft: "var(--accent-soft)",
          fg: "hsl(var(--accent-fg-hsl) / <alpha-value>)",
        },
        ring: "hsl(var(--ring-hsl) / <alpha-value>)",
        status: {
          ok: "hsl(var(--status-ok-hsl) / <alpha-value>)",
          "ok-soft": "var(--status-ok-soft)",
          warn: "hsl(var(--status-warn-hsl) / <alpha-value>)",
          "warn-soft": "var(--status-warn-soft)",
          danger: "hsl(var(--status-danger-hsl) / <alpha-value>)",
          "danger-soft": "var(--status-danger-soft)",
          info: "hsl(var(--status-info-hsl) / <alpha-value>)",
          "info-soft": "var(--status-info-soft)",
        },
      },
      borderRadius: {
        sm: "4px",
        md: "6px",
        lg: "8px",
        xl: "10px",
      },
      boxShadow: {
        panel:
          "0 1px 2px 0 rgba(0,0,0,0.08), 0 8px 24px -8px rgba(0,0,0,0.35)",
      },
    },
  },
  plugins: [],
};

export default config;
