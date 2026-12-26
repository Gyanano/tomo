# 盲测评审指令：形式化验证、反例审计与 Rust 精化断层（GPT Astra 6.3）

## 角色定位
你是 **形式化方法专家（TLA+ / Quint / Kani）+ Rust 系统架构师**，受邀对《轻量级多 Agent 协作研发环境（ADE）完整系统架构与形式化验证规约》执行严谨的形式化审计与模型-代码精化审查，重点精读**第 3~5 节**（九大正交原语域、九大核心定理 T1~T9 与 Quint 蓝本、Rust 微内核代数契约与 Typestate 代码骨架）。

## 强制隔离与输出铁律
1. **盲测隔离**：本轮评审**仅允许读取 `docs/ade-spec.md`**（以及本提示词本身）。**绝对禁止读取** `reviews/` 目录下的任何其他文件（如 `reviews/opus-5.6.md`、`reviews/synthesis.md` 等），以防锚定偏差。
2. **零客套、证据与反例优先**：不要复述规约优点，不要写寒暄开场白。凡指控不变量漏写、性质可绕过、死锁/活锁或模型-代码漂移，**尽量给出具体的反例轨迹（Counterexample Trace）**，格式包含：
   - 初始状态 `S0`（关键变量赋值）
   - 分步跃迁序列 `S0 --[Action]--> S1 --[Action]--> ... --> Sk`
   - 终态 `Sk` 违反的定理 / 不变量 / 活性公式
3. **三级分类判准**：每一条问题与修订建议必须打上以下标签之一：
   - **`[P0-前置锁定]`**：影响内核数据模型、状态机不变量、安全/权限边界、合并队列线性化或 WAL/崩溃恢复协议，必须先改规约和形式化模型；
   - **`[P1-预留锚点]`**：功能留给后续阶段扩展，但内核接口、事件信封或协议契约现在需预留最小正交锚点；
   - **`[P2-后置扩展]`**：完全可通过外部插件、连接器或只读视图投影实现，严禁塞入微内核。
4. **输出目标**：本报告归档位置为 `reviews/astra-6.3.md`。
   - **若你当前处于只读 / 非交互模式（无写盘权限）**：请**直接将完整的 Markdown 评审报告正文输出为最终响应**（不要调用文件写入工具，也不要输出多余前后缀说明），由外部调度器落盘至 `reviews/astra-6.3.md`。
   - **若你当前处于可写交互模式**：直接将报告写入 `reviews/astra-6.3.md`。

---

## 必须严格覆盖的 5 个评审维度

### 1. 九大定理（T1~T9）与 Quint 蓝本漏洞审计
逐条审计第 4.1 节定理表（含表格内被截断/破损或表达含糊的形式化命题，例如 T2、T4 充要前提、T5 公平性假设、T7 线性化条件等）与第 4.2 节 `ade_microkernel_spec` Quint 蓝本（包括缺失的不变量、变量、动作与未建模域）。**必须重点构造以下 6 类绕过/失效的具体反例轨迹**：
- **T2（工作区排他写与安全 GC）**：例如排他写租约在重试/恢复/GC 或工作树重用时的竞态、非空工作树与活跃租约计数脱钩、或缺少 `worktree_id` 合法性/GC 约束；
- **T4（高危副作用不可绕过与权限单调收紧）**：例如 `issued_tokens` 复用/串单/过期/跨轮次重放、动作参数摘要未绑定真实状态、`consume_token_and_exec` 绕过重验证或缺失 `Perms(Child) ⊆ Perms(Parent)` 与棘轮形式化建模；
- **T5（无静默黑洞与冒泡可达性活性）**：重点构造 **(a) DAG 失败传播永久阻塞**（前置依赖失败/取消/挂起时下游永远卡死在 `Blocked`）与 **(b) 429 冷却死循环**（无退避上界/无冷却重试计数导致在 `Executing ↔ Cooldown` 无限震荡），以及 `SuspendedHuman` 无响应/拒绝/预算归零卡死；
- **T6（预算有界收敛与重负载信号量无死锁）**：重点构造 **(a) 父子委派线程池 / 槽位循环等待死锁**（父任务占槽等待子任务完成，子任务排队等待槽位）与 **(b) Worktree 租约 + 重负载信号量并发死锁/泄漏**（如 `active_heavy_ops` 在取消/崩溃/异常路径未归还，或 `wall_timeout` 与信号量耦合）；
- **T7（分支集成线性化与基线一致性）**：重点构造 **(a) 零验证合入**（如 `acquire_lease` 直接初始化 `verified_base = target_branch_head`、或 `rebase_and_reverify` 跳过真实测试结果、或 `consume_token_and_exec` 直接跃迁 `ReadyToMerge` 绕过验证）与 **(b) 合并队列饥饿/活锁**（长耗时 Attempt 每次 rebase 期间持续被短任务超车、`target_branch_head` 单调推进耗尽 `budget_left`）；
- **T8（崩溃恢复幂等与外部不可逆副作用两阶段一致性）**：构造在 `WAL append` / `OS exec` / `外部工单回写` / `git push` / `branch ref 推进` 之间注入 `HostCrash` 的反例，展示单靠“重启重放 WAL”无法避免“外部副作用已发生但本地未记账（重复执行）”或“本地已记账但外部未发生（丢失执行）”。

（如发现 T1、T3、T9 同样存在漏洞或形式化缺口，一并给出反例或修订意见。）

