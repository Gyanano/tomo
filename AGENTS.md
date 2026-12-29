# ADE 多模型统一协作规约（AGENTS.md）

本文件为本仓库内所有本地模型与协作者（Claude、Codex、Gemini 等）的共同行为宪章。任何任务开工前必须先遵守以下四条铁律。

## 一、四大核心铁律

### 1. 单一事实源（Single Source of Truth）
- `docs/ade-spec.md` 是本项目架构设计、形式化建模、评审与后续实现的唯一权威基线。
- 未经双模型独立盲测评审与 `reviews/synthesis.md` 交叉收敛裁决（并经人类维护者确认），**严禁擅自修改 `docs/ade-spec.md`**。
- 所有评审意见、状态机修订与契约改动均必须引用 `docs/ade-spec.md` 中的具体章节、原语域或定理编号。

### 2. 盲测隔离原则（Blind Review Isolation）
- 执行独立盲测评审时，评审模型**绝对禁止读取** `reviews/` 目录下除自身提示词以外的任何文件（包括但不限于 `reviews/opus-5.6.md`、`reviews/astra-6.3.md`、`reviews/synthesis.md`）。
- 盲测评审必须仅基于 `docs/ade-spec.md` 独立推导问题、攻击路径或反例轨迹，杜绝锚定偏差与从众幻觉。
- 仅在所有独立盲测产出均已落盘后，才允许执行 `reviews/prompts/synthesis.md` 读取全部评审结果进行交叉收敛与冲突裁决。

### 3. 前置锁定 vs 后置扩展判准（P0 / P1 / P2 Triage）
所有评审发现、风险项与修订建议必须严格归入以下三级分类之一，禁止含糊其辞：

- **`[P0-前置锁定]`**：直接影响微内核数据模型、状态机不变量、安全/权限边界、合并队列线性化、或 WAL/崩溃恢复协议的根本约束。**必须在编码前先修订 `docs/ade-spec.md` 与 `specs/` 形式化模型**。
- **`[P1-预留锚点]`**：具体功能留给后续阶段实现，但微内核接口、事件信封（`EventEnvelope`）、错误语义或协议契约**现在必须预留最小正交锚点**，避免日后推翻核心模型。
- **`[P2-后置扩展]`**：完全可以通过进程外插件、外部连接器、CLI 适配器或只读视图投影（`ViewProjector`）实现，**严禁塞入微内核**。

### 4. 先证核后编码（Spec-First & Verify Before Coding）
- 在 `docs/ade-spec.md` v2.0 正式冻结、且 `specs/` 下 Phase 0 形式化模型（Quint / TLA+ 对九大核心定理 T1~T9 的检验及 Rust 策略/令牌代数约束）验证通过之前，**严禁在 `crates/` 中写入任何 Rust 业务源码，也严禁提前初始化前端业务代码**。
- 任何后续编码阶段均须围绕已验证的不变量与最小接口契约推进；若发现规约与实现矛盾，先回到规约与模型修订，再同步代码。

## 二、仓库目录结构

```text
.
├── AGENTS.md                        # 多模型统一协作规约（本文件）
├── .gitignore                       # Rust / Node / Quint / TLA+ / OS / IDE 通用忽略规则
├── docs/
│   └── ade-spec.md                  # 主架构规约（单一事实源）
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
└── crates/
    └── README.md                    # Phase 0+ Rust Workspace 规划说明（暂不含源码）
```

## 三、标准协作推进流程

1. 锁定基线：`docs/ade-spec.md` 入库并提交基线。
2. 并行盲测：隔离运行 `reviews/prompts/opus-5.6-review.md` 与 `reviews/prompts/astra-6.3-review.md`，分别产出 `reviews/opus-5.6.md` 与 `reviews/astra-6.3.md`。
3. 交叉收敛：人类确认后运行 `reviews/prompts/synthesis.md`，产出 `reviews/synthesis.md`，形成 v2.0 最小修订清单。
4. 规约冻结与证核：按裁决更新 `docs/ade-spec.md` 至 v2.0，在 `specs/` 完成 Phase 0 形式化建模与验证门禁。
5. 分阶段实现：证核全部通过后，按 `crates/README.md` 规划启动 Rust 微内核与最小闭环开发。

