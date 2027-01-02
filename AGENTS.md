# ADE 多模型统一协作规约（AGENTS.md）

本文件为本仓库内所有本地模型与协作者（Claude、Codex、Gemini 等）的共同行为宪章。任何任务开工前必须先遵守以下核心原则。

> **2026-12-30 路线转向（路线 B：架构瘦身）**：维护者已正式授权降级形式化流程。与本文件旧版本或 `docs/ade-spec.md` 冲突时，以本文件当前内容为准。

## 一、核心原则

### 1. Tomo 只管环境、结果和呈现
- Tomo 负责四件事：提供隔离的工作环境、聚合多家订阅、检查最终结果、让人看清状态。
- Tomo 不替模型规定过程。正常的读取、推理和长程执行不设短上限。
- 只在两种情况下熔断：驱动连续无输出超过空闲阈值，或者驱动反复发出同一个调用。阈值在设置里可调，默认空闲 30 分钟，单回合总上限 8 小时。
- 每个 Bot 有一个主聊天，不属于任何项目。主聊天只负责对话、派任务和汇报；改动项目文件的工作都在任务的隔离工作区里进行。没有凌驾于其他 Bot 的总控。
- 手机 App 是用户的遥控器，在设备协议里是一台没有 Bot 的设备（`crates/ade-kernel/src/server/main_chat/devices/phone.rs`）。它能替用户聊天、回答提问、批准或拒绝命令、处理中断的任务、确认和撤销合入、停止任务。它不能改设置、规则和密钥，也不能替电脑邀请新设备。另一台电脑拿不到这些权限：配对码分电脑用和手机用两种。
- 交付前自检、自愈循环、无进展硬锁和回合结论 JSON 都是可选项，默认关闭或不强制。

### 2. 人只处理需要人的事
- 检查通过的任务自动合入仓库默认分支。默认只在本地合并；用户按项目打开「合入后自动推送」后，才推送到远程，并且从不强制覆盖。冲突或检查失败时才通知人。
- 任何中断都要先保留工作区改动，再改变任务状态。
- 支持 ACP 协议的引擎只在 `crates/ade-harness/engines.json` 里加一行，内核和界面共用这张表，不另写驱动。用真实账号跑通对话和任务后，才把 `tested` 设为 `true`。
- 不得把内核的英文报错放进「来自 Bot 的提问」。提问卡只承载 Bot 真正提出的问题。

### 3. 形式化资产冻结
- `docs/ade-spec.md` 和 `specs/` 作为历史设计资料保留，不再扩写，也不再是新功能的前置条件。
- 修改事件日志、WAL、崩溃恢复、合并队列或策略代数时，仍要保持已有不变量，并跑完整测试。

### 4. 用真实任务验收
- 验收以模拟项目的实际结果为准，不以测试数量为准。记录放在 `VibeProject/TomoProject` 下按序号命名的项目目录里。
- 每条记录写明三项：效果是否变好、阻塞情况和次数、错误和原因。

## 二、仓库目录结构

```text
.
├── AGENTS.md                        # 多模型统一协作规约（本文件）
├── .gitignore                       # Rust / Node / Quint / TLA+ / OS / IDE 通用忽略规则
├── docs/
│   └── ade-spec.md                  # 主架构规约（已冻结的历史设计资料）
├── reviews/
│   ├── prompts/
│   │   ├── opus-5.6-review.md       # 架构与红队盲测评审指令
│   │   ├── astra-6.3-review.md      # 形式化验证与反例审计盲测指令
│   │   └── synthesis.md             # 交叉收敛与冲突裁决指令
│   ├── opus-5.6.md                  # （盲测产出）架构与红队评审报告
│   ├── astra-6.3.md                 # （盲测产出）形式化验证评审报告
│   └── synthesis.md                 # （收敛产出）v2.0 裁决与修订清单
├── specs/
│   └── README.md                    # Phase 0 形式化规约目录说明（Quint / TLA+ / Trace）
├── desktop/                         # 桌面端（Tauri）
├── mobile/                          # 手机端（Tauri），界面在 web/src/phone/
├── web/                             # 界面（React）
└── crates/
    └── README.md                    # Phase 0+ Rust Workspace 规划说明（暂不含源码）
```

