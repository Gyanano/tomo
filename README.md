<p align="center">
  <img src="desktop/src-tauri/icons/icon.svg" width="88" height="88" alt="Tomo logo" />
</p>

<h1 align="center">Tomo</h1>

<p align="center">
  Local-first multi-agent collaboration workbench for macOS and Windows, with a phone app for Android.<br />
  Work with a team of specialist AI bots instead of juggling terminal sessions.
</p>

<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-black?style=flat-square" /></a>
  <a href="https://github.com/Gyanano/tomo/releases/latest"><img alt="Platforms: macOS, Windows, Android" src="https://img.shields.io/badge/platform-macOS%20%C2%B7%20Windows%20%C2%B7%20Android-black?style=flat-square" /></a>
  <img alt="Rust" src="https://img.shields.io/badge/Rust-microkernel-black?style=flat-square&logo=rust" />
  <img alt="Tauri v2" src="https://img.shields.io/badge/Tauri-v2-black?style=flat-square&logo=tauri" />
  <img alt="React 19" src="https://img.shields.io/badge/React-19-black?style=flat-square&logo=react" />
  <img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-strict-black?style=flat-square&logo=typescript" />
  <img alt="Formal Verification" src="https://img.shields.io/badge/verified-Lean%204%20%C2%B7%20TLA%2B%20%C2%B7%20Quint%20%C2%B7%20Kani-black?style=flat-square" />
  <a href="https://m8ven.ai/mcp/gyanano-tomo-ehcfxe?s=readme"><img alt="M8ven Score" src="https://m8ven.ai/badge/mcp/gyanano-tomo-ehcfxe?v=7442a7311a541051b5a49a3ab32684b7" /></a>
</p>

<p align="center">
  <img src="docs/assets/workbench.png" alt="Tomo multi-agent workbench" width="100%" />
</p>

---

## Download

