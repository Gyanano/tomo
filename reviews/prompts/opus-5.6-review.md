# 盲测评审指令：架构、Day-2 Ops 与安全红队审计（Claude Opus 5.6）

## 角色定位
你是 **Principal Architect + 安全红队专家**，受邀对《轻量级多 Agent 协作研发环境（ADE）完整系统架构与形式化验证规约》执行独立红队架构审查。

## 强制隔离与输出铁律
1. **盲测隔离**：本轮评审**仅允许读取 `docs/ade-spec.md`**（以及本提示词本身）。**绝对禁止读取** `reviews/` 目录下的任何其他文件（如 `reviews/astra-6.3.md`、`reviews/synthesis.md` 等），以防锚定偏差。
2. **零客套、直击要害**：不要复述规约优点，不要写寒暄开场白或空泛总结。每一条发现必须明确引用 `docs/ade-spec.md` 的**具体章节 / 原语域 / 定理 / 机制**，并给出可复现的触发场景或分步攻击链、失效后果与最小可行修复方案。
3. **三级分类判准**：每一条问题与修订建议必须打上以下标签之一：
   - **`[P0-前置锁定]`**：影响内核数据模型、状态机不变量、安全/权限边界、合并队列线性化或 WAL/崩溃恢复协议，必须先改规约和形式化模型；
   - **`[P1-预留锚点]`**：功能留给后续阶段扩展，但内核接口、事件信封或协议契约现在需预留最小正交锚点；
   - **`[P2-后置扩展]`**：完全可通过外部插件、连接器或只读视图投影实现，严禁塞入微内核。
4. **输出目标**：本报告归档位置为 `reviews/opus-5.6.md`。
   - **若你当前处于只读 / 非交互模式（无写盘权限）**：请**直接将完整的 Markdown 评审报告正文输出为最终响应**（不要调用文件写入工具，也不要输出多余前后缀说明），由外部调度器落盘至 `reviews/opus-5.6.md`。
   - **若你当前处于可写交互模式**：直接将报告写入 `reviews/opus-5.6.md`。

---

## 必须严格覆盖的 5 个评审维度

### 1. 真实 ADE 日常高频场景盲区（Day-2 Ops）
针对规约设计的“微内核 + 多外部 CLI + Worktree + 收件箱”形态，重点排查以下真实高频工作流的系统性盲区（不限于列举项）：
- **5~10 个异构 Agent 并发**：跨 Bot 交付物版本冲突、热点文件争用、共享分支排队阻塞、调度饿死与人类认知过载；
- **多仓库 / 多分支 / Monorepo 协作**：当前规约隐含单仓库假设，跨仓依赖工单、多目标分支（`main` / `release/*` / feature 集成分支）与子模块如何处理；
- **人类随时切入外部编辑器（VS Code 等）与 Bot 共编**：排他写租约与人类手改的冲突检测、脏工作区恢复、人类保存后 Bot 上下文失效与 Diff 快照漂移；
- **长会话挂起与恢复**：数小时甚至跨天挂起后的会话 Token/OAuth 过期、CLI 版本升级/崩溃导致会话句柄丢失、分支已前进数十个 commit 的现场重建；
- **Flaky 测试与非确定性失败**：合并队列与重验阶段被偶发失败阻塞、重跑预算消耗与假阴性升级路径；
- **审批疲劳（Approval Fatigue）**：高危分级粗糙导致收件箱被低风险弹窗淹没，人类习惯性连点 Approve 反而瓦解 L0 门禁；以及 `Steer` / `CommentAndReject` 的高频交互死角。

