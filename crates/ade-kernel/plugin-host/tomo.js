// The one way for a page of a plugin to talk to Tomo. Loaded with <script src="/__tomo/tomo.js">.
(() => {
  "use strict";
  const waiting = new Map();
  const listeners = new Map();
  let methods = [];
  let hello = null;
  let greeted;
  const greeting = new Promise((resolve) => (greeted = resolve));
  let last = 0;

  const send = (message) => window.parent.postMessage({ tomo: 1, ...message }, "*");

  const dress = (theme) => {
    const root = document.documentElement;
    root.classList.toggle("dark", theme.colorScheme === "dark");
    root.classList.toggle("light", theme.colorScheme !== "dark");
    root.style.colorScheme = theme.colorScheme;
    for (const [name, value] of Object.entries(theme.colors)) root.style.setProperty(`--tomo-${name}`, value);
  };

  const tell = (event, detail) => {
    for (const listener of listeners.get(event) ?? []) {
      try {
        listener(detail);
      } catch (error) {
        console.error(error);
      }
    }
  };

  window.addEventListener("message", (event) => {
    const message = event.data;
    if (event.source !== window.parent || !message || message.tomo !== 1) return;
    if (message.type === "hello") {
      methods = message.methods;
      hello = { locale: message.locale, panel: message.panel, colorScheme: message.theme.colorScheme };
      tomo.locale = message.locale;
      document.documentElement.lang = message.locale;
      dress(message.theme);
      send({ type: "ready" });
      greeted();
      tell("hello", hello);
    } else if (message.type === "theme") {
      dress(message.theme);
      tell("theme", { colorScheme: message.theme.colorScheme });
    } else if (message.type === "answer" && waiting.has(message.id)) {
      const { resolve, reject } = waiting.get(message.id);
      waiting.delete(message.id);
      if (message.error) reject(Object.assign(new Error(message.error.message), { code: message.error.code }));
      else resolve(message.result);
    }
  });

  const tomo = {
    locale: "en",
    host: {
      /** Whether Tomo offers a method to this plugin. Known from the event `hello` on. */
      has: (method) => methods.includes(method),
      /** Asks Tomo for something. Fails with an error that has a `code`. */
      call: (method, params = {}) =>
        new Promise((resolve, reject) => {
          const id = (last += 1);
          waiting.set(id, { resolve, reject });
          greeting.then(() => send({ type: "call", id, method, params }));
        }),
    },
    /** `hello` once Tomo is there, `theme` when the colours change. */
    on: (event, listener) => {
      if (!listeners.has(event)) listeners.set(event, new Set());
      listeners.get(event).add(listener);
      if (event === "hello" && hello) queueMicrotask(() => listener(hello));
      return { dispose: () => listeners.get(event).delete(listener) };
    },
  };
  window.tomo = tomo;
})();