## 三、迭代流程

1. 用模拟项目复现问题，或者从运行记录里定位问题。
2. 修改代码，并为改动的行为补测试。
3. 运行 `bash scripts/lint-all.sh --fast` 和相关测试。
4. 构建未签名的 App，实机跑模拟项目，更新该项目的记录。

## 四、前端 UI 铁律（严格官方 shadcn/ui 组件规范）

本仓库所有 Web / macOS 桌面端 UI 必须严格遵守以下组件边界，并由自动化门禁 `pnpm --dir web run lint:shadcn` 强制校验：

1. **官方组件白名单**：所有交互与结构组件必须来自 `https://ui.shadcn.com/docs/components`（落地于 `web/src/components/ui/*`）及官方 shadcn AI Elements（落地于 `web/src/components/ai/*`）。
2. **严禁原生交互控件裸写**：业务与插件代码（`web/src/App.tsx`、`web/src/components/*.tsx`）中**严格禁止**直接编写 `<button>`、`<input>`、`<textarea>`、`<select>`、`<dialog>`、`<progress>`、`<details>`、`<summary>`；统一使用 `Button`、`Input`、`Textarea`、`Select`、`Checkbox`、`Switch`、`Slider`、`Dialog`、`Sheet`、`Progress`、`Accordion`、`Collapsible`、`Avatar`、`Sidebar` 等官方组件。
   - 唯一例外：隐藏的文件上传触发器 `<input type="file" ... />` 必须附带 `/* shadcn-file-input */` 注释并仅由官方 `Button` 点击触发。
