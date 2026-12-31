<p align="center">
  <img src="desktop/src-tauri/icons/icon.svg" width="88" height="88" alt="TOMO logo" />
</p>

<h1 align="center">TOMO</h1>

<p align="center">
  面向 macOS 的本地优先多 Agent 协作工作台。<br />
  像带一个专业 AI 团队一样沟通协作，而不再是在终端会话里来回切换。
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong>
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
  <img src="docs/assets/workbench.png" alt="TOMO 多 Agent 协作工作台" width="100%" />
</p>

---

## 为什么做 TOMO？

同时让 3 到 10 个编程 Agent 干活，很快就会演变成一堆终端标签页、手动管理的 Git Worktree、复制粘贴的上下文，以及不停地人工盯盘。

**TOMO 把它变成一个安静、清晰的团队聊天工作台。** 你只需要像跟同事沟通一样找对应的专业 Bot（架构师、界面工程师、后端审阅官等）对话。底层由 TOMO 自动为每次尝试创建隔离的 Git Worktree、调度并行或接力 Worker、执行只降不升的权限约束、完成验证与跨模型审阅，并只把真正需要你拍板的事项推送到收件箱。

## 核心特性

- **以 Bot 为中心的协作体验（告别会话堆砌）**：支持置顶 Bot、拖拽调整分组与文件夹、输入框内嵌 `@` 胶囊标签与图片/文件附件胶囊。每个 Bot 有一个不分项目的主聊天：它在那里回答你、给任意项目派任务，并汇报结果。
- **在手机上继续聊**：扫码把 Bot 连接到**飞书**或**微信**。手机上用的是同一个主聊天，可以提问、派任务、回答 Bot 的问题、收结果。TOMO 从你的 Mac 主动连出，不需要公网地址，只听扫码人的消息。
- **自由接入本地 CLI 与直连 API**：优先使用本机已有的编程 CLI（`Claude Code`、`OpenAI Codex`、`Gemini CLI`、`OpenCode`、`Pi`、`Cursor Agent`），同时支持直连 API（`OpenAI`、`Anthropic`、`Gemini`、`DeepSeek`），统一在设置界面管理，零 Mock、零锁定。
- **自治多 Agent 协作**：Bot 可以按需派生隔离的并行或接力 Worker、发起跨模型审阅、横向对比多份候选方案，并生成结构化交接摘要供你一键确认。
- **连接器（MCP）与外部工单**：在设置中统一配置 **连接器**（MCP 服务），在对话框中通过 `/` 快捷调用技能，支持接入 **Linear** 与 **GitHub Issues**（内置一键直达凭证申请链接）。
- **清晰的动态收件箱与定时任务**：用面向人类的自然语言汇总需要决策的事项、变更差异与执行进度；内置 Cron 定时任务配置页，轻松管理周期任务。
- **隔离的 Git Worktree 与严格安全边界**：每个任务在独立的 Git Worktree 中运行，结合 SQLite WAL 持久化、单调权限棘轮以及严格的仓库实例绑定，防止越权与跨仓串改。
- **形式化验证的 Rust 微内核**：核心状态机、合并队列线性化、权限单调性与崩溃恢复协议均由 `specs/` 下的 **Lean 4**、**Quint**、**TLA+ / TLC** 与 **Kani** 证明约束。
- **可扩展插件中心（Plugin Hub）**：支持按需启停插件、查看声明的能力徽标、将常用插件固定为左侧栏原生图标（最多 3 个），或通过 `⌘K` 快捷直达；内置 **UI 评审工作台**，支持并排与拖动分界线对比。
- **原生 macOS 应用**：基于 Tauri v2、React 19 与严格官方 `shadcn/ui` 组件构建，内置 Bot 头像工作室，支持 `en` 和 `zh-CN`。

## 界面预览

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/plugins-hub.png" alt="TOMO 插件中心" />
      <br />
      <sub><strong>插件中心（Plugin Hub）</strong>：集中管理插件启停、能力声明与左侧栏原生图标固定。</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/ui-review-plugin.png" alt="TOMO UI 评审工作台插件" />
      <br />
      <sub><strong>UI 评审工作台</strong>：点击左侧原生图标即可全画幅打开，支持并排与拖动分界线对比。</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/settings-models.png" alt="TOMO 模型、CLI 与连接器设置" width="85%" />
      <br />
      <sub><strong>模型、CLI 与连接器</strong>：一站式管理本地编程 Agent、API 供应商、MCP 连接器与外部工单平台。</sub>
    </td>
  </tr>
</table>

## 快速开始

### 环境要求

- **macOS** 13.0+（推荐 Apple Silicon）
- **Rust**（通过 `rustup` 安装 stable 工具链）
- **Node.js** 20+ 与 **pnpm**
- 至少一个本地编程 CLI（`claude`、`codex`、`gemini`、`opencode`、`pi`、`cursor-agent`），或 OpenAI / Anthropic / Gemini / DeepSeek 的 API Key

### 构建原生 macOS 应用

```bash
git clone https://github.com/Gyanano/tomo.git
cd tomo

# 安装前端依赖并构建网页与桌面端静态资源
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build
pnpm --dir web run build:desktop

# 安装 Tauri CLI 并打包 TOMO.app
pnpm --dir desktop install --frozen-lockfile
MACOSX_DEPLOYMENT_TARGET=15.0 pnpm --dir desktop run build:app
```

打包产物位于：

```text
desktop/src-tauri/target/release/bundle/macos/TOMO.app
```

### 运行本地 Web 控制台（无桌面壳模式）

如果你习惯直接通过浏览器访问本地服务：

```bash
cargo run --release -p ade-kernel --features server --bin ade-server -- --repo /path/to/your/project
```

启动后在浏览器打开终端输出的 `http://127.0.0.1:<port>/#token=...` 链接即可。

## 架构概览

```mermaid
flowchart LR
  UI["Tauri v2 / React 19 UI<br/>(shadcn/ui, 8 语言)"] -->|"HTTP + WS（严格仓库绑定）"| Kernel["ade-kernel<br/>(SQLite WAL / 调度器 / 合并队列)"]
  Kernel --> Policy["ade-policy<br/>(权限棘轮与能力约束)"]
  Kernel --> Workspace["ade-workspace<br/>(隔离 Git Worktree)"]
  Kernel --> Harness["ade-harness<br/>(CLI Agent / 直连 API / MCP 桥接)"]
  Kernel --> Projector["ade-projector<br/>(只读视图与收件箱投影)"]
  Proto["ade-proto"] --- Kernel
  Proto --- Policy
  Proto --- Workspace
  Proto --- Harness
  Proto --- Projector
```

Rust Workspace 严格划分为 6 个无环 crate（`ade-proto`、`ade-policy`、`ade-workspace`、`ade-harness`、`ade-kernel`、`ade-projector`）。完整架构规约与形式化模型请见 [`docs/ade-spec.md`](docs/ade-spec.md) 和 [`specs/`](specs/)。

## 质量门禁

```bash
bash scripts/lint-all.sh --fast    # UI/shadcn、8 语言 i18n、Rust<->TS 契约、tsc 与形式化守卫
bash scripts/lint-all.sh --strict  # 推送前完整严格检查（含构建产物新鲜度）
```

## 项目状态与贡献说明

TOMO 目前处于**快速早期迭代阶段**。

在核心交互、多插件宿主架构与适配器契约稳定之前，仓库暂时关闭 Pull Request 通道。欢迎 Star 关注或克隆到本地体验，待首个公开里程碑稳定后再开放 PR 协作。

## 开源协议

基于 [MIT License](LICENSE) 开源。
