<p align="center">
  <img src="desktop/src-tauri/icons/icon.svg" width="88" height="88" alt="TOMO logo" />
</p>

<h1 align="center">TOMO</h1>

<p align="center">
  Local-first multi-agent collaboration workbench for macOS.<br />
  Work with a team of specialist AI bots instead of juggling terminal sessions.
</p>

<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-black?style=flat-square" /></a>
  <img alt="Platform: macOS" src="https://img.shields.io/badge/platform-macOS-black?style=flat-square&logo=apple" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-microkernel-black?style=flat-square&logo=rust" />
  <img alt="Tauri v2" src="https://img.shields.io/badge/Tauri-v2-black?style=flat-square&logo=tauri" />
  <img alt="React 19" src="https://img.shields.io/badge/React-19-black?style=flat-square&logo=react" />
  <img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-strict-black?style=flat-square&logo=typescript" />
  <img alt="Formal Verification" src="https://img.shields.io/badge/verified-Lean%204%20%C2%B7%20TLA%2B%20%C2%B7%20Quint%20%C2%B7%20Kani-black?style=flat-square" />
</p>

<p align="center">
  <img src="docs/assets/workbench.png" alt="TOMO multi-agent workbench" width="100%" />
</p>

---

## Why TOMO?

Running 3 to 10 coding agents in parallel usually means drowning in terminal tabs, manual worktrees, copy-pasted context, and constant babysitting.

**TOMO turns that into a calm team chat.** You talk to specialist bots (Architect, UI Engineer, Backend Reviewer, etc.) in one desktop app. Behind the scenes, TOMO isolates every attempt in its own Git worktree, coordinates parallel or relay workers, enforces non-escalating permissions, runs verification before anything touches your main branch, and surfaces only the decisions that need you.

## Key Features

- **Bot-first workspace (not session sprawl)**: Pin bots, organize teams into drag-and-drop folders and groups, `@mention` bots inline, drop files/images as capsules. Every Bot has one main chat for all projects: it answers there, starts tasks in any project, and reports back.
- **On your phone**: Link a Bot to **Feishu** or **WeChat** by scanning a QR code. It is the same main chat: ask, start tasks, answer questions, and get results there. TOMO connects out from your Mac, needs no public address, and listens only to the person who scanned.
- **Bring your own CLIs or APIs**: Use local coding CLIs first (`Claude Code`, `OpenAI Codex`, `Gemini CLI`, `OpenCode`, `Pi`, `Cursor Agent`) or connect direct APIs (`OpenAI`, `Anthropic`, `Gemini`, `DeepSeek`) from one clean settings UI. No mocks, no lock-in.
- **Autonomous multi-agent execution**: Bots can spawn isolated parallel or relay workers, run cross-model reviews, compare candidate outputs, and produce structured handoffs before asking for approval.
- **Connectors (MCP) & Issue Trackers**: Configure external **Connectors** (MCP servers), invoke slash skills directly from chat, and connect **Linear** or **GitHub Issues** with one-click API key and token links.
- **Calm Activity Inbox & Schedules**: Review blocking decisions, diffs, and progress in human-readable language instead of raw logs. Set up recurring scheduled tasks with built-in Cron management.
- **Isolated Git Worktrees & Strict Safety**: Every task runs inside an isolated Git worktree with SQLite WAL persistence, capability/permission ratchets that never escalate silently, and strict per-repository binding.
- **Formally Verified Microkernel**: Core state transitions, merge linearization, permission monotonicity, and crash recovery are backed by **Lean 4**, **Quint**, **TLA+ / TLC**, and **Kani** proofs in `specs/`.
- **Extensible Plugin Hub**: Manage extensions from the **Plugin Hub** (enable/disable, inspect declared capabilities, pin up to 3 native icons to the left navigation rail, or launch via `⌘K`). Ships with the **UI Review Workbench** for side-by-side and drag-divider before/after visual comparisons.
- **Native macOS App**: Built with Tauri v2, React 19, and strict official `shadcn/ui` components, featuring a custom Bot Avatar Studio and full localization for `en` and `zh-CN`.

## Visual Tour

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/plugins-hub.png" alt="TOMO Plugin Hub" />
      <br />
      <sub><strong>Plugin Hub</strong>: Enable extensions, review declared capabilities, and pin tools as native icons in the left rail.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/ui-review-plugin.png" alt="TOMO UI Review Workbench plugin" />
      <br />
      <sub><strong>UI Review Workbench</strong>: Opens full-canvas from its pinned icon with side-by-side and drag-divider comparisons.</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/settings-models.png" alt="TOMO Models, CLIs, and Connectors settings" width="85%" />
      <br />
      <sub><strong>Models, CLIs &amp; Connectors</strong>: Manage local coding agents, API providers, MCP connectors, and issue trackers in one place.</sub>
    </td>
  </tr>
</table>

## Quick Start

### Prerequisites

- **macOS** 13.0+ (Apple Silicon recommended)
- **Rust** (stable toolchain via `rustup`)
- **Node.js** 20+ and **pnpm**
- At least one coding CLI (`claude`, `codex`, `gemini`, `opencode`, `pi`, or `cursor-agent`) or an API key for OpenAI, Anthropic, Gemini, or DeepSeek

### Build the Native macOS App

```bash
git clone https://github.com/Gyanano/tomo.git
cd tomo

# Install frontend dependencies and build desktop bundle assets
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build
pnpm --dir web run build:desktop

# Install Tauri CLI and compile TOMO.app
pnpm --dir desktop install --frozen-lockfile
MACOSX_DEPLOYMENT_TARGET=15.0 pnpm --dir desktop run build:app
```

The built application bundle will be located at:

```text
desktop/src-tauri/target/release/bundle/macos/TOMO.app
```

### Run the Local Web Console (Headless Server)

If you prefer running the local server and opening it in a browser:

```bash
cargo run --release -p ade-kernel --features server --bin ade-server -- --repo /path/to/your/project
```

Open the authenticated `http://127.0.0.1:<port>/#token=...` URL printed at startup.

## Architecture Overview

```mermaid
flowchart LR
  UI["Tauri v2 / React 19 UI<br/>(shadcn/ui, 8 locales)"] -->|"HTTP + WS (strict repo binding)"| Kernel["ade-kernel<br/>(SQLite WAL, Scheduler, Merge Queue)"]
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
bash scripts/lint-all.sh --fast    # UI/shadcn, 8-locale i18n, Rust<->TS contracts, tsc, formal guard
bash scripts/lint-all.sh --strict  # Full pre-push verification including dist freshness
```

## Status & Contributing

TOMO is in **active early development** and evolving rapidly.

Pull Requests are temporarily disabled while the core workflow UX, multi-plugin host architecture, and adapter contracts settle. Feel free to star the repo, follow progress, or explore the codebase locally. PRs will be opened once the first public milestone is ready.

## License

Released under the [MIT License](LICENSE).
