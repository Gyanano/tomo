# TOMO 全应用第一性原理 UX 重构方案 — 方案 A（Gemini）

> **方法论声明**：本方案仅基于 `reviews/ux-audit/00-dossier.md` 独立推导，遵循「**本质作用 -> 信息真伪筛查 -> 空间与操作阻力 -> 跨品类 Mobbin 启发 -> 官方 shadcn/ui 改造原型**」五步法，绝不堆砌表面装饰。

---

## 域 1：启动页 / 欢迎引导（Startup / Welcome）

### 1. 第一性原理定位
第一次打开 TOMO 的人类用户**并不是在打开一个代码文件夹**，而是在**入职一支随时待命的 AI 研发团队**。此时他需要回答 3 个问题：
1. TOMO 和单窗口聊天 AI / 单仓库 IDE 有什么区别？
2. 我今天第一步应该干嘛才能立刻拿到价值？
3. 我之前在 Orca / T3 Code / Claude Code / Codex / Alma 里攒下的习惯和配置，以后能不能搬过来？

### 2. 信息真伪筛查（保留 vs 狠砍）
- **狠砍**：
  - 彻底删除 `WelcomeView` 中「必须先选择项目文件夹才能进入」的硬门禁和占据首屏视觉中心的 `recentRepos` 大卡片。
  - 删除无意义的纯文字空状态（`noRecentRepos`）和与首次启动毫无关系的本地绝对路径（`/Users/...`）。
- **保留/新增**：
  - 保留 TOMO 品牌标识与 `gitInitDialog`（仅在用户后续主动挂载非 Git 目录时弹出）。
  - 新增**轻盈的 Agent Team 3 步动态演示**（CSS + `motion/react` 微动画：消息进入 `TOMO 总控` -> 拆分成并行小卡片流向 3 个彩色 Bot -> 汇合成绿色「已验证合并」圆点，全程 6s 循环、支持 `prefers-reduced-motion`）。
  - 新增**当前本机供应商就绪指示胶囊**（静默探测本地 CLI / 环境变量，让用户提前知道有没有引擎可用，无需进去碰壁）。
  - 在进入工作台前的最后一步，预留 **「从其他工具导入（规划中）」** 交互步，明确告知即将支持导入的源与「跳过直接开始」主出口（**本期仅定 UX 框架，不实现任何文件读取或导入逻辑**）。

### 3. 空间与操作阻力诊断
当前用户首次打开必须经历「找文件夹 -> 系统弹窗 -> 判断是不是 Git 仓库 -> 才看到空白界面」的 4 步高阻力冷启动，且心智完全被错误锚定在「单项目」。改造后 **2 步（< 5 秒）即可进入全局 Agent Team 工作台**，零前置文件系统打扰。