3. **无对应原生组件时的组合与报备规则**：若需求在 `ui.shadcn.com/docs/components` 中没有独立组件，**严禁自创全新基础控件**，必须仅使用现有官方组件组合实现，并明确向用户说明。当前已报备的 46 处组合实现：
   - **手机通话页 `CallPage`（头像、状态、字幕、静音、免提、挂断和授权二次确认）**：由官方 `Avatar` + `Button` + `AlertDialog` 组合实现，复用通话授权卡 `CallApproval`；
   - **通话识别设置 `CallRecognition`（本机或云端、下载进度、取消和续传）**：由官方 `Select` + `Label` + `Button` + `Progress` + `Alert` + `Skeleton` 组合实现；
   - **电脑通话授权卡 `CallApproval`（命令、合入、邮件草稿，逐个显示）**：由官方 `Card` + `ScrollArea` + `Button` + `Skeleton` 组合实现。只有点击才走已有授权接口；
   - **电脑通话窗口 `CallPanel`（Bot 头像、通话状态、时长、字幕、静音、挂断）**：由官方 `Card` + `Avatar` + `Button` 组合实现。App 里是独立的置顶小窗 `CallWindow`，浏览器里悬浮在页面上；
   - **语音通话设置 `CallSettings`（平台、共用模型密钥、音色、测试）**：由官方 `Select` + `Label` + `Input` + `Button` + `Alert` 组合实现，试听复用朗读的 Web Audio 播放器；
   - **朗读 `ReadAloud`（电脑和手机的消息按钮、音色选择、试听、自动朗读）**：由官方 `Button` + `Select` + `Label` + `Switch` 组合实现，播放使用 Web Audio；
   - **界面审阅工作台 `ReviewWorkbench`（建议列表、前后并排、拖动分界线对比、采纳和忽略、聊天里的提示卡）**：内置插件的页面，由官方 `Slider` + `Card` + `Badge` + `ToggleGroup` + `ScrollArea` + `DropdownMenu` + `Button` + `Skeleton` + `Tooltip` 组合实现，放在主界面共用的 `Resizable` 左栏和主区域里；
   - **插件中心 `PluginHubView`（Tomo 自己的插件、开关、给谁用、查看和确认权限、是否在侧边栏显示、没有加载的原因）**：由官方 `Card` + `Collapsible` + `Switch` + `ToggleGroup` + `Dialog` + `DropdownMenu` + `Input` + `Badge` + `Button` + `Skeleton` 组合实现；
   - **插件页面 `PluginFrame`（标题栏、重新加载、加载中、被 Tomo 关闭的页面）**：由官方 `Button` + `Tooltip` + `Skeleton` 组合实现，插件自己的页面放在沙箱 `iframe` 里；
   - **技能列表 `SkillList`（Bot 的技能页 `BotSkills` 和设置里的本地仓库 `SkillsPane`：开关、全局、给谁用、内容明细、更新、复制、删除）**：由官方 `Card` + `Collapsible` + `Switch` + `ToggleGroup` + `DropdownMenu` + `AlertDialog` + `Checkbox` + `Alert` + `Input` + `Badge` + `Button` + `Label` + `Skeleton` 组合实现；
   - **添加技能 `AddSkill`（来源、内容确认、更新确认）**：由官方 `Dialog` + `Alert` + `Input` + `Button` 组合实现；
   - **最左侧 Orca 风格极简图标导航栏**：由官方 `Sidebar` (`collapsible="icon"`) + `Tooltip` + `Button` + `DropdownMenu` + `Separator` + `Badge` 组合实现；
   - **多 Bot 群聊 2×2 拼图头像**：由 4 个官方 `Avatar` (`AvatarImage` + `AvatarFallback`) 组合实现；
   - **任务脉络画布（需求卡片、成果面板、尝试谱系下钻）**：由官方 `Card` + `Badge` + `Button` + `Breadcrumb` + `ScrollArea` + `Tooltip` + `Avatar` 组合实现，连线为不可交互的内联 SVG；
   - **因果动态流与三色总览条**：由官方 `Card` + `Button` + `Collapsible` + `ToggleGroup` + `Select` + `ScrollArea` + `Separator` + `Tooltip` + `Avatar` 组合实现；
   - **中断卡（中断事实、原位恢复、换引擎继续、放弃）**：由官方 `Card` + `Badge` + `Button` + `Collapsible` + `DropdownMenu` + `Tooltip` + `Separator` 组合实现；
   - **三档授权卡（本次授权、本会话授权、以后都授权）**：由官方 `Dialog` + `Card` + `Badge` + `Alert` + `Button` + `ScrollArea` + `Skeleton` 组合实现，默认焦点在「本次授权」；
   - **规则页「规则」分区（规则、会话授权、Bot 提议、候选操作）**：由官方 `Card` + `Badge` + `Alert` + `Button` + `Separator` + `Skeleton` 组合实现；
   - **全景视图（任务全景树与助手负载总览）**：由官方 `Tabs` + `Card` + `Button` + `ToggleGroup` + `Select` + `Checkbox` + `Label` + `Input` + `ScrollArea` + `Collapsible` + `Badge` + `Skeleton` + `Tooltip` + `Avatar` 组合实现，连线为不可交互的内联 SVG；
   - **提问卡（Bot 提问、现在/以后对比选项、自由输入）**：由官方 `Card` + `ToggleGroup` + `Badge` + `Button` + `Textarea` + `Alert` + `Skeleton` 组合实现；
   - **规则页「偏好」分区（按 Bot 的软偏好、Bot 提议、只读投影路径）**：由官方 `Card` + `Badge` + `Alert` + `Button` + `Select` + `Textarea` + `Label` + `Separator` + `Skeleton` 组合实现；
   - **交付卡 `HandoffCard`（完成卡、拍板卡、卡壳卡、同步卡、自检状态）**：由官方 `Card` + `Badge` + `Button` + `Avatar` 组合实现；
   - **主聊天任务卡 `RunCard`（任务状态、所属项目、提问、查看任务）**：由官方 `Card` + `Badge` + `Button` + `Avatar` 组合实现，提问部分复用提问卡；
   - **Bot 的聊天卡片 `BotCard`（选项、并排对比、步骤状态、数字横条，电脑和手机共用）**：由官方 `Card` + `Button` + `Badge` + `Progress` + `Textarea` 组合实现。Bot 只提供数据；点击只能替用户发一条看得见的消息或打开任务，不能授权、合入或删除；
   - **手机聊天连接 `MessengerLinks`（飞书和微信的扫码连接、连接状态、断开）**：由官方 `Dialog` + `AlertDialog` + `Button` + `Badge` + `Alert` + `Input` + `Label` + `Switch` + `Skeleton` 组合实现，二维码为内核生成的 `data:` 图片；
   - **输入框模型选择 `ModelPicker`（按引擎分组搜索、思考深度）**：由官方 `Popover` + `Command` + `ToggleGroup` + `Button` 组合实现；
   - **上下文圆圈 `ContextRing`（占用百分比、悬浮概览、分类明细）**：由官方 `Tooltip` + `Popover` + `Accordion` + `Button` + `Skeleton` 组合实现，圆圈为不可交互的内联 SVG，分段条为纯展示元素；
   - **任务面板 `TaskPanel`（需要你、进行中、计划中、定时、已结束，搜索和项目筛选）**：由官方 `Input` + `Select` + `Button` + `Dialog` + `Textarea` + `Label` + `Skeleton` + `Tooltip` 组合实现；
   - **Bot 资料卡 `BotInfo`（只读资料、模型、置顶、手机连接、折叠的「高级」）和侧边栏专注页 `FocusPage`（整栏阅读和编辑工作偏好、记忆、文件、资料）**：由官方 `Card` + `Collapsible` + `Input` + `Textarea` + `ScrollArea` + `AlertDialog` + `Switch` + `Label` + `Separator` + `Button` + `Tooltip` 组合实现，头像复用已报备实现；
   - **Linear 任务同步 `LinearSync`（按项目开关、标题前缀、团队、同步状态）**：由官方 `Switch` + `Input` + `Select` + `Badge` + `Skeleton` 组合实现；
   - **额度退避链 `FallbackChain`（开关、引擎顺序、恢复时间）**：由官方 `Switch` + `Popover` + `Command` + `Badge` + `Button` + `Tooltip` 组合实现；
   - **引擎设置列表 `EngineRows`（CLI 和直连 API 各占一行，点开设置密钥、默认模型、思考深度、高级选项；没装的引擎收在 `MoreEngines` 里）**：由官方 `Accordion` + `Select` + `Input` + `Switch` + `Collapsible` + `Badge` + `Button` + `Label` + `Tooltip` 组合实现，标志为内置的内联 SVG 或 `data:` 小图；
   - **设备配对 `DevicesPane` 和侧栏的远程 Bot `FarBots`（开关、配对码、连接状态、按设备分组）**：由官方 `Switch` + `Input` + `Dialog` + `Textarea` + `AlertDialog` + `Alert` + `Badge` + `Collapsible` + `Button` + `Label` + `Tooltip` 组合实现，头像复用已报备实现；
   - **任务交回的文件 `RunFiles`（文件名、大小、打开、在访达中显示、从另一台设备取回）**：由官方 `Button` + `Tooltip` 组合实现；
   - **改进进度 `RunProgress` 和每次尝试的明细 `GoalTries`（起点、最好值、目标、曲线、留下或退回、退回的改动）**：由官方 `Collapsible` + `Button` + `Skeleton` 组合实现，曲线为不可交互的内联 SVG，代码差异复用 `DiffViewer`；
   - **成果面板 `ResultPanel` 和成果标记 `ResultBadge`（交付的文件和预览、检查结果、说明、改动）**：由官方 `Button` + `Collapsible` + `Dialog` + `Table` + `Skeleton` + `Tooltip` 组合实现，放在可调宽度的 `Resizable` 侧栏或 `Sheet` 里，代码差异复用 `DiffViewer`；
   - **网页和影音预览 `PagePreview`、`MediaPreview`（电脑或手机宽度、重新加载、放大、播放）**：由官方 `ToggleGroup` + `Dialog` + `Button` + `Skeleton` + `Tooltip` 组合实现。网页放在沙箱 `iframe` 里，地址是内核为每次预览单开的本机端口，和 Tomo 的页面不同源；
   - **手机首页 `HomePage`（需要你、Bot 列表、任务列表、底部两个标签、权限提示）**：由官方 `Button` + `Avatar` 组合实现；
   - **手机聊天页 `ChatPage`（消息、图片、任务卡、进行中的任务、输入区）**：由官方 `Button` + `Textarea` 组合实现，Markdown 复用桌面端的 `SafeMarkdown`；
   - **手机界面审阅页 `ReviewPage` 和群头像 `GroupFace`（逐条采纳或忽略、前后截图、交给 Bot 做；四格头像）**：由官方 `Button` + `Skeleton` + `Avatar` 组合实现；
   - **手机任务面板 `TaskSheet` 和电脑面板 `DevicesSheet`（提问、批准命令、中断、结果、差异）**：由官方 `Drawer` + `AlertDialog` + `Collapsible` + `Textarea` + `Skeleton` + `Button` 组合实现；
   - **首次运行的聊天卡片 `EngineCard`、`BotDraftCard` 和强调色 `AccentPicker`（选引擎、登录状态、强调色、建议的 Bot）**：由官方 `ToggleGroup` + `Badge` + `Alert` + `Button` + `Skeleton` + `Tooltip` 组合实现，标志复用已报备的内联 SVG；
   - **连接器 `ConnectorsPane`（服务列表、登录进度、已连接的服务、给谁用、用密钥连接、断开、填写邮箱授权码）**：由官方 `Card` + `Collapsible` + `Switch` + `ToggleGroup` + `Dialog` + `AlertDialog` + `Input` + `Label` + `Button` + `Skeleton` 组合实现。服务列表在内核的 `connect/services.json` 里，页面不含外部网址；
   - **邮件草稿 `MailDraftCard`（收件人、正文、附件、修改、发送、不发，电脑和手机共用）**：由官方 `Card` + `Input` + `Textarea` + `Button` 组合实现。Bot 只能写草稿，发送只由用户点击；手机上要点两次；
   - **按项目的推送开关 `PushProjects`**：由官方 `Switch` + `Label` 组合实现；
   - **头像上传蒙版 `AvatarVeil`（毛玻璃、进度圆圈、从中间消融）**：覆盖在已报备的头像上，由纯展示元素和不可交互的内联 SVG 组成。
