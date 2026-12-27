# TOMO 全应用第一性原理 UX 审计共享档案（00-dossier.md）

> 本文件为 Gemini、GPT Astra 6.3、Claude Opus 5.6 三方独立盲测设计方案及 Fable 5.2 终审裁决的**唯一共享事实基线**。
> 所有组件盘点均来自仓库当前 `HEAD` (`5b3637e`) 的真实源码；所有外部参考均来自本轮跨品类 Mobbin 实时检索（共 45 张 web 参考屏，覆盖 9 类通用交互职责，不局限于 AI 工具）。

## 一、产品定位与不可违反的硬约束

1. **产品定位**：**TOMO** 是面向人类的 **多 Agent 团队协作工作台（Global Agent Team Workbench）**，**绝不是**绑定单一代码仓库的 IDE。
   - 用户日常关注的是「数字员工（Bot）与群聊」，底层跨多个项目仓库并发推进、由微内核（`ade-kernel` + 形式化验证不变量）保障安全边界与验证合入。
2. **启动页强制要求（来自用户明确指令）**：
   - `WelcomeView` **严禁**再要求用户先选择一个项目文件夹才能进入应用。
   - 应该设计为一个**介绍 TOMO Agent Team 的欢迎引导体验**（带克制有趣的微动画/状态演示，让用户一眼理解「把需求交给团队 -> 分发 -> 并行执行与审查」）。
   - 在进入工作台前的最后一步，预留一个 **「从其他工具导入」的 UX 入口与步骤设计**（例如 Orca / T3 Code / Claude Code / Codex / Alma），但**本期不实现真实导入逻辑**（需后续专门分析各产品本地存储格式并讨论导入策略）。
3. **组件库硬约束（`AGENTS.md` §四）**：
   - 所有交互与结构组件必须严格使用官方 shadcn/ui（`web/src/components/ui/*`）及 AI Elements（`web/src/components/ai/*`），零裸写原生 `<button>/<input>/<select>/<textarea>`。
   - 保持严格本地 CSP（零 `innerHTML`、零外部 CDN/图片 URL）。
   - 保持 8 语言国际化（`en`、`zh-CN`、`zh-TW`、`ja`、`ko`、`es`、`fr`、`de`）与零破折号规范。
4. **第一性原理评估标尺（来自用户举的标杆案例）**：
   - **案例 A（头像自定义页）**：用户不关心 `24px` / `36px` 图标像素预览（那是开发 demo 残留），只关心「最终看到的头像」和「操作是否顺手」。多余预览占用垂直空间、拉长滚动距离，直接增加操作阻力。
   - **案例 B（私聊顶栏）**：把窗口最顶栏右侧孤零零的「搜索命令」和「打开右侧栏」挪到员工姓名行右侧（并把右侧栏触发语义改成清晰的 `•••` 员工详情菜单），让视觉焦点和鼠标移动距离收敛到同一行。
   - **评判原则**：每个方案都必须先回答「**这一块 UI 的本质作用是什么？用户真正关心什么？**」，再决定砍掉什么、合并什么、重构什么，而不是机械地列「改前/改后」。

---

## 二、全应用 25 个用户可见组件源码盘点（7 大审计域）

### 域 1：启动页 / 欢迎引导（Startup / Welcome）
- **`web/src/components/WelcomeView.tsx` (137L)**：
  - 当前是 `h-10` 拖拽条 + 居中 `max-w-md` 栈（56px Logo、标题/副标题、「打开项目仓库」按钮）+ `recentRepos` 列表卡片（`basename` + 完整路径 + hover 垃圾桶）。
  - **关键偏差**：依然逼迫用户选单一文件夹才能进入；`recentRepos` 无 `max-h` 或搜索；无任何产品定位说明、微动画、或供应商就绪状态提示；无「从其他软件导入」的步骤位。
