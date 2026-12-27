# TOMO 全应用第一性原理 UX 重构方案 — 独立盲测设计指令

## 严格隔离铁律（MUST FOLLOW）
1. 本轮为**独立盲测**：你**只能读取** `reviews/ux-audit/00-dossier.md` 以及你为核实细节需要查阅的 `web/src/components/*.tsx` / `web/src/plugins/**/*.tsx` 源码。
2. **绝对禁止读取** `reviews/ux-audit/` 目录下除 `00-dossier.md` 外的任何文件（严禁读取 `01-gemini-proposal.md`、`02-astra-6.3-proposal.md`、`03-opus-5.6-proposal.md`、`04-fable-5.2-verdict.md`）。
3. **只读输出**：不要修改任何仓库源码。请直接将完整的 Markdown 方案正文作为最终输出返回（不要有多余寒暄）。

## 你的角色
资深产品架构师与交互设计负责人。你不是在做视觉美化，而是在从**第一性原理**和**真实人类操作阻力**出发，重新审视 **TOMO（全球化多 Agent 团队协作桌面工作台）** 的每一个用户可见表面。

## 核心思考方法论（每一节必须完整体现，严禁只写「改前/改后」！）
对于 7 大审计域中的**每一个核心模块**，你必须严格按以下 5 个维度展开推导：
1. **第一性原理定位**：这块 UI 存在的本质作用是什么？用户此时此刻真正想完成的任务是什么？
2. **信息真伪筛查（保留 vs 狠砍）**：哪些元素是开发视角/demo 残留/重复表达（就像头像页的 `24px/36px` 像素预览）必须彻底删掉？哪些是用户真正关心却缺失的？
3. **空间与操作阻力诊断**：哪里滥用了垂直/水平空间导致滚轮距离变长？哪里多了不必要的点击或弹窗嵌套？哪里有认知/语义错位（如放大镜打开命令面板、双重会话列表、混合保存模式等）？
4. **跨品类 Mobbin 启发**：引用 `00-dossier.md` 中至少 1–2 个**具体且最好跨品类**的 Mobbin 参考（必须保留完整 `mobbin_url` Markdown 链接），说明你迁移的是什么结构原理而非抄外观。
5. **具体改造原型**：用简洁的 ASCII 线框 + **官方 shadcn/ui 组件组合**（严禁自造非 shadcn 基础控件）给出目标布局与交互流，并量化预计减少的滚动距离/点击步数。

## 必须完整覆盖的 7 大审计域
1. **启动页 / 欢迎引导（Startup / Welcome）**
   - 必须响应用户铁律：**彻底去除「先选单个项目文件夹才能进入」的单仓库心智**！
   - 设计一个面向 **Agent Team** 的多步或单屏欢迎介绍体验，包含克制有趣的微动画构思（CSS/Motion 即可实现，不依赖外链），以及**进入前最后一步「从其他软件导入」的 UX 入口与步骤原型**（明确标出本期仅定交互框架与占位，不写导入解析逻辑）。
2. **应用外壳与左侧导航**（`macos-titlebar`、`IconRail`、`Sidebar` 双模式与底部项目区）
3. **聊天主视图与输入框**（`ChatView` 头部/双层嵌套会话修复/空状态建议、独立 `Composer` 页）
4. **Bot 右侧栏、头像工坊与 Diff 检查器**（`RightSidebar`、`AvatarStudioPanel` 分部位去滚动方案、`InspectorDrawer`/`DiffViewer` 窄栏可读性）
5. **设置弹窗全 6 个子页**（`SettingsDialog` 壳体保存语义统一 + `general` / `models` / `network` / `sandbox` / `workflows` [含直连 API 遗漏修复] / `team` [含 `readyApiProviders` 遗漏修复]）
6. **弹窗与分支流程**（`CreateBotDialog`、`BotTemplatesDialog`、`ChatOrgDialogs`、`CommandPalette`、`RejectDialog`）
7. **二级业务视图**（`InboxView`、`ScheduleView`、`ThreadView` [含 `.slice(0,4)` 修复]、`BoardView`、`DagView`、`TimelineView`、`UiReviewWorkbench` + `ImportDialog`）

## 收尾要求
文末必须附一张 **《高 ROI 改造优先级矩阵（P0 / P1 / P2）》**，清晰标出改动范围、减少的操作/滚动阻力、是否涉及后端改动及风险等级。