## 四、前端 UI 铁律（严格官方 shadcn/ui 组件规范）

本仓库所有 Web / macOS 桌面端 UI 必须严格遵守以下组件边界，并由自动化门禁 `pnpm --dir web run lint:shadcn` 强制校验：

1. **官方组件白名单**：所有交互与结构组件必须来自 `https://ui.shadcn.com/docs/components`（落地于 `web/src/components/ui/*`）及官方 shadcn AI Elements（落地于 `web/src/components/ai/*`）。
2. **严禁原生交互控件裸写**：业务与插件代码（`web/src/App.tsx`、`web/src/components/*.tsx`、`web/src/plugins/**/*.tsx`）中**严格禁止**直接编写 `<button>`、`<input>`、`<textarea>`、`<select>`、`<dialog>`、`<progress>`、`<details>`、`<summary>`；统一使用 `Button`、`Input`、`Textarea`、`Select`、`Checkbox`、`Switch`、`Slider`、`Dialog`、`Sheet`、`Progress`、`Accordion`、`Collapsible`、`Avatar`、`Sidebar` 等官方组件。
   - 唯一例外：隐藏的文件上传触发器 `<input type="file" ... />` 必须附带 `/* shadcn-file-input */` 注释并仅由官方 `Button` 点击触发。
3. **无对应原生组件时的组合与报备规则**：若需求在 `ui.shadcn.com/docs/components` 中没有独立组件，**严禁自创全新基础控件**，必须仅使用现有官方组件组合实现，并明确向用户说明。当前已报备的 12 处组合实现：
   - **UI 迭代审阅工作台「拖动分界线前后对比」**：由官方 `Slider` + `Card` + `Badge` + `ToggleGroup` + `Separator` + `ScrollArea` 组合实现；
   - **最左侧 Orca 风格极简图标导航栏**：由官方 `Sidebar` (`collapsible="icon"`) + `Tooltip` + `Button` + `DropdownMenu` + `Separator` + `Badge` 组合实现；
   - **多 Bot 群聊 2×2 拼图头像**：由 4 个官方 `Avatar` (`AvatarImage` + `AvatarFallback`) 组合实现；
   - **任务脉络画布（需求卡片、成果面板、尝试谱系下钻）**：由官方 `Card` + `Badge` + `Button` + `Breadcrumb` + `ScrollArea` + `Tooltip` + `Avatar` 组合实现，连线为不可交互的内联 SVG；
   - **因果动态流与三色总览条**：由官方 `Card` + `Button` + `Collapsible` + `ToggleGroup` + `Select` + `ScrollArea` + `Separator` + `Tooltip` + `Avatar` 组合实现；
   - **中断卡（中断事实、原位恢复、放弃）**：由官方 `Card` + `Badge` + `Button` + `Collapsible` + `Tooltip` + `Separator` 组合实现；
   - **三档授权卡（本次授权、本会话授权、以后都授权）**：由官方 `Dialog` + `Card` + `Badge` + `Alert` + `Button` + `ScrollArea` + `Skeleton` 组合实现，默认焦点在「本次授权」；
   - **规则页「规则」分区（规则、会话授权、Bot 提议、候选操作）**：由官方 `Card` + `Badge` + `Alert` + `Button` + `Separator` + `Skeleton` 组合实现；
   - **全景视图（任务全景树与助手负载总览）**：由官方 `Tabs` + `Card` + `Button` + `ToggleGroup` + `Select` + `Checkbox` + `Label` + `Input` + `ScrollArea` + `Collapsible` + `Badge` + `Skeleton` + `Tooltip` + `Avatar` 组合实现，连线为不可交互的内联 SVG；
   - **提问卡（Bot 提问、现在/以后对比选项、自由输入）**：由官方 `Card` + `ToggleGroup` + `Badge` + `Button` + `Textarea` + `Alert` + `Skeleton` 组合实现；
   - **规则页「偏好」分区（按 Bot 的软偏好、Bot 提议、只读投影路径）**：由官方 `Card` + `Badge` + `Alert` + `Button` + `Select` + `Textarea` + `Label` + `Separator` + `Skeleton` 组合实现；
   - **交付卡 `HandoffCard`（完成卡、拍板卡、卡壳卡、同步卡、自检状态）**：由官方 `Card` + `Badge` + `Button` + `Avatar` 组合实现。