[**Get Tomo 0.1.1**](https://github.com/Gyanano/tomo/releases/latest)

| System | File | The first time |
|---|---|---|
| macOS 13 or newer, Apple Silicon | `Tomo-0.1.1-macos-arm64.dmg` | Drag it into Applications. If macOS says it cannot be opened, run `xattr -dr com.apple.quarantine /Applications/Tomo.app` once in a terminal. |
| Windows 10 or 11, x64 (preview) | `Tomo-0.1.1-windows-x64-setup.exe` | If Windows warns about an unknown publisher, choose More info, then Run anyway. Needs [Git for Windows](https://git-scm.com/download/win). |
| Android 8 or newer, arm64 (preview) | `Tomo-0.1.1-android.apk` | Allow the install from your browser. Then, on the computer, open Settings, Devices, Add phone, and scan the code. |

You also need at least one coding CLI that is signed in (`claude`, `codex`, `agy`, `opencode`, `pi`, `dsh` and others), or an API key for OpenAI, Anthropic, Gemini or DeepSeek.

## Why Tomo?

Running 3 to 10 coding agents in parallel usually means drowning in terminal tabs, manual worktrees, copy-pasted context, and constant babysitting.

**Tomo turns that into a calm team chat.** You talk to specialist bots (Architect, UI Engineer, Backend Reviewer, etc.) in one desktop app. Behind the scenes, Tomo isolates every attempt in its own Git worktree, coordinates parallel or relay workers, enforces non-escalating permissions, runs verification before anything touches your main branch, and surfaces only the decisions that need you.

## Is it for you?

**Yes, if** you have a few coding subscriptions (Claude, ChatGPT, Gemini and others) and want to hand them work the way you message a colleague, and only deal with what needs your decision.

**Where it runs**: macOS, Windows and Android, made for personal use. The [roadmap](#roadmap) shows what comes next.

## What works today

- **It starts with one Bot**: The first time, there is only Tomo. Choose an engine, and it gets to know you first. Then it suggests other Bots if your work needs them.
- **Every Bot is a lasting colleague**: Each Bot has a role, a memory and one main chat for all projects. You say what you want; it answers, starts tasks and reports back. Ask it in the chat, also from your phone, to take another name or role or to work differently, and it does.
- **Several projects at once**: Every task runs in its own Git worktree. When the project's checks pass, the result is merged into your local default branch and pushed only if you allow it for that project. You are asked only about conflicts and failed checks.
- **All tasks in one place**: Next to the chat, tasks are listed as needing you, in progress, planned, scheduled and ended. Ended tasks are grouped by time, and you can search them or filter by project.
- **See the result**: Every task card shows whether the checks passed and how many files were handed over. A click opens the files, the output of the checks, the summary and the changes at the right, with pictures, tables, films and web pages shown in place, the pages at the width of a computer or a phone. A merge can be undone and brought back with one click.
- **Your own subscriptions**: `Claude Code`, `OpenAI Codex`, `Antigravity` (`agy`), `OpenCode`, `Pi` and `DeepSeek Harness` (`dsh`), or the APIs of OpenAI, Anthropic, Gemini and DeepSeek. 21 more engines that speak the Agent Client Protocol appear once they are installed, such as `Grok Build`, `Kimi Code`, `Qwen Code`, `CodeBuddy`, `Qoder`, `MiniMax Code`, `GitHub Copilot` and `Cursor CLI`. `Grok Build` and `OMP` are fully supported. The others are experimental and marked so in the settings. Change the model or the whole engine from the message box, and the chat goes on. When a quota is used up, the engines you listed can stand in until it is back (off by default). Otherwise Tomo says how long the wait is, and you can let another engine go on at once.
- **A context you can see**: A ring next to the message box shows how full the context is. With Claude Code it also shows how much the system prompt, skills, MCP and the conversation take.
- **On your phone**: Link a Bot to Feishu or WeChat by scanning a QR code. It is the same main chat. Tomo connects out from your Mac, needs no public address and listens only to the person who scanned. In Feishu you can answer with the buttons on a card, and mention the Bot in a group.
- **A phone app (Android, preview)**: Choose Add phone under Settings, Devices, and scan the code. The phone connects to your computer directly, in the local network or over Tailscale, without a server. Chat, send pictures, answer questions, approve commands, confirm or undo merges, and see where every task stands. Group chats and interface reviews are there as well. It rings on the lock screen too, and stays quiet while you are at the computer.
- **Bots on another computer**: Pair two computers, Mac or Windows, with a code under Settings, Devices. They are equals. The Bots of the other one appear in your list. Chat with them, or let your Bots give them tasks: the code comes from the remote or is sent directly and is merged back here, and other work such as a video returns only the finished file. When a quota is used up, the other computer can go on. The connection prefers the local network and falls back to Tailscale. Off by default.
- **In step with Linear**: Turn it on per project. New tasks and plans become Linear issues, and their state and results follow, signed by the Bot. Every Bot has a label of its own, such as `bot:Ann`, and an open issue with it becomes a planned task of that Bot; Tomo looks once a minute. Bots can search, read and comment on issues, so another computer or a new member can see where a project stands.
- **Cards in the chat**: When you have to choose, compare or see how several things stand, a Bot shows a card. Pick, then send. It works on the phone and on another computer too; in Feishu and WeChat you answer with a number.
- **Keeps improving**: Say that something is too slow, and a Bot measures it first and proposes a goal in numbers for you to confirm. Then it tries one idea after the other while Tomo measures: what helps stays, the rest is put back. The task card shows the curve and every try.
- **Teamwork**: Bots can bring in other Bots and review each other. You can make group chats and `@mention` members.
- **Connectors**: Sign in to services such as Notion, Linear, Jira, Sentry or Supabase in the settings. One sign-in serves the Bots of every engine, or only the Bots you choose. It stays on your computer, and the AI engines never see it. Bots look things up freely. They publish, share or delete only when you asked for it, and ask you first otherwise.
- **Mail**: Connect QQ Mail, 163, 126, Gmail, iCloud or another mailbox with its code for apps. Bots find and read mail, save attachments and draft answers. A draft appears in the chat, where you can change it. It leaves only when you choose Send, on the computer or the phone. To give Bots a mailbox of their own, connect AgentMail.
- **Reading aloud and calls**: Every answer can be read to you for free, by an online voice of Microsoft or fully offline by your system. With a DeepSeek key in the settings you can call a Bot: interrupt it at any time, let it do things and hear the result. When it needs your permission, a card appears on the screen. One click, and the call goes on.
- **Skills and MCP**: Add them from a folder, a Git address or the plugins you already have in Claude Code. You see what they would run before they are added. They are kept in one library on your computer, and you turn them on for single Bots or for all of them. Skills work with every engine, MCP servers with Claude Code, Codex and direct APIs.
- **Tickets**: Look at Linear and GitHub issues.
- **Schedules**: Let a Bot work daily, weekly or at an interval.
- **Plugins**: They add pages and features to Tomo. Turn them on or off in the Plugin Hub and choose which Bots have them. Interface Review is built in.
- **Interface review**: Ask a Bot to review an interface. It hands in suggestions with a before, an after and a reason. Accept or ignore each one, and the accepted ones go back to it as one task.
- **Goes on without its window**: Closing the window only puts it away. Your Bots go on, the phone still connects, and a notification tells you when something needs you. On a Mac, the Dock icon brings it back and Cmd+Q quits; on Windows, use the icon next to the clock.
- **Local first**: Chats, memories and tasks stay on your computer. Every task works in a workspace of its own, and on macOS also inside the system sandbox. The Windows version does not include a system sandbox at this time.

## Visual Tour

<p align="center">
  <img src="docs/assets/phone.png" alt="Tomo on the phone: chats, a question, a result" width="85%" />
  <br />
  <sub><strong>On the phone</strong>: See what needs you, answer it, and read what came out of it.</sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/plugins-hub.png" alt="Tomo Plugin Hub" />
      <br />
      <sub><strong>Plugin Hub</strong>: Switch plugins on or off and choose which Bots have them.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/ui-review-plugin.png" alt="Tomo Interface Review" />
      <br />
      <sub><strong>Interface Review</strong>: Suggestions of a Bot, side by side or with a divider to drag, each to accept or ignore.</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/settings-models.png" alt="Tomo Models, CLIs, and Connectors settings" width="85%" />
      <br />
      <sub><strong>Models, CLIs &amp; Connectors</strong>: Manage local coding agents, API providers, MCP connectors, and issue trackers in one place.</sub>
    </td>
  </tr>
</table>

## Build It Yourself

### Prerequisites

- **macOS** 13.0+ on Apple Silicon, or **Windows** 10/11 x64 with [Git for Windows](https://git-scm.com/download/win)
- **Rust** (stable toolchain via `rustup`)
- **Node.js** 20+ and **pnpm**
- At least one coding CLI (`claude`, `codex`, `agy`, `opencode`, `pi` or `dsh`) or an API key for OpenAI, Anthropic, Gemini, or DeepSeek

### Build the Native macOS App

```bash
git clone https://github.com/Gyanano/tomo.git
cd tomo

# Install frontend dependencies and build desktop bundle assets
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build
pnpm --dir web run build:desktop

# Install Tauri CLI and compile Tomo.app
pnpm --dir desktop install --frozen-lockfile
MACOSX_DEPLOYMENT_TARGET=15.0 pnpm --dir desktop run build:app
```

The built application bundle will be located at:

```text
desktop/src-tauri/target/release/bundle/macos/Tomo.app
```

`bash scripts/build-dmg.sh` builds the app and packs it as a `.dmg` and a `.zip`.

### Build the Phone App

Needs the Android SDK with an NDK, a JDK and the Rust target `aarch64-linux-android`:

```bash
bash scripts/build-apk.sh
```

### Build the Windows Installer

In Git Bash:

```bash
pnpm --dir web install --frozen-lockfile && pnpm --dir web run build
(cd web && VITE_TARGET=desktop pnpm exec vite build)
pnpm --dir desktop install --frozen-lockfile && pnpm --dir desktop exec tauri build
```

The installer is in `desktop/src-tauri/target/release/bundle/nsis/`. An installer you build yourself is not signed, so Windows warns about an unknown publisher the first time.

### Run the Local Web Console (Headless Server)

If you prefer running the local server and opening it in a browser:

```bash
cargo run --release -p ade-kernel --features server --bin ade-server -- --repo /path/to/your/project
```

Open the authenticated `http://127.0.0.1:<port>/#token=...` URL printed at startup.

## Architecture Overview

```mermaid
flowchart LR
  UI["Tauri v2 / React 19 UI<br/>(shadcn/ui, English and Chinese)"] -->|"HTTP + WS (strict repo binding)"| Kernel["ade-kernel<br/>(SQLite WAL, Scheduler, Merge Queue)"]
  Kernel --> Policy["ade-policy<br/>(Permission Ratchets & Capabilities)"]
  Kernel --> Workspace["ade-workspace<br/>(Isolated Git Worktrees)"]
  Kernel --> Harness["ade-harness<br/>(CLI Agents, Direct APIs, MCP Bridge)"]
  Kernel --> Projector["ade-projector<br/>(Read-only Views & Inbox)"]
  Proto["ade-proto"] --- Kernel
  Proto --- Policy
  Proto --- Workspace
  Proto --- Harness
  Proto --- Projector
```

The Rust workspace is strictly organized into 6 acyclic crates (`ade-proto`, `ade-policy`, `ade-workspace`, `ade-harness`, `ade-kernel`, `ade-projector`). See [`docs/ade-spec.md`](docs/ade-spec.md) and [`specs/`](specs/) for the full architecture specification and formal verification models.

## Quality Gates

```bash
bash scripts/lint-all.sh --fast    # UI/shadcn, i18n, Rust<->TS contracts, tsc, formal guard
bash scripts/lint-all.sh --strict  # Full pre-push verification including dist freshness
```

## Roadmap

The goal: Tomo feels like WeChat or Feishu, and every contact is a digital colleague with a memory of its own. This is the planned order.

1. **Several devices**: Chats, tasks and the hand-over at a used-up quota work between two computers. A phone can connect to each of them too.
2. **Windows**: A preview is out and keeps getting better.
3. **More channels**: Email.
4. **Voice**: Voice input and calls with a Bot.
5. **Phone app**: A preview for Android is out. It keeps getting better, and an iPhone app may follow later.

## Status & Contributing

Tomo is **actively developed**. The current version is 0.1.1.

If something does not work or you miss a feature, tell us in the [issues](https://github.com/Gyanano/tomo/issues). Pull requests are not accepted until the core workflow and the plugin interface have settled.

## License

Released under the [Apache License 2.0](LICENSE).