### 4. 跨品类 Mobbin 启发
- **Aboard**（[mobbin_url](https://mobbin.com/screens/98f97dfe-2d19-46dd-9841-5243ad17b99b?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：把首屏压缩成「1 个结果预览 + 1 个主 CTA」，拒绝填一堆前置表单。
- **Lindy**（[mobbin_url](https://mobbin.com/screens/4dd557de-ef15-4f8b-bc1d-8c972c9dd40c?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：左文案操作区 + 右温暖/清晰的「Your Agents」动态预览卡，让用户一眼锚定「进去之后长什么样」。
- **Google Workspace**（[mobbin_url](https://mobbin.com/screens/05a829a2-525b-4a6e-911a-f4d5e2e5b9ce?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：每一步都有干净利落的「跳过 / 稍后配置」出口，不锁死用户。

### 5. 具体改造原型（3 步极简引导，可随时跳过）
- **Step 1 / 2（认识你的团队）**：
  ```text
  ┌─────────────────────────────────────────────────────────────────────┐
  │ [TOMO 拖拽顶栏]                                     ● ● ○   跳过 ↗ │
  │                                                                     │
  │  [T] 你的全球化 AI 研发团队         ┌─────────────────────────────┐ │
  │  像发微信一样把需求交给 Bot，       │   「帮我加登录页并补单测」   │ │
  │  跨多个项目并行推进、严审后合入。   │            ↓ 分发           │ │
  │                                     │  [阿克] [柯德] [小艺] 并行   │ │
  │  [✓ 检测到 Claude · Codex 已就绪]   │            ↓ 验核           │ │
  │                                     │   ✓ 全部验证通过并可合并     │ │
  │  [ 下一步：快速起步 → ]             └─────────────────────────────┘ │
  └─────────────────────────────────────────────────────────────────────┘
  ```
- **Step 2 / 3（进入前最后一步：导入或全新出发 — 本期导入仅做占位）**：
  ```text
  ┌─────────────────────────────────────────────────────────────────────┐
  │  ← 返回                                             ● ● ●   跳过 ↗ │
  │                                                                     │
  │  要把之前的习惯带过来吗？                                            │
  │  未来支持一键导入你的 Bot 人设、记忆与常用工作流（本期暂未开放）：    │
  │                                                                     │
  │  [ Orca · 即将支持 ]  [ T3 Code · 即将支持 ]  [ Alma · 即将支持 ]   │
  │  [ Claude Code · 即将支持 ]      [ Codex · 即将支持 ]               │
  │                                                                     │
  │  ┌───────────────────────────────────────────────────────────────┐  │
  │  │  暂时无需导入，直接进入你的 TOMO 工作台。                      │  │
  │  │  [  进入 TOMO 工作台 →  ]   (若未检测到供应商，次按钮：去配置)  │  │
  │  └───────────────────────────────────────────────────────────────┘  │
  └─────────────────────────────────────────────────────────────────────┘
  ```
- **官方 shadcn/ui 组件组合**：`Card` + `Badge` + `Button` + `Progress`（轻量 2 步条）+ `motion/react`（纯 CSS/SVG 微动画，零外链）。
- **量化收益**：冷启动前置点击从「选目录 4 步」降至「点 1 次进入（或跳过）」；首屏心智 100% 对齐 Agent Team。

---

## 域 2：应用外壳与左侧导航（`macos-titlebar`、`IconRail`、`Sidebar`）

### 1. 第一性原理定位
左导航是全局**注意力路由器**：最左侧 `IconRail` 切换「工作模式」（聊人/看收件箱/盯工单），第二栏 `Sidebar` 回答「我现在要跟谁说话，或者哪条任务正在等我？」。顶栏只负责 macOS 窗口拖拽与最轻量的全局锚点。

### 2. 信息真伪筛查（保留 vs 狠砍）
- **狠砍**：
  - 砍掉 `Sidebar.tsx` 消息模式下选中 Bot 后展开的 **4 行内联子会话（`ml-6`）**——它与 `ChatView` 顶部的 `bot-session-tabs` 完全重复，白白把其他 Bot 顶出首屏。
  - 砍掉 Web 与 Desktop 两套分裂的顶栏控制逻辑；砍掉 `projects-pane` 在全局工作台下强占底部 `40%` 最大高度（改为默认折叠成紧凑单行计数栏，或放进 `IconRail`/二级弹层，因为用户主要和 Bot 对话，不天天切仓库）。
- **保留/新增**：
  - `IconRail` 把 **`Schedule`（定时任务）** 从 `DotsThree` 隐藏菜单里提升为常驻一级图标（日程是日常高频回访，藏在二级菜单会导致用户以为功能没做），`Plugins` 与 `autoHide` 仍可保留在 `•••`。
  - `Sidebar` **队列模式**补齐缺失的 `搜索框` + `+ 新建任务` 快捷按钮（当前完全缺失）。
  - `Sidebar` 消息行 hover 时不要「隐藏时间戳换图钉」，改为时间戳与图钉采用独立紧凑占位（或仅未置顶项 hover 在右侧淡入图标且不吞掉关键状态），避免信息闪烁。

### 3. 空间与操作阻力诊断
- 当前展开 1 个有 4 个工单的 Bot，侧边栏瞬间多出 ~140px 纵向高度，4 个成员就会触发滚动。砍掉重复子会话后**同屏可见 Bot/群组数量提升约 50%**。
- 队列模式没法搜工单、没法一键建工单，用户不得不切回总控或按快捷键。

### 4. 跨品类 Mobbin 启发
- **Slack**（[mobbin_url](https://mobbin.com/screens/3f891911-7d2e-4b0a-9eec-66e38a51b60d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：把创建/排序/管理收进分组头菜单，树形列表极度干净。
- **Campsite**（[mobbin_url](https://mobbin.com/screens/88eacfdf-9984-48c5-a2b8-755ac073e5b4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：可折叠 `置顶/收藏` 直接置于普通列表之上，优先级一目了然。
- **Discord**（[mobbin_url](https://mobbin.com/screens/656d7928-7eeb-414d-965d-eeffcd9d2a44?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：把设置/状态沉底固定，高频 `+` 就近放在分组头。

### 5. 具体改造原型
```text
┌───┬────────────────────────┐
│💬│ 成员              🔍 + │
│📥│ ────────────────────── │
│☑ │ [T] TOMO 总控       📌 │  <- 置顶区（紧凑单行）
│⏰│ ▸ 项目群组 1         + │
│⋯ │ ▾ 团队成员 3         + │
│   │   [阿克] 架构       2  │  <- 不再重复展开 4 行子会话！
│   │   [柯德] 审查         │     红点/数字角标右对齐
│   │   [小艺] 界面         │
│   │ ────────────────────── │
│☀ │ ▸ 项目仓库 (2)       + │  <- 默认折叠单行，按需展开，释放 40% 垂直空间
│⚙ │                        │
└───┴────────────────────────┘
```
- **官方 shadcn/ui 组件组合**：`Sidebar` + `Collapsible` + `ContextMenu` + `Badge` + `Button` + `DropdownMenu`。
- **量化收益**：消息侧栏减少 ~140–280px 重复纵向高度；`Schedule` 从 2 次点击降为 1 次直达。

---

## 域 3：聊天主视图与输入框（`ChatView`、`Composer`）

### 1. 第一性原理定位
聊天区是用户与 Bot 团队沟通的核心画布：
- **顶部标题行**：告诉用户「我现在在跟谁说话」+「就近查找或查看他的资料」。
- **消息流**：让人零噪音阅读对话和派单进度，而不是被嵌套的双层后台面板压迫。
- **底部输入框**：降低「发第一句话」的阻力。

### 2. 信息真伪筛查（保留 vs 狠砍）
- **狠砍 / 纠错**：
  - **彻底修复双层嵌套壳体**：当用户在 `bot-session-tabs` 点击某个 `#workItemId` 时，**禁止把完整 `<ThreadView />`（带独立 Header + 滚动条 + 第二个输入框！）塞进 `ChatView` 里**。改为：要么切换成「轻量工单只读/进度视图」（复用顶部返回/切换栏，**底部仅保留唯一 1 个输入框**并清晰标注当前发给 `主聊天` 还是 `#42`），要么提供明显的「在任务页全屏打开 ↗」按钮。
  - **纠正搜索语义错位**：`ChatView` 标题行右边的放大镜当前打开的是全局 `CommandPalette`（`⌘K`），和「在当前聊天里搜索」的用户直觉严重冲突。改方案：图标换成明确语义（`Command` 或放进 `•••`/底栏），或者点击 `MagnifyingGlass` 先支持当前会话文本过滤，并把全局 `⌘K` 标清晰。
- **保留/新增**：
  - 把藏在 `+` 弹层里的 **3 个可点击开场白建议（`Suggestion` chips）直接暴露在 `ConversationEmptyState` 画布上**，新用户打开空对话不用点 `+` 就知道怎么一句话派单。
  - 在 `ChatView` 私聊顶部标题行右边保留 `•••` 打开右侧员工档案，延续用户指定的肌肉记忆。

### 3. 空间与操作阻力诊断
- 当前 `ChatView` 内嵌 `<ThreadView />` 出现 **Header 1 (60px) + Session Tab Bar (40px) + Thread Header (56px) + 底部两个 Composer**，在 800px 高的笔记本窗口里真正用于看消息的区域被挤压到不到 50%！
- 独立 `Composer.tsx` 页（新建任务）里工作流预设、沙箱、验证命令、依赖选择**全藏在 `+` 里**，老手每次建 DAG 都要多点 2–3 次。改为把「模式/工作流切换胶囊」直接放在输入框上方一行，低频的 `verify_program/args` 才折进 `+`。

### 4. 跨品类 Mobbin 启发
- **Substack**（[mobbin_url](https://mobbin.com/screens/6f927b6f-94f0-4c33-a93f-7f0c5d50ea5f?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：把详情收进标题行右侧 `•••`，最大化主对话阅读空间。
- **Intercom**（[mobbin_url](https://mobbin.com/screens/d4d6efaf-d387-4211-9bdf-1c207d1f2714?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：顶部清晰分层（不重叠双套头部和输入）。

### 5. 具体改造原型
```text
┌─────────────────────────────────────────────────────────────────────┐
│ [小艺] 界面工程师                                   🔍(搜会话) ⌘K ••• │
│ [ 主聊天 ] [ #18 登录页 ● ] [ #21 导航栏 ✓ ]             ↗ 任务页打开  │
├─────────────────────────────────────────────────────────────────────┤
│                                                                     │
│   (空对话时直接在画布展示，不再藏进 + 号弹层！)                       │
│                [小艺]  今天想让小艺帮你推进什么？                     │
│     [ 优化设置页留白 ]   [ 审查登录表单对比度 ]   [ 建一个 UI 审阅 ]   │
│                                                                     │
├─────────────────────────────────────────────────────────────────────┤
│ [ 直接发消息给 小艺（当前作用域：#18 登录页）…              📎  +  ↑ ] │  <- 全视口唯一输入框
└─────────────────────────────────────────────────────────────────────┘
```
- **官方 shadcn/ui 组件组合**：`ConversationEmptyState` + `Suggestion` + `PromptInput` + `Tabs` + `Popover` + `Badge` + `Button`。
- **量化收益**：消除嵌套双 Header + 双 Composer 后，消息可视高度恢复 **+140–220px**；空会话发第一条消息从「2 步探查」降为「1 次点击」。

---

## 域 4：Bot 右侧栏、头像工坊与 Diff 检查器

### 1. 第一性原理定位
右侧栏是**当前选中对象的上下文抽屉**：点开某位 Bot 时，它就是这位员工的「个人办公桌」（我是谁、我记住什么、我的工位笔记、我有哪些技能）；看代码变更（Diff）时，它需要足够的水平空间让人真正看清代码差异。

### 2. 信息真伪筛查（保留 vs 狠砍）
- **狠砍**：
  - `AvatarStudioPanel.tsx`：虽然已砍掉 `24/36px` 与 `原版`，但现在把「配色 + 头饰 + 眼镜 + 身体 + 侧边」**5 大块全纵向铺开**，在 380px 窄栏里要滚动将近 2.5 屏才能看到底部的「取消/保存」！**必须改成「色板 + 部位 Tab 分页」**，一屏完整呈现预览、切换与保存按钮！
  - `RightSidebar` `技能` Tab：砍掉顶部重复展示的全局 6 个 CLI 状态徽标（那是设置页的事，不是单个 Bot 的技能）。
- **保留/新增**：
  - `AvatarStudioPanel` 固定顶部紧凑横向预览台 + 底部 Sticky「取消 / 保存」操作条（绝不被滚动淹没）。
  - **`DiffViewer` 溢出解救**：默认 380px 窄栏里看 side-by-side 或宽表格 Diff 极度痛苦。在 `Diff` Tab 右上角加 **「展开大图对比 / 宽屏弹窗」按钮（`Dialog` 或临时拉宽抽屉）**，窄栏只展示紧凑文件变更列表 + 单列 unified 摘要。

### 3. 空间与操作阻力诊断
- 改一次头像配饰需要滚 ~700px 再滚回顶部看预览——**视线与预览分离**是经典反人体工学设计。改成固定预览 + 部位 `Tabs` 后，**滚动距离直接归零（~0px）**！

### 4. 跨品类 Mobbin 启发
- **Reddit**（[mobbin_url](https://mobbin.com/screens/7d47e9f2-e587-49c7-832b-d8fb0771a76a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：固定预览 + **按部位 Tab 切换**，彻底消灭多组配饰纵向无限堆叠。
- **Family**（[mobbin_url](https://mobbin.com/screens/a470d4b8-1e6c-4b9f-ba50-59a97ad64e00?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：紧凑横向预览 + 紧凑色板，零浪费空间。
- **Upwork**（[mobbin_url](https://mobbin.com/screens/9aa6145c-770a-4149-8e35-9f1ccb0ccc72?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：低频资料（核心档案/路径）默认折叠，保持抽屉呼吸感。

### 5. 具体改造原型（`AvatarStudioPanel` 窄栏零滚动版）
```text
┌─────────────────────────────────────┐
│ ← 返回   自定义头像       ↶ ↷  随机 │
├─────────────────────────────────────┤
│ ┌────────┐  自定义装扮              │  <- 顶部固定，永不滚走
│ │  [小艺] │  [薄荷绿] [贝雷帽]       │
│ └────────┘  [ ⇧ 上传图片 ]          │
├─────────────────────────────────────┤
│ [配色] [头饰] [眼镜] [胸徽] [侧饰]   │  <- 官方 Tabs，一次只显 1 组！
│ ┌─────┐ ┌─────┐ ┌─────┐             │
│ │ 无  │ │耳麦 │ │耳机 │             │
│ └─────┘ └─────┘ └─────┘             │
│ ┌─────┐ ┌─────┐ ┌─────┐             │
│ │贝雷 │ │王冠 │ │新芽 │             │
│ └─────┘ └─────┘ └─────┘             │
├─────────────────────────────────────┤
│              [ 取消 ]  [ 保存头像 ]  │  <- 底部固定，永远一触即达
└─────────────────────────────────────┘
```
- **官方 shadcn/ui 组件组合**：`Tabs` + `Card` + `Badge` + `Button` + `Accordion` + `Dialog`（用于全宽 Diff 查看）。
- **量化收益**：`AvatarStudioPanel` 垂直滚动从 ~700px 降至 **~0px（一屏完结）**；Diff 代码可读宽度从 380px 扩展至 `90vw`。

---

## 域 5：设置弹窗全 6 个子页（`SettingsDialog.tsx`）

### 1. 第一性原理定位
设置是「**低频改规则、一次改明白**」的控制室。它最怕两件事：(1) **保存心智混乱**（改了这个马上生效，改了那个却还要点保存）；(2) **表单冗余噪音**（每张卡重复一样的文字和徽标，逼用户滚来滚去）。

### 2. 信息真伪筛查与 6 子页逐一诊断
- **壳体（最关键 P0！）**：
  - **统一持久化语义**：消除当前「语言/主题即时生效 + `superagent_*` 即时落盘 + 其余字段要按底部 Save」的分裂行为！建议在 TOMO 桌面应用中采用**「即时生效为主（Instant Save）」或统一成清晰显式的「有未保存更改」栏**——最优解是：**一般开关/下拉/语言/主题全部即时保存（带轻量 toast 确认），仅涉及密钥/路径/批量文本编辑时提供明确行内/页脚 `保存`**，绝不再让用户猜「我刚才改的到底存没存」。
- **`general`（通用）**：
  - **狠砍**：删除重复的 `Chat Organization`（`autoDispatch` + `RouterMode`），该开关已在 ChatView 总控上下文里就近提供，或在 `team` 页作为总控 Bot 专属设置管理。
  - **升级**：`主题` 从纯文字 3 态胶囊升级为 **3 张迷你 UI 缩略图卡**（暗色/浅色/跟随系统），一眼看懂。
- **`models`（模型与供应商）**：
  - **狠砍**：`CLI 工具` 6 张卡片**每张都重复渲染相同的 3 个徽标（`stream-json`、`resume`、`read-only review`）**——这是典型的开发者自我安慰信息！全移至区段顶部的一句小字说明，卡片本身瞬间变矮 **~35%**，6 张卡在 640px 弹窗里几乎**一屏全见、零滚动**！
  - `直连 API` 聚焦卡片把底部过长的安全说明文字精简成 1 个短图标 + Tooltip（`0600 · 不回显`），让底栏清爽对称。
- **`network`（网络）**：已很紧凑，仅需统一左标题/右控件的视觉基线，并将 2×2 代理输入框放进条件折叠区（当「自动系统代理」开启且未填自定义时更安静）。
- **`sandbox`（沙箱）**：保留并发与验证命令，把只读「内核安全锁」3 条收紧为顶部紧凑单行绿色状态摘要胶囊组（无需占满一整张大卡）。
- **`workflows`（工作流）**：
  - **必修 Bug**：Driver 下拉（L1992–2010）**漏掉了 4 家直连 API**，必须复用统一的 grouped DriverSelect 组件！
  - **结构减滚动**：点击「编辑」不要在长列表内展开占满视口的手风琴，改为「列表 <-> 单卡编辑视图」视图切换（带 `← 返回列表`），彻底消灭弹窗内套超长滚动。
- **`team`（团队成员）**：
  - **必修 Bug**：L2171 警告条只检查 `installedClis`、漏掉 `readyApiProviders`！统一走 `getInstalledRealProviders(installedClis, readyApiProviders)`。
  - 同 `workflows`，编辑某位 Bot 时切换到单页编辑态（左侧头像+昵称，下面紧凑 2 列栅格），并统一调用零滚动版 `AvatarStudioPanel`。

### 3. 跨品类 Mobbin 启发
- **Manus**（[mobbin_url](https://mobbin.com/screens/bde074f5-fa6d-43ce-9cfc-826757f69296?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：外观用迷你缩略图卡代替纯文字下拉，直观度拉满。
- **Notion Mail**（[mobbin_url](https://mobbin.com/screens/ceac6379-ed72-49de-8508-d94084f8c13d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：统一「左说明 + 右控件」行结构，外跳项标 `↗`。
- **YouTube Music**（[mobbin_url](https://mobbin.com/screens/9cd9ab1a-8783-4142-8b29-9e062c94966d?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：消除不必要的 Save/Cancel 摩擦，统一持久化心智。
- **Todoist**（[mobbin_url](https://mobbin.com/screens/eedffc82-e1ac-4f93-b1c5-3f680e6c66c4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：左导航区分「个人偏好」与「团队与执行」，降低定位阻力。

### 4. 官方 shadcn/ui 组合与量化收益
- 组合：`Dialog` + `Tabs` + `Card` + `SelectGroup`/`SelectLabel` + `Switch` + `ToggleGroup` + `Tooltip`。
- **量化收益**：`models` CLI 标签页高度降低 **~35%**；`workflows` 与 `team` 编辑态消除弹窗内滚屏灾难；修复 2 个直连 API 真实遗漏 Bug；彻底解决混合保存困惑。

---

## 域 6：弹窗与分支流程（`CreateBot`、`BotTemplates`、`ChatOrg`、`CommandPalette`、`Reject`）

### 1. 第一性原理定位
所有弹窗都应「**快开快关、尺寸稳定、键盘闭环**」。

### 2. 信息真伪筛查与阻力诊断
- **`CreateBotDialog`**：
  - 点击头像时弹窗从 `480px` 猛然跳宽到 `680px` 造成视觉眩晕。改为固定 `max-w-[540px]`（配合零滚动 Tab 版 `AvatarStudioPanel`，**弹窗尺寸零跳变**！）。
  - **补齐缺口**：暴露 `sandbox_tier`（默认收起在「高级」一行或紧凑 2 选 1），免得建完又跑去设置页改。
- **`BotTemplatesDialog`**：
  - 增加顶部极简分类胶囊（`全部 / 研发 / 审查 / 设计 / 运维`）；左侧卡片精简为头像 + 名称 + 一行短述（hover 或选中态显「使用」），提升一屏浏览密度。
- **`CommandPalette`（高 ROI 修复！）**：
  - **补齐 3 个严重缺失的一级视图**：`Chat`（消息）、`Schedule`（日程）、`Plugins`（插件）。
  - 增加**键盘图例底栏**（`↑↓ 选择 · ↵ 打开 · Esc 关闭`）和**高频创建动作**（`新建 Bot`、`新建群聊`、`打开设置 → 直连 API`）带 `Settings > ...` 面包屑。
- **`ChatOrgDialogs` & `RejectDialog`**：已经非常克制，保持不动即可（`GroupDialog` 可把成员列表空态提示做得更清晰）。

### 3. 跨品类 Mobbin 启发
- **Juicebox**（[mobbin_url](https://mobbin.com/screens/2af813bf-0129-45d1-81ed-069edee76e16?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：底栏固定键盘提示图例，增强可发现性。
- **Devin**（[mobbin_url](https://mobbin.com/screens/e37a4e69-9a61-4f36-8019-14dc60adcea9?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：索引深层设置路径（`Settings > Models > OpenAI`），直达无需层层翻菜单。
- **Zoom**（[mobbin_url](https://mobbin.com/screens/fb024a28-87b1-41e8-a2bf-7cfa4e9666e8?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：模板画廊右上角保留 `+ 空白新建` 逃生口。

### 4. 官方 shadcn/ui 组合与量化收益
- 组合：`Dialog` + `Command` + `Badge` + `Button` + `ScrollArea`。
- **量化收益**：`⌘K` 直达率从 5/8 视图升至 **8/8 视图 + 深层设置直达**；`CreateBotDialog` 切头像零抖动。

---

## 域 7：二级业务视图（Inbox / Schedule / Threads / Boards / DAG / Timeline / UI Review）

### 1. 第一性原理定位
这些视图是**异步监工与审批台**：用户进来不是为了欣赏后台表，而是为了「**3 秒内拍板待办、看清堵点、快速修正**」。

### 2. 逐视图诊断与改造
- **`InboxView`（高频审批降阻力）**：
  - **狠砍多余点击**：当前必须「点开卡片 -> 才露出批准/退回/合并按钮」。改成**待审批阻塞项直接把核心动作（`批准` / `退回`）外露在卡片右侧**，已处理项仅留轻量状态胶囊和右缘未读小点。
  - **顶部摘要条**：汇总「`X` 项等你拍板 · `Y` 项可合并」，避免逐条扫读。
- **`ScheduleView`（列表降噪 + 规则预览）**：
  - **列表卡片**：把 5 个并排按钮（`立即运行` / `编辑` / `打开工单` / `草稿至聊天` / `删除`）收敛为 **`立即运行` + `编辑` + `•••` 溢出菜单**（收进打开工单/草稿至聊天/删除），卡片干净一倍。
  - **配置页**：在保存按钮上方加一条**实时自然语言摘要**（如「将于每周一、三、五 09:00 由 [阿克] 自动执行，下次运行：明天 09:00」）。
- **`ThreadView`（头栏瘦身 + Bug 修复）**：
  - **必修 Bug**：`Cross Review` 下拉（L420）**静默截断 `.slice(0, 4)`**，导致第 5 个及以上 Bot 根本选不到！改为完整列表（支持 `max-h-60 overflow-y-auto`）。
  - **头栏瘦身**：9 组元素收敛为左侧 `#id + 标题 + 1 个主状态徽标`，右侧 **`验证合入`（主）+ `交叉审查` + `•••`（Context/编辑器/终止）+ `Diff`**。
- **`BoardView`**：固定显示核心阶段列（`阻塞 / 待运行 / 运行中 / 待人工 / 已完成 / 失败`），**不要隐藏空列**，否则看板列左右跳动丧失空间记忆。
- **`DagView` & `TimelineView`**：`DagView` 至少在卡片间展示清晰的缩进层级与阶段编号（如 `Stage 1 -> Stage 2`），真正的 2D 拖拽连线画布标为 P2 独立评估，不强塞重型依赖。
- **`UiReviewWorkbench`**：已高度聚焦；建议把默认选中条目的「驳回 / 通过 / 指派 UI Bot」收口至底部统一紧凑操作栏，与左右对比区对齐。

### 3. 跨品类 Mobbin 启发
- **Aboard**（[mobbin_url](https://mobbin.com/screens/cb9fecf9-7bac-4677-9510-0125393cce8a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：待办行内直接给二元审批按钮，零展开一步处理。
- **Asana**（[mobbin_url](https://mobbin.com/screens/ce717ee0-8445-49d2-9dda-227a396cef9a?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：顶部置顶待处理摘要卡。
- **Quicken**（[mobbin_url](https://mobbin.com/screens/05e2093d-4926-40fe-a050-79b83477daf4?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：提交前实时自然语言回显复合定时规则。
- **Homerun**（[mobbin_url](https://mobbin.com/screens/7fb6a517-417e-414a-a112-a480a06c1355?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)）：用极简圆点表达已读/未读，卡片清爽。

---

## 《高 ROI 改造优先级矩阵（P0 / P1 / P2）》

| 优先级 | 改造项 | 涉及文件 | 削减的阻力 / 修复的问题 | 后端改动 | 风险 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **P0** | 修复 `SettingsDialog` 2 个 API 遗漏 bug (`workflows` 驱动下拉、`team` 告警条) | `SettingsDialog.tsx` | 直连 API 用户不再被错误阻断 | 无 | 低 |
| **P0** | `ThreadView` 移除 `.slice(0,4)` 截断 + 头栏收敛 | `ThreadView.tsx` | 第 5+ 个 Bot 恢复可选；头栏从 9 组减至 4 组 | 无 | 低 |
| **P0** | `AvatarStudioPanel` 改成固定预览 + 5 部位 `Tabs` + 固定底栏 | `AvatarStudioPanel.tsx`, `BotCreateDialogs.tsx` | 窄栏滚动距离 ~700px → **~0px**；弹窗零跳变 | 无 | 低 |
| **P0** | `CommandPalette` 补齐 `Chat`/`Schedule`/`Plugins` + 键盘图例 + 深层设置路径 | `CommandPalette.tsx` | `⌘K` 全域直达率 100% | 无 | 低 |
| **P0** | `SettingsDialog` CLI 卡去重 3 个重复徽标 + 主题缩略图卡 + `general` 去重 | `SettingsDialog.tsx` | `models` 滚动高度 -35%；视觉化更直观 | 无 | 低 |
| **P0** | `IconRail` 提拔 `Schedule` 为常驻图标；`Sidebar` 去重复内联子会话 | `IconRail.tsx`, `Sidebar.tsx` | 同屏 Bot 可见数 +50%；日程点击 2→1 | 无 | 低 |
| **P1** | 启动页重构为 Agent Team 介绍引导 + 微动画 + 「未来导入」步骤占位 | `WelcomeView.tsx`, `App.tsx`, locales | 彻底摆脱单仓库心智，冷启动 ≤2 步 | 无 | 中 |
| **P1** | `ChatView` 消除内嵌双 Header / 双 Composer；空态直接展示 `Suggestion` chips | `ChatView.tsx`, `Composer.tsx` | 消息可视高度 +140~220px；开场白零探查 | 无 | 中 |
| **P1** | `SettingsDialog` 统一保存心智（即时保存 vs 显式保存）+ `workflows`/`team` 切页编辑 | `SettingsDialog.tsx` | 消除保存困惑与手风琴长滚动 | 无 | 中 |
| **P1** | `InboxView` 阻塞审批外露 + 顶部摘要；`ScheduleView` 5 按钮收敛 + 自然语言预览 | `InboxView.tsx`, `ScheduleView.tsx` | 高频审批 2→1 步；日程卡降噪 50% | 无 | 低 |
| **P1** | `DiffViewer` 加宽屏弹窗；`BoardView` 固定全阶段列；`Sidebar` 队列模式补搜索与新建 | `DiffViewer.tsx`, `BoardView.tsx`, `Sidebar.tsx` | Diff 可读性跃升；看板空间记忆稳定 | 无 | 低 |
| **P2** | 从 Orca / T3 Code / Alma / Claude / Codex 导入真实数据（须先调研存储格式） | 新增导入模块 | 零成本迁移老用户资产 | 是 | 高 |
| **P2** | `DagView` 2D 可视化连线画布 | `DagView.tsx` | 复杂依赖一目了然 | 无 | 中 |