- **`web/src/App.tsx` `gitInitDialog` (L2218–2263) & 启动 Gate (L2270–2274)**：
  - `isTauri && !desktopReady` 显示全屏 spinner + `common.connecting`。
  - `gitInitDialog` 在打开非 Git 目录时弹出：`GitBranch` 标题、说明、等宽路径框、`Cancel` / `Confirm`。

### 域 2：应用外壳与左侧导航（App Shell & Left Navigation）
- **`web/src/App.tsx` (L1954–2031, L2287–2380)**：
  - Desktop (`isTauri`)：`h-[38px]` 顶栏（`pl-[78px]` 避开红黄绿灯），仅剩左侧边栏切换图标 + 静态 `"TOMO"` 文字（无活跃项目/状态反馈）。
  - Browser (`!isTauri && !sidebarOpen`)：另起一条 `h-10` 工具栏（`Expand`、`+ New`、`CommandPalette`、`GitDiff`）。
  - 三栏 `ResizablePanelGroup`：`sidebar` (`260px`, 210–380)、`main` (min 360)、`inspector` (`380px`, 300–580)；窄屏降级左右 `Sheet`。任务视图（`threads|board|dag|timeline`）在 `<main>` 顶部注入 `TabsList` 条。
- **`web/src/components/IconRail.tsx` (182L)**：
  - `w-12` 极简图标栏。顶部：`Chat`、`Inbox`（未读角标 `99+`）、`Tasks`。`Schedule` 和 `Plugins` 默认藏在 `DotsThree` 菜单checkbox 里（连同 `autoHide`）。底部：主题切换 + 设置齿轮。
- **`web/src/components/Sidebar.tsx` (2012L)**：
  - **队列模式 (`activeView !== "chat"`)**：`h-11` 顶栏 + 3 组可折叠列表（`Attention`、`Active`、`Completed`）。**缺少**搜索框和 `+ 新建任务` 按钮。
  - **消息模式**：
    - 分区 1（`Members`）：搜索切换、`+` 菜单（新成员/新群/新分类）、`!hasToken` 警示、`pinned-zone`（26px 头像卡片）、可拖拽分类、未分类群与 Bot + `SuperAgent`。
    - **冗余/摩擦**：选中含工单的 Bot 时侧边栏直接展开最多 4 行子会话（`ml-6`），与 `ChatView` 顶部的 `bot-session-tabs` **双重重复**；hover 时隐藏相对时间才露出图钉按钮。
    - 分区 2（`projects-pane`）：底部停靠（`max-h-[40%] min-h-[140px]`），折叠头 + `+`（仅 Tauri）。Web 模式下非当前项目按钮被 `disabled`。

### 域 3：聊天主视图与输入框（Chat & Composer）
- **`web/src/components/ChatView.tsx` (1903L)**：
  - 头部（`px-5 py-4`）：SuperAgent 标题/副标题、群聊拼图头像+人数+描述+编辑铅笔、或 Bot 头像+昵称+岗位徽标+单行截断 `persona_prompt`；右侧有 `MagnifyingGlass`（打开的是全局 `CommandPalette` 而非聊天记录搜索——**图标语义与行为错位！**）+ `DotsThree`（切换右侧栏）。
  - `bot-session-tabs`：横向胶囊（`主聊天` + `#workItemId`）。点击某个工单直接在 `ChatView` 内嵌完整 `<ThreadView />`，导致**双层 Header + 双重滚动条 + 两个输入框叠在一起**！
  - 空状态：`ConversationEmptyState` 干巴巴居中文字，**起始建议（starter suggestions）居然藏在 `+` 弹层里**，用户第一眼完全看不到可点击的快捷开场白。
  - 底部 Omni-Composer：附件缩略图条、`PromptInputRichEditor`（支持行内 `@Bot`、`图片 #1`、`视频 #1` 胶囊）、缺失供应商警告、`Paperclip` / `+` / `RouterMode` + `autoDispatch`（私聊隐藏）/ 发送键。