4. **本地严格安全策略**：保持零 `innerHTML` / `dangerouslySetInnerHTML`、零外部 CDN/图片源（CSP `img-src 'self' data:`，仅允许内置头像与经魔数校验的本地上传头像）。维护者已同意放宽一处：`frame-src` 和 `media-src` 允许 `http://127.0.0.1:*`，只用于预览任务成果和显示插件页面。
5. **插件页面的例外（维护者已同意）**：插件的页面在沙箱 `iframe` 里运行，和 Tomo 的页面不同源，所以不要求使用 shadcn 组件。
   - 插件页面不能联网，也拿不到内核的令牌。它只能通过 `window.tomo` 请求 `plugin_api.rs` 里的方法，内核逐次检查权限。
   - 随 Tomo 提供的插件（`crates/ade-kernel/builtin-plugins`）和页面接口（`crates/ade-kernel/plugin-host`）仍然不得使用 `innerHTML` 和外部网址，由 `lint:shadcn` 检查。
   - 改动插件页面的隔离方式后，应当用 `scripts/plugin-check.py` 在 macOS 和 Windows 的 App 里各检查一次。Windows 门禁会自动检查。

## 五、全局 Lint 与形式化回归门禁

本仓库在前端、跨语言协议、桌面 CSP 与形式化资产各层启用自动化门禁，统一入口为 `scripts/lint-all.sh` 并通过 `.githooks/` 自动触发：