4. **本地严格安全策略**：保持零 `innerHTML` / `dangerouslySetInnerHTML`、零外部 CDN/图片源（CSP `img-src 'self' data:`，仅允许内置头像与经魔数校验的本地上传头像）。

## 五、全局 Lint 与形式化回归门禁

本仓库在前端、跨语言协议、桌面 CSP 与形式化证明五层启用自动化门禁，统一入口为 `scripts/lint-all.sh` 并通过 `.githooks/` 自动触发：

1. **UI 与严格 CSP 门禁（`pnpm --dir web run lint:shadcn`）**：校验 `web/src/components/ui/*` 官方白名单、零裸写原生交互控件、零 `innerHTML`、零外部 URL、零 `blob:` / `URL.createObjectURL`。
2. **8 语言全局适配门禁（`pnpm --dir web run lint:i18n`）**：强制 `en`、`zh-CN`、`zh-TW`、`ja`、`ko`、`es`、`fr`、`de` 精确 8 文件并在 `SUPPORTED_LOCALES` 注册；校验零重复键、零空翻译、键集合与 `{var}` 插值占位符 100% 对齐、零破折号（`—`）、`t("...")` 字面量引用，并拦截业务 JSX 中裸写的硬编码 CJK 文案。
3. **架构与前后端契约门禁（`node scripts/lint-contracts.mjs`）**：校验 `crates/` 严格 6 crate 与依赖隔离、`KernelCommand` ↔ `ArbiterCommandBody` 字段必填性一致、`tauri.conf.json` CSP 安全红线、嵌入前端 `dist` 产物存在性及新鲜度（`--strict` 下 `web/src` 新于 `dist` 直接拦截）。
4. **TypeScript 类型门禁（`pnpm --dir web run typecheck`）**：`tsc --noEmit` 零错误。
5. **形式化证明条件变更门禁（`node scripts/lint-formal-guard.mjs`）**：静态禁绝 Lean 4 `sorry`/`admit`/`axiom`，保护 `docs/ade-spec.md` 单一事实源；对 `docs/ade-spec.md` + `specs/*` 与内核不变量文件计算 SHA-256 指纹并写入 `.git/tomo-formal-gate.stamp`。一旦条件或内核核心文件变更，推送或执行门禁时强制重跑 `specs/run-all-gates.sh`：
   - 提交前快速检查（自动）：`bash scripts/lint-all.sh --fast`（`.githooks/pre-commit`）
   - 推送前严格检查（自动）：`bash scripts/lint-all.sh --strict`（`.githooks/pre-push`）
   - 变更自动补跑：`bash scripts/lint-all.sh`（指纹过期时自动跑完整五阶段证明并更新印章）
   - 全量重跑并盖章：`bash scripts/lint-all.sh --full`（包含 Lean 4、Quint、TLC、Kani、全量测试、Clippy 与 Tauri 桌面测试）

## 六、版本发布与语义化版本铁律

本仓库所有清单文件（`Cargo.toml`、`desktop/src-tauri/Cargo.toml`、`desktop/src-tauri/tauri.conf.json`、`desktop/package.json`、`web/package.json`）当前统一锁定为初始发布版本 **`0.1.0`**，并严格遵守以下规则：

1. **严禁擅自升级版本号**：除非人类维护者明确指示升级版本，否则任何提交、构建或打包都不得改动任何清单文件中的 `version` 字段。
2. **默认仅允许最小补丁位 +1**：当维护者要求升级但未指明升级位时，**只能**升级 `PATCH` 位（例如 `0.1.0` → `0.1.1`）。
3. **升级 Minor / Major 必须先提案**：若判断某次迭代适合升级 `MINOR` 或 `MAJOR` 位，必须先向人类维护者说明理由并取得明确同意后再修改版本号。
