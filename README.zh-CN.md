<p align="center">
  <img src="desktop/src-tauri/icons/icon.svg" width="88" height="88" alt="Tomo logo" />
</p>

<h1 align="center">Tomo</h1>

<p align="center">
  本地优先的多 Agent 协作工作台，支持 macOS 和 Windows，另有 Android 手机 App。<br />
  像带一个专业 AI 团队一样沟通协作，而不再是在终端会话里来回切换。
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong>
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
  <img src="docs/assets/workbench.png" alt="Tomo 多 Agent 协作工作台" width="100%" />
</p>

---

## 下载

[**下载 Tomo 0.1.1**](https://github.com/Gyanano/tomo/releases/latest)

| 系统 | 文件 | 第一次打开 |
|---|---|---|
| macOS 13 以上，Apple 芯片 | `Tomo-0.1.1-macos-arm64.dmg` | 拖进「应用程序」。如果 macOS 提示无法打开，在终端运行一次 `xattr -dr com.apple.quarantine /Applications/Tomo.app` |
| Windows 10 或 11，x64（预览版） | `Tomo-0.1.1-windows-x64-setup.exe` | Windows 提示来源未知时，点「更多信息 → 仍要运行」。需要先安装 [Git for Windows](https://git-scm.com/download/win) |
| Android 8 以上，arm64（预览版） | `Tomo-0.1.1-android.apk` | 允许浏览器安装应用。装好后在电脑上打开「设置 → 设备 → 添加手机」，用手机扫码 |

还需要至少一个已登录的编程 CLI（`claude`、`codex`、`agy`、`opencode`、`pi`、`dsh` 等），或者 OpenAI、Anthropic、Gemini、DeepSeek 的 API Key。

## 为什么做 Tomo？

同时让 3 到 10 个编程 Agent 干活，很快就会演变成一堆终端标签页、手动管理的 Git Worktree、复制粘贴的上下文，以及不停地人工盯盘。

**Tomo 把它变成一个安静、清晰的团队聊天工作台。** 你只需要像跟同事沟通一样找对应的专业 Bot（架构师、界面工程师、后端审阅官等）对话。底层由 Tomo 自动为每次尝试创建隔离的 Git Worktree、调度并行或接力 Worker、执行只降不升的权限约束、完成验证与跨模型审阅，并只把真正需要你拍板的事项推送到收件箱。

## 适合你吗？

**适合**：你手上有几份编程订阅（Claude、ChatGPT、Gemini 等），想像发微信一样把活派给它们，自己只处理需要拿主意的事。

**目前支持的平台**：macOS、Windows 和 Android，面向个人使用。后续方向见[规划](#规划)。

## 现在能做什么

- **一个 Bot 起步**：第一次打开只有 Tomo。选好引擎，它会先认识你，再按你做的事建议要不要添加别的 Bot。
- **每个 Bot 是一位长期同事**：每个 Bot 有自己的角色、记忆和一个主聊天，主聊天不分项目。你说要做什么，它回答、派任务、汇报结果。在聊天里（包括手机上）让它改名字、角色或做事方式，它就会改。
- **同时推进多个项目**：每个任务在自己的 Git Worktree 里运行。项目检查通过后，结果自动合入本地默认分支。默认不推送，可以按项目打开「合入后自动推送」。冲突或检查失败时才找你。
- **一处看全任务**：聊天右侧按「需要你、进行中、计划中、定时、已结束」列出这个 Bot 的任务。已结束的任务按时间分组，可以搜索，也可以按项目筛选。
- **结果直接看**：每张任务卡上有检查是否通过和交付文件数。点开就在右侧看到文件、检查输出、说明和代码差异，图片、表格、视频和网页直接显示，网页可以切换电脑和手机宽度。合入的改动可以一键撤销，也可以恢复。
- **用你已有的订阅**：支持 `Claude Code`、`OpenAI Codex`、`Antigravity`（`agy`）、`OpenCode`、`Pi` 和 `DeepSeek Harness`（`dsh`），也支持 OpenAI、Anthropic、Gemini、DeepSeek 的 API。另外 21 个支持 ACP 协议的引擎装好就会自动出现，例如 `Grok Build`、`Kimi Code`、`Qwen Code`、`CodeBuddy`、`Qoder`、`MiniMax Code`、`GitHub Copilot` 和 `Cursor CLI`；其中 `Grok Build` 和 `OMP` 已完成适配，其余为实验性支持，设置里有标注。在输入框里就能换模型或换引擎，聊天接着继续。额度用完时，可以按你设定的顺序自动换用其他引擎，恢复后再换回来（默认关闭）。没有打开时，Tomo 会说明要等到几点，你也可以当场让另一个引擎接着做。
- **看得见的上下文**：输入框旁的圆圈显示上下文占用。使用 Claude Code 时，还能看到系统提示、技能、MCP 和对话各占多少。
- **在手机上继续聊**：扫码把 Bot 连接到飞书或微信，用的是同一个主聊天。Tomo 从你的 Mac 主动连出，不需要公网地址，只听扫码人的消息。飞书里可以点卡片上的按钮回答，也可以把 Bot 拉进群里 @ 它。
- **手机 App（Android，预览版）**：在「设置 → 设备」里点「添加手机」，用手机扫码。手机直接连你的电脑，走局域网或 Tailscale，不经过服务器。可以聊天、发图片、回答提问、批准命令、确认或撤销合入，随时看任务状态；也能在群聊里说话，逐条审阅界面建议。锁屏时也会提醒你，你在用电脑时不响。
- **和另一台电脑上的 Bot 聊**：在「设置 → 设备」里用配对码连接两台电脑（Mac 或 Windows），没有主从之分。对方的 Bot 会出现在左侧列表里，可以直接聊，也可以让你的 Bot 给它们派任务。代码从远程仓库拉取或直接传过去，做完合回本机；剪视频这类任务只交回成品。一台的额度用完时，可以由另一台接着做。优先走局域网，不通时走 Tailscale。默认关闭。
- **和 Linear 同步**：按项目打开。新任务和计划会成为 Linear 工单，状态和结果随后更新，并署上 Bot 的名字。每个 Bot 有自己的标签，例如 `bot:阿克`。带这个标签的未开始工单会进入该 Bot 的「计划中」，Tomo 每分钟查一次。Bot 能搜索、阅读和评论工单，所以换一台电脑或加入新成员时，看 Linear 就能了解项目进展。
- **聊天卡片**：要你选择、对比方案或看几件事的状态时，Bot 会给一张卡片，选好再点「发送」就行。手机和另一台电脑上也能点；飞书和微信里回复序号。
- **持续改进**：说「太慢了，帮我优化」，Bot 会先实测，再提一个可以量化的目标让你确认。之后它反复尝试，由 Tomo 测量：变好的留下，没变好的退回。任务卡上能看到曲线和每次尝试。
- **团队协作**：Bot 可以拉其他 Bot 一起做，也可以互相审阅。你可以建群聊，用 `@` 点名。
- **连接器**：在设置里登录 Notion、Linear、Jira、Sentry、Supabase 等服务，登录一次，所有引擎的 Bot 都能用，也可以只给某几个 Bot。登录信息只存在这台电脑上，AI 引擎看不到。Bot 可以随时查资料；发布、分享、删除这类操作，只在你明确要求后才做，否则先问你。
- **邮箱**：用授权码连接 QQ、163、126、Gmail、iCloud 或其他邮箱。Bot 能查找和阅读邮件、保存附件、起草回复。草稿显示在聊天里，你可以修改，只有你点「发送」才会发出，电脑和手机都可以。想给 Bot 单独的邮箱，可以连接 AgentMail。
- **朗读和通话**：每条回答都可以免费朗读，声音来自微软在线语音，也可以换成完全离线的系统声音。在设置里填 DeepSeek 密钥后，可以和 Bot 打电话：随时打断，它会去办事并把结果说给你听。需要授权时屏幕上弹出卡片，点一下就行，不会中断通话。
- **技能和 MCP**：从文件夹、Git 地址或你在 Claude Code 里装过的插件中添加，添加前先列出它会运行什么。技能集中放在这台电脑的本地仓库里，可以逐个给 Bot 打开，也可以给所有 Bot。技能对所有引擎生效，连接器目前支持 Claude Code、Codex 和直连 API。
- **工单**：查看 Linear 和 GitHub 的工单。
- **定时任务**：让 Bot 按天、按周或按间隔运行。
- **插件**：给 Tomo 增加页面和功能，在插件中心里开关，并决定给哪些 Bot 用。目前内置的是「界面审阅」。
- **界面审阅**：让 Bot 审一遍界面，它交回带前后截图和理由的建议。你逐条采纳或忽略，采纳的合成一个任务交回给它做。
- **关掉窗口也在干活**：关窗口只是收起来，Bot 继续工作，手机也连得上，有事会弹通知。Mac 上点 Dock 图标打开，按 Cmd+Q 退出；Windows 上用右下角的图标打开或退出。
- **本地优先**：聊天、记忆和任务记录都存在你的电脑上。每个任务都在独立的工作区里进行，macOS 上还会启用系统沙箱。Windows 版目前不含系统沙箱。

## 界面预览

<p align="center">
  <img src="docs/assets/phone.png" alt="手机上的 Tomo：聊天列表、提问、结果" width="85%" />
  <br />
  <sub><strong>手机上</strong>：看哪些事需要你，当场回答，再看做成了什么。</sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/plugins-hub.png" alt="Tomo 插件中心" />
      <br />
      <sub><strong>插件中心</strong>：开关插件，决定给哪些 Bot 用。</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/ui-review-plugin.png" alt="Tomo 界面审阅" />
      <br />
      <sub><strong>界面审阅</strong>：Bot 交来的建议，并排或拖动分界线对比，逐条采纳或忽略。</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/settings-models.png" alt="Tomo 模型、CLI 与连接器设置" width="85%" />
      <br />
      <sub><strong>模型、CLI 与连接器</strong>：一站式管理本地编程 Agent、API 供应商、MCP 连接器与外部工单平台。</sub>
    </td>
  </tr>
</table>

## 自己构建

### 环境要求

- **macOS** 13.0+（Apple 芯片），或 **Windows** 10/11 x64，并装好 [Git for Windows](https://git-scm.com/download/win)
- **Rust**（通过 `rustup` 安装 stable 工具链）
- **Node.js** 20+ 与 **pnpm**
- 至少一个本地编程 CLI（`claude`、`codex`、`agy`、`opencode`、`pi`、`dsh`），或 OpenAI / Anthropic / Gemini / DeepSeek 的 API Key

### 构建原生 macOS 应用

```bash
git clone https://github.com/Gyanano/tomo.git
cd tomo

# 安装前端依赖并构建网页与桌面端静态资源
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build
pnpm --dir web run build:desktop

# 安装 Tauri CLI 并打包 Tomo.app
pnpm --dir desktop install --frozen-lockfile
MACOSX_DEPLOYMENT_TARGET=15.0 pnpm --dir desktop run build:app
```

打包产物位于：

```text
desktop/src-tauri/target/release/bundle/macos/Tomo.app
```

`bash scripts/build-dmg.sh` 会先构建 App，再打成 `.dmg` 和 `.zip`。

### 构建手机 App

需要 Android SDK（含 NDK）、JDK 和 Rust 目标 `aarch64-linux-android`：

```bash
bash scripts/build-apk.sh
```

### 构建 Windows 安装包

在 Git Bash 里运行：

```bash
pnpm --dir web install --frozen-lockfile && pnpm --dir web run build
(cd web && VITE_TARGET=desktop pnpm exec vite build)
pnpm --dir desktop install --frozen-lockfile && pnpm --dir desktop exec tauri build
```

安装包位于 `desktop/src-tauri/target/release/bundle/nsis/`。自己构建的安装包不带签名，第一次运行时 Windows 会提示来源未知。

### 运行本地 Web 控制台（无桌面壳模式）

如果你习惯直接通过浏览器访问本地服务：

```bash
cargo run --release -p ade-kernel --features server --bin ade-server -- --repo /path/to/your/project
```

启动后在浏览器打开终端输出的 `http://127.0.0.1:<port>/#token=...` 链接即可。

## 架构概览

```mermaid
flowchart LR
  UI["Tauri v2 / React 19 UI<br/>(shadcn/ui, 中英双语)"] -->|"HTTP + WS（严格仓库绑定）"| Kernel["ade-kernel<br/>(SQLite WAL / 调度器 / 合并队列)"]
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
bash scripts/lint-all.sh --fast    # UI/shadcn、中英双语 i18n、Rust<->TS 契约、tsc 与形式化守卫
bash scripts/lint-all.sh --strict  # 推送前完整严格检查（含构建产物新鲜度）
```

## 规划

目标：Tomo 用起来像微信或飞书，每个好友都是有自己记忆的数字员工。下面按计划的先后顺序排列。

1. **多设备协作**：两台电脑之间的聊天、派任务和额度接力已经能用。手机也可以分别连接每台设备。
2. **Windows 支持**：预览版已经发布，会持续完善。
3. **更多消息通道**：邮箱。
4. **语音**：语音输入，以及和 Bot 通话。
5. **手机 App**：Android 预览版已经发布，会持续完善，之后再考虑 iPhone 版。

## 项目状态与贡献说明

Tomo 正在**持续更新**，当前版本是 0.1.1。

使用中遇到问题，或者有想要的功能，欢迎到 [Issues](https://github.com/Gyanano/tomo/issues) 告诉我们。核心交互和插件接口定型之前，暂不接收 Pull Request。

## 开源协议

基于 [Apache License 2.0](LICENSE) 开源。