1. **UI 与严格 CSP 门禁（`pnpm --dir web run lint:shadcn`）**：校验 `web/src/components/ui/*` 官方白名单、零裸写原生交互控件、零 `innerHTML`、零外部 URL、零 `blob:` / `URL.createObjectURL`。内置插件和插件页面接口的文件也检查 `innerHTML` 和外部 URL。
2. **中英双语门禁（`pnpm --dir web run lint:i18n`）**：强制 `en`、`zh-CN` 精确 2 文件并在 `SUPPORTED_LOCALES` 注册；校验零重复键、零空翻译、键集合与 `{var}` 插值占位符 100% 对齐、零破折号（`—`）、`t("...")` 字面量引用，并拦截业务 JSX 中裸写的硬编码 CJK 文案。
3. **架构与前后端契约门禁（`node scripts/lint-contracts.mjs`）**：校验 `crates/` 严格 6 crate 与依赖隔离、`KernelCommand` ↔ `ArbiterCommandBody` 字段必填性一致、`tauri.conf.json` CSP 安全红线、嵌入前端 `dist` 产物存在性及新鲜度（`--strict` 下 `web/src` 新于 `dist` 直接拦截）。
4. **TypeScript 类型门禁（`pnpm --dir web run typecheck`）**：`tsc --noEmit` 零错误。
5. **形式化资产门禁（`node scripts/lint-formal-guard.mjs`）**：静态禁绝 Lean 4 `sorry`/`admit`/`axiom`，并对下列文件计算 SHA-256 指纹：`docs/ade-spec.md`、`specs/*`、`crates/ade-policy/src`，以及内核的 `history.rs`、`merge_queue.rs`、`recovery.rs`、`wal.rs`、`credentials.rs`。预算、驱动、沙箱、回合编排和服务端代码不在指纹内。
   - 提交前快速检查（自动）：`bash scripts/lint-all.sh --fast`，指纹过期只提示
   - 推送前严格检查（自动）：`bash scripts/lint-all.sh --strict`，指纹过期会拦截
   - 完整证明（只在手动执行时运行）：`bash scripts/lint-all.sh --full`