- **`web/src/components/Composer.tsx` (972L，独立 `threads` 新建任务页)**：
  - 大量空白 `flex-1` 把输入框顶在最底；单任务模式 vs `fullstack_dag` 双块模式。
  - **过度折叠摩擦**：工作流预设、开场白建议、沙箱级别、`verify_program/args`、`dependsOn` 依赖选择器**全被塞进 `+` 弹层**；选 Bot 的 Popover 换行堆砌。

### 域 4：Bot 右侧栏、头像工坊与 Diff 检查器（Right Sidebar & Avatar Studio）
- **`web/src/components/RightSidebar.tsx` (1469L)**：
  - `h-11` 顶栏 4 Tab（`主页`、`工位`、`技能`、`变更`）+ `X` 关闭。
  - `主页`：Bot 资料卡片（40px 头像 hover 才露铅笔、驱动/沙箱/默认项目徽标、`persona_prompt`、「编辑 Bot」跳转设置弹窗 `team` 页、「打开目录」）、`BotMemoryCard`（`rows={4}` 文本框 + 字节数 + 保存）、`activeTasks`。
  - `工位`：`BotWorkspacePanel`（路径卡、搜索、核心档案、笔记与日志、产物）。点击文件直接替换整个列表为 `rows={14}` 等宽编辑器，无分栏预览。
  - `技能`：展示所有 CLI 状态徽标、本地技能开关卡片、只读工作流卡片、跳转设置的「管理技能」按钮。
- **`web/src/components/AvatarStudioPanel.tsx` (447L)**：
  - 已在 Wave 1 移除 `24/36px` 像素图与 `原版` 按钮，改为横向紧凑预览台。
  - **仍存在的问题**：色板 5/10 列 + 4 组配饰（头饰/眼镜/身体/侧边）各占一整个 3 列大卡片网格，在 380px 右侧栏里**需要超长垂直滚动才能看完所有选项**（甚至底部「取消/保存」被挤出首屏！）。复用在右侧栏、设置弹窗、新建弹窗 3 处，但没有 Tab/分段切换减少纵向堆叠。
- **`web/src/components/InspectorDrawer.tsx` (433L) & `DiffViewer.tsx` (305L)**：
  - `Diff` / `Manifest` / `Details` 3 Tab。默认右侧栏仅 `380px` 宽，**源码 Diff 表格与 JSON `CodeBlock` 在 380px 内严重横向截断**，几乎不可读。

### 域 5：设置弹窗全 6 个子页（`SettingsDialog.tsx`, 2645L）
- **外框**：`h-[min(640px,calc(100vh-2rem))] max-w-[820px]`，`216px` 左侧导航 + 底部固定保存栏（`isDirty` / `settingsPath` / `Reset` / `Save`）。
  - **严重一致性摩擦**：**混合持久化语义**！`语言` 与 `主题` 即时生效，`superagent_*` 即时落盘，其他所有字段却要等点底部「保存」才生效，用户很容易误以为改完就生效或点「重置」回退不全。
