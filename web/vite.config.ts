import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import path from "node:path";

const isPhoneBuild = process.env.VITE_TARGET === "phone";
/** The page is served by the app itself, without a server that adds a nonce. */
const isDesktopBuild = process.env.VITE_TARGET === "desktop" || isPhoneBuild;

function adeHtmlPlugin(desktop: boolean): Plugin {
  return {
    name: "ade-csp-html",
    apply: "build",
    enforce: "post",
    transformIndexHtml() {
      if (desktop) {
        return `<!doctype html>
<html lang="en"${isPhoneBuild ? "" : ' class="dark"'}>
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0${isPhoneBuild ? ", viewport-fit=cover, interactive-widget=resizes-content" : ""}" />
    <title>TOMO</title>
    <link rel="stylesheet" href="/assets/app.css" />
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/assets/app.js"></script>
  </body>
</html>
`;
      }
      return `<!doctype html>
<html lang="en" class="dark">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>TOMO Arbiter Console</title>
    <link rel="stylesheet" href="/assets/app.css" />
  </head>
  <body>
    <div id="root"></div>
    <script type="module" nonce="__ADE_NONCE__" src="/assets/app.js"></script>
  </body>
</html>
`;
    },
  };
}

export default defineConfig({
  plugins: [react(), adeHtmlPlugin(isDesktopBuild)],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "src"),
    },
  },
  build: {
    outDir: path.resolve(
      __dirname,
      isPhoneBuild ? "../mobile/dist" : isDesktopBuild ? "../desktop/dist" : "../crates/ade-kernel/assets/dist",
    ),
    emptyOutDir: true,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    sourcemap: false,
    rollupOptions: {
      input: path.resolve(__dirname, isPhoneBuild ? "phone.html" : "index.html"),
      output: {
        inlineDynamicImports: true,
        entryFileNames: isDesktopBuild ? "assets/app.js" : "app.js",
        chunkFileNames: isDesktopBuild ? "assets/app.js" : "app.js",
        assetFileNames: (assetInfo) => {
          const name = assetInfo.names?.[0] ?? assetInfo.name ?? "";
          if (name.endsWith(".css")) {
            return isDesktopBuild ? "assets/app.css" : "app.css";
          }
          return isDesktopBuild ? "assets/[name][extname]" : "[name][extname]";
        },
      },
    },
  },
  server: {
    port: 5173,
    proxy: {
      "/api": "http://127.0.0.1:8787",
      "/ws": {
        target: "ws://127.0.0.1:8787",
        ws: true,
      },
    },
  },
});