6. **Windows 门禁（GitHub Actions，`.github/workflows/windows.yml`）**：推送到 `windows` 分支时，在 Windows 机器上运行全部 Rust 测试、`scripts/smoke-test.py`（用脚本代替付费引擎，跑完整任务）、打 NSIS 安装包，并安装启动一次。
   - 平台差异集中在 `crates/ade-proto/src/os.rs`：解析路径用 `os::canonicalize`，启动 Git 用 `os::git`，启动其他程序用 `os::command` 或 `os::launch`。业务代码不得直接写 `std::fs::canonicalize` 或 `Command::new("git")`。
   - Windows 上没有系统沙箱。维护者已同意任务在无沙箱的情况下运行：工作区仍然隔离，停止任务时结束整个进程树，界面必须写明没有系统沙箱。来自外部系统的任务（`external_source`）在 Windows 上一律拒绝。

## 六、版本发布规则

所有清单文件的版本号必须一致：`Cargo.toml`、`desktop/src-tauri/Cargo.toml`、`desktop/src-tauri/tauri.conf.json`、`desktop/package.json`、`web/package.json`，以及 `mobile/` 下的 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`。

1. **不得擅自发版**：只有人类维护者明确要求发版时，才修改版本号、打标签、上传安装包。平时的提交、构建和打包都不改版本号。
2. **默认补丁位加 1**：维护者要求发版但没有指定版本时，升级 `PATCH` 位（例如 `0.1.0` → `0.1.1`）。
3. **指定了版本就按指定的**：`MINOR` 和 `MAJOR` 位只在维护者指定时才升级。认为该升时可以提出来，由维护者决定。
4. **每次发版用新的标签**，不覆盖已经发布的版本，除非维护者明确要求。