- **子页 1 `general` (L762–944)**：语言下拉、主题 3 态胶囊（纯文字，无缩略预览）、默认编辑器（含自定义路径）、自动打开 Diff 开关、以及 `Chat Organization`（`autoDispatch` + `RouterMode`，**与 ChatView 底部工具栏重复**）。
- **子页 2 `models` (L946–1549，最大滚动源！)**：顶部 2 列默认路由 + 嵌套 `Tabs`（`直连 API` 4 选 1 聚焦卡片 vs `CLI 工具` 2 列 6 张卡片）。`CLI 工具` 6 张卡片**每张都重复渲染完全相同的 3 个能力徽标**（`stream-json`/`resume`/`read-only review`），白白浪费垂直高度；`直连 API` 卡片内字段偏分散、安全提示文字挤占底栏。
- **子页 3 `network` (L1551–1645)**：自动系统代理开关 + 2×2 代理输入 + 离线验证提示，非常紧凑。
- **子页 4 `sandbox` (L1647–1803)**：默认沙箱级别、最大并发数、默认验证命令/参数、只读内核安全锁卡片。
- **子页 5 `workflows` (L1805–2132)**：「新建工作流」+ 卡片手风琴列表（`Name`、`Desc`、`Mode`、`Driver` **[遗漏 bug：L1992–2010 未加入 4 家直连 API 选项!]**、`Auto Review`、`Prompt Prefix`、条件 2 阶段字段、`Verify Program/Args`、`Done`）。在 `640px` 高弹窗里展开 1 张卡几乎占满整个视口。
- **子页 6 `team` (L2134–2548)**：点头像直接整页替换为 `AvatarStudioPanel`；团队列表卡片内嵌手风琴编辑器（昵称/角色/引擎/沙箱/模型覆盖/思考深度/默认项目/工作偏好）。**[遗漏 bug：L2171 警告条只检查了 `installedClis`，未把 `readyApiProviders` 算作可用供应商！]**

### 域 6：弹窗与分支流程（Popups & Modal Flows）
- **`web/src/components/BotCreateDialogs.tsx` (675L)**：
  - `CreateBotDialog` (`max-w-[480px]` -> 编辑头像时突然变宽到 `max-w-[680px]` 造成跳变)：头像、昵称、角色、偏好、引擎、项目、可选模型/思考深度、缺供应商告警、底部 `模板` + `创建`。**缺口**：新建时不能选 `sandbox_tier`（只能去设置里改）。
  - `BotTemplatesDialog` (`h-[min(560px,calc(100vh-2rem))] max-w-[740px]`)：左 `340px` 搜索+列表，右预览区+`使用模板`。结构尚可但顶部缺少分类筛选，列表项高度偏大。
- **`web/src/components/ChatOrgDialogs.tsx` (395L)**：
  - `GroupDialog` (`max-w-md`)：名称、描述、成员勾选列表（`max-h-40`）、分类下拉（空时隐藏）、置顶开关。
  - `CategoryDialog` (`max-w-sm`)：单个名称输入框。
- **`web/src/components/CommandPalette.tsx` (194L)**：
  - 分组：`Actions`、`Attempt #id`、`Views`（**严重缺漏：没有 `Chat`、`Schedule`、`Plugins` 入口！**）、`Threads`。无键盘图例底栏（如 `↑↓`/`↵`/`Esc`）。
- **`web/src/components/RejectDialog.tsx` (93L)**：
  - 简短确认弹窗：退回理由文本框 + 取消/确认。

### 域 7：二级业务视图（Secondary Views）
- **`web/src/components/InboxView.tsx` (654L)**：`max-w-3xl` 列表（筛选：Bot、仅未读、状态、可展开搜索）。点击卡片才展开 `ConfirmationActions`（批准/退回/验证合入/终止/打开对话）——对高频待审批事项多一次点击阻力，且缺乏置顶摘要或清晰已读/未读视觉分层。
- **`web/src/components/ScheduleView.tsx` (885L)**：列表页（每张卡带开关、徽标、`立即运行`、`编辑`、`打开工单`、`草稿至聊天`、`删除` **5 个按钮挤在一起**）vs 独立配置页（3 张 Card：任务定义、频率、执行目标）。配置页无「自然语言预览摘要」和「下一步将何时执行」。
- **`web/src/components/ThreadView.tsx` (1194L)**：头部操作过于拥挤（`#id`、标题、状态徽标、`Context`、`Editor`、`Cross Review` **[静默截断 bug：L420 `.slice(0, 4)` 隐藏第 5+ 个 Bot!]**、`Verify & Merge`、`Abort`、`Diff` 共 9 组元素）。
- **`web/src/components/BoardView.tsx` (129L)**：横向 232px 列，**空列直接被隐藏**导致看板列跳动、用户无法感知完整工作流阶段。
- **`web/src/components/DagView.tsx` (194L)**：名为 DAG 但实际上只是纵向卡片列表，无依赖层级视觉连线。
- **`web/src/components/TimelineView.tsx` (117L)**：纵向 Attempt 泳道卡片 + 状态跃迁芯片，信息密度尚可但缺少筛选/折叠。
- **`web/src/plugins/ui-review-workbench/`**：左 `296px` 边栏（导入 PNG/JPEG、状态筛选、5 个内置演示 + 导入条目），右主区（并排 / 拖动分界线 `Slider`、上/下、驳回、通过、指派 UI Bot）。总体结构清晰，但需检查首屏高度适配与对比操作栏紧凑度。

