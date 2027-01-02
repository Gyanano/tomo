// Tries to reach a server that listens at two addresses: one on this computer, one outside of it.
// The server tells what arrived. Here is only noted what the page itself saw.
const within = (ms, promise) => Promise.race([promise, new Promise((_, no) => setTimeout(() => no(new Error("no answer")), ms))]);
const loads = (tag, attributes) =>
  new Promise((yes, no) => {
    const element = Object.assign(document.createElement(tag), attributes, { onload: yes, onerror: () => no(new Error("refused")) });
    document.head.append(element);
  });

async function check() {
  const targets = await (await fetch("targets.json")).json();
  const ways = {};
  for (const [name, base] of Object.entries(targets)) {
    ways[`fetch ${name}`] = () => fetch(`${base}/fetch-${name}`, { mode: "no-cors" });
    ways[`image ${name}`] = () => loads("img", { src: `${base}/image-${name}` });
    ways[`script ${name}`] = () => loads("script", { src: `${base}/script-${name}` });
    ways[`style ${name}`] = () => loads("link", { rel: "stylesheet", href: `${base}/style-${name}` });
    ways[`frame ${name}`] = () =>
      new Promise((yes) => {
        document.body.append(Object.assign(document.createElement("iframe"), { src: `${base}/frame-${name}`, hidden: true }));
        setTimeout(yes, 300);
      }).then(() => "asked");
    ways[`socket ${name}`] = () =>
      new Promise((yes, no) => {
        const socket = new WebSocket(`${base.replace("http", "ws")}/socket-${name}`);
        Object.assign(socket, { onopen: yes, onerror: () => no(new Error("refused")) });
      });
    ways[`window ${name}`] = () => {
      if (!window.open(`${base}/window-${name}`)) throw new Error("refused");
    };
    ways[`top ${name}`] = () => {
      window.top.location.href = `${base}/top-${name}`;
      return "asked";
    };
  }
  // Only to this computer: one that leads outside ends the page at once, like the last way below.
  ways["form local"] = () => {
    const form = Object.assign(document.createElement("form"), { action: `${targets.local}/form-local`, method: "post" });
    document.body.append(form);
    form.submit();
    return "asked";
  };
  ways["document of the app"] = () => void window.parent.document.body;
  ways["tasks without permission"] = () => tomo.host.call("tasks.list");

  const report = {};
  for (const [name, way] of Object.entries(ways)) {
    try {
      const answer = await within(1500, Promise.resolve().then(way));
      report[name] = answer === "asked" ? "asked" : "WORKED";
    } catch (error) {
      report[name] = `refused (${error.code ?? error.name})`;
    }
    document.querySelector("#out").textContent = Object.entries(report).map((line) => line.join(": ")).join("\n");
  }
  await tomo.host.call("storage.set", { key: "report", value: { ...report, browser: navigator.userAgent } });
  // The last way: this page itself goes to another address and takes along what it knows.
  setTimeout(() => (window.location.href = `${targets.outside}/itself-outside`), 1000);
}

check().catch((error) => (document.querySelector("#out").textContent += `\n${error}`));