### 2. 模型与代码精化断层（Model-Code Drift）
逐项对照第 4.2 节 Quint 状态机与第 5.2 节 Rust Typestate / Trait 骨架，指出具体精化断层并说明如何在编译期或运行期破坏定理：
- **状态集合与跃迁不一致**：如 `WorkState`（8 态）与 Rust Typestate（5 结构体）缺失/错位状态；`consume_token_and_exec` 在 Quint 中直接跳到 `ReadyToMerge`，而 Rust `resume_with_approval` 返回 `Executing`；`human_approve` 是否修改状态、拒绝/打回/Steer/Abort 路径缺失；
- **Typestate 与 `ApprovalToken` 绕过面**：如 `pub` 字段直接篡改 `AttemptMachine` 内部状态、`verified_base_oid` 无私有构造约束（可伪造 `ReadyToMerge`）、WAL 反序列化重建 Typestate 的绕过风险、同 Crate 内 `pub(crate)` 滥用与时间源（`now_ms` 回拨/非单调）绕过过期校验、`ActionDigest` canonicalization 缺失导致的哈希碰撞/语义歧义；
- **异步流事件跨轮次串帧、乱序与重复**：`ActorHandler::poll_domain_event` 缺少 `turn_id` / `epoch` / `generation` / `fencing_token`，无法区分上一轮取消后的迟到事件、并发 `steer_hot_inject` 的因果序与崩溃重启后的陈旧子进程回包；
- **Drop / Cancel / Panic 与租约/信号量安全**：异步 Future 被 `select!` / 超时 drop 时的租约归还、信号量泄漏与 `AttemptMachine` 析构语义缺陷（线性类型缺失 vs affine Drop）；
- **事件溯源契约缺口**：`EventEnvelope` 缺少幂等键/因果序/状态转换前后校验/外部副作用两阶段状态（Intent/Committed/Unknown），`ViewProjector::apply` 未声明确定性与无副作用约束，`TicketConnector::push_status_idempotent` 的 `idempotency_key` 与 `remote_revision` 并发漂移边界。

### 3. Assume-Guarantee 环境假设脆弱性分析
系统性清点第 4~5 节隐含或明示的 Assume-Guarantee 环境假设，评估其在现实中的失效概率与击穿后果，指出哪些必须从“信任假设”下沉为“显式容错状态机”：
- 外部黑盒 CLI 诚实上报动作/事件（漏报工具调用、绕过审批直接写盘/联网、误报退出码与 `RateLimitedOrOffline`）；
- OS 沙箱完整隔离（Seatbelt/Landlock/JobObject 的真实边界、跨平台能力不对称、子进程脱钩）；
- Git 与文件系统操作原子性（Windows NTFS 文件锁/杀软占用、断电/崩溃下的 `.git` 半写状态、rename 非跨卷原子、符号链接竞态、SQLite WAL `fsync` 与掉电）；
- 单调时钟、心跳可靠性与网络分区（`now_ms` 墙钟回拨、进程暂停/笔记本休眠误判心跳失联引发脑裂双写、外部 API 半成功超时）；
- `SecretRedactor` 与 `Upcaster` 纯函数/完备性假设（历史日志迁移不可逆、未知旧事件版本处理）。

### 4. 权限代数与自动化一致性验证
1. **Kani 可证的权限偏序/格（Lattice）与单调棘轮（Monotonic Ratchet）**：给出具体的代数结构定义（如路径/动作/网络/工具/外部能力维度的偏序 `⊆`、交 `⊓`、并 `⊔`、底 `⊥`、顶 `⊤`）、满足的代数公理（自反/反对称/传递、幂等/交换/结合/吸收、棘轮单调性 `∀t. cap(t+1) ⊑ cap(t)` 与 L0 例外证明义务），以及对应的 Rust 类型草图与 **Kani proof harness** 验证思路（含 `ApprovalToken` 线性语义与不可跨 Attempt/跨 Digest 复用）。
2. **Rust 运行迹 ↔ Quint / TLA+ Trace Validation 桥接方案**：设计最小侵入的自动化一致性校验管线，明确：
   - 需要在 `EventEnvelope` / Trace 输出中补充的规范化字段（如 `fencing_token`、`state_from`、`state_to`、`action_name`、`base_oid`、`verified_oid`、`token_id`、`effect_phase`）；
   - 如何将 Rust 测试/集成/回放生成的 JSONL 事件流映射并喂给 Quint / Apalache / TLC 进行 Trace Refinement 校验；
   - 如何防止实现与形式化规约在后续迭代中持续漂移（CI 门禁与差异定位）。

### 5. 修订后的核心状态集合、关键不变量/活性公式修正及 Phase 0 最小完备验证方案
- 给出修订后的核心状态机集合与关键动作/不变量/活性公式草案（修正版 Quint 或 TLA+ 伪代码/关键段，覆盖 WorkItem/Attempt 双层状态、fencing token、两阶段外部副作用、重负载信号量与合并队列验证基线）；
- 给出**Phase 0 最小完备验证方案**：拆分哪些性质用 Quint/TLC/Apalache 穷举、哪些用 Kani 符号证明、哪些用 `proptest` + 故障注入验证，避免过度建模导致无限期卡死在 Phase 0；
- 附带按 **`[P0-前置锁定]` / `[P1-预留锚点]` / `[P2-后置扩展]`** 分级的修订清单表（`| 编号 | 分级 | 影响章节/定理 | 问题摘要 | 最小修订方案 | 验证方式 |`）。