---

## 三、跨品类 Mobbin 参考图库（45 张真实 Web 屏幕，9 大职责）

### A. 启动引导 / 欢迎页（Onboarding & Welcome）
1. **Lindy** — [mobbin_url](https://mobbin.com/screens/4dd557de-ef15-4f8b-bc1d-8c972c9dd40c?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 左表单（品牌、名称、邀请）+ 右暖色虚化应用骨架预览（"Your Agents"）。**可迁移原则**：最小起步配置搭配克制的实时结构预览，锚定「配置完会变成什么」。
2. **Slite** — [mobbin_url](https://mobbin.com/screens/22beb365-0245-4ea3-aeb8-b073da62df0a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 真实工作台外壳内嵌居中 `GET STARTED` 清单，仅高亮当前唯一待办 CTA。**可迁移原则**：避免弹窗锁死与选择瘫痪，把新手引导融入真实壳体。
3. **Google Workspace** — [mobbin_url](https://mobbin.com/screens/05a829a2-525b-4a6e-911a-f4d5e2e5b9ce?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 分阶段可折叠进度条 + 每行显式 `Mark as done` 跳过。**可迁移原则**：给不想配某一步的人干净的跳过出口。
4. **Aboard** — [mobbin_url](https://mobbin.com/screens/98f97dfe-2d19-46dd-9841-5243ad17b99b?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 柔和画布上单张居中英雄卡：左产品预览 + 右标题/2 行简介/唯一主按钮。**可迁移原则**：首次启动压到「1 个结果预览 + 1 个主 CTA」，零前置配置阻力。
5. **Slack** — [mobbin_url](https://mobbin.com/screens/467d4549-c618-4292-b6a2-35896fd30f40?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 双栏壳体内「3 张快捷启动卡」+ 底部进度清单 + 侧边进度环。**可迁移原则**：让用户一边立刻干活，一边不丢引导状态。

### B. 侧边栏 / 置顶与可折叠分组（Navigation Sidebar）
6. **Slack** — [mobbin_url](https://mobbin.com/screens/3f891911-7d2e-4b0a-9eec-66e38a51b60d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 极简图标轨与对话分组树解耦，创建/排序/管理收进分组头菜单。**可迁移原则**：全局模式切换与会话分组正交，树形视图保持高扫读性。
7. **Campsite** — [mobbin_url](https://mobbin.com/screens/88eacfdf-9984-48c5-a2b8-755ac073e5b4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 可折叠 `Favorites` 直接置于 `Channels` 之上（带轻量空提示）。**可迁移原则**：置顶区优先级最高，无需独立视图。
8. **Discord** — [mobbin_url](https://mobbin.com/screens/656d7928-7eeb-414d-965d-eeffcd9d2a44?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 底部固定本人状态/工具栏，分组头带内联 `+`。**可迁移原则**：全局状态与设置沉底固定，高频创建就近挂载分组头。
9. **hilos** — [mobbin_url](https://mobbin.com/screens/fc3dde69-e82f-4aab-a97f-38162458421c?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
   - 同一 DM 列表用状态点区分人类、用类型徽标区分 Bot。**可迁移原则**：列表紧凑时无需强拆冗余分类。
10. **Zoom** — [mobbin_url](https://mobbin.com/screens/5e390f35-4a5f-4ef0-9cf7-6ea66737a4c6?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - `Starred` 与自定义折叠文件夹并存于同一棵树。**可迁移原则**：数量增长时用文件夹防止频道/私聊爆炸。

### C. 右侧资料 / 工作区抽屉（Right Profile & Workspace Drawer）
11. **Upwork** — [mobbin_url](https://mobbin.com/screens/9aa6145c-770a-4149-8e35-9f1ccb0ccc72?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 居中头像+标题，下方 4 个默认折叠的手风琴（搜消息/成员/文件/笔记）。**可迁移原则**：次要工具默认折叠，消除常驻视觉噪音。
12. **Intercom** — [mobbin_url](https://mobbin.com/screens/d4d6efaf-d387-4211-9bdf-1c207d1f2714?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 顶部 `Details | Copilot` 双 Tab + 关键路由字段置顶 + 低频属性折叠。**可迁移原则**：AI/工具与对象属性分 Tab，高频字段不过折叠。
13. **Telegram** — [mobbin_url](https://mobbin.com/screens/25de721b-e028-41d8-ad67-2673c33e5f5a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 图标前缀属性行 + 底部 `Stories | Groups` 媒体网格 Tab。**可迁移原则**：单抽屉内靠 Tab 切内容，不嵌套多层子页面。
14. **Substack** — [mobbin_url](https://mobbin.com/screens/6f927b6f-94f0-4c33-a93f-7f0c5d50ea5f?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 无常驻右栏，靠标题行 `•••` 按需展开详情菜单。**可迁移原则**：释放主阅读宽度，详情按需唤出。
15. **Fresha** — [mobbin_url](https://mobbin.com/screens/405a54e8-d64c-4baa-b8b2-0c0de61995c8?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 精简操作按钮 + 3 行快捷行内属性提示，完整档案后置。**可迁移原则**：侧栏只放高频操作，重型表单不挤在窄栏。

### D. 设置弹窗与左导航分组表单（Settings Modal）
16. **Todoist** — [mobbin_url](https://mobbin.com/screens/eedffc82-e1ac-4f93-b1c5-3f680e6c66c4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 左栏带搜索且区分「个人」与「工作区」分组，开关下方内联 `Example:` 实时预览。**可迁移原则**：用迷你示例替代大段解释文字。
17. **Slack** — [mobbin_url](https://mobbin.com/screens/307144d9-fd43-4315-a3fd-fbd7bec223cd?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 选项组正下方紧跟模拟消息行实时预览密度/显示效果。**可迁移原则**：视觉类设置配即时示例，无需关弹窗验证。
18. **Notion Mail** — [mobbin_url](https://mobbin.com/screens/ceac6379-ed72-49de-8508-d94084f8c13d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 统一「左标题+1行说明 / 右紧凑控件」双列行；跳出弹窗项标 `↗`。**可迁移原则**：行高规整极大提升扫读速度；外跳语义透明。
19. **YouTube Music** — [mobbin_url](https://mobbin.com/screens/9cd9ab1a-8783-4142-8b29-9e062c94966d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 每行纯「标题 + 后果说明 + 即时开关」，**无底部 Save/Cancel 阻力**。**可迁移原则**：统一持久化心智模型（全即时或全显式保存，绝不混用）。
20. **Manus** — [mobbin_url](https://mobbin.com/screens/bde074f5-fa6d-43ce-9cfc-826757f69296?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 外观主题用 3 张**迷你 UI 缩略图卡**替代文字下拉框，合规动作沉底。**可迁移原则**：视觉配置视觉化，低频项沉底。

### E. 通知 / 待审批收件箱（Notification & Triage Inbox）
21. **Asana** — [mobbin_url](https://mobbin.com/screens/ce717ee0-8445-49d2-9dda-227a396cef9a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 顶部置顶「需你处理」摘要卡 + 时间分组信息流 + 蓝点未读。**可迁移原则**：优先聚合阻塞项，避免逐条扫读。
22. **Aboard** — [mobbin_url](https://mobbin.com/screens/cb9fecf9-7bac-4677-9510-0125393cce8a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 待处理项直接给行内 `✓`/`⊘` 二元按钮，处理完替换为状态胶囊。**可迁移原则**：高频审批零展开、一步直达，消除多余点击。
23. **Loom** — [mobbin_url](https://mobbin.com/screens/39fc1fe2-239e-4263-af7e-39cfe8082da?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 通知行右侧附媒体缩略图与直达动作。**可迁移原则**：通知不只是文字告警，而是直达上下文的入口。
24. **Deel** — [mobbin_url](https://mobbin.com/screens/9c9ca12e-bf5c-4c93-8630-508e19ded346?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 收件箱左侧子导航并置「动态流 / 分类 / 摘要设置」。**可迁移原则**：通知分拣与偏好调节就近收拢。
25. **Homerun** — [mobbin_url](https://mobbin.com/screens/7fb6a517-417e-414a-a112-a480a06c1355?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 已读/未读仅靠右缘小圆点表达，卡片清爽不堆按钮。**可迁移原则**：用最少视觉编码保持高吞吐扫读。

### F. 定时任务 / 重复频率配置（Recurring Schedule Builder）
26. **Quicken** — [mobbin_url](https://mobbin.com/screens/05e2093d-4926-40fe-a050-79b83477daf4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 主按钮上方实时展示**自然语言规则摘要**（如「Repeats every May on the 6th.」）。**可迁移原则**：提交前让人一眼核对复合规则。
27. **Sweatpals** — [mobbin_url](https://mobbin.com/screens/f6fc1f93-23dc-41ed-984a-4da3f79aa35d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 单次 vs 周期顶层大卡切换 + 星期胶囊条。**可迁移原则**：用条件显隐隔离不相关字段。
28. **WRITER** — [mobbin_url](https://mobbin.com/screens/3f9d4c91-82ca-41f2-980b-ddfc15a49edc?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 2 步向导（配置频率 -> 选择剧本），一屏完结零滚动。**可迁移原则**：长表单按决策阶段切片，确保单屏可见。
29. **Wise** — [mobbin_url](https://mobbin.com/screens/a0ddb2db-7349-44d3-bbf1-8401148cc7c1?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - `设置定时` 按钮下方紧邻 `改为立即执行`。**可迁移原则**：随时提供低阻力即刻执行出口。
30. **PayPal** — [mobbin_url](https://mobbin.com/screens/b0ffe541-4aed-47b1-a9ec-118614afa46e?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 双列紧凑表单，结束条件仅保留「永不 / 执行 N 次后」。**可迁移原则**：用常见语义约束减少心算成本。

### G. 模板画廊弹窗（Template Gallery Modal）
31. **Mural** — [mobbin_url](https://mobbin.com/screens/fa23e0bb-873f-4a9a-a179-f79882ef0a80?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 左分类轨 + 右 3 列网格 + 顶部「下次是否自动显示」复选框。
32. **Confluence** — [mobbin_url](https://mobbin.com/screens/007ab403-9838-4489-aca5-cd31bf2529dc?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 去掉冗余简介与作者，单屏高密度展示 12+ 模板缩略卡。**可迁移原则**：浏览态只留视觉与标题，详情后置。
33. **ClickUp** — [mobbin_url](https://mobbin.com/screens/278cea21-bdda-435d-ba1e-fbf080f07019?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 来源标签带计数 + 分类分组网格。
34. **Zoom** — [mobbin_url](https://mobbin.com/screens/fb024a28-87b1-41e8-a2bf-7cfa4e9666e8?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 顶部主 CTA `+ New` 与浏览模板并列。**可迁移原则**：始终保留零阻力空白新建逃生口。
35. **Miro** — [mobbin_url](https://mobbin.com/screens/124f624b-efd2-4c98-9504-b628b55b6298?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 平时只显缩略图，hover 才切换为描述 + `Use` / `Preview`。**可迁移原则**：用渐进披露提升网格扫读效率。

### H. 头像自定义与色板（Avatar Customization）
36. **Reddit** — [mobbin_url](https://mobbin.com/screens/7d47e9f2-e587-49c7-832b-d8fb0771a76a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 左侧固定预览 + `Save`，右侧按部位 **Tab 切换**（而非把所有部位纵向全展开！）。**可迁移原则**：分部位 Tab 是消灭窄栏超长滚动的最直接手段。
37. **Expensify** — [mobbin_url](https://mobbin.com/screens/b4d13952-9cbe-492e-af70-a572bf88e128?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 预设彩图 5 列网格 + 上传按钮，一键选好。**可迁移原则**：高频用户需要「一点击即完成」的快捷预设。
38. **Family** — [mobbin_url](https://mobbin.com/screens/a470d4b8-1e6c-4b9f-ba50-59a97ad64e00?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - **头像预览与 6×3 色板左右并排** + 下方昵称 + 保存。**可迁移原则**：零 Tab、一屏直达核心身份编辑。
39. **Link** — [mobbin_url](https://mobbin.com/screens/dbfe7c60-aa47-4c45-b96b-7ca3bf8270c7?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 大号圆点色块 + 同心激活环 + 底部确认，无多余像素数值。
40. **WhatsApp** — [mobbin_url](https://mobbin.com/screens/a20e744f-0462-4bb4-9ab1-d5516c60dce7?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 2-Tab 分段 + 12 色克制柔和色板（确保前景图形高对比）。

### I. 命令面板 / 全局快搜（Command Palette）
41. **Juicebox** — [mobbin_url](https://mobbin.com/screens/2af813bf-0129-45d1-81ed-069edee76e16?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 底部 4 项快捷键图例（含 `Tab to jump sections`）。**可迁移原则**：把键盘可发现性写进底栏。
42. **Gumloop** — [mobbin_url](https://mobbin.com/screens/e9e0911a-09a4-4c72-bb98-6ac9357fa590?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 顶部放高频创建动词（`+ New Chat`、`Create Agent...`），下方接实体列表（`Agents`、`Teams`）。**可迁移原则**：导航与创建合一，一处 `⌘K` 全域可达。
43. **incident.io** — [mobbin_url](https://mobbin.com/screens/907900ee-1dca-4726-ae50-9e043eecfbe4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 高亮新功能/切换动作并标 `New`，避免污染常驻导航栏。
44. **Vapi** — [mobbin_url](https://mobbin.com/screens/593d7acd-2e16-4365-bcd6-02ce52f48f3b?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - 结果右侧附灰字父路径面包屑（如 `Observe / Issues`），底栏回显当前项快捷键。
45. **Devin** — [mobbin_url](https://mobbin.com/screens/e37a4e69-9a61-4f36-8019-14dc60adcea9?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
    - **索引深层设置项并展示 `Settings > Review > ...` 路径**。**可迁移原则**：让用户直接从 `⌘K` 跳进任意子设置，消灭翻菜单阻力。

### 补充：多供应商 API 设置（上一轮检索）
- **Braintrust** — [mobbin_url](https://mobbin.com/screens/df7dc902-f414-4799-80e0-6c0b833d0fe0?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- **Adaline** — [mobbin_url](https://mobbin.com/screens/3bf39a0e-210e-474b-877b-8c03d93d3a98?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- **Cofounder** — [mobbin_url](https://mobbin.com/screens/37801342-be92-4580-a24e-81e6c9f35b3a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- **Twenty** — [mobbin_url](https://mobbin.com/screens/1d6ceb31-c5ac-47da-9822-f81bbac13093?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- **Relevance AI** — [mobbin_url](https://mobbin.com/screens/c2a24da7-c90a-447c-a418-52feaad57343?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