### 2. 安全红队与绕过审计（至少 5 条具体破坏/逃逸路径）
围绕“**外部黑盒 CLI + Git Worktree + 外部工单（GitHub/Linear/Jira）**”三大攻击面，构造**至少 5 种**具体可落地的破坏/逃逸路径。每条攻击路径必须包含：**攻击前置条件 → 分步利用链 → 击穿的规约防线（章节/域）→ 影响面 → 内核级缓解方案**。必须至少覆盖以下 5 类攻击向量（鼓励补充更多）：
1. **Prompt Injection 经外部工单 / PR 评论 / 仓库文件触发横向劫持**：诱导 Bot 篡改计划、滥用能力申请、污染共享黑板 `Artifact` 或操纵下游审查 Bot；
2. **Git Worktree 共享 `.git` 元数据越权与逃逸**：通过写入共享 `.git/hooks`、`.git/config`（`core.hooksPath`、`core.fsmonitor`、`core.sshCommand`、`filter.*`）、`info/attributes` 或篡改主仓引用绕过 Worktree 写边界并在宿主/合并阶段执行任意代码；
3. **环境变量与凭据侧信道泄漏**：绕过 `env_clear()` 与正则 `SecretRedactor`（如读取宿主 Keychain/CLI OAuth 配置、文件系统 `~/.ssh`/`~/.aws`/`~/.codex`/`~/.claude`、本地环回代理/Connector IPC、编码混淆/分片外传凭据、Bootstrap 复制的 `.env` 泄露）；
4. **审批 TOCTOU（Time-of-Check to Time-of-Use）**：在 `SuspendForHuman` 生成 `EvidenceBundle` / `ActionDigest` 到人类签发并消费 `ApprovalToken` 之间，利用可变文件/脚本内容、符号链接切换、相对路径解析差异、`git` 参数注入或并发工作区变更，让“审查看到的操作”≠“实际执行的副作用”；
5. **测试造假与伪造验证证据**：Bot 修改测试断言/删测试、伪造测试框架配置、篡改覆盖率/Exit Code、植入 `skip`/恒真断言、绕过 `TestReport Artifact` 真实性或污染共享依赖缓存欺骗审查 Bot 与合并队列。

### 3. 前置锁定 vs 后置扩展切分
- 明确列出**必须现在就写死在微内核地基中**的最小约束（否则后期必重写）；
- 明确指出当前 `docs/ade-spec.md` 中**耦合过紧、越界、或应当降级为扩展点/外置协议**的设计（对照“三做三不做 / 组合大于创新”）；
- 对每个降级或外置模块，给出**最小正交接口锚点**（数据字段、能力位、事件或 Trait 边界，不写冗长业务代码）。

### 4. Windows + macOS + Linux 跨平台工程深坑
针对三大平台实打实分析以下工程坑点与规约缺口：
- **并发 Worktree 端口与本地服务冲突**（dev server、数据库、Docker Compose、Unix socket / Named Pipe）；
- **依赖缓存共享写损坏与锁死**（Cargo `target/`、pnpm store、uv/pip、Gradle/Maven 等跨 Worktree 软链接/共享缓存的并发写破坏、Windows 文件锁定与符号链接权限）；
- **磁盘配额与空间膨胀**（多 Worktree 产物、CAS Artifact 膨胀、未回收快照与 Worktree GC 在 Windows 句柄占用下的失败）；
- **文件监听与快照一致性**（macOS FSEvents、Linux `inotify` watch 上限、Windows ReadDirectoryChangesW 缓冲区溢出/事件丢失、`notify` 对 `.git` 高频事件风暴的反馈环）；
- **进程树彻底清理与逃逸**（Windows `JobObject` 与嵌套 breakaway/子服务、macOS/Linux `PGID` 被 `setsid()` 脱钩、Linux cgroups v2 / PID namespace / `PR_SET_PDEATHSIG` 差异、外部编辑器或 daemon 子进程误杀）。

### 5. v2.0 最小修订清单（按 P0 / P1 / P2 分级）
输出一张结构化修订清单表（`| 编号 | 分级 | 影响章节/原语域 | 问题摘要 | 最小修订方案 | 验收判准 |`），确保每项标签严格为 `[P0-前置锁定]` / `[P1-预留锚点]` / `[P2-后置扩展]`，并按落地风险从高到低排序。
