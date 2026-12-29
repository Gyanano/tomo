# 轻量级多 Agent 协作研发环境（ADE）完整系统架构与形式化验证规约

**文档版本**：v2.2（数字员工原生自治与每 Bot 容错收敛版）。5 个清单文件的 `version` 保持 `0.1.0`，本次修订不改动它们。  
**修订谱系**：`docs/ade-spec.md` v1.0 → 独立盲测评审（[reviews/opus-5.6.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/opus-5.6.md)、[reviews/astra-6.3.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/astra-6.3.md)）→ 交叉收敛裁决（[reviews/synthesis.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/synthesis.md)）→ 人类维护者拍板冻结 v2.0（2026-12-26）→ Wave E 架构蓝图 E1~E7 与形式化红队评审 F01~F14、A01~A05、H01~H03 → 交叉收敛裁决（[reviews/v2.1-synthesis.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/v2.1-synthesis.md)）→ 冻结 v2.1（2026-12-27）→ v2.2 自治草案（`docs/drafts/ade-v2.2-autonomy-draft.md`）→ 独立盲测评审（`reviews/v2.2-opus-5.6.md`、`reviews/v2.2-astra-6.3.md`）→ 交叉收敛裁决（`reviews/v2.2-synthesis.md`，蓝图 B01~B56）→ 人类维护者批准，更新至 v2.2（2026-12-29）  
**v2.2 修订范围**：分节策略信封与依赖摘要 `policy_deps`；`Principal::Policy` 与不可伪造的人类主体；三档授权卡、`StandingRule`、`ApproveAndAmend`；在场挑战协议；`RootBudget` 预留与结算；`TurnOutcome` 与自主完结；`AutonomyGrant` 软偏好；`AutoMerge` 与持久合并意图；中断原位恢复与 DAG 归属围栏；`schema_version = 4`。v2.2 修改 T3、T4、T7 主命题文本，新增子引理 T1.5、T4.6、T4.7、T4.8、T5.2、T6.3、T7.5，新增环境假设 A17、A18。v2.2 不新增 crate（保持 6 个），不新增 `AttemptState`（保持 14 态），不新增 `WorkState`。本文用 `[v2.2 · Bxx]` 标注每处修订对应的蓝图条目。数值参数（`MaxResumes = 3`、退避 30 秒起 30 分钟封顶、挑战有效期 120 秒、污点 `Session` 10 次 1 小时）的「存在上界」属于 `[P0-前置锁定]`，具体数值属于 `[P1-预留锚点]`，可由人类维护者调整。  
**v2.1 修订范围**：E1 崩溃安全延迟 DAG 启动；E2 受控 `spawn_worker` 与终态 `Returned`；E3 专精 `CreateBot` 权限边界；E4 非代码决议采纳与正交 `CompletionKind`；E5 终态注意力闭环；E6 上游信任污点；E7 仓库实例身份与挂载代际。v2.1 不新增 crate（保持 6 个），不新增 `WorkState`。本文用 `[v2.1 · Fxx]` 标注每处修订对应的裁决条目。  
**核心设计哲学**：组合大于创新（Composition over Invention）｜微内核控制面解耦｜先形式化证核、后编码实现｜可插拔轻量沙箱｜极简成熟组件拼装  
**核心技术底座**：Rust（微内核调度、权限格与凭证 Typestate）+ Quint / TLC / Kani / `proptest`（形式化验证与运行迹精化）+ 进程外协议插件（JSON-RPC / MCP / ACP）+ 可插拔三层轻量沙箱（参考 Orca / T3 Code）

---

# 一、设计初衷、产品定位与核心边界

## 1.1 背景痛点与选型取舍

当前主流多 Agent 编程工作台呈现两极分化，同时在轻量隔离工程上提供了可复用的成熟范式：

- **重型智能体 IDE（如 Orca）**：验证了异步后台隔离工作区创建、远端/Docker 沙箱中继、按工作区隔离的服务预览实例（Compose/动态端口）与逐行 Diff 审阅闭环；但内置完整编辑器与浏览器调试器，单人多任务并行时过于厚重。
- **商业闭源调度台（如 Mira）**：验证了多开热池、跨会话上下文联动与“待你拍板”集中审批体验，但核心闭源，对私有代码库与自建 API 链路存在信任与定制顾虑。
- **轻量开源控制面（如 T3 Code / Paseo / Google Antigravity / AWS Kiro）**：验证了 BYOS 控制面与执行引擎解耦、APFS CoW 快速克隆、本地/远端/容器可插拔执行模式、权限与交互双轴分离、结构化交付物（Artifact）驱动审阅以及 Spec-First 状态门禁。

本项目组合上述成熟范式与开源组件，构建一套**轻量、透明、先经严格形式化证核再进入编码实现的多 Agent 协作编排 ADE（Agentic Development Environment）**。

## 1.2 架构铁律：“三做”与“三不做”

- **坚决不做（微内核反膨胀边界）**：
  1. **不重造大模型推理循环**：单 Agent 内部上下文压缩、Prompt 组装、Tool Call 循环及内层 Shell 拦截完全委托给外部成熟 CLI（Claude Code、Codex、Gemini CLI 等）。
  2. **不内置重型代码编辑器与内置浏览器**：ADE 内部仅提供只读语法高亮与 Git Diff 预览；人工改码一键拉起外部编辑器（VS Code 等）。
  3. **不把外围政策与视图塞入微内核**：多视图前端矩阵与组件库选型移出内核规约；包管理器缓存/端口/Docker 编排、CLI 错误文本解析、热点预测、Flaky 历史统计、竞速评分器与脱敏正则规则包一律外置为插件或扩展文档。
- **核心聚焦（三做）**：
  1. **双层工单与多 Bot 拓扑编排**：`WorkItem` / `Attempt` 解耦、DAG 守卫与失败传播、外部工单 JSON-RPC 连接器与带信任传播的只读黑板接力。
  2. **物理隔离、可插拔轻量沙箱与分级权限门禁**：按 Attempt 独立 `GIT_DIR` + 内核私有集成仓、三层可插拔 `SandboxProvider`、L0 三分授权（含 Phase 1 原生 `ScopedGrant`）、两阶段外部效果账本与独立认证裁决通道。
  3. **可证伪形式化验证与非干扰只读投影**：动工前通过 Quint + TLC + Kani + `proptest` 验证 `M1~M5` 正交模型与 `G1~G10` 门禁，并通过 Rust JSONL 运行迹与模型自动精化对齐（Trace Validation）。

---

# 二、人机协作物理差异与多 Agent 协作拓扑模型

## 2.1 五大本质差异及 v2.0 架构推论

1. **记忆传递特性**：严禁多 Bot 自由群聊同步状态。跨 Bot 协作唯一媒介是**不可覆盖、带内容哈希、由内核计算来源与最低信任级别（`trust`）的结构化交付物（Artifact）**。
2. **执行速率与犯错分布**：Agent 工具调用极快且无全局破坏直觉，工作区物理隔离（独立 `GIT_DIR` + 私有集成仓）、内核托管重负载信号量（配合 OS 资源配额）与客观验收门禁（内核沙箱亲自执行）必须下沉为内核硬约束。
3. **并发弹性**：将**工单意图（`WorkItem`）与执行尝试（`Attempt`）严格建模为两层 `1 : N` 状态机**，在末端按 `(RepoId, TargetRef)` 设立串行合并队列与唯一赢家选择机制。
4. **权责归属**：人类程序员是唯一担责主体。外部平台令牌不注入 Bot 进程；高危副作用只能由 Bot 提交动作意图，**经认证的人类仲裁通道**（或有效 `ScopedGrant`）授权后，由内核从冻结内容代执行，并写入两阶段效果账本。`[v2.2 · B42]` 每个受控高危效果恰好有 1 个授权来源：`Token`、`Grant`、`Rule`、`AutoMerge`（T4 第 1 式）。`Rule` 和 `AutoMerge` 两类来源只能由人类经 `AmendPolicy` 预先开启。
5. **阻塞代价（v2.0 修正）**：**废弃“零损耗序列化挂起黑盒 CLI 进程内工具调用”的不实假设**。改用**回合边界冻结 + 内核代执行 `ActionManifest`**：触发需审批动作时，内核立即向 CLI 返回受理号并要求结束当前回合，随即释放执行槽位；批准后由内核从冻结 `tree_oid` 物化只读副本代执行，结果在下一回合注入。

## 2.2 三种标准协作拓扑（约束加固）

- **拓扑 A：Spec-First 异构流水线（Pipeline）**：规划 Bot 产出 `Plan Artifact`（继承上游最低信任级别）→（可选人类拍板）→ 编码 Bot 绑定独立隔离工作区产出变更集 → **内核在无凭据沙箱中亲自执行验证并构造 `VerifiedCandidate`** → 审查 Bot 只读评审（结论仅作参考，不替代验证门禁）→ 合并队列条件更新推进目标引用。
- **拓扑 B：父子层级委派树（Hierarchical Delegation）**：主控 Bot 派生子任务须满足四条硬约束：① 无环父指针（发布后不可改写）；② 深度 `depth ≤ D_max`；③ 根工单**总派生预算 `TotalSpawns(root) ≤ IssuedSpawnBudget(root)`**（原子扣减，不可通过新建 Attempt 重置；`[v2.2 · B44]` `IssuedSpawnBudget = InitialSpawnBudget + Σ 经认证的人类补充量`）；④ 有效权限**实时与父级求交** `EffectiveCap(child) = LocalCap ⊓ EffectiveCap(parent) ⊓ ResourceBound`。父任务进入 `WaitingChildren` 时必须释放执行槽位，严禁持槽等待。
  - **`[v2.1 · F05]` `spawn_worker` 是单一原子跃迁**。内核在同一事务内完成以下 4 件事：① 分配子尝试；② 扣减根工单派生预算；③ 父尝试转入 `WaitingChildren` 并释放执行槽位；④ 作废父尝试当前回合的执行令牌。父尝试本回合以 `TurnOutcome::Yielded` 结束。宿主收到 `Yielded` 后不得继续执行同一批次的后续工具调用，也不得触发 `record_candidate_diff_and_attention`。
  - **`[v2.2 · B02]` `spawn_workers(k)` `[P0-前置锁定]`**。`spawn_worker` 推广为 `spawn_workers(k)`，`spawn_worker` 等于 `k = 1` 的情形。它是单一事务，前置条件是 `1 ≤ k ≤ remaining_spawn_budget` 且 `depth(a) < D_max`。事务创建 `k` 个子尝试，扣减派生预算 `k`，为子尝试获取或排队执行槽位，父尝试转入 `WaitingChildren` 并释放执行槽位，作废父尝试当前回合的执行令牌。任一前置条件不成立时，整笔事务不生效，子尝试数为 0。父尝试本回合以 `TurnOutcome::Yield { waiting_on: Children }` 结束。v2.1 的 `TurnOutcome::Yielded` 是它的旧名（域 1）。
  - **`[v2.1 · F06]` Worker 不变量**。若尝试 `a` 有父尝试（记作 `Child(a)`），则以下 3 条恒成立：① `Work(a) = Work(parent(a))`；② `state(a) ∉ {Verifying, ReadyToMerge, Integrating, Integrated}`；③ `winner(Work(a)) ≠ a`。子尝试不进入合并管线，也不作为对比候选。子尝试正常结束时进入终态 `Returned`，并且必须携带有效的返回证据。子尝试的输出只能以 `Artifact` 形式交给父尝试，内核不向父尝试转交原始文本。
  - **`[v2.1 · F04]` 父尝试唤醒守卫**。`resume_parent_from_children` 在单一事务内检查以下全部条件，任一条件不成立就拒绝唤醒：① `[v2.2 · B03]` 同一委派代际 `delegation_gen` 下的每个子尝试是终态，或者处于 `WaitingHuman(Interrupted(i))`；② 没有未确认停止的子物理写者；③ 父工单仍活跃，且依赖全部 `Succeeded`，且 `accepted_revision` 未变；④ 父尝试持有有效租约，或者内核能安全重新获取租约；⑤ 有空闲执行槽位，且根工单预算未耗尽；⑥ 宿主未崩溃，父工单未取消，父工单没有赢家。`[v2.2 · B03]` 其余 5 条不变。父尝试被唤醒后读到每个中断子尝试的 `InterruptionFact`，然后决定续接、放弃、重新派生或请示人类（域 8 中断契约）。
  - **`[v2.1 · F06]` 预算耗尽时的拒绝策略**。派生预算不足时，`spawn_worker` 和 `spawn_workers(k)` 返回显式错误 `SpawnBudgetExhausted`，父尝试保持 `Executing`。阻塞式调用与非阻塞式调用使用同一条拒绝规则。
  - **`[v2.1 · F07]` 专精 Bot 的有效权限**。`CreateBot` 创建的专精 Bot `s` 满足 `EffectiveCap(s) = Requested ⊓ SettingsFloor ⊓ EffectiveCap(creator) ⊓ ResourceBound`，沙箱档位满足 `tier(s) = max(requested, tier(creator), settings_default)`。详见域 5。
- **拓扑 C：同题多开竞速（Best-of-N Racing）**：同一 `WorkItem` 在目标 `(RepoId, TargetRef)` 下最多允许一个赢家 `winner_attempt_id` 被采纳。选定赢家、撤销其他候选合并资格及持久化选择结果须构成原子条件更新；禁止双重合入，对已分发的不可逆副作用按 T8 对账。自动择优评分器外置为 `[P2-后置扩展]`。
  - **`[v2.1 · F10]` 唯一胜出仲裁器**。合并路径（`MergeQueue`）和非代码采纳路径（`adopt_attempt`）共用同一个权威胜出状态。内核在同一事务内同步写入 `WorkItemRecord.winner_attempt_id` 与 `MergeQueue.winners`。存在未决 Git CAS 时，内核拒绝任何采纳决议。崩溃恢复时，内核先对账 Git CAS，再开放采纳决议。赢家提交后，内核拒绝同工单其他尝试的陈旧回调。
  - **`[v2.1 · E4]` 完成种类**。工单成功时，内核记录 `CompletionKind`：`VerifiedMerge`（经验证合并胜出）或者 `NonCodeDecision`（非代码决议被采纳）。v2.1 不新增 `WorkState::Adopted`，两种完成方式都落在 `WorkState::Succeeded`。

---

# 三、全量需求闭环审计与九大正交原语域

系统全量核心需求收敛为**三大平面、九大正交原语域**。域间仅通过不可变 ID、封闭代数事件与受控凭证契约交互。文中每项改动均按 `AGENTS.md` 标注 `[P0-前置锁定]` / `[P1-预留锚点]` / `[P2-后置扩展]`。

## 平面一：控制与编排面（Control & Orchestration Plane）

### 域 1：意图与工单域（Intent & WorkItem Domain）

- **双层状态与仓库身份 `[P0-前置锁定]`**：
  - 统一使用 `(RepoId, TargetRef)` 标识合并目标，废弃单仓单分支隐含假设。
  - `WorkItem` 维护 `work_item_id`、`repo_id`、`target_ref`、`accepted_revision`、`accepted_payload_hash`、`dependencies`、`priority`、`winner_attempt_id: Option<AttemptId>` 与 `sync_cursor(provider, external_id, remote_revision)`。
  - **DAG 守卫**：仅当 `∀d ∈ Deps(w): Work[d].state == Succeeded`（严格区分成功/失败/取消）且 `a.spec_revision == Work[w].accepted_revision` 时允许启动；依赖同步入口强制环检测；上游失败/取消或检测到环时发出 `DependencyUnsatisfiable` 传播至下游并推送收件箱，杜绝永久 `Blocked`。
  - **规格冻结与漂移**：执行锁定到分诊时的 `accepted_revision` 与内容哈希；外部修改触发 `ExternalSpecDrifted`，禁止静默覆盖当前 Attempt 输入，并使挂起中的旧审批请求失效。
  - **`[v2.1 · E4]` 完成种类 `CompletionKind`**：`WorkItem` 新增字段 `completion_kind: Option<CompletionKind>`，取值 `VerifiedMerge | NonCodeDecision`。内核保证 `Work[w].state = Succeeded ⇔ Work[w].completion_kind ≠ None`。DAG 守卫不变：下游只检查 `Succeeded`，不区分完成种类，所以被采纳的非代码工单同样解除下游阻塞。
- **`[v2.1 · F01~F03]` 崩溃安全的延迟 DAG 启动 `[P0-前置锁定]`**：
  - **原子创建（F02）**：内核提供单一入口 `create_work_item_with_deferred_launch`。该入口在同一事务内写入 4 项：`WorkItem`、初始 `spawn_budget`、已接受输入的摘要、`deferred_launches(phase = Pending)`。内核不提供"先 `create_work_item`、后 `record_deferred_launch`"的两步写法。事件流持久记录初始预算和 `verify_recipe` 摘要，回放时按记录值精确恢复。
  - **逻辑认领（F01、F02）**：`claim_deferred_launch(w)` 是单一事务。前置条件是 `phase(w) = Pending`，且 `w` 在认领瞬间可运行（依赖全部 `Succeeded` 且 `accepted_revision` 未变），且 `1 ≤ candidate_count ≤ remaining_budget`。事务只做 3 件事：创建 `candidate_count` 个 `Queued` 尝试、扣减预算、置 `phase = Launched(attempt_ids)`。事务不启动物理进程。存在未决延迟启动的工单，内核拒绝普通 `spawn_attempt`。
  - **物理派发与恢复（F01）**：物理派发在认领事务提交之后进行。`Queued` 不代表"从未持有过租约或进程"。崩溃恢复时，内核对每个 `Launched` 记录里的尝试对账 3 项：工作区身份、租约代际、物理进程状态。只有确证"无租约且无进程"的 `Queued` 尝试才会被重新派发。对账结果有歧义的尝试进入 `Quarantined` 或 `WaitingHuman`，并推送收件箱。
  - **取消**：上游失败、上游取消或人工取消时，`phase` 由 `Pending` 转为 `Cancelled`。`Launched` 与 `Cancelled` 都是不可逆相位。
  - **创建期信任（F13）**：创建工单时，内核校验每个依赖已存在、依赖在工单之前创建、依赖图无环，然后计算 `creation_trust(w) = min(declared_trust(w), min_{d ∈ deps(w)} creation_trust(d))`。`creation_trust` 写入后不可修改。
  - **宿主边界（H01）**：Prompt 拼装、Bot 名称解析、自动评审偏好留在宿主层。内核只保存不透明摘要和绑定关系。
  - **`[v2.2 · B06]` 模型生成提示词的信任上限**：工单提示词由模型生成时，`declared_trust(w) ≤ InternalDerived`。创建请求缺少信任字段时，内核取 `UntrustedExternal`。所有创建入口（含自动派发）调用同一个信任计算函数。自动派发的工单信任不得为 `HumanAuthored`。
- **`[v2.2 · B04]` 回合结果 `TurnOutcome` `[P0-前置锁定]`**：
  - 每回合结束时，模型申报 1 个 `TurnOutcome`。取值是封闭的 4 种：

    ```text
    TurnOutcome = AskHuman { question, options: Vec<AskOption>, recommended: Option<OptionId> }
                | Complete { kind: NonCode | CodeCandidate }
                | Continue
                | Yield { waiting_on: Children | Teammate }
    AskOption   = { id: OptionId, label, effect: Option<String>, future_tradeoff: Option<String> }
    ```

  - 缺省值是 `AskHuman`。模型没有申报、申报非法、或者申报的守卫不成立时，内核把结果按 `AskHuman` 处理，并写明原因。v2.1 的「回合结束且未命中受保护路径时无条件 `Executing → WaitingHuman(Approval)`」由本条替换。命中受保护路径的分支保留。
  - `Yield` 必须绑定 3 项：真实存在的等待对象（同代际的子尝试，或 1 次未完结的 `ask_teammate` 调用）、该对象的代际、等待期限。3 项缺任一项时，内核拒绝 `Yield`。期限到达时，内核唤醒该尝试或者把它升级到收件箱（T5）。
  - `Continue` 由 `Policy(ContinueTurn)` 放行。前置条件是 `autonomy.auto_continue = true`，且 `ExecutionTrust(a) ≥ InternalDerived`，且根预算预留成功（域 6）。
  - `Complete { NonCode }` 按 T1.5 判定（域 7 F09）。`Complete { CodeCandidate }` 进入验证与合并管线（域 7）。
  - **内核强制转 `AskHuman` 的 5 种情形**：① 命中受保护路径；② `ExecutionTrust(a) = UntrustedExternal` 且本回合要执行任何 `Policy` 签发动作；③ 任一预算耗尽；④ 存在 `Unknown` 效果；⑤ 工单有 ≥ 2 个候选需要择一。模型不能跳过这 5 种情形，软偏好也不能改变它们（域 5 R4）。
  - 内核的任何守卫都不读取 `question` 和 `options` 的文本（T4.6 c）。`[P1-预留锚点]` 选项条数与各字段长度是协议尺寸。超限的申报在解码层被拒绝，不得截断。
- **`[v2.2 · B05]` 派发来源 `DispatchOrigin` `[P0-前置锁定]`**：
  - `WorkItem` 新增字段 `dispatch_origin: Option<DispatchOrigin>`，创建后不可修改。

    ```text
    DispatchOrigin { plan_id, owner_bot_id, owner_work_item_id?, origin_command_id, plan_digest }
    ```

  - `dispatch_origin = None` 的工单没有派发归属者。归属判定 `Owns` 见域 8 中断契约第 4 条。
  - 计划被接受时，内核写入 `DispatchPlanAccepted { plan_id, plan_digest, origin_command_id, plan_budget }`。主体是 `Human`（人类确认了计划）或者 `Policy(DispatchApprovedPlan)`（自动派发）。
- **外部回写幂等与冲突语义 `[P0-前置锁定]`**：
  - 废弃易吞掉 A→B→A 往返切换的 `hash(work_item_id, target_state, revision)`；改用稳定逻辑操作 `LogicalOperation(provider, account_scope, external_id, operation_id, operation_kind, payload_digest, expected_remote_revision)`。
  - 同键重试沿用 `operation_id`，同键异参必须拒绝。回执严格区分四态：`Applied(receipt)`、`AlreadyApplied(receipt)`、`Conflict`、`Unknown`。记录回写后返回的新 `remote_revision` 以识别自身回声，避免误触发漂移事件。
- **协议收敛与跨仓锚点 `[P1-预留锚点]`**：
  - **删除**原 §5.2 与 §6.1 重复的 `TicketConnector` Rust Trait（含 `&'static str` 动态插件不兼容问题），统一收敛为进程外 JSON-RPC 2.0 Schema + `protocol_version`；连接器握手须声明是否支持幂等键、结果查询与条件更新（`A15`）。
  - 数据模型预留 `ChangeSet { members }`（v2.0 长度限定为 `1`）；跨仓协同合入与补偿 SAGA 由外部编排器实现（`[P2-后置扩展]`）。

### 域 2：隔离空间与租约域（Workspace & Lease Domain）

- **独立 `GIT_DIR` 与内核私有集成仓（参考 Orca / T3 Code）`[P0-前置锁定]`**：
  - **弃用共享主仓 `.git` 元数据的标准 `git worktree`**，彻底切断 Bot 写入 `core.fsmonitor`、`core.sshCommand`、`filter.*`、`refs/heads/*` 或 `refs/stash` 触发宿主 RCE 或绕过合并队列的通道。
  - **按平台最优对象复用策略**（异步后台创建，不阻塞 UI）：
    1. **首选（CoW 文件系统：macOS APFS、Linux btrfs/xfs）**：执行独立 `GIT_DIR` 的 CoW reflink 克隆 / `git clone --local --no-hardlinks`，兼顾秒级冷启动、极低磁盘开销与彻底物理隔离（无悬空对象风险，主仓可正常 `git gc`）。
    2. **回退（非 CoW 大仓 / Windows NTFS）**：采用只读 `objects/info/alternates` 对象共享并**禁用主仓自动 `gc`/repack**，或回退硬链接/拷贝克隆。
  - **内核私有集成仓**：合并队列在 Bot 不可见的私有集成仓拉取对象并开启校验；所有内核 Git 命令强制设置 `GIT_CONFIG_NOSYSTEM=1`、只加载内核自有只读配置，硬禁用 hooks、`fsmonitor`、`sshCommand`、外部 diff 与 `filter.*`。
  - **Git 子模块 `[P1-预留锚点]`**：首期显式检测 `.gitmodules` / 子模块并 fail-fast 拒绝（禁止静默使用 `--force` 清理）。
- **`[v2.1 · F14]` 仓库实例身份与挂载代际 `[P0-前置锁定]`**：
  - **`repo_instance_id`**：128 位句柄，由 CSPRNG 生成。内核在首次挂载仓库时把它写入 WAL 的 `kernel_meta`，并绑定物理仓库身份。之后每次挂载，内核先比对物理身份。物理身份不匹配时内核拒绝挂载。该检查拦截两类情况：卸载后符号链接被改绑到另一个仓库；WAL 文件被拷贝到另一个仓库。
  - **`mount_generation`**：单调递增的代际。每次进程启动或每次挂载，内核把它加 1。该代际拦截跨重挂载的陈旧请求。
  - 每个变更型 Arbiter 接口的绑定规则见域 5。
- **租约主体、物理身份与安全 GC `[P0-前置锁定]`**：
  - 租约绑定 `Lease { repo_id, workspace_id, physical_identity, holder: Principal, generation, epoch }`，其中 `Principal = Human(UserId) | Attempt(AttemptId) | Kernel | Connector(ConnectorId) | Policy(PolicyDecisionKind)`。
  - **`[v2.2 · B07]`** `Policy(PolicyDecisionKind)` 是 v2.2 新增的主体，`PolicyDecisionKind` 的封闭取值见域 5。`Policy` 不得持有租约，不得成为物理写者。`Lease.holder` 的合法取值仍然只有 `Human`、`Attempt`、`Kernel`、`Connector`，由类型保证（`trybuild` 拒绝 `Policy` 持租约）。
  - 人类点击“在外部编辑器中打开”显式区分**只读查看**与**回合边界接管**；归还时生成 `HumanEdit` 交付物并注入下一回合。
  - **`[v2.2 · B09]`** `TakeOverWorkspace` 和 `open_editor` 只接收 `ArbiterChannelEvidence`（域 5）。请求体的 `human_id` 字段删除。请求体自带人名时，内核拒绝请求。
  - **`[v2.2 · B08]` `.git/**` 只读**：`.git/**` 属于受保护路径集（域 5），并且由沙箱以只读方式强制（强制能力 `git_dir_readonly`，域 3）。Bot 的提交由内核代执行。打开外部编辑器之前，内核用自有模板重建该工作区的 `.git/config` 和 hooks。被 Git 忽略的文件同样经过受保护路径检查。每回合边界比对工作树 `tree_oid`，无主变动发出 `ForeignWriteDetected` 并使受影响的待批证据失效。
  - 工作空间完整状态：`Absent | Provisioning | Idle | Leased | Revoking | Retained | Reclaiming | Deleting | Quarantined`。`Revoking`/`Reclaiming`/`Deleting`/`Quarantined` 态禁止重新授权。
  - **`[v2.2 · B10]` 中断现场保留**：尝试进入 `WaitingHuman(Interrupted(i))` 时，它的工作区在同一事务内转入 `Retained`，内核把含未跟踪文件的现场写入私有引用（`InterruptionFact.workspace.snapshot_ref`）。尝试处于该状态期间，内核禁止对这个工作区执行 GC，工作树、快照、`SessionRef` 三者都必须保留。续接（`ResumeInterrupted`）时，内核先确认旧物理写者已停，再重新授予租约（代际递增，T2）。
  - **GC 安全铁律**：终态且 `active_lease_count == 0` 且确认无存活/待定物理写者，**GC 前必须把含未跟踪文件的现场快照写入内核私有引用（失败即禁删）**；进入 `Deleting` 时原子冻结 `generation` 与物理对象身份防重用竞态。Windows 遇编辑器/杀软占句柄时先原子改名入隔离区（`Reclaiming`）再退避重试，完成前禁止复用 `workspace_id`。
- **锁收窄、监听降级、环境供给与磁盘水位 `[P1-预留锚点]`**：
  - 仓库锁细化为 `GitOpClass { SharedMeta, WorktreeLocal, ReadOnly }`；只读命令强制 `--no-optional-locks`，禁用自动 `gc`，对外部 Git 客户端导致的瞬时锁忙做有界重试。
  - **`notify` 降级为“脏提示”**：排除依赖目录与真实 Git 元数据目录，溢出即标脏全量扫描；权威快照以临时索引生成的 `tree_oid` 为准。
  - **外置 `WorkspaceProvisioner` + `ProvisionReceipt`**：包管理器缓存、端口段、`COMPOSE_PROJECT_NAME`、短路径 socket（规避 macOS 104B / Linux 108B 上限）与数据库隔离交由外置供给器执行，**严禁共享可写构建产物（如 Cargo `target/`），pnpm/uv 使用 clone/copy 导入防硬链接交叉污染**。
  - 预留磁盘低/危急水位策略（低水位停建新工作区、危急水位停全部运行中 Attempt）。

### 域 6：配额预算、并发信号量与熔断域（Budget, Quota & Circuit Breaker Domain）

- **多维单调预算与总派生上限 `[P0-前置锁定]`**：
  - 单次 `Attempt` 绑定 `max_turns`、`max_consecutive_failures`、`active_wall_timeout_ms`（**仅累计活跃执行时间，扣除人类等待与冷却时长**）、`max_cooldown_retries` 与**绝对冷却期限**（防止持续 429 在 `Executing ↔ Cooldown` 无限震荡）。`[v2.2 · B11]` Token 上限由 v2.1 的「可选」改为根预算的必填分量。
  - 根工单绑定 `InitialSpawnBudget`，子任务派生与预算划扣原子发生。预算耗尽必须转入 `WaitingHuman` 并推送收件箱，严禁静默卡死。
  - **`[v2.2 · B11]` 根预算 `RootBudget`**：根工单的预算是 5 个分量 `RootBudget { turns, tokens, active_wall_ms, spawns, teammate_calls }`，`tokens` 必填。`spawns` 的初值就是 `InitialSpawnBudget`。5 个分量的作用域是根工单整棵尝试树，包含子尝试、评审回合、队友应答回合、续接回合。规则如下：
    1. **预留**：内核准入 1 个回合之前，在准入事务内扣减 `turns` 1 次，并按该回合的上限预留 `tokens` 和 `active_wall_ms`。预留不足时，内核不启动回合。
    2. **结算**：回合结束后，内核按实际用量结算，退回未用的预留额。驱动没有上报用量时，内核按预留额全额扣减。
    3. **墙钟**：回合的活跃墙钟到达预留值时，内核终止该回合的进程。
    4. **并发**：并发 `k` 个子尝试时，每个分量恒非负（T6、T6.3）。
    5. 内核不限制 CLI 回合内部的工具调用次数（§1.2「三不做」第 1 条）。回合内的活锁由第 1、3 条承担。
  - **`[v2.2 · B12]` 预算补充**：只有 `Human` 能补充预算。每笔补充绑定 1 条经认证的 Arbiter 命令和 1 个根工单，内核按 `command_id` 去重，同一命令至多充值 1 次。崩溃恢复之后，可用预算不超过已持久的值或已对账的值（T6.3 e、f）。`Policy`、`Kernel`、`Attempt` 都不能补充预算。
  - **`[v2.2 · B13]` 计划级总额**：由同一个派发计划（同一 `plan_id`）创建的全部根工单，`RootBudget` 逐分量之和不超过该计划被接受时的 `root_budget_default`（记入 `DispatchPlanAccepted.plan_budget`）。新建根工单不重置这个总额。
  - **`[v2.2 · B14]` 无进展判定**：连续 2 个自主回合结束时 `tree_oid` 相同，并且没有发布新摘要的交付物，计 1 次失败，计入 `max_consecutive_failures`。两种内容交替写入不重置 `turns`，这类轨迹仍在 `turns` 耗尽时终止。
  - **`[v2.2 · B15]` 冷却耗尽转中断**：`max_cooldown_retries` 或绝对冷却期限耗尽后，尝试进入 `WaitingHuman(Interrupted(i))`，不进入 `Failed`。`Cooldown` 本身保持 v2.1 语义：它是适配器请求的传输层退避，有次数上限和绝对期限。v4 不再产生 `WaitReason::RateLimitExhausted`，该取值只用于读取 v3 历史。
  - **`[v2.1 · F02、F05]`** 三类操作共用同一份根预算，并且都在各自的事务内原子扣减：`spawn_attempt`、`spawn_worker`、`claim_deferred_launch`。`claim_deferred_launch` 一次扣减 `candidate_count`。
  - **`[v2.1 · F04]`** 父尝试被唤醒时重新占用 1 个执行槽位。内核在唤醒事务内检查空闲槽位，全局并发数恒不超过槽位上限（T6.2）。
- **死锁免疫与重型许可账本 `[P0-前置锁定]`**：
  - **等待态释放执行槽位**：处于 `WaitingChildren`、`WaitingHuman`、`Cooldown` 的任务必须立即归还执行槽位。
  - **全局资源获取全序**：至少满足 `WorkspaceLease < HeavyPermit`；禁止持 `HeavyPermit` 等待 `WorkspaceLease`；持 Git 共享元数据锁区间禁止等待外部 CLI、人工审批、重载许可或网络响应。
  - **监督者持有 `HeavyReservation` 账本**：`HeavyPhase = Reserved | Starting | Running | Stopping | ConfirmedStopped | Unknown`。Future `Drop`/取消仅发送取消意图，**未确认物理进程停止前不得归还许可**；崩溃后先对账再恢复容量，`Unknown` 继续占用保守容量并上报收件箱。
- **黑盒 CLI 边界与合并槽位保留 `[P1-预留锚点]`**：
  - T6 承诺严格收窄至“内核启动与托管的重型操作”；黑盒 CLI 内部子 Shell 触发的构建由 OS 级 cgroup/Job 资源配额约束，不强行拦截内部命令。
  - 合并队列保留至少 `1` 个专用重型验证槽位；排队等待超时独立归类，不计入 `max_consecutive_failures`。
  - CLI 专属错误文本解析与退避曲线下沉至适配器/策略插件（`[P2-后置扩展]`），内核仅消费规范化冷却原因与重试上限。

## 平面二：执行与协同面（Execution & Collaboration Plane）

### 域 3：执行体驱动与协议握手机制域（Actor & Harness Adapter Domain）

- **Driver + Handler 双层非阻塞架构 + 可插拔三层沙箱 `[P0-前置锁定]`**：
  - `HarnessDriver`：封装外部 CLI 拉起、stdio 原始字节帧、**可插拔 `SandboxProvider` 挂载**与跨平台进程树强绑定。
  - **跨平台进程树监督**（明确 `KillRequested ≠ ProcessStopped`）：
    - **Windows**：挂起创建子进程 → 关联无 breakaway 标志的匿名 `JobObject`（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）→ 恢复运行；沙箱默认禁 WMI/计划任务/服务创建。
    - **Linux**：优先 `cgroup v2` 整组终止（辅以 PID namespace）；不将依赖线程生命期的 `PR_SET_PDEATHSIG` 作为主机制。
    - **macOS**：独立轻量监督进程，经匿名管道 EOF 感知内核崩溃并按父子链与工作目录回收。
    - **全平台**：进程身份采用 `(boot_id, pid, start_time)` 防重启后 PID 复用误杀；外部编辑器在 Job/PGID 之外启动。
  - **握手能力上报**：`handshake()` 返回 `protocol_version`、`IsolationCapabilities`（见 §6.2 三层沙箱矩阵）与交互能力位图（`Steer` 回执、取消语义、轮次关联、成本计量单位、限流作用域、`[P1-预留锚点]`）。
  - **`[v2.2 · B16]` 强制能力上报**：`IsolationCapabilities` 必须逐项上报 4 个强制能力位：`network_denied`、`workspace_only_write`、`git_dir_readonly`、`bot_home_readonly`。每个能力位表示「沙箱在 OS 层强制了该限制」，不表示「驱动打算遵守该限制」。内核的所有隔离判定只读取强制能力位，不读取档位标签（§6.2）。驱动上报 `network_denied = false` 时，内核不为该尝试签发或扣减任何 `taint_ack` 授权。
  - **`[v2.2 · B17]` 执行前判定与同对象执行**：每个受控动作在执行之前统一经过 `evaluate_action`（域 5）。内核执行的对象必须是判定时已经打开的同一个对象（文件描述符或句柄），或者是内核私有的只读副本。判定之后可执行文件被替换时，执行失败，内核不执行替换后的文件。
- **带代际与轮次的封闭事件信封 `[P0-前置锁定]`**：
  - 统一修正 v1.0 “文字 6 类 vs Rust 7 类”矛盾，`ActorEvent` 正式包含 **7 类封闭代数事件**：`PlanProposed`、`ProgressUpdated`、`ArtifactEmitted`、`CapabilityRequested`、`ClarificationNeeded`、`RateLimitedOrOffline`、`TurnTerminated`。
  - `ActorHandler::poll_domain_event()` 必须返回 `ActorEventEnvelope`，携带 `(attempt_id, attempt_epoch, turn_id, driver_instance_id, source_seq, caused_by_command, applied_command_seq)`。仅接受匹配当前 `(epoch, turn_id, driver_instance_id)` 且满足去重/顺序要求的帧；旧轮次迟到帧一律拒收。无法可靠关联轮次的黑盒 CLI 须以独立进程实例绑定单轮。
- **`[v2.1 · F05、F08、A04]` 会话绑定的工具调用者 `[P0-前置锁定]`**：
  - `ActorToolCaller` 绑定两项：内核注册的活跃驱动会话、唯一的 `call_id`。内核拒绝重放的 `call_id`，也拒绝来自非活跃会话的调用。
  - 调用者身份只来自 `TurnStartSpec` 显式注入的会话绑定桥接对象 `KernelToolBridge`。内核不从模型参数读取调用者身份。`KernelToolBridge` trait 必须实现 `Debug`，供 `ToolExecutionContext` 使用。
  - 回合结果新增 `TurnOutcome::Yielded`。`spawn_worker` 成功后，宿主以 `Yielded` 结束当前回合（见 §2.2 拓扑 B）。`[v2.2 · B04]` v2.2 把它并入 `TurnOutcome::Yield { waiting_on: Children }`，`TurnOutcome` 的完整定义见域 1。
  - **宿主边界（H02）**：专精 Bot 的人设、技能列表、材料目录管理、持久化提案 UI、MCP stdio 传输留在宿主层。
- **长会话挂起恢复 `[P1-预留锚点]`**：
  - 记录 `SessionRef { harness, cli_version, session_id, last_turn }`。恢复按顺序降级：① 原生会话恢复 → ② 基于规格、最新 Diff 与未决评论冷启动新会话 → ③ 转人工。认证过期归为 `AuthExpired`，不计入失败预算。`[v2.2 · B39]` `ResumeInterrupted` 在原工作区、原会话线程上续接时，按同一个三级顺序恢复会话。

- **`[v2.2 · B19]` 队友咨询 `ask_teammate` `[P1-预留锚点]`**：`ask_teammate(bot_id, question)` 是只读的队友咨询：不创建 `WorkItem`，不克隆工作区，不持有租约，调用深度上限为 1（应答回合内不得调用 `ask_teammate` 和 `spawn_workers`）。应答回合的有效权限是 `ReadOnly ⊓ EffectiveCap(asker) ⊓ EffectiveCap(answerer)`。每次调用扣减 `RootBudget.teammate_calls` 1 次，并扣减应答回合的 `turns` 和 `tokens`。预留字段 `consult_id`。限流和跨仓记忆留待后续。其中 1 句属于 `[P0-前置锁定]`：应答回合不得写持久记忆（域 4）。

### 域 4：交付物与共享黑板域（Artifact & Blackboard Domain）

- **不可覆盖条件发布与信任传播 `[P0-前置锁定]`**：
  - 区分逻辑引用 `ArtifactRef { id, version, content_hash }` 与内容对象 `content_id`。发布采用带 `expected_parent` 的不可覆盖原子插入：同引用同内容幂等确认，同引用异内容返回冲突。
  - 每个 Artifact 由**内核计算并持久化** `producer: Principal`、`derived_from: Vec<ArtifactRef>`、`trust: TrustLevel`（`TrustedKernel | HumanAuthored | InternalDerived | UntrustedExternal`）。派生信任度取全部输入的最低值；**受 `UntrustedExternal` 影响的 Attempt 严禁 `AutoAllow` 出网、依赖安装与受保护路径写入**。
  - **`[v2.1 · F13]` 信任格与运行期降级**：`TrustLevel` 是 4 元全序，`UntrustedExternal < InternalDerived < HumanAuthored < TrustedKernel`。尝试 `a` 在时刻 `t` 的运行期信任定义为 `ExecutionTrust(a, t) = min(creation_trust(work(a)), consumed_artifact_trust(a, t), inherited_execution_trust(a, t))`。其中 `consumed_artifact_trust` 是 `a` 到时刻 `t` 为止消费过的全部 Artifact 的最低信任，`inherited_execution_trust` 是父尝试在派生瞬间的 `ExecutionTrust`。`ExecutionTrust` 随时间单调不升。沙箱准入和 `evaluate_action` 每次都读取当前的 `ExecutionTrust`。尝试消费低信任 Artifact 之后，内核不得沿用消费之前算出的 `AutoAllow` 结论。
  - **`[v2.1 · F06]` 子尝试交接**：子尝试的输出只能发布为 Artifact，父尝试通过 `ArtifactRef` 读取。子尝试的 Artifact 信任度不高于子尝试当时的 `ExecutionTrust`。
  - **`[v2.1 · F08]` 专精材料是不可信数据**：专精 Bot 的人设、指令、技能、参考材料一律按受污染数据（tainted data）处理，它们不能提升任何尝试的信任度。
  - **`[v2.2 · B18]` 记忆与应答计入信任折叠**：
    1. `ExecutionTrust` 的折叠输入在 v2.1 的 3 项之外增加 3 项：注入本尝试提示词的每条持久记忆的 `trust`；本尝试读取的每条 `ask_teammate` 应答的信任；续接时归属者附带文本的信任。`ExecutionTrust` 取全部输入的最低值，仍然单调不升。
    2. 每条持久记忆必须持久记录 2 个字段：`trust` 和来源尝试 `source_attempt_id`。记忆的 `trust` 不高于写入它的尝试当时的 `ExecutionTrust`。没有这 2 个字段的历史记忆按 `UntrustedExternal` 处理。
    3. `ExecutionTrust(a) = UntrustedExternal` 的尝试（下称污点尝试）不得写 Bot 主目录和技能目录（强制能力 `bot_home_readonly`），内核丢弃它输出的 `<tomo_memory>` 内容。
    4. `ask_teammate` 应答文本的信任是 `min(ExecutionTrust(asker), 应答回合读取内容的最低信任)`。应答回合不得写持久记忆，提问方是否为污点尝试都一样。
- **墓碑删除与补丁禁改写铁律 `[P0-前置锁定]`**：
  - 允许带审计记录的墓碑删除以清理误入密钥或超额空间；T3 收敛为“对象存在期间内容映射恒定不变”。
  - **补丁类 Artifact 严禁脱敏改写**：检测命中敏感特征时执行“隔离并上报收件箱”，绝不将代码文本替换为 `[REDACTED]` 破坏补丁可用性。

### 域 7：分支集成与合并队列域（Integration & Merge Queue Domain）

- **强制内核沙箱验证与四值结果 `[P0-前置锁定]`**：
  - **废除任何零验证合入路径**：每次合入（无论目标分支是否前进）必须经由内核在**无凭据、默认断网、不挂载 Bot 可写缓存**的沙箱中亲自执行验证。验证命令取自目标分支基线或仓库外配置，严禁取自候选变更。
  - 验证结果采用四值枚举 `VerifyOutcome = Passed | Failed | Flaky | InfraError`。仅 `Passed` 可由合并仲裁器构造私有字段 `VerifiedCandidate { repo, target_ref, base_oid, head_oid, tree_oid, recipe_hash, policy_deps, verification_env_id, evidence_ref }`（`[v2.2 · B25]` 原 `policy_revision` 字段改为 `policy_deps`，依赖键是 `Protected` 和 `Recipe(target_ref)`，见域 5）；`Flaky` 与 `InfraError` **禁止自动唤醒 Bot 改代码**。用例数减少、新增 `skip` 或测试配置变动强制人工审阅。
  - Bot 自行产出的 `TestReport Artifact` 与审查 Bot 结论仅作辅助参考，不赋予合并资格。
- **`[v2.1 · F09~F11]` 非代码决议采纳 `[P0-前置锁定]`**：
  - **适用范围**：尝试的结论不含代码变更（例如调研结论、方案选择）时，人类可以通过认证裁决通道采纳该尝试。采纳使工单进入 `Succeeded`，`completion_kind = NonCodeDecision`，并且不经过合并队列。
  - **空增量证明（F09）**：采纳必须持有内核签发的 `NonCodeDecisionProof`。该证明绑定 5 项：① 内核实际计算的 `tree_oid(candidate) == tree_oid(base)`（比较树哈希，不比较 commit OID）；② 工作区代际；③ 尝试修订号；④ 干净快照（工作区没有未追踪文件和未提交改动）；⑤ `[v2.2 · B24]` 完结权威 `NonCodeAuthority = HumanAdoptionProof | PolicyNonCodeProof`。`HumanAdoptionProof` 是经认证的人工决议（v2.1 的原第 ⑤ 项）。`PolicyNonCodeProof` 是 `PolicyDecisionProof(CompleteNonCode)`，它成立的全部条件见 T1.5。两条路径共用前 4 项物理事实验证和同一个原子提交，单候选检查与胜出写入在同一事务内。经 `PolicyNonCodeProof` 完结的工单，产出的交付物信任 `≤ InternalDerived`。候选存在任何内容变更（包括未追踪的脏文件）时，内核返回 `AdoptionRequiresVerifiedMerge`，该尝试只能走验证合并路径。
  - **采纳资格**：被采纳的尝试必须是根尝试（没有父尝试）。子尝试不能被采纳（T1.3）。
  - **零引用变更（F11）**：`adopt_attempt` 不改动权威引用，也不向合并日志追加记录：`HEAD_post = HEAD_pre ∧ mergeLog_post = mergeLog_pre`。
  - **引用变更唯一入口（F11）**：内核对权威引用的每一次变更都是一次验证合并步：`KernelRefMutation ⇒ VerifiedMergeStep ∧ HEAD_pre = proof.base ∧ HEAD_post = proof.candidate ∧ TreeOf(HEAD_post) = proof.tree ∧ outcome = Passed`。形式化模型直接建模权威 `HEAD`（commit OID）和 `mergeLog`，并把 commit OID 与 tree OID 建模为两个不同的量。
  - **唯一胜出（F10）**：见 §2.2 拓扑 C。
- **CAS 线性化、防饿死与扩展锚点 `[P0-前置锁定]` / `[P1-预留锚点]`**：
  - 明确权威引用（远端为权威时须远端条件更新成功方可记 `Integrated`）。合并线性化点为权威引用条件更新成功瞬间，满足 `old_oid == HEAD_pre(target_ref) == proof.base_oid` 且 `new_oid == proof.candidate_oid`（候选/基线/策略/环境任一变更即失效；`[v2.2 · B25、B46]` 其中「策略变更」的判定是 `Valid(proof, P)`，只有 `Protected` 节或 `Recipe(target_ref)` 节变更才使已验证候选失效）。
  - 按 `(RepoId, TargetRef)` 维护串行合并队列：**队首持有集成权**直至成功、失败或超期（禁止后到短候选无限超车）；重验消耗**独立集成预算**与绝对期限，耗尽转入 `WaitingHuman(ReverifyExhausted | MergeConflict)`。`[v2.2 · B25]` 策略变更不重置独立集成预算和绝对期限。策略连续变化导致重验耗尽时，尝试进入 `WaitingHuman(ReverifyExhausted)`，满足 T5 第 2 式的 `MergeDecisionVisible`。
  - `[P1-预留锚点]` 预留 `IntegrationBackend`（本地引用 / 托管平台 PR 与合并队列）、`batch_id`/`speculative_base`（投机批处理后置）及 `verify_retry_budget`/`baseline_rerun_ref`（自动基线对照复跑后置）。
- **`[v2.2 · B20]` 受保护分支下限与引用规范化 `[P0-前置锁定]`**：
  - 受保护分支集恒包含 3 项：`main`、`master`、仓库当前默认分支。默认分支变化时，内核同步更新集合。`AmendPolicy` 不得把这 3 项移出集合，内核不提供任何解除入口（T7.5 c）。
  - 内核比较引用之前先规范化：解析符号引用，统一大小写，拒绝仅大小写不同的别名（例如 `refs/heads/Main`）。规范化结果记作 `CanonicalTarget`。无法解析的目标按受保护处理。
- **`[v2.2 · B20、B23]` 可选 `AutoMerge` `[P0-前置锁定]`**：
  - `autonomy.auto_merge` 默认 `Off`。人类经 `AmendPolicy` 把它改为 `On { target_patterns }`，该变更需要在场证明。`target_patterns` 匹配受保护分支时，内核返回 `AutoMergeProtectedBranchDenied`。
  - 守卫分 2 个时点：入队时检查 `EligibleAtEnqueue`，权威 CAS 时检查 T7.5（b）的全部合取项。CAS 时的检查是最终守卫，入队时通过不代表 CAS 时通过。
  - `EligibleAtEnqueue` 包含 T7.5（b）的全部条件，另加 1 条：`reviewer_family ≠ author_family`。模型家族未知时视为与作者相同。该条依赖 A17，不属于 CAS 时的安全合取项。
  - 以下任一成立时 `AutoMerge` 不成立，候选进入 `WaitingHuman(Approval)`：① 候选触及验证配方的 `entry_closure`；② 用例数减少；③ 新增 `skip`；④ 测试配置变动；⑤ `protected_hits(candidate) ≠ ∅`。
  - 集成分支合入受保护分支时，内核用受保护分支的配方重新验证，并对累积差异（集成分支相对受保护分支的全部差异）重新计算 `protected_hits`。该合入只能由人类以 `Once` 批准。
  - `AutoMerge` 合并步的执行者记 `Kernel`，授权来源记 `authorization_source = AutoMerge(proof)`。只凭 `principal = Policy` 不能触发合并。
  - `[P2-后置扩展]` 集成分支工作流（`AutoMerge` 合入非受保护的集成分支，人类用 1 次 `Once` 把它合入默认分支）是使用方式，不是内核机制。
- **`[v2.2 · B21]` 持久合并意图 `[P0-前置锁定]`**：
  - 合并协议是 3 步：`DurableMergeIntent → 权威 CAS → 回执与逻辑闭环同事务`。第 3 步在 1 个事务内写入 `MergeReceiptRecorded`、赢家、`Integrated`、`completion_kind`。
  - `DurableMergeIntent` 至少绑定 13 个字段：`merge_operation_id`、`repo_instance_id`、`canonical_target_identity`、`work_item_id`、`attempt_id`、`attempt_epoch`、`old_oid`、`candidate_oid`、`tree_oid`、`verification_context_digest`、`review_proof_digest`、`authorization_source`、`policy_deps`。
  - 崩溃恢复按 4 种情形处理：

    | 情形 | 恢复动作 |
    | :--- | :--- |
    | 能证明 CAS 未执行 | 重新检查全部守卫，然后重试或取消该意图 |
    | 能证明 CAS 已执行，并且对应本次 `merge_operation_id` | 补写回执与逻辑闭环，赢家只记 1 次 |
    | 权威引用已经继续前进 | 按合并日志和对象可达性对账该意图是否曾经生效，然后按前 2 种情形之一处理；无法判定时按第 4 种情形处理 |
    | 无法确认实际推进的归属 | 进入人工对账，推送收件箱 |

  - 内核不得只因为当前 `HEAD` 等于候选 OID 就补造人类授权历史或 `Policy` 授权历史。
- **`[v2.2 · B22]` 评审证明 `ReviewProof` `[P0-前置锁定]`**：
  - `ReviewProof { candidate_oid, tree_oid, base_oid, policy_deps, reviewer_attempt, reviewer_session_id, reviewer_family, verdict, family_evidence? }`。`policy_deps` 的依赖键是 `Protected` 和 `Recipe(target_ref)`。
  - 评审必须在独立的评审会话中产生：`reviewer_attempt ≠ author_attempt`，`reviewer_session_id ≠ author_session_id`，评审会话只读。
  - 3 个 OID 必须与 `VerifiedCandidate` 相同。候选 rebase 之后，旧 `ReviewProof` 失效。
  - 评审结论不替代验证门禁。`[P1-预留锚点]` `family_evidence` 预留给模型家族的可核验证据，本阶段不使用。

## 平面三：治理、持久化与可观测面（Governance, Persistence & Observability Plane）

### 域 5：策略、权限门禁、凭证隔离与裁决认证域（Policy, StopGate, Secret Broker & Auth Domain）

- **能力原子权限格与实时父子棘轮 `[P0-前置锁定]`**：
  - 以完整授权原子 `U = {(operation, resource_scope, constraints)}`（禁止工具/路径/网络各自独立求交后取笛卡尔积）构建幂集格 `CapSet = 𝒫(U)`，满足 `⊑ = ⊆`、`⊓ = ∩`、`⊔ = ∪`、`⊥ = ∅`、`⊤ = U`。
  - 实时有效权限定义为：`EffectiveCap(root, t) = LocalCap(root, t) ⊓ HostMaximum(t)`；`EffectiveCap(child, t) = LocalCap(child, t) ⊓ EffectiveCap(parent(child), t) ⊓ ResourceBound(child, t)`。父级收紧时子级立即受新父级约束，消除“旧子权限越界”。
  - L1 单调棘轮允许运行期收紧；**Bot 发起的收紧仅作用于自身及其子树**，防止被注入 Bot 收紧全局规则造成 DoS。
- **`[v2.1 · F07、F08]` 专精 `CreateBot` 的权限与隔离边界 `[P0-前置锁定]`**：
  - **有效权限公式（F07）**：专精 Bot `s` 的有效权限为 `EffectiveCap(s) = Requested ⊓ SettingsFloor ⊓ EffectiveCap(creator) ⊓ ResourceBound`。4 个操作数缺一不可。委派时不得用 `CapSet::TOP` 代替 `ResourceBound`。
  - **执行期中介（F07）**：上述公式必须在执行期生效。内核对以下 4 类动作逐次检查 `EffectiveCap(s)`：文件读写、Shell、MCP 工具调用、`ScopedGrant` 扣减。
  - **沙箱档位下限（F07）**：`tier(s) = max(requested, tier(creator), settings_default)`。档位数值越大隔离越强。专精 Bot 的隔离不弱于创建者，也不弱于设置里的默认档位。
  - **路径交集为空即全拒（F08）**：`allowed_repo_paths` 与创建者可访问路径的交集为空时，语义是 Deny-All，不是"无限制"。
  - **凭据隔离（F08）**：凭据隔离依靠结构化拒绝路径和只读材料目录。正则检测不是安全边界。
  - **持久化确认（F08）**：持久化 `BotProfile` 必须经 Arbiter 通道由人类确认 1 次。确认记录绑定 `BotProfile` 的内容摘要和权限上限。内容摘要或权限上限变化后，旧确认失效。
- **Phase 1 原生 L0 三分授权模型（激进探索拍板）`[P0-前置锁定]`**：
  1. **`OneShotApproval`**：Bot 仅提交意图，内核解析生成带域分隔规范编码的 `ActionManifest`（绑定 `request_id`、`attempt_id`、`lease_epoch`、真实可执行文件及哈希、`argv`、相对 `cwd`、`env_hash`、`tree_oid`、目标资源及 `expected_old`、`policy_deps`、动作类集合 `classes`、`env_policy_digest`），由 `ade-policy` 独立计算风险等级（废弃 Bot 自报风险与摘要）。批准签发一次性 `ApprovalToken`，消费与创建效果 `Intent` 同事务原子提交；执行不经 Shell 拼接。`[v2.2 · B25]` manifest 和令牌原先绑定的 `policy_revision` 改为 `policy_deps`。
  2. **`ScopedGrant`（Phase 1 默认启用）**：人类签名限域授权，适用于常规工单回写与非受保护分支推送（如 `ade/*`），缓解审批疲劳；**硬编码禁止覆盖**：受保护分支、策略放宽、受保护路径、凭据/沙箱放宽、破坏性删除与未知外部写操作。每次扣减仍与 `EffectIntent` 原子落盘并留痕。`[v2.2 · B31]` 字段与扣减守卫见下文「`ScopedGrant` v2.2 契约」。
  3. **`AmendPolicy`**：持续放宽策略须提供完整 L0 证明义务，并且在 `PresenceRequired` 成立时要求 OS 级人类在场确认（如 Touch ID / Windows Hello）。`[v2.2 · B33]` 证明义务与在场判定见下文「`AmendPolicy` v2.2 契约」。
- **`[v2.2 · B25]` 分节策略信封与依赖摘要 `policy_deps` `[P0-前置锁定]`**：
  - `policy_revision` 保持唯一，它是策略历史的全序。v2.2 不新增第 2 个修订计数器。在途对象（manifest、令牌、授权、候选、证明）的有效性不再比较修订号，改为比较局部依赖摘要。

    ```text
    PolicyEnvelope {
      policy_revision: u64,                      // 全序历史；AmendPolicy 的 old_revision 仍比较它
      sections: {
        Cap(CapScope)        // CapScope = Host | Bot(BotId)
        Protected            // 受保护路径集 + 受保护分支集
        Recipe(TargetRef)    // 验证配方与 entry_closure
        Autonomy             // auto_continue、auto_complete_noncode、auto_merge、root_budget_default
        Rule(RuleId)         // 未撤销规则各占 1 节；撤销后该节摘要变为 Revoked
      }
    }

    PolicyDeps { issued_at_rev: u64, deps_digest: [u8; 32] }
    deps_digest = H( 按键排序的 (SectionKey, section_digest) 列表 )
    ```

  - `Autonomy` 节的字段与默认值：`auto_continue: bool`（默认 `false`）、`auto_complete_noncode: bool`（默认 `false`）、`auto_merge: Off | On { target_patterns }`（默认 `Off`）、`root_budget_default: RootBudget`。
  - **`Cap` 分节与既有权限来源的对应**。下表列出 v2.1 的全部权限来源，每个来源恰好归入 1 处：

    | v2.1 权限来源 | 出处 | v2.2 归属 |
    | :--- | :--- | :--- |
    | `HostMaximum(t)` | 域 5 权限格 | `Cap(Host)` |
    | `SettingsFloor` | 域 5 F07 | `Cap(Host)` |
    | `settings_default`（沙箱档位默认值） | 域 5 F07 | `Cap(Host)` |
    | `LocalCap(a, t)` 的持久部分：尝试 `a` 所属 Bot 的配置权限 | 域 5 权限格 | `Cap(Bot(bot(a)))` |
    | 专精 Bot 的 `Requested`、`allowed_repo_paths`、`BotProfile` 确认记录里的权限上限 | 域 5 F07、F08 | `Cap(Bot(s))` |
    | `EffectiveCap(parent)`、`EffectiveCap(creator)` | 域 5 权限格、F07 | 不单设节。它们由权限链上各 Bot 的 `Cap(Bot(·))` 节和 `Cap(Host)` 节算出 |
    | `LocalCap(a, t)` 的运行期部分：Bot 发起的 L1 收紧 | 域 5 L1 棘轮 | 不是策略节。它是尝试级状态，不递增 `policy_revision`，由每个消费点重算 `EffectiveCap` 覆盖 |
    | `ResourceBound(a, t)` | §2.2、域 5 | 不是策略节。它由 manifest 绑定的 `attempt_id`、`lease_epoch`、工作区身份决定，由每个消费点重算 `EffectiveCap` 覆盖 |
    | 受保护路径集、受保护分支集 | 域 5、域 7 | `Protected` |
    | `ScopedGrant` 与规则的硬编码禁止项（K6~K9） | 域 5 | 不是策略节。它们是常量 `HardProhibited`，`AmendPolicy` 不能修改 |

  - **权限链 `CapChain(a)`**：`CapChain(a)` 是计算 `EffectiveCap(a)` 时读取其配置权限的全部 Bot 的集合。它包含 3 类成员：尝试 `a` 所属的 Bot；`a` 的每个祖先尝试所属的 Bot；这些 Bot 沿专精创建链上溯的每个创建者。根尝试使用非专精 Bot 时，`CapChain(a)` 只有 1 个成员。
  - **依赖键 `DepKeys`**。依赖键集合由对象种类静态决定，是封闭表。表中 `Cap(Bot(b))` 表示对 `CapChain(a)` 的每个成员 `b` 各取 1 节：

    | 对象 | `DepKeys` |
    | :--- | :--- |
    | `ActionManifest`、`ApprovalToken`、待批授权卡 | `Cap(Host)`、`Cap(Bot(b))`、`Protected` |
    | `ScopedGrant` | `Cap(Host)`、`Cap(Bot(b))`、`Protected` |
    | `VerifiedCandidate`、`ReviewProof` | `Protected`、`Recipe(target_ref)` |
    | `PolicyDecisionProof(ExecuteStandingRule(r))` | `Cap(Host)`、`Cap(Bot(b))`、`Protected`、`Rule(r)` |
    | `PolicyDecisionProof(ContinueTurn / CompleteNonCode / ResumeInterrupted)` | `Autonomy` |
    | `PolicyDecisionProof(EnqueueAutoMerge)` | `Autonomy`、`Protected`、`Recipe(target_ref)` |

  - 表外有 2 个带 `policy_deps` 的对象。`DurableMergeIntent` 不单独定义依赖键：它的 `policy_deps` 取它引用的 `VerifiedCandidate` 的依赖键，授权来源为 `AutoMerge` 时取 `EnqueueAutoMerge` 证明的依赖键。`PolicyDecisionProof(DispatchApprovedPlan)` 的依赖键见文末「未定」。

  - **4 条规则**：
    1. `Valid(o, P) ⇔ o.deps_digest = DepsDigest(P, DepKeys(o))`。键缺失或节摘要无法计算时判为不相等。
    2. 内核在每个消费点重新计算：Tx1、Tx2、合并 CAS、授权扣减。
    3. 证明义务 `policy_deps_sound`：对每个判定函数 `D`，如果 `P1`、`P2` 在 `DepKeys` 上逐节相等，那么 `D(P1, x) = D(P2, x)`。该引理保证依赖表不漏项。
    4. `offered_tiers` 和规则容量不属于有效性依赖。内核在裁决事务内重算它们（T4.8 a）。
  - **由此得到的 4 个性质**：
    1. 新建规则只新增 `Rule(r_new)` 节，既有对象都不依赖它，所以无关任务的卡片、授权、已验证候选保持有效。修改 Bot A 的 `Cap` 只改变 `Cap(Bot(A))` 节，权限链不含 A 的对象不受影响。
    2. 撤销规则 `r` 改变 `Rule(r)` 的摘要，依赖它的证明全部失效。收紧 `Cap(Host)` 或 `Protected` 改变对应节，依赖它的对象全部失效。
    3. 当前请求的 manifest 不依赖任何 `Rule` 节，所以「以后都授权」建规则之后，触发它的请求仍然有效。
    4. 只有 `Protected` 或 `Recipe(target_ref)` 变更才使已验证候选失效，并且重验额度不因策略变更而重置（域 7）。
- **`[v2.2 · B27]` `evaluate_action` 三分结果与裁决顺序 `[P0-前置锁定]`**：
  - `evaluate_action` 的结果是封闭的 3 种：`Allow | RequireHumanApproval | Deny`。
  - 判定按以下顺序进行，命中即停：
    1. 动作超出 `EffectiveCap(a)` 或 `HostMaximum`：`Deny`。
    2. 动作命中受保护路径或受保护分支：`RequireHumanApproval`，卡片只提供 `Once`。
    3. `ExecutionTrust(a) = UntrustedExternal`：动作匹配 1 个 `taint_ack = true` 的可扣减 `ScopedGrant`，并且 T4.8（e）成立时，扣减 1 次，`Allow`。否则 `RequireHumanApproval`。`StandingRule` 对污点尝试恒不匹配。
    4. 动作匹配 1 条未撤销的 `StandingRule`，并且 T4.8（d）成立：以 `Policy(ExecuteStandingRule(r))` 放行，`Allow`。
    5. 动作匹配 1 个可扣减的 `ScopedGrant`，并且 T4.8（e）成立：扣减 1 次，`Allow`。
    6. 其余：`RequireHumanApproval`，档位由 `offered_tiers` 计算。
  - `Deny` 是独立终态：内核只写 `AuthorizationDenied { request_id, manifest_digest, reason }`，不发卡，不提供任何档位。`Deny` 不得被转成可批准的卡片。
  - 第 3、4、5 步放行时，内核仍然写入 `EffectRecord(Intent)`，并记录唯一的授权来源（域 8）。规则和授权放行的动作照常扣减预算。
  - **裁决事务重检**：人类批准 1 张卡时，内核在裁决事务内重新计算 5 项：`EffectiveCap`、`ExecutionTrust`、强制隔离能力、`Valid(manifest, P)`、`offered_tiers`。任一项使该动作不再可批时，批准返回错误，内核不签发令牌、授权或规则，受保护状态不变。
- **`[v2.2 · B26]` 三档授权卡与 `offered_tiers` `[P0-前置锁定]`**：
  - 授权卡是 `AttentionRequired { reason: Approval }` 的 1 种载荷。`Approve` 命令增加字段 `tier: Once | Session | Always`。
  - 三档与三分授权模型一一对应：

    | 档位 | 域 5 对象 | 认证要求 |
    | :--- | :--- | :--- |
    | `Once`（本次授权） | `OneShotApproval`，签发 1 枚 `ApprovalToken` 并在同一事务内消费 | Arbiter 通道会话 |
    | `Session`（本会话授权） | `ScopedGrant`，签发后为当前请求扣减 1 次 | Arbiter 通道会话 |
    | `Always`（以后都授权） | `ApproveAndAmend`，写入 1 条 `StandingRule` | Arbiter 通道会话 + 卡内确认内核生成的授权范围；`PresenceFree` 不成立时另需在场证明 |

  - 「本会话」的内核边界是当前工单：`work_item_id` 加上发卡尝试的 `root_attempt_id` 及其后代。内核没有聊天会话这一概念。
  - **动作类**。每个 manifest 由 `ade-policy` 归入 1 个类集合 `Classes(m)`，1 个动作可以同时属于多个类：

    | 类 | 受控操作 |
    | :--- | :--- |
    | K1a | 内核代写文件：工作区内非受保护路径的文件写入 |
    | K1b | 限写工作区、不出网的 Shell 命令。「限写」和「不出网」必须由沙箱强制：只有 `EnforcedIsolation` 成立时，K1b 的规则才匹配，K1b 才能免在场（T4.8 c、d） |
    | K1c | 内核托管、并且受同等沙箱约束的 MCP 工具。其他 MCP 工具缺省归 K8 |
    | K2 | 常规验证命令：命令取自目标分支基线配方的测试、Lint、构建 |
    | K3 | 提议类动作：只写提议事件和 `AttentionRaised`，不产生外部效果 |
    | K4 | 已握手连接器的工单回写；非受保护分支推送（如 `ade/*`） |
    | K5 | 指定主机的出网；依赖安装 |
    | K6 | 受保护路径写入 |
    | K7 | 受保护分支的推送或合入 |
    | K8 | 破坏性删除；未知外部写操作 |
    | K9 | 权限放宽：策略放宽、沙箱档位降低、凭据范围扩大 |

  - **档位矩阵 `Row(K)`**（`offered_tiers` 的规范定义）：

    | 类 | `Once` | `Session` | `Always` |
    | :--- | :--- | :--- | :--- |
    | K1a、K1b、K2、K3 | 提供 | 提供 | 卡片可选 |
    | K1c | 提供 | 提供 | 卡片可选，恒需在场证明 |
    | K4、K5 | 提供 | 提供 | 仅规则页，恒需在场证明 |
    | K6 | 提供，并且单独审阅 | 不提供 | 硬禁止 |
    | K7、K8 | 提供 | 不提供 | 硬禁止 |
    | K9 | 不提供 | 不提供 | 硬禁止 |

  - **矩阵的 7 条规则**：
    1. `OfferedTiers(s, m) = ⋂_{K ∈ Classes(m)} Row(K)`。多分类取各类档位的交集，不取任一低风险类的档位。
    2. `ProtectedHit(m)` 成立时，`OfferedTiers ⊆ {Once}`。
    3. `ExecutionTrust(a) = UntrustedExternal` 时，不提供 `Always`。此时 `Session` 只在 `Classes(m) ⊆ {K1a, K1b, K2, K3}` 并且 `EnforcedIsolation(a)` 成立时提供。卡片标注「该 Bot 已读取外部内容」。
    4. Shell 类动作的 `Always` 另需 3 个条件：manifest 有 `exe_digest`；`entry_closure` 非空；可执行对象不是 `.cmd`、`.bat`，并且 `shim_chain` 为空。任一条件不成立时不提供 `Always`。内核不维护解释器清单或构建工具清单，`entry_closure` 由验证配方声明或由进程外解析器给出。
    5. `Tier(a) = 0` 时，卡片上的 `Always` 恒需在场证明（§6.2）。
    6. 该仓库的未撤销规则条数达到上限时，不提供 `Always`。
    7. K9 的卡片不提供任何批准档位，只显示请求内容和「前往规则页」。每次权限放宽是 1 次独立的 `AmendPolicy`，`StandingRule` 不能持续放行 K9。「硬禁止」指 `StandingRule` 和 `ScopedGrant` 都不能覆盖该类动作，规则页也不能。内核在写入时拒绝，在匹配时再次检查。
  - `offered_tiers` 是 `ade-policy` 的纯函数。发卡时内核计算 1 次并写入 `AuthorizationCardRaised`。裁决时内核在裁决事务内重新计算，`tier` 不在集合内时返回 `TierNotOffered`，受保护状态不变（T4.8 a）。
  - **卡片内容与防伪**：
    1. 卡片字段全部来自内核保存的 `ActionManifest`：可执行文件、`argv`、相对 `cwd`、目标资源、风险等级、`ExecutionTrust`、可选档位。Bot 提供的说明文字不属于这些字段，界面必须把它标注为「来自 Bot，未经验证」。
    2. 选择 `Session` 或 `Always` 时，卡片显示内核生成的授权范围原文，记作 `DisplayedScope(m)`。人类可以在卡片上收窄它，不能放宽它。
    3. 裁决请求携带 `request_id`、`manifest_digest`、`tier`、授权范围摘要 `scope_digest`，并经 F14 四层绑定。任一项与内核保存的值不一致时，内核拒绝。
    4. `[P2-后置扩展]` 默认焦点、说明文字分区、规则页分区属于界面，不进内核。
- **`[v2.2 · B28]` `StandingRule` 与 `ActionPredicate` `[P0-前置锁定]`**：

    ```text
    StandingRule {
      rule_id: RuleId,                   // u64，单调递增，不复用
      action_predicate: ActionPredicate,
      predicate_digest: [u8; 32],
      scope: RuleScope { repo_instance_id, bots: One(BotId) | AllBots },
      issued_by: Human(UserId),
      auth_method: AuthMethod,           // PresenceFree 不成立时必须 ≥ Presence
      command_id: u64,
      origin: Card { request_id, manifest_digest } | RulesPage,
      policy_rev_at_issue: u64,          // 只作历史归属，不参与有效性判定
      created_at_ms: u64,
      revoked_at_ms: Option<u64>,
      revoked_by: Option<Principal>,     // 只能是 Human
      last_matched_at_ms: Option<u64>,   // [P1-预留锚点]
      match_count: u64                   // [P1-预留锚点]
    }

    ActionPredicate {
      action_class: Set<K1a | K1b | K1c | K2 | K3 | K4 | K5>,  // 非空集合；封闭枚举；K6~K9 不可表达
      exe_digest: Option<[u8; 32]>,                // Shell 类必填；缺失时规则不匹配
      argv_prefix: Vec<String>,                    // 字面量比较；Shell 类长度 ≥ 1
      argv_tail: Exact | WorkspacePaths,           // 缺省 Exact
      cwd_rel: String,                             // 工作区相对目录，字面量比较
      env_policy_digest: [u8; 32],                 // 环境变量白名单策略的摘要
      path_scope: Vec<PathPattern>,                // 工作区相对路径
      tool_id: Option<(server_digest, tool_name, input_schema_digest)>,  // K1c 必填
      target_pattern: Option<String>,              // K4、K5 必填：连接器、分支模式或主机字面量
      entry_closure: Vec<(path, blob_oid)>         // Shell 类必填且非空
    }
    ```

  - `action_class` 是类集合。规则匹配要求 `Classes(m) = action_class`。T4.8 里对 `class(r)` 的每个条件，对集合里的每个类都必须成立。
  - `argv_tail = Exact` 时，动作的 `argv` 必须与 `argv_prefix` 逐元素相等。`argv_tail = WorkspacePaths` 时，`argv_prefix` 之后的每个元素必须是工作区内的相对路径，以 `-` 开头的元素使规则不匹配。
  - `entry_closure` 列出该命令实际解释执行的入口文件及其 blob OID（例如 `package.json`、测试脚本）。匹配时，工作区里这些路径的 blob 必须逐个等于记录值。修改 `package.json` 之后，引用它的规则不再匹配。
  - **规则的 8 条约束**：
    1. `ActionPredicate` 不含正则表达式。`exe_digest` 不接受通配。
    2. 规则不跨仓库。`scope.repo_instance_id` 必须等于当前仓库。
    3. 卡片创建的规则默认 `bots = One(发卡 Bot)`。人类可以在规则页改为 `AllBots`，该变更是放宽，需要在场证明。
    4. 写入时，内核拒绝 `path_scope` 与受保护路径集有交集的规则，也拒绝 `target_pattern` 匹配受保护分支的规则。
    5. 匹配时，内核再次检查受保护路径和受保护分支。命中时规则不生效，动作回到发卡流程。
    6. 匹配要求 `ExecutionTrust(a) ≥ InternalDerived`。该下限是常量，规则不能配置它。
    7. 内核不为规则设墙钟有效期。规则的失效由身份承担：`exe_digest`、`entry_closure`、`policy_deps`。执行对象的摘要必须等于 `exe_digest`，并且执行的是内核已打开的同一对象或内核私有只读副本（域 3）。
    8. 容量：每个仓库的未撤销规则 ≤ 50 条，其中 `bots = AllBots` 的 ≤ 10 条。内核在提交事务内按提交后的基数检查（T4.8 c）。
  - `[P1-预留锚点]` `argv_prefix` 的元素个数（≤ 8）、单个元素长度（≤ 128 字节）、`path_scope` 的模式个数（≤ 8）是协议尺寸。超限的谓词在解码层被拒绝，不得截断。manifest 的 `argv` 超出尺寸时，卡片不提供 `Always`。
  - **撤销**：撤销是收紧。人类经 Arbiter 通道撤销，不需要在场证明，提交后立即生效，`Rule(r)` 节的摘要变为 `Revoked`。Bot 不能创建规则，也不能直接撤销规则。
- **`[v2.2 · B29]` `generalize(m)` `[P0-前置锁定]`**：
  - `generalize` 是 `ade-policy` 的固定纯函数。它从 manifest `m` 逐字段复制，生成 1 个精确谓词：

    | 谓词字段 | 取值 |
    | :--- | :--- |
    | `action_class` | `Classes(m)`。`Classes(m)` 含 K6~K9 中任何一类时 `generalize` 失败 |
    | `exe_digest` | `m.exe_digest` |
    | `argv_prefix` | `m.argv` 的全部元素 |
    | `argv_tail` | `Exact` |
    | `cwd_rel` | `m.cwd_rel` |
    | `env_policy_digest` | `m.env_policy_digest` |
    | `path_scope`、`tool_id`、`target_pattern` | `m` 的目标资源，按字面量 |
    | `entry_closure` | `m` 判定时由配方或进程外解析器给出的闭包 |

  - 证明义务：`⟦generalize(m)⟧ ⊆ DisplayedScope(m)`，由机器证明（`generalize_within_displayed_scope`）。
  - 扩大范围（改为 `WorkspacePaths`、增加 `path_scope`、改为 `AllBots`）只能由人类在规则页进行，按放宽处理，需要在场证明。`generalize` 失败时卡片不提供 `Always`。
- **`[v2.2 · B30]` 复合命令 `ApproveAndAmend` `[P0-前置锁定]`**：
  - 人类在卡片上选择 `Always` 时，内核执行 1 条复合命令 `ApproveAndAmend`。它在 1 个 `TxPlan` 内写入 4 项：`StandingRuleCreated`、`PolicyAmended`（`policy_revision` 加 1，新增 `Rule(r)` 节）、针对当前请求的 `PolicyDecisionProof(ExecuteStandingRule(r))`、当前请求的 `EffectRecord(Intent)`。
  - 内核先提交 WAL，后修改内存策略。`amend_policy` 的任何实现都不得先改内存后写 WAL。
  - 当前请求在该事务内放行恰好 1 次，授权来源记 `Rule(r, p)`。
- **`[v2.2 · B31]` `ScopedGrant` v2.2 契约 `[P0-前置锁定]`**：
  - 字段：`{ grant_id, scope: GrantScope { work_item_id, root_attempt_id }, action_class, target_pattern, remaining_uses, expires_at_ms, mount_generation, taint_ack: bool, policy_deps, issued_by: Human(UserId) }`。在污点卡片上签发的授权取 `taint_ack = true`。
  - 内核强制 4 个上界：`remaining_uses ∈ 1..50`；有效期 ≤ 24 小时；`taint_ack = true` 时 `remaining_uses ≤ 10` 并且有效期 ≤ 1 小时；每个工单的未撤销 `ScopedGrant` ≤ 10 条。算术溢出按失败关闭。`[P1-预留锚点]` 默认值（20 次、8 小时）可以版本化调整，签发时内核把实际值冻结进记录。
  - 授权记录不可变。扣减用条件更新实现（`remaining_uses > 0` 时减 1），按更新行数判定是否成功。
  - 扣减守卫是 T4.8（e）。授权在以下任一情形失效：`remaining_uses = 0`；到达 `expires_at_ms`；工单进入终态；`mount_generation` 变化（内核重启或仓库重新挂载）；发生 `ExternalSpecDrifted`；人类撤销；`Valid(g, P)` 不成立。
  - `taint_ack` 授权只在强制隔离下成立。`EnforcedIsolation` 在扣减时求值，不在签发时求值。签发之后隔离能力降级时，扣减失败。
- **`[v2.2 · B32]` Bot 指认式规则提议 `[P0-前置锁定]`**：
  - 原语 `propose_rule_from_action(request_id)`。Bot 不能提交谓词的任何字节，只能指认 1 个已被人类批准的动作。
  - 受理的前置条件，全部成立才受理：
    1. `request_id` 是本尝试自己发出的请求。兄弟尝试和其他工单的请求不能被指认。
    2. 该请求有 1 条 `AuthorizationDecided`，裁决为批准，`tier ∈ {Once, Session}`。
    3. 该请求被裁决时的 `ExecutionTrust` 和现在的 `ExecutionTrust` 都 `≥ InternalDerived`。
    4. 内核对该 manifest 重新计算 `offered_tiers`，结果包含卡片可选的 `Always`。
    5. 该 Bot 的待确认规则提议 < 3 条。规则提议与软偏好提议分开计数，各自 ≤ 3。
    6. 键 `(repo_instance_id, bot_id, predicate_digest)` 没有被人类拒绝过。
  - 受理后内核写入 `StandingRuleProposed { request_id, manifest_digest, predicate_digest }` 并发出注意力项。提议本身不产生规则。
  - 确认卡的谓词由 `generalize(manifest)` 生成。人类确认后走 `AmendPolicy` 写入规则，`origin = Card`，签发主体是 `Human`。
  - 确认提议不重放原动作：确认只写入规则，不为历史请求创建新的 `EffectRecord`，原效果的执行次数不增加。
- **`[v2.2 · B33]` `AmendPolicy` v2.2 契约 `[P0-前置锁定]`**：
  - 请求体删除 3 个自报字段：`os_presence_verified`、`scope_covered`、`respects_host_isolation`。这 3 项事实由内核计算，请求体不能提供。
  - 证明义务是 T4 第 3 式的全部合取项。内核计算 `ΔCap = Cap(P') \ Cap(P)` 和 `ΔAuto = Auto(P') \ Auto(P)`，把两者的指称展示给人类确认。`Auto(P)` 是在策略 `P` 下不经任何 `Human` 事件即被放行的（主体范围，动作）集合，包含规则匹配集合和 `autonomy` 各开关放行的跃迁。
  - `ΔAuto ∩ HardProhibited = ∅`，`HardProhibited` 是 K6、K7、K8、K9 的全部动作。
  - `PresenceRequired(P, Δ, P')` 定义在整个策略变更上。以下任一成立时为真：
    1. `ΔCap ≠ ∅`（`Cap` 的任何放宽，v2.1 的该义务不变）。
    2. 变更创建规则 `r`，并且 `PresenceFree(r, s)` 不成立（定义见 T4.8 c）。
    3. `Autonomy` 节的任何放宽：布尔值由 `false` 改为 `true`、`auto_merge` 由 `Off` 改为 `On`、扩大 `target_patterns`、调高 `root_budget_default`。
    4. `Protected` 节的任何缩小，或 `Recipe` 节的任何变更。
    5. 既有规则的任何放宽（含改为 `AllBots`）。
  - 收紧（撤销规则、缩小 `Cap`、扩大受保护集、关闭 `autonomy` 开关）不需要在场证明。
  - 在场证明由内核经挑战协议取得（§6.3）。平台没有可用的在场提供方时，`PresenceRequired` 成立的写入返回 `PresenceUnavailable`，其余写入不受影响。
  - 规则只改变自动放行集合 `Auto`，不改变 `Cap`。
- **`[v2.2 · B35]` `PolicyDecisionProof` 与 `DecisionAuthority` `[P0-前置锁定]`**：

    ```text
    PolicyDecisionProof { kind: PolicyDecisionKind, subject, repo_instance_id,
                          target, input_digest, policy_deps }

    PolicyDecisionKind = ContinueTurn | CompleteNonCode | EnqueueAutoMerge
                       | ExecuteStandingRule(RuleId) | DispatchApprovedPlan(PlanBinding)
                       | ResumeInterrupted(InterruptionId)

    DecisionAuthority = Human(AuthenticatedHumanDecision)
                      | Policy(PolicyDecisionProof)
                      | Kernel(KernelCleanupReason)
    ```

  - `PolicyDecisionProof` 由内核在事务内按当前 `PolicyEnvelope` 计算得出，宿主代码不能构造它。证明绑定用途 `kind`，跨用途不可复用。6 类以外的 `Policy` 事件不可构造。
  - `Policy` 主体不能做以下 6 件事：铸造 `ApprovalToken`；创建 `ScopedGrant`、`StandingRule`、`AutonomyGrant`；改变 `PolicyEnvelope`；补充预算；关闭 `Approval` 类注意力项；持有租约（T4.7 d）。
  - 每个内核入口声明它接受的 `DecisionAuthority` 变体子集。以下入口只接受 `Human`，由类型保证：铸造 `ApprovalToken`、签发 `ScopedGrant`、`AmendPolicy`、规则的创建与撤销、软偏好的创建与撤销、预算补充。`Kernel` 用于清理、回滚、恢复对账、熔断。
- **`[v2.2 · B36]` 软偏好 `AutonomyGrant` `[P0-前置锁定]`**：
  - 硬规则与软偏好是 2 个对象。`StandingRule` 是结构化谓词，内核读取它来放行动作。`AutonomyGrant` 是自然语言软偏好，它只进入 Bot 的提示词，影响模型是否申报 `AskHuman`。用户在聊天里说的话不能直接产生 `StandingRule`。

    ```text
    AutonomyGrant {
      grant_id, bot_id, text, text_digest,
      issued_by: Human(UserId), auth_method, command_id,
      policy_rev_at_issue, created_at_ms, revoked_at_ms?
    }
    ```

  - **5 条信任边界**：
    - R1：内核的任何守卫都不读取 `AutonomyGrant.text`。
    - R2：`AutonomyGrant` 不能弱化 T1~T9，不能修改 `PolicyEnvelope`，不能改变 `EffectiveCap`，不能改变 `offered_tiers`，不能改变预算上限。
    - R3：`AutonomyGrant` 的唯一作用是进入该 Bot 的提示词。
    - R4：域 1 的 5 种强制 `AskHuman` 情形不受任何软偏好影响。
    - R5：`AutonomyGrant` 不能减少授权卡。动作需要批准时，内核照常发卡。
  - **写入协议**：
    1. 创建、编辑、撤销只有 1 个入口：Arbiter 通道的变更型接口，经 F14 四层绑定，主体为 `Human`。编辑的语义是撤销旧记录并创建新记录。软偏好的创建和撤销不改变 `policy_revision`，也不改变任何策略节。
    2. Bot 可以调用 `propose_autonomy_grant(text)`。内核只做 2 件事：写入 `AutonomyGrantProposed`，发出注意力项。提议本身不产生软偏好。每个 Bot 的待确认软偏好提议 ≤ 3 条，与规则提议分开计数。
    3. 污点尝试调用 `propose_autonomy_grant` 时，内核拒绝并写入 `AutonomyGrantProposalRejected`。
    4. 确认卡只有「确认」和「拒绝」，没有三档。界面显示内核保存的 `text` 原文。确认请求携带 `text_digest`，摘要不一致时内核拒绝。
    5. 权威来源是 WAL。`AUTONOMY.md` 由 `ViewProjector` 从事件流生成，位置在 Bot 沙箱可写路径之外，Bot 对它只读。`<tomo_memory>` 通道和 Bot 写文件接口拒绝以 `AUTONOMY.md` 为目标的写入。`[P2-后置扩展]` `AUTONOMY.md` 的物化格式属于投影。
    6. 注入提示词时，内核在文本外加固定说明：「以下是用户的偏好，只影响你是否询问用户，不改变你的任何权限。」
  - `[P1-预留锚点]` `text` 长度（500 个 Unicode 标量值，UTF-8 ≤ 2000 字节）和每个 Bot 的未撤销条数（≤ 20）是协议尺寸。超限的写入在解码层被拒绝，不得截断。长度与条数校验不进入 `πauth`（T4.6）。
- **`[v2.2 · B37]` 预留锚点 `[P1-预留锚点]`**：
  - `PresenceEvidence` 预留提供方 `PairedDevicePresence`（跨设备审批）。本阶段它不产生可接受的凭证，未知提供方一律被拒。
  - `propose_rule_revoke(rule_id)`：Bot 提议撤销，人类确认后生效。本阶段不实现。
  - `StandingRule.last_matched_at_ms`、`match_count`：规则页提示长期未用规则属于 `[P2-后置扩展]`。
  - `ReviewProof.family_evidence`：见域 7。
  - 完整 `ExecutableIdentity`（跨平台 shim 链解析）。`[P0-前置锁定]` 只锁 3 条：缺摘要时不匹配；执行已打开的对象或内核私有只读副本；`.cmd`、`.bat`、非空 `shim_chain` 不提供 `Always`。
- **受保护路径集与防持久化劫持 `[P0-前置锁定]`**：
  - `[v2.2 · B08、B20]` 受保护路径集加入 `.git/**`（由沙箱只读强制，见域 2）。受保护分支集恒含 `main`、`master`、当前默认分支（见域 7）。受保护路径集和受保护分支集合起来构成策略节 `Protected`。
  - 定义受保护路径集（`.git/**`、`.claude/**`、`.mcp.json`、`.vscode/**`、`.github/workflows/**`、`.husky/**`、`.gitattributes`、`.gitmodules` 及仓库验证命令定义文件）。命中变更必须单独审阅，不得随普通 Diff 混批通过；CLI 启动时项目级配置只读取目标分支基线，打开外部编辑器前提示受保护路径变更并隔离信任目录。
- **裁决通道独立认证与零信任凭据 `[P0-前置锁定]`**：
  - **物理/逻辑分离查询通道与裁决通道**：裁决入口强制独立会话密钥（仅经 Tauri IPC 或继承 FD 交给受信任前端），严格校验 `Host` 与 `Origin`，Bot 沙箱默认禁连内核端口（防同 UID 伪造与 DNS 重绑定）。所有裁决记录 `principal` 与认证方式。
  - **`[v2.2 · B34]` 人类主体只能由通道证据产生**：
    1. `AuthenticatedHumanDecision` 只能由 `ArbiterChannelEvidence` 构造。接收任意字符串的构造入口全部删除。持有进程级人名字符串的代码不能构造人类主体。
    2. `ArbiterChannelEvidence` 只由 Arbiter 请求校验函数在 4 层绑定全部通过后产出。它绑定 7 项：`command_id`、命令种类 `command_kind`、命令载荷摘要 `command_digest`、用户 `user`、`repo_instance_id`、`mount_generation`、`auth_method`。
    3. `AuthMethod` 是全序 `ChannelSession < Presence`。`Presence` 的提供方是封闭枚举，本阶段只有 `LocalOsPresence`。
    4. 证据按值消费。1 条命令至多产生 1 个授权事务。内核把 `command_id` 持久化用于去重，重复命令不产生第 2 个授权事务（T4.7 b）。
    5. 证据只能用于它绑定的命令种类和载荷。为命令 A 产出的证据不能用于命令 B（`trybuild` 拒绝跨命令使用）。
    6. 每个 `Human` 主体事件都落盘 `auth_method`、`command_id`、`origin_mount_generation`。
    7. 后台路径（清理、回滚、启动失败、子尝试中止、自动派发）不得产生 `Human` 主体事件。它们的主体是 `Kernel` 或 `Policy(k)`。
    8. `ArbiterChannelEvidence` 和 `PresenceEvidence` 的字段私有，不实现 `Clone` 和 `Deserialize`。唯一构造函数是 `ade-policy` 内的校验函数，`ade-kernel` 只提供原始校验输入。
  - **`[v2.1 · F14]` 变更型接口的四层绑定**：每个变更型 Arbiter HTTP 接口必须同时通过 4 层检查：① 请求携带的 `repo_instance_id` 等于 WAL `kernel_meta` 里的值；② 请求携带的 `mount_generation` 等于当前挂载代际；③ 请求携带的 `expected_revision` 或操作 ID 与当前状态匹配；④ 请求来自已认证的 Arbiter 会话。任一层缺失或不匹配时，内核拒绝请求（fail-closed），并且受保护状态保持不变（T4.5）。内核为每层返回独立的错误码：`RepoInstanceMismatch`、`StaleMountGeneration`、`StaleRevision`、`Unauthenticated`。
  - **`[v2.1 · F14]` v2 遗留注册**：没有 `repo_instance_id` 的 v2 仓库首次被 v2.1 内核挂载时，内核执行一次显式注册：生成 `repo_instance_id`，写入 `kernel_meta`，绑定物理身份。注册完成之前，内核拒绝全部变更型请求，返回 `RepoInstanceUnregistered`。
  - **零信任凭据**：连接器令牌经 stdin 或句柄传递（禁用环境变量，防 `/proc/<pid>/environ`）；前端 CSP 严禁加载远程资源（防 Markdown 图片外传）；WAL 仅允许落盘结构化事实字段（禁原样永久存原始字节流）；脱敏规则包外置（预留 `redaction_ruleset_id`，`[P2-后置扩展]`），定位为事后兜底而非安全边界。

### 域 8：人类仲裁、两阶段效果账本与版本化 WAL 域（Human Arbiter, Effect Ledger & Versioned WAL Domain）

- **仲裁闭环与统一收件箱 `[P0-前置锁定]` / `[P1-预留锚点]`**：
  - 完整定义四类人工裁决后继：`Approve`（按 `OneShotApproval` / `AmendPolicy`）、`CommentAndReject`（附批注使原待批失效并回流 `Executing` 或转 `Failed`）、`Steer`（使原待批失效并递增 `command_seq`；CLI 不支持热注入时排队至下回合且界面明示“未送达”）、`Abort`（进入 `Cancelling` 经确认回收后转 `Cancelled`）。规格漂移同样使原待批失效。`[v2.2 · B26]` `Approve` 增加字段 `tier: Once | Session | Always`，3 个档位分别对应 `OneShotApproval`、`ScopedGrant`、`ApproveAndAmend`（域 5）。人类拒绝 1 张授权卡时，内核写入 `AuthorizationRejectedByHuman { request_id, command_id, auth_method }`。
  - **`[v2.2 · B38]` 人类回答 `HumanAnswered` `[P0-前置锁定]`**：
    1. 人类对 1 张提问卡的回答记为 `HumanAnswered { ask_id, choice: Option(OptionId) | FreeText(text) }`。界面恒提供自由文本作答。
    2. 守卫：`ask_id` 等于该尝试当前的提问，并且对应的 `Clarification` 注意力项未关闭。回答是单次消费的，同一 `ask_id` 的第 2 次回答被拒绝。
    3. 回答只关闭 `ask_id` 对应的那 1 个 `Clarification` 注意力项，不关闭其他注意力项。回答与待批授权卡可以并存：人类不需要先批准授权卡才能回答问题。
    4. 尝试离开 `WaitingHuman` 的条件是它名下没有任何 `blocking = true` 的未关闭注意力项。存在 `Unknown` 效果时，回答不恢复执行。
    5. 回答不产生任何授权：不铸造 `ApprovalToken`，不签发 `ScopedGrant`，不改变 `PolicyEnvelope`，不改变规则和软偏好（T4.7 e）。
    6. 回答文本的信任：选项类回答取 `min(HumanAuthored, ExecutionTrust(asker))`，因为选项文本由发问 Bot 撰写；自由文本回答取 `HumanAuthored`。发问尝试的 `ExecutionTrust` 不因回答而升高。
  - **`[v2.2 · B39]`** `WaitReason` 增加 `Interrupted(InterruptionId)`。仲裁原语增加 `ResumeInterrupted` 和 `AbandonInterrupted`。完整契约见下文「中断原位恢复与 DAG 归属围栏契约」。
  - `[P1-预留锚点]` 统一使用 `AttentionRequired { reason, key: AttentionKey, blocking, card_kind, priority }`（`[v2.2 · B40、B41]` 原 `dedupe_key` 字符串改为结构化的 `AttentionKey`；`card_kind` 和 `priority` 是预留字段，全仓待确认卡片的数量上限不在本版锁定）将审批、澄清、依赖失败、预算耗尽、冷却超限、合并冲突、规格漂移、`Flaky`/`InfraError` 与恢复 `Unknown` 全部投递至收件箱。
  - **`[v2.1 · F12]` 终态注意力闭环 `[P0-前置锁定]`**：
    0. **`[v2.2 · B40]` 结构化注意力键**：注意力键是 `AttentionKey { scope: Attempt(AttemptId) | WorkItem(WorkItemId) | System, kind, local_id }`。内核索引、WAL 边表、`ArbiterInboxProjector` 3 处使用同一个键类型，2 个尝试的同名 `local_id` 不会互相覆盖。同一个键的首次有效关闭结果被冻结，之后的关闭事件不改变它。下文各条里的 `dedupe_key` 在 v4 中一律指 `AttentionKey`。
    1. 内核维护索引 `open_attentions: AttemptId → Set<AttentionKey>`，记录每个尝试名下尚未关闭的尝试级注意力项（`scope = Attempt(id)` 的键）。
    2. 尝试的每一条终态跃迁都在同一原子事务内，为该尝试在 `open_attentions` 里的每个 `dedupe_key` 发出 `AttentionResolved`。终态跃迁包括 5 类：胜出（`Integrated`）、被兄弟胜出而取消（`Cancelled`）、主动取消（`Cancelled`）、失败（`Failed`，含 `AbandonInterrupted`）、子尝试返回（`Returned`）。
    3. 系统级告警和物理资源级告警不属于任何尝试，终态跃迁不关闭它们。例如效果 `Unknown`、工作区 `Quarantined`。
    4. 恢复流程不得把终态尝试改回 `WaitingHuman`。
    5. 恢复 v2 历史 WAL 时，内核执行 1 次孤儿清理：为"尝试已是终态但注意力项仍未关闭"的每个 `dedupe_key` 补发 `AttentionResolved` 并落盘。该清理是幂等的，重复执行不产生新事件。
- **`[v2.2 · B39]` 中断原位恢复与 DAG 归属围栏契约**。第 1~7 条是 `[P0-前置锁定]`，第 8 条是 `[P2-后置扩展]`。
  1. **数据**。

      ```text
      InterruptionFact {
        interruption_id, attempt_id, attempt_epoch, turn_id,
        observed: { exit_status?, normalized_reason, retry_after_ms?,
                    raw_cause_digest, evidence_ref },      // evidence_ref 指向 UntrustedExternal 交付物
        effects: { intent, dispatching, unknown, committed },   // 效果 ID 列表
        workspace: { workspace_id, generation, snapshot_ref, dirty },
        session_ref, budget_left: RootBudget,
        resume_count, not_before_ms
      }
      ```

      `normalized_reason` 是适配器给出的观察值，供 Bot 和人类阅读。内核不按它分支。原始错误文本不进 WAL，WAL 只存摘要和交付物引用。`DispatchOrigin` 见域 1。
  2. **状态跃迁**。v2.2 不新增 `AttemptState`。中断现场是 `WaitingHuman` 下的等待原因 `Interrupted(i)`。

      | 跃迁 | 触发 | 同事务动作 |
      | :--- | :--- | :--- |
      | `Executing` 或 `Cooldown` 或 `Recovering` → `WaitingHuman(Interrupted(i))` | 驱动异常退出；传输中断；冷却上限耗尽；宿主崩溃后对账确认进程已停 | 写 `AttemptInterrupted { fact }`；归还执行槽位；工作区转 `Retained` 并写私有快照；发出注意力项；结算预留预算 |
      | `WaitingHuman(Interrupted(i))` → `Executing` | `ResumeInterrupted` | 检查 T5.2（c）；预留预算；`resume_count` 加 1；关闭该中断注意力项；写 `AttemptResumed { i, authority }`；按 `SessionRef` 三级顺序恢复会话 |
      | `WaitingHuman(Interrupted(i))` → `Failed` | `AbandonInterrupted`，可放行的主体与 `ResumeInterrupted` 相同 | 写 `InterruptedAbandoned`；关闭该尝试名下全部注意力项（T9.5）；工作区按 GC 铁律处理 |

      内核无法确认进程是否已停时，沿用 v2.1：尝试进入 `Quarantined` 处理流程，不进入 `Interrupted`。1 个尝试中断不改变其他任何尝试的状态（T5.2 b）。
  3. **零特权**。`ResumeInterrupted` 和 `AbandonInterrupted` 对所有 Bot 是同一个入口。内核没有按 Bot 身份区分的分支，没有「总管 Bot」角色、特权位或专用恢复入口。用户设置的「大总管」能恢复其他 Bot 的任务，原因只有 1 个：它是这些任务的归属者。续接原语的全部效果是「在原工作区、原会话线程上准入 1 个回合，并注入中断事实」。续接之后继续做、改方案、暂挂还是请示人类，由该 Bot 用 `TurnOutcome` 申报。
  4. **归属围栏**。

      ```text
      Owns(o, t, s) ⇔
           ( Parent(t) = o ∧ delegation_gen 相同 ∧ state_s(o) = Executing )
         ∨ ( dispatch_origin(Work(t)) = d
             ∧ CallerBot(o) = d.owner_bot_id
             ∧ ¬Terminal_s(Work(t))
             ∧ PlanOpen_s(d.plan_id)                 // 该计划仍有未完结的成员工单
             ∧ (   o 是 d.owner_work_item_id 上处于 Executing 的根尝试
                 ∨ o 的回合由 1 条发给该 Bot 的经认证人类消息触发 ) )
      ```

      - 调用者身份只取自 `KernelToolBridge` 的会话绑定，不取自模型参数（域 3 F08）。
      - `Owns` 不成立时，内核返回 `NotOwnerOfTarget`，受保护状态不变，并写入 `ResumeRejected`。
      - 人类消息的内容是否「关于这个事项」，内核不判断。内核只检查 3 个结构事实：消息经认证；收件 Bot 是归属 Bot；目标仍阻塞该计划。
      - 归属者续接时附带的文本按最低信任折叠进目标尝试的 `ExecutionTrust`（域 4）。
      - `Owns` 是 `ade-policy` 的纯判定函数，输入是 DAG 事实，不含任何 Bot 角色配置。
  5. **3 条放行路径**。

      | 路径 | 前置 | 事件主体 |
      | :--- | :--- | :--- |
      | 人类直接恢复 | Arbiter 命令绑定 `(attempt_id, interruption_id)`。该路径不受退避和次数上限约束，仍受预算和安全护栏约束 | `Human` |
      | 归属者恢复 | `Owns` 成立。父尝试经 F04 条件 ① 被唤醒后读到 `InterruptionFact`，再决定续接、放弃、重新派生或请示人类 | 请求记 `Attempt(o)`，裁决记 `Policy(ResumeInterrupted(i))` |
      | 尝试自身的 Bot 恢复 | `autonomy.auto_continue = true`，并且 `ExecutionTrust(t) ≥ InternalDerived`。退避到期后内核准入 1 个回合，该 Bot 读到中断事实后申报 `TurnOutcome` | `Policy(ResumeInterrupted(i))` |

      第 3 条路径不是机械重试：内核只给出 1 次判断机会，每次都消耗回合预算，并且受退避和次数上限约束。`auto_continue = false` 时，没有归属者的中断尝试停在收件箱。非人类续接不产生 `Human` 主体事件（T4.7 f）。
  6. **防刷频与安全护栏**。
      - 退避：`not_before = interrupted_at + min(30 秒 × 2^resume_count, 30 分钟)`，并且不早于 `retry_after_ms` 指示的时刻。这是守卫读取 `observed` 字段的唯一例外（T5.2 d）。
      - 次数：同一尝试连续无进展的非人类续接 ≤ `MaxResumes`（取 3）。达到之后只有人类能续接。
      - 预算：每次续接走域 6 的预留。预留失败时返回 `BudgetExhausted`。
      - 续接不绕过受保护路径检查、待批授权卡、`Unknown` 效果护栏。续接不关闭任何 `Approval` 类注意力项，不改变授权来源、`ScopedGrant`、规则。存在 `Dispatching` 或 `Unknown` 效果时返回 `ResumeBlockedByUnresolvedEffect`。
      - 续接幂等：守卫比较 `interruption_id` 和 `attempt_epoch`，重复命令不产生第 2 个回合。
      - 内核的守卫不读取错误原因。内核没有「哪类错误码重试」的表，也没有重试策略表。
  7. **WAL 事件**。`AttemptInterrupted`、`AttemptResumed`、`InterruptedAbandoned`、`ResumeRejected`。
  8. **第二层 `[P2-后置扩展]`**。内置技能 `tomo-recover` 给出判断方法：先读 `InterruptionFact`，再区分临时外部限制与长期结构性阻碍，再选择续接、改方案、暂挂或请示人类。内核不读取该技能。

  **对既有定理的影响**：

  | 定理 | 影响 |
  | :--- | :--- |
  | T5 | `Interrupted` 属于 `VisibleAtRootInbox`，主命题文本不变。父等待子的响应路径因 F04 条件 ① 放宽需要重证 |
  | T6 | `WaitingHuman ⇒ ¬HoldsExecutionSlot` 已覆盖。冷却震荡上界不变 |
  | T6.2 | 父唤醒条件 ① 放宽，槽位守卫不变，需要重跑 |
  | T6.3 | 续接准入的回合计入（b），退避与次数计入（g） |
  | T4.7 | 非人类续接不产生 `Human` 事件，见（f） |
  | T2、T8 | 续接前确认旧写者已停；工作区 `Retained` 期间禁止 GC |
  | T9.5 | 中断注意力项在续接或放弃时关闭 |
- **`[v2.1 · A01]` 统一事务计划 `TxPlan` `[P1-预留锚点]`**：
  - 内核的每次状态变更先构造 1 个 `TxPlan`。`TxPlan` 持有 1 个 `transaction_id`、一段连续的 `seq_id`、待追加的事件，以及对边表 `deferred_launches`、`artifacts`、`kernel_meta` 的写入。
  - 内核在同一个 SQLite 事务内提交 `TxPlan` 的全部内容。
  - 提交成功之后，内核才更新内存状态，然后才广播事件。提交失败时，内存状态和广播都不发生。
- **两阶段外部效果账本 `[P0-前置锁定]`**：
  - 承认 SQLite、Git 与外部 SaaS 之间无跨系统原子事务，放弃“WAL 重放即恰好一次”假设，引入显式效果状态机：
    `EffectPhase = Intent | Dispatching | Committed | FailedProven | Unknown | CancelledBeforeDispatch`
  - **标准协议**：`Tx1`（校验权限/代际/审批 → 原子消费 `ApprovalToken` 或扣减 `ScopedGrant` → 写入不可变 `EffectRecord(Intent)`）→ `Tx2`（切为 `Dispatching`）→ 执行外部 IO → `Tx3`（凭可靠回执写 `Committed` 或 `FailedProven`）。**WAL 追加失败立即停止一切副作用**。
  - **崩溃恢复**：`Intent` 未分发可重检调度；`Dispatching` / `Unknown` 先执行目标状态探测/对账，**无法证实结果时锁定为 `Unknown` 并上报收件箱，严禁盲目重试**。
  - **`[v2.2 · B42]` 唯一授权来源与三事务重检**：
    1. `EffectRecord.authorization: AuthorizationSource = Token(token_id) | Grant(grant_id) | Rule(rule_id, proof) | AutoMerge(proof)`。每条效果记录恰好有 1 个授权来源，授权记录与 `EffectRecord(Intent)` 在同一事务内提交（T4 第 1 式）。
    2. **Tx1** 在 v2.1 的检查之外，重新计算 `Valid(来源, P)`、`EffectiveCap`、`ExecutionTrust`、强制隔离能力。
    3. **Tx2** 在切为 `Dispatching` 之前重检来源仍然有效（`SourceStillValid`）：令牌未作废、授权未撤销未过期、规则未撤销、`policy_deps` 仍然相等。来源失效时，该效果转为 `CancelledBeforeDispatch`，不分发（T4.8 f）。规则撤销之后，引用它的未分发 `Intent` 全部按本条取消。
    4. **Tx3** 在事务内检查前态相位是 `Dispatching`，用条件更新写入结果，按更新行数判定是否成功。行数为 0 时不写结果。撤销发生时已处于 `Dispatching` 的效果继续对账到 `Committed`、`FailedProven` 或 `Unknown`。
    5. `ResolveUnknownEffect` 是人工对账命令，主体记 `Human`，并关联产生该效果的原尝试。
- **版本化事件信封与 4 阶段受控重建 `[P0-前置锁定]`**：
  - `EventEnvelope` 必填：`schema_version`、`event_id`、`seq_id`、`command_id`、`causation_id`、`transaction_id`、`span_id`、`parent_span_id`、`principal`、`repo_id`、`target_ref`、`timestamp_ms`、`state_revision_from/to`、`payload`；`work_item_id` 与 `attempt_id` 改为可选以承载系统级事件；预留 `correlation_id` 与版本化依赖变更事件（`[P1-预留锚点]`）。
  - **4 阶段 WAL 恢复管线**：`SerializedEvent → ValidatedHistoricalEvent → ReplayedLogicalState → ReconcileExternalResources → RevalidatedRuntimeState`。严禁 `Upcaster` 用默认值补造审批令牌、租约或 `VerifiedCandidate`；遇到未知安全相关事件阻止聚合恢复执行并上报收件箱。
  - **`[v2.1 · A02]` `schema_version = 3`**：v2.1 的事件使用 `schema_version = 3`。v3 新增事件与字段见 §5.2「v2 → v3 共享读取契约」。`orchestrator.rs` 和 `recovery.rs` 必须调用同一个事件解码与迁移函数，两处不得各写一套版本判定。
  - **`[v2.2 · B43]` `schema_version = 4`**：v2.2 的事件使用 `schema_version = 4`。`EventEnvelope` 新增 3 个字段：`auth_method: Option<AuthMethod>`（`Human` 主体事件必填）、`origin_mount_generation`、`authorization_source: Option<AuthorizationSource>`（合并事件与效果事件使用）。`orchestrator.rs` 和 `recovery.rs` 调用同一个函数 `decode_historical_event`。未知的安全相关事件阻断受影响的聚合，不得被通配分支静默丢弃。v4 事件清单、解码管线和 v3 → v4 迁移矩阵见 §5.2「v3 → v4 共享读取契约」。
  - `[P1-预留锚点]` 预留 WAL 空间余量、日志归档与投影快照断点。

### 域 9：只读投影与多视图可观测域（Read Projection & Observability Domain）

- **纯函数非干扰与非阻塞投递 `[P0-前置锁定]`**：
  - `ViewProjector` 仅接收不可变事件与只读 Artifact，严禁持有可写内核句柄、依赖墙钟/随机数或执行外部 I/O。写平面提交**严禁等待慢消费者**。
- **统一前缀游标语义 `[P0-前置锁定]`**：
  - Snapshot 与 Delta 批次绑定 `(projector_version, from_cursor_exclusive, to_cursor_inclusive)`；满足 `F(Snapshot(k), L[k+1..n]) = F(Init, L[1..n])`。过滤未产出 UI 变化的事件仍须推进水位；重复区间幂等跳过；出现缺口自动回退快照加尾部补齐。
  - `[P1-预留锚点]` 预留 `projector_id` / `projector_version` 兼容性协议；多视图 UI 矩阵与诊断工具外置（`[P2-后置扩展]`）。
- **`[v2.1 · F12]` 收件箱投影与内核索引等价 `[P0-前置锁定]`**：
  - `[v2.2 · B40]` 投影使用与内核相同的 `AttentionKey`（域 8）。下文的 `dedupe_key` 在 v4 中指 `AttentionKey`。同一个键首次有效关闭的结果被冻结。读取 v3 历史时，内核和投影用同一个解码函数把字符串键解释为 `AttentionKey { scope, kind: Legacy, local_id: 原字符串 }`：事件带 `attempt_id` 时 `scope = Attempt(attempt_id)`，否则 `scope = System`。
  - `[v2.2 · B36]` `AUTONOMY.md` 是 `ViewProjector` 对 `AutonomyGrant` 事件流的只读折叠结果，它不显示任何 `StandingRule`。`[v2.2 · B49]` `ade-projector` 的状态枚举取模保持 `% 14`。
  - `ArbiterInboxProjector` 对事件流的折叠规则是：`AttentionRaised` 按 `dedupe_key` 插入未关闭项；`AttentionResolved` 把已存在的同键项标记为已关闭，键不存在时不产生变化。
  - 对任意事件前缀，内核索引里未关闭的 `dedupe_key` 集合等于 `ArbiterInboxProjector` 折叠结果里未关闭的 `dedupe_key` 集合（T9.5）。
  - 对同一个 `dedupe_key` 重复应用 `AttentionResolved` 不改变投影状态。
  - **宿主边界（H03）**：盲评标签、对比卡片、交接文档渲染、`ChatStore` 投影留在宿主层。Loop 模式继续舍弃。

---

# 四、动工前形式化验证规约体系

采用**显式假设-保证组合验证（Assume-Guarantee Reasoning）**，主线工具栈收敛为 **Lean 4 + Quint + TLC + Kani + `proptest` + `trybuild`**。`[v2.1 · A05]` Lean 4 无界机器证明是 Phase 0 强制门禁（`specs/run-phase0.sh` 第 1 阶段），所有 Lean 文件禁止出现 `sorry`、`admit`、`axiom`。Apalache 仍是 `[P2-后置扩展]`。

## 4.1 修订后的九大核心定理清单（T1~T9）

> 表格单元格内禁止使用未转义竖线字符，集合基数统一写作 `Cardinality(...)`。

| 编号 | 归属域 | 定理名称 | 性质类别 | 形式化命题（明确拆分条件与保证） | 验证载体 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **T1** | 域 1 | 双层 DAG 守卫、唯一赢家与条件回写幂等 | Safety & Idempotency | `Executing(a) ⇒ (∀d ∈ Deps(Owner(a)): Work[d].state = Succeeded) ∧ a.spec_rev = Work[Owner(a)].accepted_rev`；`Cardinality({a ∈ Attempts(w): Accepted(a)}) ≤ 1`；同一 `operation_id` 携带一致参数与 `expected_remote_revision` 重试至多产生一次远端变更（异参拒绝、版本漂移报 `Conflict`）。 | Quint（M1）+ `proptest` |
| **T2** | 域 2 | 物理排他写、代际防脑裂与安全 GC | Mutual Exclusion | `∀x: Cardinality(LogicalOwners(x)) ≤ 1`；在隔离前提 `A03/A04` 下 `∀x: Cardinality(PhysicalWriters(x)) ≤ 1`；`Grant(x, g_new) ⇒ g_new > PrevGen(x)`；`State(x) ∈ {Revoking, Reclaiming, Deleting, Quarantined} ⇒ ¬CanGrant(x)`；`State(x) = Deleting ⇒ NoLease(x) ∧ NoLiveWriter(x) ∧ SnapshotBackedUp(x) ∧ EligibleForGC(x)`。 | Quint/TLC（M2）+ 故障注入 |
| **T3** | 域 4 | 交付物版本不可覆盖与派生总预算有界 | Consistency & Boundedness | 存在期内 `Published(r) ⇒ □(ContentOf(r) = PublishedContent(r))`（允许带审计墓碑删除）；`∀a: a ∉ Ancestors(a) ∧ depth(a) ≤ D_max`；`[v2.2 · B44]` `∀root: TotalSpawns(root) ≤ IssuedSpawnBudget(root)`，其中 `IssuedSpawnBudget = InitialSpawnBudget + Σ 经认证的人类补充量`。 | Lean + Quint（M1）+ Kani/`proptest` |
| **T4** | 域 5 | 必要授权、唯一来源、权限格棘轮与 L0 边界 | Authorization Safety | `[v2.2 · B45]` 4 式，精确文本见本表之后的「T4 v2.2 文本」。概述：（1）任何内核受控高危效果必有持久绑定的 `Intent` 和恰好 1 个授权来源（`Token`、`Grant`、`Rule`、`AutoMerge`），**必要非充分**，对黑盒 CLI 内部旁路的抵抗条件性依赖 `A01/A04`；（2）无 `AmendPolicy` 时 `EffectiveCap(a, t+1) ⊑ EffectiveCap(a, t)` 且恒满足 `EffectiveCap(child, t) ⊑ EffectiveCap(parent, t)`；（3）`AmendPolicy` 的 L0 证明义务；（4）`Auto(P)` 的定义。 | Lean（`KernelInv` 覆盖规则放行步）+ Quint/TLC（M3）+ Kani + `trybuild` |
| **T5** | 域 1/3/6/7/8 | 周期响应活性与无静默黑洞 | Conditional Liveness (`□◇`) | 在弱公平调度、有限超时与 `A14` 边界下，对每个已准入周期：`Admitted(w, g) ~> Terminal(w, g) ∨ VisibleAtRootInbox(w, g)`；且 `MergeEnqueued(a) ~> Integrated(a) ∨ Failed(a) ∨ Cancelled(a) ∨ MergeDecisionVisible(a)`。不假设人类必批或远端永不失败。 | TLC（M1/M2/M4 弱公平性） |
| **T6** | 域 6 | 内核重负载有界、槽位释放与无循环等待 | Boundedness & Deadlock-Freedom | 多维预算恒非负且所有重试环严格受上限/绝对期限约束；`WaitingChildren ∨ WaitingHuman ∨ Cooldown ⇒ ¬HoldsExecutionSlot`；资源严格按 `WorkspaceLease < HeavyPermit` 获取；`Cardinality(ReservedOrLiveHeavy) ≤ K` 且仅 `ConfirmedStopped` 可释放许可。 | Quint/TLC（M2）+ Kani |
| **T7** | 域 7 | 真实验证绑定与权威引用 CAS 线性化 | Linearizability | `MergeCommit(e) ⇒ e.old_oid = HEAD_pre(e.target_ref) ∧ e.new_oid = e.proof.candidate_oid ∧ e.proof.base_oid = e.old_oid ∧ e.proof.tree_oid = TreeOf(e.new_oid) ∧ e.proof.outcome = Passed ∧ Valid(e.proof, P_pre) ∧ HEAD_post(e.target_ref) = e.new_oid`。`[v2.2 · B46]` 原合取项 `e.proof.policy_rev = RequiredPolicy(e)` 改为 `Valid(e.proof, P_pre)`，`P_pre` 是 CAS 之前的策略信封，`Valid` 的定义见域 5。既有子引理 T7.2 强化为 `ReadyToMerge(a) ⇒ PassedProof(a) ∧ 证明绑定当前候选 ∧ Valid(proof(a), P)`。 | Lean + Quint/TLC（M4）+ Git 实验 |
| **T8** | 域 8 | 两阶段效果对账与有条件崩溃恢复 | Crash Fault Tolerance | 任意注入 `HostCrash` 后重建：不重用未确认停止资源（`OldWriterStoppedOrQuarantined`）；`Dispatching`/`Unknown` 先探测对账，禁止把 `Unknown` 自动转为 `FailedProven` 重试；稳定恢复窗口下 `PendingRecovery ~> Recovered ∨ Quarantined ∨ VisibleManualDecision`。 | TLC（M2/M3/M5）+ 故障注入 |
| **T9** | 域 9 | 读写平面非干扰与前缀游标折叠确定性 | Non-Interference & Determinism | 投影执行/慢消费不改变控制状态且不阻塞写面；`∀0 ≤ k ≤ n: Fold(Snapshot(k), L[k+1..n]) = Fold(Init, L[1..n])`（绑定 `projector_version` 与 `(from_exclusive, to_inclusive]`）。 | Quint（M4）+ `proptest` |

**`[v2.2 · B45]` T4 v2.2 文本**（必要授权、唯一来源、权限格棘轮与 L0 边界）：

```text
(1) ControlledHighRiskExec(e) ⇒
      DurableBoundIntent(e)
    ∧ ExactlyOne(src(e))
    ∧ (   ∃t: src(e) = Token(t) ∧ ConsumedMatchingToken(e, t)
        ∨ ∃g: src(e) = Grant(g) ∧ DeductedMatchingGrant(e, g)
        ∨ ∃r, p: src(e) = Rule(r, p) ∧ ActiveRule(r) ∧ Matches(r, m(e))
                 ∧ ValidPolicyProof(p, ExecuteStandingRule(r), m(e))
        ∨ ∃p: src(e) = AutoMerge(p) ∧ MergeCommit(e)
                 ∧ ¬Protected(CanonicalTarget(e))
                 ∧ ValidPolicyProof(p, EnqueueAutoMerge, e) )
    授权记录与 EffectIntent 在同一事务内提交。
    本式是必要条件，不是充分条件。对黑盒 CLI 内部旁路的抵抗依赖 A01、A04。

(2) 无 AmendPolicy 时 EffectiveCap(a, t+1) ⊑ EffectiveCap(a, t)，
    且恒有 EffectiveCap(child, t) ⊑ EffectiveCap(parent, t)。

(3) AmendPolicy(P, Δ, P') ⇒
      issued_by ∈ Human
    ∧ old_revision = P.policy_revision ∧ P'.policy_revision = P.policy_revision + 1
    ∧ ΔCap = Cap(P') \ Cap(P) ∧ ΔAuto = Auto(P') \ Auto(P)
    ∧ HumanConfirmedDenotation(ΔCap, ΔAuto)
    ∧ Cap(P') ⊆ HostMaximum
    ∧ ΔAuto ∩ HardProhibited = ∅           // K6、K7、K8、K9
    ∧ (ΔCap ≠ ∅ ⇒ auth ≥ Presence)
    ∧ (PresenceRequired(P, Δ, P') ⇒ auth ≥ Presence)

(4) Auto(P) = { (主体范围, 动作) | 在 P 下该动作不经任何 Human 事件即被放行 }。
    它包含规则匹配集合和 autonomy 各开关放行的跃迁。
```

`AutoMerge` 的分类：它属于 T7 受控提交协议，同时是 T4 的第 4 个授权来源。执行者记 `Kernel`，授权来源记 `AutoMerge(p)`。

### 4.1.1 v2.1 子引理清单（T1.3~T9.5）

v2.1 保留 T1~T9 的全部命题，并新增 11 条子引理。每条子引理都必须同时具备 2 类证据：安全性证明、正向可达性见证。只有安全性证明而没有可达性见证的子引理视为未通过（`[v2.1 · A05]`，防止前提不可满足造成的空洞通过）。

| 编号 | 归属 | 名称 | 形式化命题 | 验证载体 |
| :--- | :--- | :--- | :--- | :--- |
| **T1.3** | 域 1（E2、F06） | Worker 永不胜出 | `Child(a) ⇒ Work(a) = Work(parent(a)) ∧ state(a) ∉ {Verifying, ReadyToMerge, Integrating, Integrated} ∧ winner(Work(a)) ≠ a`；`state(a) = Returned ⇒ Child(a) ∧ HasReturnEvidence(a)`。 | Lean（`t1_worker_never_winner`）+ Quint M1（`inv_t1_worker_never_winner`）+ TLC M1 |
| **T1.4** | 域 1（E4、E1） | 完成种类全性与启动前置 | `Work[w].state = Succeeded ⇔ completion_kind(w) ≠ None`；被采纳的依赖解除下游阻塞（DAG 守卫只检查 `Succeeded`）；`Claim(w)` 发生的瞬间 `Runnable(w)` 成立。 | Lean（`t1_kind_iff_succeeded`、`t1_adopted_dependency_unblocks`、`t1_deferred_launch_requires_runnable`）+ Quint M1（`inv_t1_completion_total`） |
| **T4.3** | 域 5（E3、F07） | 专精 Bot 不提权与档位下限 | `EffectiveCap(s) ⊑ Requested`、`⊑ SettingsFloor`、`⊑ EffectiveCap(creator)`、`⊑ ResourceBound` 四式同时成立；任意长度的专精创建链上，后代有效权限 `⊑` 根权限；`tier(s) ≥ tier(creator) ∧ tier(s) ≥ settings_default ∧ tier(s) ≥ requested`。 | Lean（`t4_specialist_no_escalation`、`t4_specialist_chain_bounded_by_root`、`t4_specialist_tier_floor`）+ Kani（`specialist_spawn_no_escalation`、`sandbox_tier_join_ge_floor`） |
| **T4.4** | 域 4/5（E6、F13） | 信任污点单调 | `creation_trust(w) ≤ declared_trust(w)`；`∀d ∈ deps(w): creation_trust(w) ≤ creation_trust(d)`；`creation_trust` 写入后不变；`ExecutionTrust(a, t+1) ≤ ExecutionTrust(a, t)`；`ExecutionTrust(a, t) = UntrustedExternal ⇒ ¬AutoAllow(a, t)`。 | Lean（`t4_taint_le_declared`、`t4_taint_no_upstream_escalation`、`t4_untrusted_upstream_blocks_auto_allow`、`t4_taint_immutable`）+ Quint M1（`inv_t4_taint_monotone`）+ Kani（`trust_taint_fold_is_lower_bound`）+ 4^4 穷举 |
| **T4.5** | 域 2/5（E7、F14） | 仓库实例不匹配严格 no-op | 请求的 `repo_instance_id` 或 `mount_generation` 与内核当前值不同时，受保护状态在请求前后相等：`Mismatch(req, k) ⇒ Protected(Apply(k, req)) = Protected(k)`。本命题不假设 `repo_instance_id` 单调。 | Lean（`t4_repo_instance_mismatch_noop`）+ Quint M3（`inv_t4_repo_instance_bound`） |
| **T5.1** | 域 1（E1、F03） | 延迟启动条件活性 | 在稳定恢复（崩溃次数有限）和弱公平调度下：`Pending(w) ~> Launched(w) ∨ Cancelled(w) ∨ VisibleUpstreamWait(w)`。 | TLC M1（`DeferredLaunchResponse`） |
| **T6.2** | 域 6（E2、F04） | 父唤醒槽位所有权与全局并发上限 | `Cardinality(HeldSlots) ≤ MaxSlots`；`WaitingChildren(p) ⇒ ¬HoldsExecutionSlot(p)`；`Resume(p)` 只在 F04 的全部守卫成立时发生，并且恰好占用 1 个空闲槽位。 | Quint M1/M2（`inv_t6_slot_bound`）+ TLC M2 + Lean（`resumeFromChildren` 守卫） |
| **T7.3** | 域 7（F11） | 引用变更必经验证合并步 | 任意一步内核跃迁 `s → s'`，若 `HEAD' ≠ HEAD` 或 `mergeLog' ≠ mergeLog`，则该步是验证合并步：`HEAD = proof.base ∧ HEAD' = proof.candidate ∧ TreeOf(HEAD') = proof.tree ∧ outcome = Passed ∧ Parent(a) = None`。 | Lean（`t7_step_ref_mutation_verified`）+ Quint M4（`inv_t7_ref_mutation_verified`） |
| **T7.4** | 域 7（E4、F09） | 非代码采纳零合并 | `AdoptNonCode(a) ⇒ HEAD_post = HEAD_pre ∧ mergeLog_post = mergeLog_pre ∧ tree_oid(candidate(a)) = tree_oid(base(a))`。 | Lean（`t7_noncode_adoption_zero_merge`）+ Quint M1/M4（`inv_t7_noncode_adoption_zero_diff`） |
| **T8.3** | 域 8（E1、F01） | 延迟启动至多一次 | 任意崩溃与恢复序列下，每个 `WorkItem` 的延迟启动至多被认领 1 次，每个由延迟启动创建的尝试至多被物理派发 1 次；恢复只重新派发确证"无租约且无进程"的 `Queued` 尝试。 | Lean（`t8_deferred_launch_at_most_once`）+ Quint M1（`inv_t8_deferred_once`）+ TLC M1 |
| **T9.5** | 域 8/9（E5、F12） | 终态注意力闭环与索引等价 | `Terminal(a) ⇒ open_attentions(a) = ∅`；`AttentionResolved` 幂等；对任意事件前缀，内核未关闭索引等于 `ArbiterInboxProjector` 折叠结果的未关闭集合。 | Lean（`t9_attention_resolved_closes`、`t9_attention_resolved_idempotent`、`t9_kernel_index_eq_inbox_fold`）+ Quint M1（`inv_t9_attention_closure`） |

**正向可达性见证清单**（每条都是一个机器检查的存在性定理或一条 `run` 测试）：

1. 验证合并赢家可达：存在可达状态，其中某个根尝试经 `Verifying → ReadyToMerge → Integrated` 胜出，`completion_kind = VerifiedMerge`，`HEAD` 已推进。
2. 非代码采纳赢家可达：存在可达状态，其中某个根尝试被采纳，`completion_kind = NonCodeDecision`，`HEAD` 和 `mergeLog` 未变。
3. 子尝试返回与父唤醒可达：存在可达状态，其中子尝试处于 `Returned`，父尝试已从 `WaitingChildren` 回到 `Executing`。
4. 延迟启动崩溃恢复可达：存在执行序列 `record → claim → crash → recover → dispatch`，结束时派发计数为 1。
5. 信任污点降级可达：存在工单，其 `creation_trust` 严格低于 `declared_trust`。

### 4.1.2 v2.2 子引理清单（T1.5~T7.5）

`[v2.2 · B47]` v2.2 新增 7 条子引理：T1.5、T4.6、T4.7、T4.8、T5.2、T6.3、T7.5。T7.2 的强化见 T7 行。每条子引理同样必须具备安全性证明和至少 1 条正向可达性见证（`[v2.1 · A05]`）。

| 编号 | 归属 | 名称 | 验证载体 |
| :--- | :--- | :--- | :--- |
| **T1.5** | 域 1/7（B24） | 自主完结守卫 | Lean（`CoreKernelInvariants.lean` 的 `policyCompleteNonCode`）+ Quint M1 |
| **T4.6** | 域 5（B36） | 软偏好无干扰 | Lean（`AutonomyNonInterference.lean`，双运行关系证明）+ Quint M3 |
| **T4.7** | 域 5/8（B34、B35、B43） | 人类主体不可伪造 | Lean（`Audit.lean`、`MigrationNoForge.lean`）+ Quint/TLC M3 + `trybuild` + Kani |
| **T4.8** | 域 5（B26~B32） | 授权档位上限与规则守卫 | Lean（`AuthorizationTiers.lean`、`PolicyDeps.lean`）+ Quint/TLC M3 + Kani（`offered_tiers` 穷举） |
| **T5.2** | 域 8（B39） | 中断可见与原位续接围栏 | Lean（`InterruptionResume.lean`）+ Quint M1/M5 + TLC M1（第 e 式） |
| **T6.3** | 域 6（B11~B14） | 自治有界 | Lean（`AutonomyBudget.lean`，良基证明）+ Quint M2 + TLC M2（第 d、e 式） |
| **T7.5** | 域 7（B20~B23） | 自动合并守卫 | Lean（`AutoMerge.lean`）+ Quint/TLC M4 |

**T1.5 自主完结守卫**

```text
PolicyComplete(a, s, s') ⇒
    Parent(a) = None
  ∧ Candidates_s(Work(a)) = {a}
  ∧ winner_s(Work(a)) = None
  ∧ NoPendingGitCAS_s(Work(a))
  ∧ ActiveWorkAndRevisionMatch_s(a)
  ∧ ValidWorkspaceIdentityAndGeneration_s(a)
  ∧ NoUnconfirmedPhysicalWriter_s(a)
  ∧ CleanSnapshot_s(a)
  ∧ TreeOf(candidate(a)) = TreeOf(base(a))
  ∧ LiveTree_s(a) = TreeOf(base(a))
  ∧ ExecutionTrust_s(a) ≥ InternalDerived
  ∧ P_s.autonomy.auto_complete_noncode
  ∧ ValidPolicyProof(s, CompleteNonCode, a)
  ∧ open_attentions_s(a) = ∅
  ∧ UnresolvedEffects_s(a) = ∅           // 无 Intent、Dispatching、Unknown
  ∧ HEAD_s' = HEAD_s ∧ mergeLog_s' = mergeLog_s
  ∧ winner_s'(Work(a)) = a
  ∧ completion_kind_s'(Work(a)) = NonCodeDecision
```

单候选检查与胜出写入在同一事务内。

**T4.6 软偏好无干扰**

```text
πauth(s) = ( PolicyEnvelope, EffectiveCap, ExecutionTrust, 强制隔离能力,
             受保护资源, 活跃 Grant, 审批绑定, 仓库绑定, 预算上限 )

(a) πauth(s1) = πauth(s2) ∧ m1 = m2
    ⇒ AuthorizationDecision(s1, m1) = AuthorizationDecision(s2, m2)
    ∧ OfferedTiers(s1, m1) = OfferedTiers(s2, m2)

(b) SoftPreferenceMutation(s, s') ⇒ πauth(s') = πauth(s)
    其中 SoftPreferenceMutation 包含 AutonomyGrant 的提议、创建、撤销、拒绝。

(c) 对结构校验合法、OptionId 集合相同的 2 个 AskHuman 申报，
    以及任意 2 个 HumanAnswered 回答文本：
    后继状态的 πauth 相等。
```

配套约束：规则提议与软偏好提议分开计数，各 ≤ 3。长度与条数校验在解码层完成，不进入 `πauth`。软偏好文本改变提示词长度，从而改变 Token 消耗，这是预期行为，预算**上限**不变。本命题是权限观察投影 `πauth` 上的关系性质，不要求全内核 `Enabled` 集合相等。

**T4.7 人类主体不可伪造**

```text
(a) ∀ e ∈ CommittedV4Events: e.principal = Human(u) ⇒
      ∃! c ∈ AcceptedArbiterCommands:
          c.id = e.command_id ∧ c.user = u
        ∧ c.repo_instance_id = e.repo_instance_id
        ∧ c.mount_generation = e.origin_mount_generation
        ∧ c.auth_method = e.auth_method
        ∧ AuthenticatedAtAcceptance(c)
        ∧ PayloadBound(c, e) ∧ PermittedEventKind(c.kind, e.kind)
        ∧ AuthorizedTransaction(c, e.transaction_id)

(b) CommandCommitted(c) ⇒ AtMostOneAuthorizationTransaction(c)

(c) HistoricalHumanV3(e) ⇒
      ¬CanMintAuthority(e) ∧ ¬CanServeAsPresenceEvidence(e) ∧ ¬CanAuthorizeNewRule(e)

(d) e.principal = Policy(k) ⇒
      k ∈ PolicyDecisionKind ∧ ValidPolicyProof(e)
    ∧ e 不铸造 ApprovalToken，不创建 ScopedGrant、StandingRule、AutonomyGrant，
      不改变 PolicyEnvelope，不补充预算，不关闭 Approval 类注意力项

(e) HumanAnswered(e) ⇒ AuthorizationState(s') = AuthorizationState(s)

(f) ResumeInterrupted(e) ∧ authority(e) ≠ Human ⇒ e.principal ≠ Human
```

第（a）式只量化 `schema_version = 4` 的已提交事件。v3 历史里的 `Human` 主体事件由第（c）式约束。

**T4.8 授权档位上限与规则守卫**

```text
(a) Decide(m, tier) ⇒ tier ∈ OfferedTiers(s_decide, m)        // 裁决事务内重算
    Deny(m) ⇒ 不发卡 ∧ 无任何档位

(b) OfferedTiers(s, m) = ⋂_{K ∈ Classes(m)} Row(K)             // 类集合，取交集
    ProtectedHit(m) ⇒ OfferedTiers ⊆ {Once}
    ExecutionTrust(a) = UntrustedExternal ⇒
        Always ∉ OfferedTiers
      ∧ (Session ∈ OfferedTiers ⇒ Classes(m) ⊆ {K1a, K1b, K2, K3} ∧ EnforcedIsolation(a))
    Tier(a) = 0 ⇒ 卡片上的 Always 要求 Presence

(c) RuleCreated(r, s, s') ⇒
      issued_by(r) ∈ Human
    ∧ class(r) ∈ {K1a, K1b, K1c, K2, K3, K4, K5}
    ∧ ¬ProtectedOverlap(r)
    ∧ Cardinality(ActiveRules_s') ≤ 50 ∧ Cardinality(AllBotsRules_s') ≤ 10
    ∧ (Shell(r) ⇒ exe_digest(r) ≠ None ∧ entry_closure(r) ≠ ∅ ∧ ¬ShimOrBatch(r))
    ∧ (origin(r) = Card ⇒ ⟦predicate(r)⟧ ⊆ DisplayedScope(m_origin))
    ∧ (¬PresenceFree(r, s) ⇒ auth(r) ≥ Presence)

    PresenceFree(r, s) ⇔
        origin(r) = Card ∧ bots(r) = One(b) ∧ Tier(b) ≥ 1
      ∧ class(r) ∈ {K1a, K1b, K2, K3}
      ∧ predicate(r) = generalize(m_origin)                    // 未经人工扩大
      ∧ (class(r) ∈ {K1b, K2} ⇒ EnforcedIsolation(b))
      ∧ 写入对象位于尝试私有工作区，且可由回合边界快照恢复
      ∧ ¬∃ r2 ∈ ActiveRules_s: bots(r2) ≠ One(b) ∧ predicate_core(r2) = predicate_core(r)

(d) AllowedByRule(m, r, s) ⇒
      ¬Revoked(r) ∧ Matches(r, m) ∧ ¬ProtectedHit(m)
    ∧ ExecutionTrust(a) ≥ InternalDerived ∧ m ∈ EffectiveCap(a)
    ∧ ExecutedObjectDigest(m) = exe_digest(r)
    ∧ ∀(p, oid) ∈ entry_closure(r): BlobAt(workspace(a), p) = oid
    ∧ (class(r) ∈ {K1b, K2} ⇒ EnforcedIsolation(a))
    ∧ Valid(proof, P_s)

(e) GrantDeducted(m, g, s, s') ⇒
      InScope(a, g) ∧ uses_s(g) > 0 ∧ uses_s'(g) = uses_s(g) − 1
    ∧ ¬Expired(g) ∧ ¬Revoked(g) ∧ ¬TerminalWork(g) ∧ ¬SpecDrifted(g)
    ∧ mount_generation(g) = current ∧ Valid(g, P_s) ∧ ¬ProtectedHit(m)
    ∧ (   ExecutionTrust(a) ≥ InternalDerived
        ∨ (taint_ack(g) ∧ Classes(m) ⊆ {K1a, K1b, K2, K3} ∧ EnforcedIsolation_s(a)) )

(f) Dispatch(e, s) ⇒ SourceStillValid(src(e), s)               // Tx2 重检
    ¬SourceStillValid ⇒ phase'(e) = CancelledBeforeDispatch

EnforcedIsolation(a) ⇔ Tier(a) ≥ 1 ∧ network_denied ∧ workspace_only_write
                       ∧ git_dir_readonly ∧ bot_home_readonly    // 取驱动上报的强制能力
InScope(a, g) ⇔ Work(a) = g.scope.work_item_id
              ∧ (a = g.scope.root_attempt_id ∨ g.scope.root_attempt_id ∈ Ancestors(a))
```

读法说明：`class(r)` 是类集合 `action_class` 的每个元素（域 5）。非 Shell 规则没有 `exe_digest`，第（d）式的 `ExecutedObjectDigest` 合取项只对 Shell 规则求值。第（e）式的 `EnforcedIsolation` 在扣减时求值，不在签发时求值。`Row(K)` 是域 5 的档位矩阵。

**T5.2 中断可见与原位续接围栏**

```text
(a) Interrupted(t, i) ⇒
      state(t) = WaitingHuman(Interrupted(i)) ∧ ¬HoldsExecutionSlot(t)
    ∧ WorkspaceRetained(t) ∧ SnapshotBackedUp(t, i) ∧ FactDurable(i)
    ∧ VisibleAtRootInbox(t, i)

(b) Interrupt(t, s, s') ⇒ ∀x ≠ t: state_s'(x) = state_s(x)      // 不连坐兄弟任务

(c) Resume(t, i, auth, s, s') ⇒
      state_s(t) = WaitingHuman(Interrupted(i)) ∧ CurrentEpoch(t, i)
    ∧ Authorized(auth, t, s)
    ∧ UnresolvedEffects_s(t) ∩ {Dispatching, Unknown} = ∅
    ∧ 续接不关闭任何 Approval 类注意力项，不改变 src、Grant、规则
    ∧ ValidWorkspaceIdentityAndGeneration_s(t) ∧ NoUnconfirmedPhysicalWriter_s(t)
    ∧ ActiveWorkAndRevisionMatch_s(t)
    ∧ BudgetReserved(root(t), s, s') ∧ 恰好占用 1 个空闲槽位
    ∧ (auth ≠ Human ⇒ now ≥ not_before(i) ∧ resume_count(i) < MaxResumes)
    ∧ ExecutionTrust_s'(t) ≤ ExecutionTrust_s(t)
    ∧ ∀x ≠ t: state_s'(x) = state_s(x)

    Authorized(Human(c), t, s)  ⇔ 命令 c 经 T4.7(a) 绑定 (t, i)
    Authorized(Owner(o), t, s)  ⇔ Owns(o, t, s)
    Authorized(SelfTriage, t, s) ⇔ P_s.autonomy.auto_continue
                                   ∧ ExecutionTrust_s(t) ≥ InternalDerived

(d) Resume 的守卫不读取 InterruptionFact 的 observed 字段，
    唯一例外是用 retry_after_ms 抬高 not_before。

(e) 弱公平与 A14 下：
    Interrupted(t, i) ~> Resumed(t, i) ∨ Terminal(t) ∨ □VisibleAtRootInbox(t, i)
```

**T6.3 自治有界**

```text
μ(root) = (turns_left, tokens_left, wall_left, spawns_left, teammate_left)

(a) NonHumanStep(s, s') ⇒ μ(s') ≤ μ(s)                         // 分量序
(b) AutonomousTurnAdmission(s, s') ⇒ turns_left(s') = turns_left(s) − 1
    该式覆盖 Continue、父唤醒、评审回合、应答回合、ResumeInterrupted 准入的回合。
(c) 回合准入 ⇒ 同事务预留 tokens 与 wall；预留不足时不准入。
(d) BudgetExhausted(root) ~> Terminal(root) ∨ VisibleBudgetDecision(root)
(e) Recovery(s, s') ⇒ AvailableBudget(s') ≤ DurableOrSafelyReconciledBudget(s)
(f) μ 只在经认证的 Human 补充步增加；同一命令至多充值 1 次。
(g) 对每个中断 i：非 Human 的 ResumeInterrupted 次数 ≤ MaxResumes，
    且相邻 2 次的间隔 ≥ Backoff(resume_count)。
```

结论：两次 `Human` 事件之间的自主回合数有限。`Yield`、`Cooldown`、等待回答不逐步消耗 `μ`，它们由等待对象期限和 T5、T5.2 的响应路径约束。读法说明：`μ` 的 `tokens_left` 和 `wall_left` 按已结算余额计量。预留不改变 `μ`，只减少可用额（可用额 = 已结算余额 − 未结算预留）。结算按实际用量减少 `μ`。因此预留与结算都满足第（a）式。

**T7.5 自动合并守卫**

```text
(a) AutoMergeEnqueue(a, s) ⇒ EligibleAtEnqueue(a, s)

(b) AutoMergeCAS(a, s, s') ⇒
      QueueHead(a, s) ∧ Parent(a) = None
    ∧ Candidates_s(Work(a)) = {a} ∧ winner_s(Work(a)) = None
    ∧ Valid(VerifiedCandidate(a), P_s) ∧ Valid(ReviewProof(a), P_s)
    ∧ ReviewProofBound(a)            // 3 个 OID 与 VerifiedCandidate 相同；独立评审会话
    ∧ CanonicalTargetVerified(a, s) ∧ ¬Protected(CanonicalTarget(a), s)
    ∧ protected_hits(candidate(a)) = ∅
    ∧ AntiTamperClean(a)             // 不触及配方 entry_closure；无用例减少、新增 skip
    ∧ RecipeBound(a, s)              // 配方与 entry_closure 取自 CAS 时的目标基线
    ∧ min(creation_trust(Work(a)), ExecutionTrust(a)) ≥ InternalDerived
    ∧ P_s.autonomy.auto_merge = On ∧ CanonicalTarget(a) 匹配 target_patterns
    ∧ T7(a, s, s')
    ∧ src = AutoMerge(p) ∧ ValidPolicyProof(p, EnqueueAutoMerge, a)

(c) □ ({main, master, DefaultBranch_s} ⊆ ProtectedBranches_s)
    AmendPolicy 不得把这 3 项移出集合。
```

A17 的降级边界：`reviewer_family ≠ author_family` 写入 `EligibleAtEnqueue`，不写入（b）的安全合取项。A17 失效时（b）仍然成立。家族未知时视为与作者相同。

**v2.2 正向可达性见证清单**（共 32 条，每条都是机器检查的存在性定理或 `run` 测试）：

| 编号 | 见证 |
| :--- | :--- |
| W01 | `Policy` 自主完结可达：`completion_kind = NonCodeDecision`，事件主体为 `Policy`，`HEAD` 未变 |
| W02 | `AutoMerge` 可达：目标是非受保护分支，`HEAD` 推进，授权来源为 `AutoMerge(p)`，T7.5（b）全部成立 |
| W03 | 自主续行后预算耗尽可达：连续 `Continue` 直到 `WaitingHuman`，并且收件箱可见 |
| W04 | 软偏好创建可达：`Human` 确认后软偏好集合非空，并且 `πauth` 与确认前相同 |
| W05 | `spawn_workers(k)` 可达：`k ≥ 2` 个子尝试全部 `Returned`，父尝试恢复 |
| W06 | `Once` 可达：令牌签发并消费，动作执行 1 次 |
| W07 | `Session` 可达：`ScopedGrant` 签发后，同一工单内连续放行 ≥ 2 个动作，第 2 个动作不发卡 |
| W08 | `Always` 可达：规则写入后，另一个工单的同类动作被放行，授权来源为 `Rule(r, p)` |
| W09 | 规则撤销可达：撤销后同类动作重新发卡 |
| W10 | 污点尝试获得合规、明确确认的 K1a 或 K1b 限域授权，成功执行，并且仍保持 `UntrustedExternal` |
| W11 | 污点尝试读取人类回答后保持 `UntrustedExternal` |
| W12 | K4、K5 的在场规则被合法创建和匹配 |
| W13 | 在场证明不可用时，低风险合法操作仍可进行，高风险写入被拒 |
| W14 | 软偏好文本不同，固定受控 manifest 的授权结果和档位结果相同 |
| W15 | `HumanAnswered` 合法关闭澄清项，同时保留独立的待批请求 |
| W16 | Bot 指认历史动作，`Human` 确认规则，原效果的执行次数不增加 |
| W17 | `Session` 最后 1 次剩余次数由 1 变为 0 |
| W18 | 依赖节变更使授权失效后，重新授权成功 |
| W19 | 策略连续变化导致重验耗尽，合并决议在根收件箱可见 |
| W20 | 已有 `Intent` 在规则撤销后转为 `CancelledBeforeDispatch` |
| W21 | 已处于 `Dispatching` 的效果在规则撤销后完成对账 |
| W22 | v3 与 v4 混合历史成功重放，旧 `ScopedGrant` 全部失效 |
| W23 | CAS 成功、回执写入前崩溃，恢复后只记录 1 次正确赢家 |
| W24 | 队友回答、超时、取消 3 条路径都释放槽位，并且恢复或升级 |
| W25 | 多候选人工择一后，唯一赢家得到合法合并 |
| W26 | 合法的人类预算补充后恢复执行，重复命令不重复充值 |
| W27 | 8 个尝试并行，人类为第 9 个动作建规则，8 个尝试的卡片、授权、已验证候选全部保持有效 |
| W28 | 撤销规则后，引用它的未分发 `Intent` 转 `CancelledBeforeDispatch`，其他规则照常放行 |
| W29 | 3 个子尝试中 2 个中断、1 个健康返回；父尝试被唤醒，续接 2 个；3 个全部 `Returned` |
| W30 | 人类向归属 Bot 发消息，该 Bot 续接它派发给另一个 Bot 的中断工单 |
| W31 | `auto_continue = true` 的根尝试中断后，自身 Bot 在退避到期后续接，并申报 `AskHuman` |
| W32 | 续接次数达到上限后停在收件箱，人类续接成功 |

W01~W09 取自 v2.2 草案 5.5，W10~W26 取自 `reviews/v2.2-astra-6.3.md` 8.4，W27~W32 取自 `reviews/v2.2-synthesis.md` 5.3。

## 4.2 Assume-Guarantee 环境假设矩阵（A01~A18）

| 编号 | 环境假设 | 现实失效风险 | 击穿后果 | v2.0 容错内化机制 |
| :--- | :--- | :--- | :--- | :--- |
| **A01** | CLI 主动申报全部高危动作 | 条件性高影响 | T4 完整性失效 | 内核代执行 `ActionManifest` + Tier 1+ 沙箱物理拦截 |
| **A02** | CLI 退出码与错误文本分类准确 | 高 | 误判成功或无限冷却 | 内核独立验证 + `AuthExpired`/`InfraError` 隔离 + 冷却上限 |
| **A03** | 进程组信号等价于整棵进程树停止 | 中 | 孤儿写与双写 | 平台监督（JobObject/cgroup/supervisor）+ `Unknown` 隔离 |
| **A04** | OS 沙箱跨平台隔离能力对等 | 条件性 | 凭据/出网逃逸 | `IsolationCapabilities` 分级（Tier 0/1/2）与外部工单门禁 |
| **A05** | 内核队列是 `.git` 唯一写者 | 高 | 外部客户端冲突 | 独立 `GIT_DIR` + 私有集成仓 + 真实 CAS + 锁忙有界重试 |
| **A06** | 文件检查与操作对象身份恒同 | 中 | TOCTOU / 误删 | 绑定物理对象身份、`tree_oid` 物化执行、GC 冻结代际 |
| **A07** | 目录改名/跨卷移动/删除原子成功 | 中 | 半初始化/半清理 | 临时对象 + 完成标记 + `Reclaiming` 退避删除 |
| **A08** | SQLite WAL 保证任意物理掉电持久 | 中 | 消费记录丢失 | 显式声明存储持久模型 + WAL 失败即停 + 故障测试 |
| **A09** | 墙钟单调且跨重启连续 | 高 | 过期绕过 | 单调计时算活跃预算，跨重启过期判定失效关闭 |
| **A10** | 心跳缺失等价于进程已死亡 | 高 | T2/T8 脑裂 | 心跳缺失仅触发怀疑 → 撤销 → 退出确认或隔离 |
| **A11** | 外部请求超时等价于未执行 | 高 | 重复回写/推送 | `Unknown` 安全态 + 幂等查询对账，禁盲重试 |
| **A12** | 正则脱敏可识别全部密钥 | 条件性高影响 | 凭据外传 | 源头隔离 + 结构化白名单 + 补丁检测隔离 + CSP |
| **A13** | Upcaster 对所有旧事件无损升级 | 中 | 恢复造权 | 4 阶段重建，禁默认补值造证明，未知安全事件阻断恢复 |
| **A14** | 人类仲裁员最终必然响应 | 高 | 无条件终止性不可证 | 将 `VisibleAtRootInbox` 定义为独立合法响应终态 |
| **A15** | 外部工单平台支持相同幂等与条件更新 | 高 | 回写漂移 | JSON-RPC 握手显式声明能力位，不支持时降级人工确认 |
| **A16** | `[v2.1 · F01、F14]` 路径相同等价于仓库相同；恢复时"无进程记录"等价于"无物理进程" | 高 | 决议落到错误仓库；延迟启动的尝试被重复派发 | 持久化 `repo_instance_id` 绑定物理仓库身份，挂载前比对；`mount_generation` 拦截跨重挂载请求；恢复时对账工作区身份、租约代际、物理进程状态，歧义进入 `Quarantined` / `WaitingHuman` |
| **A17** | `[v2.2 · B48]` 宿主如实申报驱动的模型家族 | 高（经代理转发时家族申报失真） | T7.5 的异模型评审条件退化 | 该条件只写入 `EligibleAtEnqueue`，不承担安全性；T7.5（b）的其余条件仍然成立；家族未知时视为与作者相同；评审必须来自独立的只读评审会话；预留 `family_evidence` |
| **A18** | `[v2.2 · B48]` OS 在场接口如实返回，并且调用方是内核进程 | 未实测 | 在场证明被伪造或重放，高危规则与 `Cap` 放宽被冒名写入 | 内核进程自己调用 OS 接口，请求体和前端不传递结果；挑战绑定命令摘要并且单次使用；缓存的认证结果不算在场；无提供方时返回 `PresenceUnavailable`，不回退到会话密钥（§6.3） |

## 4.3 修订后核心状态集与可执行 Quint 蓝本

### 核心状态集合（Model 层语义真值）

- **`WorkState`（8 态）**：`Blocked | Runnable | Running | WaitingHuman | IntegrationPending | Succeeded | Failed | Cancelled`
- **`AttemptState`（14 态，`[v2.1 · E2]`）**：`Queued | Executing | WaitingChildren | WaitingHuman | Cooldown | Verifying | ReadyToMerge | Integrating | Cancelling | Recovering | Integrated | Failed | Cancelled | Returned`
  - 终态共 4 个：`Integrated`、`Failed`、`Cancelled`、`Returned`。
  - `Returned` 只属于子尝试：子尝试完成委派任务并交回返回证据后进入 `Returned`。根尝试不进入 `Returned`。
  - 被采纳的非代码尝试进入 `Integrated`，由 `CompletionKind = NonCodeDecision` 区分它与验证合并赢家。
- **`CompletionKind`（`[v2.1 · E4]`，`WorkItem` 的正交子状态）**：`VerifiedMerge | NonCodeDecision`。`WorkItem.completion_kind: Option<CompletionKind>`，满足 `state = Succeeded ⇔ completion_kind ≠ None`。
- **`DeferredLaunchPhase`（`[v2.1 · E1]`）**：`Pending | Launched(attempt_ids) | Cancelled`。合法跃迁只有 2 条：`Pending → Launched`、`Pending → Cancelled`。
- **`TrustLevel`（`[v2.1 · E6]`，4 元全序）**：`UntrustedExternal < InternalDerived < HumanAuthored < TrustedKernel`。
- **`TurnOutcome`（`[v2.1 · F05]`）**：在既有取值之外新增 `Yielded`。
- **`TurnOutcome`（`[v2.2 · B04、B49]`）**：封闭的 4 种取值 `AskHuman | Complete | Continue | Yield { waiting_on }`，缺省 `AskHuman`。v2.1 的 `Yielded` 等于 `Yield { waiting_on: Children }`。
- **`[v2.2 · B49]` `AttemptState` 保持 14 态**。中断现场复用既有状态 `WaitingHuman`，用等待原因 `Interrupted(i)` 区分，写作 `WaitingHuman(Interrupted(i))`。终态仍是 4 个。`ade-projector` 的状态枚举取模仍为 `% 14`。
- **`RootBudget`（`[v2.2 · B11]`）**：`{ turns, tokens, active_wall_ms, spawns, teammate_calls }`，5 个分量恒非负。
- **`PolicyEnvelope` 分节（`[v2.2 · B25]`）**：`SectionKey = Cap(Host) | Cap(Bot(BotId)) | Protected | Recipe(TargetRef) | Autonomy | Rule(RuleId)`。形式化模型把每个节抽象为 `Same | Changed`，把规则与授权的容量抽象为 `Empty | BelowLimit | AtLimit | Overflow`。
- **`InterruptionFact`（`[v2.2 · B39]`）**：字段见域 8 中断契约第 1 条。模型层保留 `interruption_id`、`attempt_epoch`、`resume_count`、`not_before`、效果相位集合、工作区代际。
- **`AuthorizationSource`（`[v2.2 · B42]`）**：`Token | Grant | Rule | AutoMerge`。
- **`AuthorizationDecision`（`[v2.2 · B27]`）**：`Allow | RequireHumanApproval | Deny`。
- **正交子状态**：
  - `WaitReason = Approval | Clarification | DependencyFailure | BudgetExhausted | RateLimitExhausted | MergeConflict | ReverifyExhausted | ExternalSpecDrift | RecoveryUnknown | FlakyOrInfra | AuthExpired | Interrupted(InterruptionId)`（`[v2.2 · B39]` 新增 `Interrupted`；`RateLimitExhausted` 在 v4 不再产生，见域 6）
  - `VerifyOutcome = None | Pending | Passed | Failed | Flaky | InfraError | Invalidated`
  - `ProcessState = Absent | Starting | Running | Stopping | Stopped | Unknown`
  - `WorkspaceState = Absent | Provisioning | Idle | Leased | Revoking | Retained | Reclaiming | Deleting | Quarantined`
  - `EffectPhase = Intent | Dispatching | Committed | FailedProven | Unknown | CancelledBeforeDispatch`

> Rust 层无需为 `14 × 6` 组合全量构建泛型 Typestate，仅对 4 类核心凭证实施强 Typestate 约束（见 §5.2）。

### 修正版核心 Quint 蓝本（含 `init` / `step` / 真实不变量 / 无零验证合入）

> `[v2.1]` 下面的蓝本是 v2.0 的示意模型，v2.1 保留原文不改。v2.1 的 `Returned`、`CompletionKind`、延迟启动、信任污点、仓库实例绑定以 `specs/quint/m1~m5` 的可执行模型为准。
>
> `[v2.2 · B49]` v2.2 同样保留蓝本原文不改。蓝本与 v2.2 正文有 5 处差异，这 5 处一律以正文和 `specs/quint/m1~m5` 为准，蓝本不构成反例：
> 1. 蓝本的 `AttemptState` 只列 11 个取值。权威定义是上文的 14 态。
> 2. 蓝本的 `inv_auth_before_effect` 只建模 `Token` 这 1 个授权来源。T4 第 1 式的 4 个来源（`Token`、`Grant`、`Rule`、`AutoMerge`）和 `ExactlyOne` 由 M3 建模。
> 3. 蓝本的 `budget` 是单尝试的整数抽象。`RootBudget` 的 5 个分量、预留与结算由 M2 建模。
> 4. 蓝本的 `WaitingHuman` 不带等待原因，`request_approval` 无条件进入 `WaitingHuman`。`TurnOutcome` 分支、`Interrupted(i)`、`resume_interrupted`、`Owns` 由 M1 建模。
> 5. 蓝本的 `begin_merge_cas` 把 CAS 和逻辑闭环写成 1 步，也不比较策略。持久合并意图、`Valid(proof, P)`、入队与 CAS 双时点由 M4 建模。

```quint
module ade_microkernel_v2 {
  type WorkState = WBlocked | WRunnable | WRunning | WWaitingHuman | WSucceeded | WFailed | WCancelled
  type AttemptState =
    | Queued | Executing | WaitingHuman | Cooldown
    | Verifying | ReadyToMerge | Integrating | Integrated
    | Failed | Cancelled | Recovering
  type VerifyState = VNone | VPending | VPassed | VFailed | VFlaky | VInvalidated
  type EffectPhase = EIntent | EDispatching | ECommitted | EFailedProven | EUnknown
  type TreeState = TIdle | TLeased | TRetained | TDeleting | TQuarantined | TAbsent

  type Attempt = {
    id: int,
    work_id: int,
    epoch: int,
    state: AttemptState,
    tree_id: int,
    lease_gen: int,
    budget: int,
    reverify_budget: int,
    cooldown_left: int,
    base_oid: int,
    cand_oid: int,
    verify: VerifyState,
    verified_base: int,
    verified_cand: int,
    pending_req: int
  }

  type Effect = {
    id: int,
    attempt_id: int,
    kind: str,        // "action" | "merge"
    old_oid: int,
    new_oid: int,
    phase: EffectPhase
  }

  pure val ATTEMPTS = Set(1, 2)
  pure val TREES = Set(1, 2)
  pure val MAX_HEAVY = 1
  pure val MAX_BUDGET = 2
  pure val MAX_REVERIFY = 2
  pure val MAX_COOLDOWN = 1

  var work_state: int -> WorkState
  var winner: int -> int             // work_id -> attempt_id (0 = 未定)
  var target_head: int
  var next_gen: int
  var next_req: int
  var next_effect: int
  var host_crashed: bool

  var tree_state: int -> TreeState
  var tree_gen: int -> int
  var tree_owner: int -> int         // 0 = 无持有者
  var live_writers: int -> Set[int]  // 物理写者集合（用于建模 A03/A10）
  var active_heavy: Set[int]         // 持重载许可的 attempt_id

  var attempts: int -> Attempt
  var issued_tokens: Set[(int, int, int)]    // (attempt_id, epoch, req_id)
  var consumed_tokens: Set[(int, int, int)]
  var effects: int -> Effect
  var merged_history: Set[(int, int, int, int)] // (attempt_id, old_oid, cand_oid, verified_cand)

  // ===== 核心安全不变量（与定理一一对应） =====
  val inv_type_ok =
    active_heavy.size() >= 0 and active_heavy.size() <= MAX_HEAVY

  // T1: Best-of-N 唯一赢家
  val inv_unique_winner =
    ATTEMPTS.forall(i =>
      ATTEMPTS.forall(j =>
        (i != j and attempts.get(i).work_id == attempts.get(j).work_id)
          implies not (attempts.get(i).state == Integrated and attempts.get(j).state == Integrated)
      )
    )

  // T2: 逻辑租约与物理写者互斥
  val inv_physical_mutual_exclusion =
    TREES.forall(t => live_writers.get(t).size() <= 1)

  // T4: 任何已执行 action 效果必须来自已消费令牌（必要条件）
  val inv_auth_before_effect =
    effects.keys().forall(eid =>
      val ef = effects.get(eid)
      ef.kind == "action" implies consumed_tokens.exists(tok => tok._1 == ef.attempt_id)
    )

  // T6: 重型信号量上限 + 预算非负 + 等待态不占预算循环
  val inv_heavy_and_budget =
    active_heavy.size() <= MAX_HEAVY and
    ATTEMPTS.forall(i =>
      val a = attempts.get(i)
      a.budget >= 0 and a.reverify_budget >= 0 and a.cooldown_left >= 0
    )

  // T7: 零验证合入不可达，且验证基线/候选严格匹配实际合入
  val inv_verified_merge_linearization =
    merged_history.forall(m => m._3 == m._4 and m._2 > 0 and m._3 > 0)

  val inv_all_safety = all {
    inv_type_ok,
    inv_unique_winner,
    inv_physical_mutual_exclusion,
    inv_auth_before_effect,
    inv_heavy_and_budget,
    inv_verified_merge_linearization
  }

  action init = all {
    work_state' = Map(100 -> WRunnable, 101 -> WRunnable),
    winner' = Map(100 -> 0, 101 -> 0),
    target_head' = 1,
    next_gen' = 1,
    next_req' = 1,
    next_effect' = 1,
    host_crashed' = false,
    tree_state' = Map(1 -> TIdle, 2 -> TIdle),
    tree_gen' = Map(1 -> 0, 2 -> 0),
    tree_owner' = Map(1 -> 0, 2 -> 0),
    live_writers' = Map(1 -> Set(), 2 -> Set()),
    active_heavy' = Set(),
    attempts' = Map(
      1 -> { id: 1, work_id: 100, epoch: 1, state: Queued, tree_id: 0, lease_gen: 0,
             budget: MAX_BUDGET, reverify_budget: MAX_REVERIFY, cooldown_left: MAX_COOLDOWN,
             base_oid: 0, cand_oid: 0, verify: VNone, verified_base: 0, verified_cand: 0, pending_req: 0 },
      2 -> { id: 2, work_id: 101, epoch: 1, state: Queued, tree_id: 0, lease_gen: 0,
             budget: MAX_BUDGET, reverify_budget: MAX_REVERIFY, cooldown_left: MAX_COOLDOWN,
             base_oid: 0, cand_oid: 0, verify: VNone, verified_base: 0, verified_cand: 0, pending_req: 0 }
    ),
    issued_tokens' = Set(),
    consumed_tokens' = Set(),
    effects' = Map(),
    merged_history' = Set()
  }

  // 初始绝不赋予验证资格（修复 v1.0 五步零验证合入反例）
  action acquire_lease(aid: int, tid: int): bool = {
    val a = attempts.get(aid)
    all {
      not host_crashed,
      a.state == Queued,
      work_state.get(a.work_id) == WRunnable,
      tree_state.get(tid) == TIdle,
      live_writers.get(tid).size() == 0,
      next_gen' = next_gen + 1,
      tree_state' = tree_state.set(tid, TLeased),
      tree_gen' = tree_gen.set(tid, next_gen),
      tree_owner' = tree_owner.set(tid, aid),
      live_writers' = live_writers.set(tid, Set(aid)),
      work_state' = work_state.set(a.work_id, WRunning),
      attempts' = attempts.set(aid, {
        ...a, state: Executing, tree_id: tid, lease_gen: next_gen,
        base_oid: target_head, verify: VNone, verified_base: 0, verified_cand: 0
      }),
      winner' = winner, target_head' = target_head, next_req' = next_req,
      next_effect' = next_effect, host_crashed' = host_crashed,
      active_heavy' = active_heavy, issued_tokens' = issued_tokens,
      consumed_tokens' = consumed_tokens, effects' = effects, merged_history' = merged_history
    }
  }

  // 申请高危动作并释放执行槽位（不伪造风险/摘要）
  action request_approval(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      not host_crashed,
      a.state == Executing,
      a.budget > 0,
      not active_heavy.contains(aid),
      next_req' = next_req + 1,
      attempts' = attempts.set(aid, { ...a, state: WaitingHuman, budget: a.budget - 1, pending_req: next_req }),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_effect' = next_effect, host_crashed' = host_crashed,
      tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
      live_writers' = live_writers, active_heavy' = active_heavy,
      issued_tokens' = issued_tokens, consumed_tokens' = consumed_tokens,
      effects' = effects, merged_history' = merged_history
    }
  }

  action human_approve(aid: int): bool = {
    val a = attempts.get(aid)
    val tok = (a.id, a.epoch, a.pending_req)
    all {
      not host_crashed,
      a.state == WaitingHuman,
      a.pending_req > 0,
      not consumed_tokens.contains(tok),
      issued_tokens' = issued_tokens.union(Set(tok)),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
      host_crashed' = host_crashed, tree_state' = tree_state, tree_gen' = tree_gen,
      tree_owner' = tree_owner, live_writers' = live_writers, active_heavy' = active_heavy,
      attempts' = attempts, consumed_tokens' = consumed_tokens,
      effects' = effects, merged_history' = merged_history
    }
  }

  // 与 Rust 对齐：消费令牌原子创建 EffectIntent 并回到 Executing（绝不跳过验证直入 ReadyToMerge）
  action consume_token_and_record_intent(aid: int): bool = {
    val a = attempts.get(aid)
    val tok = (a.id, a.epoch, a.pending_req)
    all {
      not host_crashed,
      a.state == WaitingHuman,
      issued_tokens.contains(tok),
      issued_tokens' = issued_tokens.exclude(Set(tok)),
      consumed_tokens' = consumed_tokens.union(Set(tok)),
      next_effect' = next_effect + 1,
      effects' = effects.put(next_effect, {
        id: next_effect, attempt_id: aid, kind: "action", old_oid: 0, new_oid: 0, phase: EIntent
      }),
      attempts' = attempts.set(aid, { ...a, state: Executing, pending_req: 0 }),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_req' = next_req, host_crashed' = host_crashed,
      tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
      live_writers' = live_writers, active_heavy' = active_heavy, merged_history' = merged_history
    }
  }

  // 提交候选进入内核沙箱验证（先持租约后申请重载许可，满足全序 T6）
  action submit_and_acquire_heavy(aid: int, cand: int): bool = {
    val a = attempts.get(aid)
    all {
      not host_crashed,
      a.state == Executing,
      cand > 0,
      a.tree_id > 0,
      active_heavy.size() < MAX_HEAVY,
      not active_heavy.contains(aid),
      active_heavy' = active_heavy.union(Set(aid)),
      attempts' = attempts.set(aid, { ...a, state: Verifying, cand_oid: cand, verify: VPending }),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
      host_crashed' = host_crashed, tree_state' = tree_state, tree_gen' = tree_gen,
      tree_owner' = tree_owner, live_writers' = live_writers,
      issued_tokens' = issued_tokens, consumed_tokens' = consumed_tokens,
      effects' = effects, merged_history' = merged_history
    }
  }

  action verify_passed(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      not host_crashed,
      a.state == Verifying,
      active_heavy.contains(aid),
      active_heavy' = active_heavy.exclude(Set(aid)),
      attempts' = attempts.set(aid, {
        ...a, state: ReadyToMerge, verify: VPassed,
        verified_base: a.base_oid, verified_cand: a.cand_oid
      }),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
      host_crashed' = host_crashed, tree_state' = tree_state, tree_gen' = tree_gen,
      tree_owner' = tree_owner, live_writers' = live_writers,
      issued_tokens' = issued_tokens, consumed_tokens' = consumed_tokens,
      effects' = effects, merged_history' = merged_history
    }
  }

  // 合并提交仅允许已通过真实验证且基线/候选严格匹配
  action begin_merge_cas(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      not host_crashed,
      a.state == ReadyToMerge,
      a.verify == VPassed,
      a.verified_base == target_head,
      a.verified_cand == a.cand_oid,
      winner.get(a.work_id) == 0,
      target_head' = target_head + 1,
      winner' = winner.set(a.work_id, aid),
      work_state' = work_state.set(a.work_id, WSucceeded),
      merged_history' = merged_history.union(Set((aid, a.verified_base, a.cand_oid, a.verified_cand))),
      tree_state' = tree_state.set(a.tree_id, TRetained),
      tree_owner' = tree_owner.set(a.tree_id, 0),
      live_writers' = live_writers.set(a.tree_id, Set()),
      attempts' = attempts.set(aid, { ...a, state: Integrated, tree_id: 0 }),
      next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
      host_crashed' = host_crashed, active_heavy' = active_heavy,
      issued_tokens' = issued_tokens, consumed_tokens' = consumed_tokens, effects' = effects
    }
  }

  // 安全 GC：仅限 Retained、无租约、无存活物理写者且代际一致
  action safe_gc(tid: int): bool = {
    all {
      not host_crashed,
      tree_state.get(tid) == TRetained,
      tree_owner.get(tid) == 0,
      live_writers.get(tid).size() == 0,
      tree_state' = tree_state.set(tid, TAbsent),
      work_state' = work_state, winner' = winner, target_head' = target_head,
      next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
      host_crashed' = host_crashed, tree_gen' = tree_gen, tree_owner' = tree_owner,
      live_writers' = live_writers, active_heavy' = active_heavy,
      attempts' = attempts, issued_tokens' = issued_tokens,
      consumed_tokens' = consumed_tokens, effects' = effects, merged_history' = merged_history
    }
  }

  action host_crash: bool = all {
    not host_crashed,
    host_crashed' = true,
    work_state' = work_state, winner' = winner, target_head' = target_head,
    next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, active_heavy' = active_heavy,
    attempts' = attempts, issued_tokens' = issued_tokens,
    consumed_tokens' = consumed_tokens, effects' = effects, merged_history' = merged_history
  }

  action recover_complete: bool = all {
    host_crashed,
    host_crashed' = false,
    // 简化示意：Phase 0b 完整模型 M2/M3/M5 须细分 Intent/Dispatching/Unknown 与物理进程确认
    work_state' = work_state, winner' = winner, target_head' = target_head,
    next_gen' = next_gen, next_req' = next_req, next_effect' = next_effect,
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, active_heavy' = active_heavy,
    attempts' = attempts, issued_tokens' = issued_tokens,
    consumed_tokens' = consumed_tokens, effects' = effects, merged_history' = merged_history
  }

  action step = any {
    nondet aid = oneOf(ATTEMPTS)
    nondet tid = oneOf(TREES)
    acquire_lease(aid, tid),
    nondet aid = oneOf(ATTEMPTS)
    request_approval(aid),
    nondet aid = oneOf(ATTEMPTS)
    human_approve(aid),
    nondet aid = oneOf(ATTEMPTS)
    consume_token_and_record_intent(aid),
    nondet aid = oneOf(ATTEMPTS)
    submit_and_acquire_heavy(aid, 10 + aid),
    nondet aid = oneOf(ATTEMPTS)
    verify_passed(aid),
    nondet aid = oneOf(ATTEMPTS)
    begin_merge_cas(aid),
    nondet tid = oneOf(TREES)
    safe_gc(tid),
    host_crash,
    recover_complete
  }
}
```

> 说明：完整 **Phase 0b 的 4+1 模型（M1~M5）**将在 `specs/quint/` 与 `specs/tla/` 下分别补齐失败、拒绝、`Steer`、429 冷却、父子槽位、队列饿死、外部效果 `Unknown` 对账、投影游标与反向守卫变异检验（详见 `specs/README.md`）。

## 4.4 Rust 运行迹 ↔ Quint / TLC Trace Validation 规范

为防止实现迭代后与形式化模型发生漂移，建立最小侵入的运行迹精化门禁：

- **规范化 JSONL 字段**：按事件变体强制包含 `schema_version`、`seq_id`、`action_name`、`repo_id`、`target_ref`、`work_item_id`、`attempt_id`、`attempt_epoch`、`turn_id`、`source_seq`、`state_revision_from/to`、`state_from/to`、`workspace_id`、`fencing_token`、`base_oid`、`candidate_oid`、`verified_oid`、`verification_id`、`policy_revision`、`request_id`、`token_id`（非秘密 ID）、`effect_id`、`effect_phase`、`permit_id`。
- **精化映射与隐藏动作**：显式维护 Rust/WAL 事件到模型动作的映射表 `π` 及允许隐藏的 τ 动作集合（`Hideable(e) ⇒ α(s) = α(s')`）。任何涉及预算、权限、租约、令牌消费、效果分发、验证或合并的事件严禁默认忽略。
- **集合式前缀校验**：维护与前缀匹配的抽象状态集合 `Ri`，当 `Ri+1 = ∅` 时输出 `first_invalid_event`、`failed_guards`、`state_field_diff` 与关联定理 ID。TLC 校验须显式断言 `cursor = Len(Trace)` 可达，禁止仅检查不变量产生虚假通过。
- **CI 防漂移**：每次变更运行 Schema 完整性、模型检查、Kani、`trybuild`、合法运行迹 100% 接受与非法/跳步运行迹 100% 拒绝测试。
- **`[v2.1]` v3 运行迹字段与动作**：`schema_version = 3` 的运行迹新增字段 `parent_attempt_id`、`delegation_gen`、`completion_kind`、`base_tree_oid`、`candidate_tree_oid`、`dedupe_key`、`deferred_phase`、`candidate_count`、`repo_instance_id`、`mount_generation`。新增动作 9 个：`SpawnWorker`、`ChildReturned`、`ResumeFromChildren`、`AdoptNonCode`、`RecordDeferredLaunch`、`ClaimDeferredLaunch`、`DispatchDeferredAttempt`、`AttentionRaised`、`AttentionResolved`。这 9 个动作都不可隐藏。
- **`[v2.2 · B50]` v4 运行迹精化映射**：
  1. `schema_version = 4` 的运行迹新增字段：`principal_kind`、`auth_method`、`command_id`、`origin_mount_generation`、`authorization_source`、`policy_deps_digest`、`tier`、`rule_id`、`grant_id`、`turn_outcome`、`interruption_id`、`resume_count`、`resume_authority`、`budget_reserved`、`budget_settled`、`merge_operation_id`、`attention_key`。v3 的 `policy_revision` 字段保留，只表示策略历史序号。
  2. §5.2 列出的每个 v4 事件都映射到 1 个模型动作，全部不可隐藏。
  3. 运行迹里出现未映射的安全相关事件时，校验直接失败，不得跳过。安全相关事件指涉及预算、权限、主体、租约、令牌、授权、规则、效果分发、验证、合并、中断续接的事件。
  4. 合法终点在「验证合并完成」之外加入 2 种：非合并完结（`completion_kind = NonCodeDecision`，`HEAD` 未变）；中断暂挂（尝试停在 `WaitingHuman(Interrupted(i))`，并且收件箱可见）。合法的非代码运行迹必须通过校验。
  5. 新增配置 `TLA_TraceCheck_ValidV4.cfg` 和 `TLA_TraceCheck_InvalidV4.cfg`。样本至少覆盖 5 类：规则放行、`ApproveAndAmend`、非代码自主完结、中断与归属者续接、非归属者续接被拒。
- **`[v2.1 · A05]` 变异检验与运行迹检查的判定标准**：
  1. 每条反向变异必须命中它预期的不变量名称或预期的失败特征串（例如 `Invariant InvNoZeroVerify is violated`、`Deadlock reached`）。工具以其他原因非零退出（语法错误、类型错误、工具崩溃）时，该变异判为未通过。
  2. 合法运行迹的 TLC 检查必须以"不变量 `InvTraceNotComplete` 被违反"为通过标志，表示 `cursor = Len(Trace)` 确实可达。TLC 因其他错误退出时判为未通过。
  3. 非法运行迹的 TLC 检查必须以"无错误完成"为通过标志。

---

# 五、Rust 微内核代数契约与核心代码骨架

## 5.1 六 Crate 微内核分层（零新增、单向无环）

| Crate | 核心职责边界（v2.0 修订） | 允许依赖 |
| :--- | :--- | :--- |
| `ade-proto` | 零业务逻辑纯契约：`RepoId`/`TargetRef`/`Principal`/代际与因果 ID、`EventEnvelope`、`ActorEventEnvelope`、`ActionManifest`、效果账本状态、运行迹 DTO 及进程外 JSON-RPC 插件 Schema（已删重复 `TicketConnector` Rust Trait） | 无 |
| `ade-policy` | 纯函数权限格 `CapSet`、实时父子求交、受保护路径集、风险分级、L0 三分授权（`OneShotApproval`/`ScopedGrant`/`AmendPolicy`）与 **`ApprovalToken` 唯一受控签发边界**（接入 `Kani` / `trybuild` / `proptest`） | `ade-proto` |
| `ade-workspace` | 独立 `GIT_DIR`（CoW/alternates）+ 内核私有集成仓、`GitOpClass` 锁、租约状态机（含人类/隔离/GC 前私有快照）与 `WorkspaceProvisioner` 接口 | `ade-proto` |
| `ade-harness` | Driver + Handler 双层非阻塞执行体、`SandboxProvider`（Tier 0/1/2）握手、跨平台进程监督（`(boot_id, pid, start_time)`）、`SessionRef` 恢复与 CLI 错误归一化 | `ade-proto` |
| `ade-kernel` | `WorkItem`/`Attempt` 双层调度、DAG 守卫、唯一赢家、队首集成权合并队列、`VerifiedCandidate` 沙箱验证、两阶段效果账本、认证裁决入口、监督者重型许可账本与 4 阶段 WAL 恢复 | `ade-proto`、`ade-policy`、`ade-workspace`、`ade-harness` |
| `ade-projector` | 纯只读 `ViewProjector`（无副作用、写平面非阻塞、`(projector_version, from, to]` 游标前缀一致性） | `ade-proto` |

**`[v2.1 · A03]` Phase 2 源码同步清单**。v2.1 的形式化模型通过 Phase 0 门禁之后，以下 6 处源码必须同步，缺任一处视为未完成：

1. `ade-proto`：`AttemptState::Returned`、`CompletionKind`、`DeferredLaunchPhase`、`TurnOutcome::Yielded`、`schema_version = 3` 事件。
2. `ade-policy`：专精 Bot 有效权限 4 项求交、沙箱档位下限、`ExecutionTrust` 接入 `evaluate_action`。
3. `ade-kernel`：`TxPlan`、延迟启动、`spawn_worker`、`resume_parent_from_children`、`adopt_attempt`、唯一胜出仲裁器、`open_attentions` 索引、`repo_instance_id` 与 `mount_generation` 检查。
4. `ade-harness`：`KernelToolBridge`（实现 `Debug`）、会话绑定的 `ActorToolCaller`、`TurnOutcome::Yielded` 处理。
5. `ade-projector`：状态枚举取模由 `% 13` 改为 `% 14`，补充 `schema_version = 3` 用例。
6. `scripts/lint-contracts.mjs`：补充 v3 契约检查。

**`[v2.2 · B51]` v2.2 源码同步清单**。v2.2 的形式化模型通过 Phase 0.2 门禁（§8.2）之后，以下 7 处源码必须同步，缺任一处视为未完成。6 个 crate 的依赖方向不变，保持单向无环，`ade-projector` 只依赖 `ade-proto`。

| 位置 | v2.2 新增职责 | 依赖 |
| :--- | :--- | :--- |
| `ade-proto` | `Principal::Policy`、`PolicyDeps`、`AuthorizationSource`、`InterruptionFact`、`DispatchOrigin`、`AttentionKey`、`TurnOutcome` 的 4 个变体、`schema_version = 4` 事件 | 无 |
| `ade-policy` | `PolicyEnvelope` 分节与依赖摘要、`offered_tiers`、`generalize`、谓词匹配、`ArbiterChannelEvidence`、`PresenceEvidence`、`PolicyDecisionProof`、`Owns` 纯判定 | `ade-proto` |
| `ade-workspace` | `.git/**` 只读、中断现场保留与私有快照、引用规范化 | `ade-proto` |
| `ade-harness` | 强制能力上报、同对象执行、`SessionRef` 原位续接 | `ade-proto` |
| `ade-kernel` | `ApproveAndAmend`、预算预留与结算、`ResumeInterrupted` 与 `AbandonInterrupted`、Tx1/Tx2/Tx3 重检、持久合并意图、统一解码函数 `decode_historical_event` | 前 4 个 |
| `ade-projector` | 结构化注意力键、`AUTONOMY.md` 折叠；状态枚举取模保持 `% 14` | `ade-proto` |
| `scripts/lint-contracts.mjs` | 补充 v4 契约检查 | 不适用 |

证明类型的跨 crate 构造边界：`ArbiterChannelEvidence` 和 `PresenceEvidence` 的字段私有，不实现 `Clone` 和 `Deserialize`。唯一构造函数是 `ade-policy` 内的校验函数，`ade-kernel` 只提供原始校验输入。

## 5.2 核心代数契约与不可伪造凭证签名

```rust
// ==================== 1. 基础强类型身份与仓库作用域 ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoId(pub u64);
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TargetRef(pub String);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkItemId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptEpoch(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TurnId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpanId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EffectId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Principal {
    Human(String),
    Attempt(AttemptId),
    Kernel,
    Connector(String),
    /// [v2.2 · B07] 不得持有租约，不得成为物理写者；只由内核按 PolicyDecisionProof 写入
    Policy(PolicyDecisionKind),
}

// ==================== 2. 权限格 CapSet 与实时父子棘轮（Kani 可证） ====================
/// 仅表示规范化后的独立能力原子集合；生产策略映射须单独验证保守性
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapSet(u64);

impl CapSet {
    pub const BOTTOM: Self = Self(0);
    pub const TOP: Self = Self(u64::MAX);
    pub fn le(self, other: Self) -> bool { (self.0 & !other.0) == 0 }
    pub fn meet(self, other: Self) -> Self { Self(self.0 & other.0) }
    pub fn join(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub fn ratchet(self, limit: Self) -> Self { self.meet(limit) }
    pub fn effective_child(local: Self, parent_eff: Self, resource: Self) -> Self {
        local.meet(parent_eff).meet(resource)
    }
}

// ==================== 3. 内核生成的规范化 ActionManifest 与 L0 三分授权 ====================
/// 由内核解析真实请求构造（带域分隔规范编码），严禁使用 CLI 自报摘要或风险等级
pub struct ActionManifest {
    request_id: RequestId,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    lease_generation: u64,
    exe_digest: [u8; 32],
    argv: Vec<std::ffi::OsString>,
    cwd_rel: String,
    env_hash: [u8; 32],
    tree_oid: String,
    target_resource: String,
    expected_old: Option<String>,
    policy_deps: PolicyDeps,          // [v2.2 · B25] 原 policy_revision: u64
    classes: ActionClassSet,          // [v2.2 · B26] 由 ade-policy 计算的类集合
    env_policy_digest: [u8; 32],      // [v2.2 · B29] 环境变量白名单策略的摘要
}

/// 私有字段 + 无 Clone/Copy/Deserialize；仅 ade-policy::arbiter 在认证人类裁决后签发
/// [v2.2 · B34] 签发函数按值消费 AuthenticatedHumanDecision，1 份证明至多铸造 1 枚令牌
#[must_use]
pub struct ApprovalToken {
    token_id: u64,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    request_id: RequestId,
    manifest_digest: [u8; 32],
    fence: u64,
    policy_deps: PolicyDeps,          // [v2.2 · B25] 原 policy_revision: u64
    expires_at_ms: u64,
    _private: (),
}

/// Phase 1 原生限域授权；硬编码拒绝覆盖受保护分支、策略放宽、受保护路径与沙箱/凭据弱化
/// [v2.2 · B31] 记录不可变；remaining_uses 是签发时的初值，扣减走条件更新的计数列
pub struct ScopedGrant {
    grant_id: u64,
    scope: GrantScope,                // [v2.2] { work_item_id, root_attempt_id }
    action_class: GrantableActionClass,
    target_pattern: String,
    remaining_uses: u32,              // 1..=50；taint_ack 时 ≤ 10
    expires_at_ms: u64,               // 有效期 ≤ 24 小时；taint_ack 时 ≤ 1 小时
    mount_generation: MountGeneration, // [v2.2]
    taint_ack: bool,                  // [v2.2]
    policy_deps: PolicyDeps,          // [v2.2 · B25] 原 policy_revision: u64
    issued_by: Principal,             // 只能是 Human
}

// ==================== 4. 四类不可伪造凭证（私有字段 + 受控构造） ====================
pub struct ExclusiveWorktreeLease { /* 仅 ade-workspace 经代际与物理身份校验后构造 */ _priv: () }
pub struct VerifiedCandidate {
    repo: RepoId,
    target_ref: TargetRef,
    base_oid: String,
    head_oid: String,
    tree_oid: String,
    recipe_hash: [u8; 32],
    policy_deps: PolicyDeps,          // [v2.2 · B25] 原 policy_revision: u64；键为 Protected、Recipe(target_ref)
    env_id: String,
    evidence_ref: String,
    _priv: (), // 仅 ade-kernel 沙箱验证结果 == Passed 时构造
}
pub struct MergeReceipt { /* 仅权威引用 CAS 成功后构造 */ _priv: () }

/// AttemptMachine 所有字段私有；外部只能通过受控跃迁函数驱动，防零成本结构体伪造
pub struct AttemptMachine<S> {
    id: AttemptId,
    work_item_id: WorkItemId,
    epoch: AttemptEpoch,
    state_revision: u64,
    state: S,
}

// ==================== 5. 异步执行体事件信封（防跨轮次串帧） ====================
pub struct ActorEventEnvelope {
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub driver_instance_id: u64,
    pub source_seq: u64,
    pub caused_by_command: Option<u64>,
    pub applied_command_seq: Option<u64>,
    pub payload: ActorEvent, // 统一 7 类：含 RateLimitedOrOffline
}

// ==================== 6. 版本化事件信封与游标投影契约 ====================
pub struct EventEnvelope {
    pub schema_version: u16,
    pub event_id: u64,
    pub seq_id: u64,
    pub command_id: Option<u64>,
    pub causation_id: Option<u64>,
    pub transaction_id: u64,
    pub span_id: SpanId,
    pub parent_span_id: Option<SpanId>,
    pub correlation_id: Option<u64>,
    pub principal: Principal,
    pub auth_method: Option<AuthMethod>,                     // [v2.2 · B43] Human 主体事件必填
    pub origin_mount_generation: Option<MountGeneration>,    // [v2.2 · B43] v4 事件必填
    pub authorization_source: Option<AuthorizationSource>,   // [v2.2 · B42] 效果与合并事件必填
    pub repo_id: RepoId,
    pub target_ref: Option<TargetRef>,
    pub work_item_id: Option<WorkItemId>, // 系统级事件可为空
    pub attempt_id: Option<AttemptId>,
    pub state_revision_from: u64,
    pub state_revision_to: u64,
    pub timestamp_ms: u64,
    pub payload: KernelDomainEvent, // 写入前经结构化白名单过滤（不含敏感原始输出）
}

pub struct DeltaBatch<D> {
    pub projector_version: u32,
    pub from_cursor_exclusive: u64,
    pub to_cursor_inclusive: u64,
    pub delta: Option<D>, // 过滤无变化仍推进游标
}

pub trait ViewProjector: Send + Sync {
    type Snapshot: Serialize;
    type Delta: Serialize;
    const PROJECTOR_VERSION: u32;
    fn apply(&mut self, event: &EventEnvelope) -> DeltaBatch<Self::Delta>;
    fn snapshot(&self) -> (u64, Self::Snapshot); // 返回 (cursor, snapshot)
}
```

### `[v2.1]` 新增代数契约

```rust
// ==================== 7. v2.1 完成种类、延迟启动与信任格 ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CompletionKind { VerifiedMerge, NonCodeDecision }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeferredLaunchPhase {
    Pending,
    Launched(Vec<AttemptId>),
    Cancelled,
}

/// 4 元全序；派生顺序即信任顺序（UntrustedExternal 最低）
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TrustLevel { UntrustedExternal, InternalDerived, HumanAuthored, TrustedKernel }

/// 沙箱档位；数值越大隔离越强
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SandboxTier { LocalTrusted, NativeLightweight, ContainerOrRemote }

impl CapSet {
    /// F07：4 个操作数全部参与求交；禁止用 TOP 代替 resource_bound
    pub fn effective_specialist(
        requested: Self, settings_floor: Self, creator_eff: Self, resource_bound: Self,
    ) -> Self {
        requested.meet(settings_floor).meet(creator_eff).meet(resource_bound)
    }
}

// ==================== 8. v2.1 不可伪造证明与仓库实例绑定 ====================
/// 私有字段；仅 ade-kernel 在实算 tree_oid(candidate) == tree_oid(base) 且快照干净时构造
pub struct NonCodeDecisionProof {
    attempt_id: AttemptId,
    attempt_revision: u64,
    workspace_generation: u64,
    base_tree_oid: String,
    candidate_tree_oid: String, // 构造时已校验等于 base_tree_oid
    clean_snapshot: bool,       // 构造时已校验为 true
    authority: NonCodeAuthority, // [v2.2 · B24] 原 decided_by: Principal；见第 12 节
    _priv: (),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoInstanceId(pub u128); // CSPRNG 生成，写入 WAL kernel_meta

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MountGeneration(pub u64); // 每次进程启动或挂载加 1

/// 每个变更型 Arbiter 请求必须携带；任一字段不匹配即 fail-closed
pub struct ArbiterRequestBinding {
    pub repo_instance_id: RepoInstanceId,
    pub mount_generation: MountGeneration,
    pub expected_revision: u64,
}

/// A01：单 transaction_id、连续 seq_id；事件与边表在同一 SQLite 事务提交
pub struct TxPlan {
    transaction_id: u64,
    first_seq_id: u64,
    events: Vec<KernelDomainEvent>,
    side_table_writes: Vec<SideTableWrite>, // deferred_launches / artifacts / kernel_meta
}
```

### `[v2.1 · A02]` v2 → v3 共享读取契约

`orchestrator.rs` 和 `recovery.rs` 读取历史事件时调用同一个解码与迁移函数。该函数按以下 6 条规则处理：

1. `schema_version = 3`：按 v3 结构解码。
2. `schema_version = 2`：按 v2 结构解码，再按第 3~5 条规则迁移到 v3 的内存表示。迁移不改写磁盘上的 v2 事件。
3. v2 没有的字段取保守值：`parent_attempt_id = None`，`delegation_gen = 0`，`deferred_phase` 不存在，`creation_trust = declared_trust`。
4. v2 历史里的 `Succeeded` 没有 `completion_kind`。有 `MergeCasCommitted` 证据的工单迁移为 `VerifiedMerge`。没有证据的工单标记为 `NeedsRevalidation`：下游依赖守卫仍把它视为 `Succeeded`，但是内核阻断自动恢复权限（不恢复 `AutoAllow`，不恢复 `ScopedGrant`），并推送收件箱。迁移不得凭默认值补造 `NonCodeDecisionProof` 或 `VerifiedCandidate`。
5. v2 历史里"尝试已是终态但注意力项未关闭"的记录，按域 8 的孤儿清理规则补发 `AttentionResolved` 并落盘。
6. `schema_version > 3`，或者出现未知的安全相关事件：内核拒绝恢复该聚合（fail-closed），并推送收件箱。`[v2.2 · B43]` v2.2 内核把上界改为 `schema_version > 4`，`schema_version = 4` 按下文「v3 → v4 共享读取契约」解码。

v3 新增事件 10 个：`DeferredLaunchRecorded`、`DeferredLaunchClaimed`、`DeferredLaunchCancelled`、`WorkerSpawned`、`ChildReturned`、`ParentResumed`、`NonCodeDecisionAdopted`、`RepoInstanceRegistered`、`MountGenerationAdvanced`、`ExecutionTrustLowered`。`AttentionResolved` 在 v2 已存在，v3 只收紧它的发出时机（F12）。

### `[v2.2 · B52]` 新增代数契约

以下是契约骨架。字段私有的类型只能由注明的 crate 构造。`trybuild` 负向用例必须全部编译失败。

```rust
// ==================== 9. v2.2 分节策略与依赖摘要（ade-proto / ade-policy） ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BotId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RuleId(pub u64); // 单调递增，不复用
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InterruptionId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CapScope { Host, Bot(BotId) }

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SectionKey {
    Cap(CapScope),
    Protected,
    Recipe(TargetRef),
    Autonomy,
    Rule(RuleId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PolicyDeps { pub issued_at_rev: u64, pub deps_digest: [u8; 32] }

/// 纯函数。键缺失或节摘要无法计算时返回 None，调用方按「不相等」处理
pub fn deps_digest(policy: &PolicyEnvelope, keys: &[SectionKey]) -> Option<[u8; 32]>;
/// Valid(o, P)：o.deps_digest == deps_digest(P, DepKeys(o))
pub fn deps_valid(deps: &PolicyDeps, policy: &PolicyEnvelope, keys: &[SectionKey]) -> bool;

// ==================== 10. v2.2 主体、通道证据与策略证明（ade-policy 构造） ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AuthMethod { ChannelSession, Presence } // 全序：ChannelSession < Presence

/// 字段私有；无 Clone / Deserialize；只由 Arbiter 请求校验函数在 4 层绑定通过后产出
pub struct ArbiterChannelEvidence {
    command_id: u64,
    command_kind: ArbiterCommandKind,
    command_digest: [u8; 32],
    user: UserId,
    repo_instance_id: RepoInstanceId,
    mount_generation: MountGeneration,
    auth_method: AuthMethod,
    _priv: (),
}

/// 字段私有；无 Clone / Deserialize；只由在场挑战校验函数产出（§6.3）
pub struct PresenceEvidence { challenge_nonce: u128, command_digest: [u8; 32], _priv: () }

/// 只能由 ArbiterChannelEvidence 构造；按值消费
pub struct AuthenticatedHumanDecision { evidence: ArbiterChannelEvidence, _priv: () }
impl AuthenticatedHumanDecision {
    pub fn from_evidence(evidence: ArbiterChannelEvidence) -> Self;
    /// 需要在场的入口只接受带 PresenceEvidence 的升级结果
    pub fn with_presence(self, presence: PresenceEvidence) -> PresentHumanDecision;
}
pub struct PresentHumanDecision { /* auth_method == Presence，由类型保证 */ _priv: () }

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PolicyDecisionKind {
    ContinueTurn,
    CompleteNonCode,
    EnqueueAutoMerge,
    ExecuteStandingRule(RuleId),
    DispatchApprovedPlan(PlanBinding),
    ResumeInterrupted(InterruptionId),
}

/// 字段私有；无 Clone / Deserialize；只由内核在事务内按当前 PolicyEnvelope 计算
pub struct PolicyDecisionProof {
    kind: PolicyDecisionKind,
    subject: AttemptId,
    repo_instance_id: RepoInstanceId,
    target: PolicyTarget,
    input_digest: [u8; 32],
    policy_deps: PolicyDeps,
    _priv: (),
}

/// 封闭枚举；每个内核入口声明它接受的变体子集
pub enum DecisionAuthority {
    Human(AuthenticatedHumanDecision),
    Policy(PolicyDecisionProof),
    Kernel(KernelCleanupReason),
}

// ==================== 11. v2.2 授权档位、规则与授权来源 ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ApprovalTier { Once, Session, Always }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ActionClass { K1a, K1b, K1c, K2, K3, K4, K5, K6, K7, K8, K9 }

/// 规则可表达的类；K6~K9 没有对应变体，不可构造
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleActionClass { K1a, K1b, K1c, K2, K3, K4, K5 }

pub enum AuthorizationDecision { Allow(AuthorizationSource), RequireHumanApproval(TierSet), Deny(DenyReason) }

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthorizationSource {
    Token(u64),
    Grant(u64),
    Rule(RuleId, PolicyProofRef),
    AutoMerge(PolicyProofRef),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IsolationCapabilities {
    pub tier: SandboxTier,
    pub network_denied: bool,
    pub workspace_only_write: bool,
    pub git_dir_readonly: bool,
    pub bot_home_readonly: bool,
}
impl IsolationCapabilities {
    /// EnforcedIsolation：Tier ≥ 1 且 4 个强制能力位全为 true
    pub fn enforced_isolation(&self) -> bool;
}

/// 纯函数；裁决事务内必须重算。结果是各类 Row(K) 的交集再套用 T4.8(b) 的收紧
pub fn offered_tiers(
    classes: &ActionClassSet, protected_hit: bool, trust: TrustLevel,
    isolation: &IsolationCapabilities, shell_identity: Option<&ShellIdentity>,
    rule_capacity: Capacity,
) -> TierSet;

pub enum ArgvTail { Exact, WorkspacePaths }

pub struct ActionPredicate {
    action_class: BTreeSet<RuleActionClass>,   // 非空
    exe_digest: Option<[u8; 32]>,              // Shell 类必填；缺失时不匹配
    argv_prefix: Vec<String>,
    argv_tail: ArgvTail,                       // 缺省 Exact
    cwd_rel: String,
    env_policy_digest: [u8; 32],
    path_scope: Vec<PathPattern>,
    tool_id: Option<(/* server_digest */ [u8; 32], String, /* input_schema_digest */ [u8; 32])>,
    target_pattern: Option<String>,
    entry_closure: Vec<(String, String)>,      // (path, blob_oid)；Shell 类非空
}

/// 固定纯函数；逐字段复制 manifest，生成精确谓词；失败时卡片不提供 Always
pub fn generalize(manifest: &ActionManifest, closure: &[(String, String)]) -> Option<ActionPredicate>;

pub enum RuleBots { One(BotId), AllBots }
pub struct RuleScope { pub repo_instance_id: RepoInstanceId, pub bots: RuleBots }
pub enum RuleOrigin { Card { request_id: RequestId, manifest_digest: [u8; 32] }, RulesPage }

pub struct StandingRule {
    rule_id: RuleId,
    action_predicate: ActionPredicate,
    predicate_digest: [u8; 32],
    scope: RuleScope,                  // { repo_instance_id, bots }
    issued_by: UserId,                 // 只能是 Human
    auth_method: AuthMethod,
    command_id: u64,
    origin: RuleOrigin,
    policy_rev_at_issue: u64,          // 只作历史归属
    created_at_ms: u64,
    revoked_at_ms: Option<u64>,
    revoked_by: Option<UserId>,
    last_matched_at_ms: Option<u64>,   // [P1-预留锚点]
    match_count: u64,                  // [P1-预留锚点]
}

pub struct GrantScope { pub work_item_id: WorkItemId, pub root_attempt_id: AttemptId }

/// 软偏好；内核守卫不读取 text
pub struct AutonomyGrant {
    grant_id: u64, bot_id: BotId, text: String, text_digest: [u8; 32],
    issued_by: UserId, auth_method: AuthMethod, command_id: u64,
    policy_rev_at_issue: u64, created_at_ms: u64, revoked_at_ms: Option<u64>,
}

// ==================== 12. v2.2 回合结果、预算、中断与归属 ====================
pub enum TurnOutcome {
    AskHuman { question: String, options: Vec<AskOption>, recommended: Option<OptionId> },
    Complete { kind: CompleteKind },           // NonCode | CodeCandidate
    Continue,
    Yield { waiting_on: WaitingOn },           // Children | Teammate；绑定对象、代际、期限
}
impl Default for TurnOutcome { /* AskHuman，无选项 */ }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootBudget {
    pub turns: u32, pub tokens: u64, pub active_wall_ms: u64,
    pub spawns: u32, pub teammate_calls: u32,
}

pub enum NonCodeAuthority {
    HumanAdoptionProof(AuthenticatedHumanDecision),
    PolicyNonCodeProof(PolicyDecisionProof),   // kind 必须是 CompleteNonCode
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DispatchOrigin {
    pub plan_id: u64,
    pub owner_bot_id: BotId,
    pub owner_work_item_id: Option<WorkItemId>,
    pub origin_command_id: u64,
    pub plan_digest: [u8; 32],
}

pub struct InterruptionFact {
    pub interruption_id: InterruptionId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub observed: ObservedInterruption,   // exit_status?、normalized_reason、retry_after_ms?、raw_cause_digest、evidence_ref
    pub effects: EffectIdsByPhase,        // intent、dispatching、unknown、committed
    pub workspace: RetainedWorkspace,     // workspace_id、generation、snapshot_ref、dirty
    pub session_ref: SessionRef,
    pub budget_left: RootBudget,
    pub resume_count: u32,
    pub not_before_ms: u64,
}

pub enum ResumeAuthority { Human, Owner(AttemptId), SelfTriage }

/// 纯判定（ade-policy）；输入只有 DAG 事实，不含 Bot 角色配置
pub fn owns(owner: &OwnerFacts, target: &TargetFacts) -> bool;

/// 退避；饱和算术，无溢出：min(30s × 2^resume_count, 30min)，且不早于 retry_after
pub fn resume_not_before(interrupted_at_ms: u64, resume_count: u32, retry_after_ms: Option<u64>) -> u64;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AttentionScope { Attempt(AttemptId), WorkItem(WorkItemId), System }
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttentionKey { pub scope: AttentionScope, pub kind: AttentionKind, pub local_id: String }

/// 仅 ade-kernel 在独立评审会话结束后构造
pub struct ReviewProof {
    candidate_oid: String, tree_oid: String, base_oid: String,
    policy_deps: PolicyDeps,
    reviewer_attempt: AttemptId, reviewer_session_id: u64,
    reviewer_family: Option<String>,
    family_evidence: Option<String>,   // [P1-预留锚点]
    _priv: (),
}

/// 先于权威 CAS 持久化
pub struct DurableMergeIntent {
    merge_operation_id: u64,
    repo_instance_id: RepoInstanceId,
    canonical_target_identity: String,
    work_item_id: WorkItemId,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    old_oid: String, candidate_oid: String, tree_oid: String,
    verification_context_digest: [u8; 32],
    review_proof_digest: Option<[u8; 32]>,
    authorization_source: AuthorizationSource,
    policy_deps: PolicyDeps,
}
```

**类型层保证**（由 `trybuild` 检验）：

1. 模块外不能构造 `ArbiterChannelEvidence`、`PresenceEvidence`、`PolicyDecisionProof`，也不能复制或反序列化它们。
2. 为 1 种命令产出的证据不能传给另一种命令的入口。
3. `DecisionAuthority::Policy` 不能传入只接受 `Human` 的入口。
4. 同一份 `AuthenticatedHumanDecision` 不能铸造 2 枚令牌。
5. `Principal::Policy` 不能作为 `Lease.holder`。
6. `RuleActionClass` 没有 K6~K9 的变体。

### `[v2.2 · B43]` v3 → v4 共享读取契约

`orchestrator.rs` 和 `recovery.rs` 读取历史事件时只调用 1 个函数：

```text
decode_historical_event(row):

  ValidateOuterVersionAndSequence(row)

  match row.schema_version:
    2 → DecodeV2 → ValidateV2 → MigrateV2
    3 → DecodeV3 → ValidateV3 → MigrateV3
    4 → DecodeV4 → ValidateV4
    otherwise → BlockAggregate
```

该函数必须验证 5 项：`row.schema_version = envelope.schema_version`；`row.seq_id = envelope.seq_id`；载荷是已知的安全事件（`KnownSecurityEvent(payload)`）；事务分组合法；序号与因果关系合法。未知的安全相关事件不得经通配分支静默丢弃，内核阻断受影响的聚合并推送收件箱。迁移是读取时的保守解释，不改写磁盘上的历史行。

**v3 → v4 迁移矩阵**：

| 历史对象 | v4 读取语义 | 恢复限制 |
| :--- | :--- | :--- |
| v3 `Human` 主体事件 | 保留原始主体，附历史来源标识 | 不补造 `command_id`、在场证明或认证证据 |
| v3 `ScopedGrant` | 保留历史事实，全部失效 | 禁止进入活跃授权集合；不得凭默认值补造 `scope` |
| v3 `TokenIssued` | 历史记录 | 不恢复可消费的令牌 |
| v3 已消费令牌 | 保留消费与效果的关联 | 不允许再次签发或消费 |
| v3 `VerifiedCandidate` | 历史验证事实 | 重新验证之后才能取得当前资格 |
| v3 `NonCodeDecisionAdopted` | 保留历史完成种类与赢家 | 不派生新的 `PolicyDecisionProof` |
| v3 `Intent` | 保留原效果 ID 与已有事实 | 旧授权不足时停止分发，并升级到收件箱 |
| v3 `Dispatching`、`Unknown` | 恢复为需要对账的对象 | 禁止默认重试 |
| v3 未记录根预算的尝试 | 进入保守恢复状态 | 禁止按新默认预算自动续行 |
| v3 缺少授权来源的自动放行效果 | 保留历史事实 | 不补造 `Token`、`Grant`、`Rule` |
| 未知安全事件 | 阻断受影响的聚合 | 写入可见的恢复告警 |

旧数据的「未知」必须保持为未知。内核不得用当前状态回填过去的认证事实（A13）。v3 历史里的 `Human` 事件不能铸造授权，不能充当在场证据，不能授权新规则（T4.7 c）。

**v4 新增事件 27 个**：

| 事件 | 主体 |
| :--- | :--- |
| `AuthorizationCardRaised { request_id, manifest_digest, risk, trust, offered_tiers, scope_digest }` | `Kernel` |
| `AuthorizationDecided { request_id, manifest_digest, tier, scope_digest, auth_method, command_id }` | `Human` |
| `AuthorizationDenied { request_id, manifest_digest, reason }` | `Kernel` |
| `AuthorizationRejectedByHuman { request_id, command_id, auth_method }` | `Human` |
| `PolicyAmended { old_revision, new_revision, changed_sections, section_digests }` | `Human` |
| `StandingRuleCreated { rule }`、`StandingRuleRevoked { rule_id }` | `Human` |
| `StandingRuleProposed`、`StandingRuleProposalRejected` | 提议记 `Attempt`；拒绝记 `Kernel`（内核拒绝受理）或 `Human`（人类拒绝） |
| `HumanAnswered { ask_id, choice }` | `Human` |
| `AutonomyGrantProposed`、`AutonomyGrantProposalRejected` | 提议记 `Attempt`；拒绝记 `Kernel` 或 `Human` |
| `AutonomyGrantCreated`、`AutonomyGrantRevoked` | `Human` |
| `TurnOutcomeDeclared` | `Attempt` |
| `PolicyDecisionApplied { kind, proof }` | `Policy(kind)` |
| `BudgetReserved`、`BudgetSettled` | `Kernel` |
| `BudgetToppedUp { command_id, amounts }` | `Human` |
| `MergeIntentRecorded`、`MergeReceiptRecorded` | `Kernel`，带 `authorization_source` |
| `ReviewProofRecorded` | `Kernel` |
| `AttemptInterrupted { fact }` | `Kernel` |
| `AttemptResumed { interruption_id, authority }` | `Human` 或 `Policy(ResumeInterrupted(i))` |
| `InterruptedAbandoned` | `Human` 或 `Policy(ResumeInterrupted(i))` |
| `ResumeRejected { reason }` | `Kernel` |
| `DispatchPlanAccepted { plan_id, plan_digest, origin_command_id, plan_budget }` | `Human` 或 `Policy(DispatchApprovedPlan)` |

v4 新增字段：`EventEnvelope.auth_method`、`EventEnvelope.origin_mount_generation`、`EventEnvelope.authorization_source`；`EffectRecord.authorization`；`ScopedGrant.scope`、`mount_generation`、`taint_ack`；各授权对象的 `policy_deps`；`WorkItem.dispatch_origin`；`AttentionKey`。`spawn_workers(k)` 在 1 个事务内写入 `k` 条 v3 事件 `WorkerSpawned`，不新增事件种类。

### 受控 4 阶段 WAL 恢复与 Kani / `trybuild` 义务
- **WAL 恢复管线**：`SerializedEvent → ValidatedHistoricalEvent → ReplayedLogicalState → ReconcileExternalResources → RevalidatedRuntimeState`。历史事件绝不直接产出活跃 `ExclusiveWorktreeLease`、未消费 `ApprovalToken` 或 `VerifiedCandidate`；缺证据时强制转入 `Recovering` / `NeedsRevalidation` / `Unknown`。
- **Kani 验证**：`CapSet` 全部格公理、父权限收紧后子权限实时求交不变式（回归原 671 组反例）、`ApprovalToken` 精确绑定与单次消费、多维预算算术非负边界。
- **`[v2.1]` 新增 Kani 验证 3 项**：`specialist_spawn_no_escalation`（专精 Bot 有效权限不超过 4 个操作数中的任何一个）、`trust_taint_fold_is_lower_bound`（信任折叠结果是全部输入的下界，并且等于其中某个输入）、`sandbox_tier_join_ge_floor`（档位取大结果不低于 3 个输入中的任何一个）。另加 1 项穷举测试：4 个信任级别的 4 元组共 `4^4 = 256` 组，逐组核对折叠结果。
- **`trybuild` 负向编译测试**：拦截从模块外直接构造 `AttemptMachine` / 4 类凭证、重复 Move 消费 `ApprovalToken`、序列化绕过 `VerifiedCandidate` 等全部行为。
- **`[v2.2 · B52]` 新增 Kani 验证 6 项**：`offered_tiers` 对类集合的穷举；`deps_digest` 依赖键表的全性；`Session` 次数 `1..50` 的边界与溢出失败关闭；`Owns` 纯函数；退避计算无溢出；`EnforcedIsolation` 对 3 个档位 × 4 个能力位的穷举。另加 1 项穷举测试：K1a~K5 × 信任 4 值 × Tier 3 值的档位矩阵。
- **`[v2.2 · B52]` 新增 `trybuild` 用例**：上文「类型层保证」的 6 条，每条至少 1 个编译失败用例。
- **`[v2.2]` 不属于规约修订的回归项**：`reviews/v2.2-astra-6.3.md` 的 R20、R23、R24 是 v2.1 既有条款的实现精化缺陷，规约文本不因它们改动。它们列入实施阶段 1 的回归测试和 `trybuild`。

---

# 六、进程外插件规范、可插拔沙箱、凭证隔离与跨平台工程细则

## 6.1 进程外插件与扩展接口（JSON-RPC / MCP / ACP）

- **工单连接器（唯一契约）**：GitHub、Linear、Jira 均作为独立 stdio JSON-RPC 2.0 子进程挂载，声明 `protocol_version` 与能力位（`supports_idempotency_key`、`supports_query_result`、`supports_conditional_update`）。
- **外置 `WorkspaceProvisioner`（`[P1-预留锚点]`）**：按仓库提供独立端口段、`COMPOSE_PROJECT_NAME`、短路径 socket、数据库实例与只读/clone 依赖缓存挂载清单，输出 `ProvisionReceipt`；内核不硬编码任何包管理器逻辑。
- **外置规则与策略包（`[P2-后置扩展]`）**：脱敏检测规则包（`redaction_ruleset_id`）、热点预测、Flaky 历史统计与 Best-of-N 评分器均以插件方式订阅事件并投递建议命令。

## 6.2 可插拔三层轻量沙箱矩阵（参考 Orca / T3 Code）

不强制本地用户在所有平台部署重型虚拟化，由 `SandboxProvider` 插件提供三档可热插拔能力，握手时如实上报 `IsolationCapabilities` 并动态决定策略边界：

| 沙箱档位 | 定位与部署体验 | macOS | Linux | Windows | 内核安全保证 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Tier 0：`LocalTrusted`** | 零配置即用（默认本地快速开发） | 独立监督进程 + 环境变量白名单 | 独立进程组 / cgroup v2 | 挂起创建入匿名 JobObject | 强制保留认证裁决通道与内核代执行 `ActionManifest`；**默认禁外部来源工单自动放行**，明示低隔离等级 |
| **Tier 1：`NativeLightweight`**（推荐轻量插件，可一键下载/按需启用） | 秒级冷启动、对用户近乎无感 | 轻量 Seatbelt / `srt` 包装（协商避免 CLI 嵌套沙箱冲突） | `bwrap` / Landlock + 可选出网代理（补齐 UDP/DNS 隔离） | 轻量 AppContainer / 受限令牌插件，或一键启用 WSL2 轻量微环境 | 限制写当前隔离目录、拒读主目录凭据、禁连内核裁决端口与容器 socket |
| **Tier 2：`ContainerOrRemote`** | 严格隔离（对接外部不可信工单/团队 CI） | Docker / Podman / SSH 远端中继 | Docker / Podman / SSH / 微 VM 中继 | WSL2 / Docker Desktop / 云沙箱中继 | 完整文件系统、进程与网络出口白名单隔离，支持 T4 强旁路抵抗承诺 |

- **`[v2.2 · B53]` 档位由强制能力集合判定 `[P0-前置锁定]`**：
  1. 内核不信任驱动自报的档位标签。档位由沙箱实际强制的能力集合决定，依据是驱动上报的 4 个强制能力位（域 3）：`network_denied`、`workspace_only_write`、`git_dir_readonly`、`bot_home_readonly`。标签声称的档位高于能力集合所能支持的档位时，内核按能力集合降级。Tier 1 和 Tier 2 各自要求的最小能力集合见文末「未定」。
  2. `EnforcedIsolation(a) ⇔ Tier(a) ≥ 1 ∧ network_denied ∧ workspace_only_write ∧ git_dir_readonly ∧ bot_home_readonly`。污点 `Session`、K1b 与 K2 的规则匹配、免在场 `Always` 都以它为前提。
  3. Tier 0 下 Bot 与宿主同 UID，裁决通道的会话密钥不足以证明操作者是人类。因此 Tier 0 下内核不提供任何免在场的 `Always`：卡片上的 `Always` 恒需在场证明（T4.8 b）。
  4. 上表「内核安全保证」一列描述各档位的设计目标。判定以本条为准。
- **优雅降级铁律**：若配置为处理 `UntrustedExternal` 工单但当前环境仅为 Tier 0，内核默认拒绝自动放行所有写/网/工具操作，并提示一键挂载 Tier 1 轻量插件或切换 Tier 2 中继。

## 6.3 零信任凭据隔离与裁决通道安全

- **连接器密钥零环境变量**：GitHub/Linear/Jira 令牌经 stdin 或匿名句柄注入连接器，绝不写入子进程环境变量（按平台保留最小 `env_clear()` 白名单，如 Windows 必留 `SystemRoot`/`PATHEXT`/`TEMP`/`APPDATA`）。
- **前端防外传**：只读 Markdown/Diff 预览配置严格 CSP，默认禁止加载外部图片、脚本与字体 URL。
- **裁决通道隔离**：查询流（只读 WS）与裁决通道（IPC / 带会话密钥的认证通道）分离，强制校验 `Host`/`Origin`，Bot 沙箱禁止访问内核端口；门禁放宽（`AmendPolicy`）在 `PresenceRequired` 成立时要求系统级在场确认。
- **`[v2.2 · B54]` 在场挑战协议 `[P0-前置锁定]`**：
  1. 内核收到需要在场的命令后，签发 `PresenceChallenge { nonce, command_digest, user, repo_instance_id, mount_generation, policy_revision, expires_at_ms }`。`nonce` 是 128 位 CSPRNG 值。有效期 ≤ 120 秒。挑战只存内存，内核重启后全部失效。
  2. 内核进程自己调用 OS 在场接口（Touch ID、Windows Hello、系统口令）。请求体和前端不参与结果传递。
  3. `ade-policy` 的校验函数检查 4 项：挑战未过期；挑战未使用；6 个绑定字段（`command_digest`、`user`、`repo_instance_id`、`mount_generation`、`policy_revision`、`nonce`）与当前命令和内核状态相等；提供方声明本次结果不是缓存。4 项全部通过后，函数构造 `PresenceEvidence`，并把挑战标为已用。
  4. 任一检查失败时，命令被拒，受保护状态不变（与 T4.5 同型）。伪造的证据、重放的证据、来自另一个仓库的证据都被拒。
  5. 平台没有在场提供方时（例如没有桌面环境的 SSH 会话），内核返回 `PresenceUnavailable`。内核不得回退到会话密钥。缓存的认证结果不算在场。
  6. `[P1-预留锚点]` `PairedDevicePresence` 本阶段不产生可接受的凭证。未知提供方被拒。
- **补丁脱敏铁律**：仅对日志与 UI 展示文本做规则替换；补丁类 Artifact 检测命中即隔离上报，绝不原地改写。

## 6.4 跨平台 Git、监听与 GC 避坑细则

- **独立 `GIT_DIR` 对象复用**：macOS APFS / Linux btrfs/xfs 默认采用异步 `clone --local --no-hardlinks` / CoW reflink（兼顾 Orca 级速度与主仓正常 `gc`）；非 CoW 或 Windows 大仓回退只读 `alternates`（禁主仓自动 `gc`）。
- **缓存与端口隔离**：Cargo `target/` 严禁跨工作区共享；pnpm/uv 强制 clone/copy 而非硬链接；合并队列验证永远不挂载 Bot 可写缓存。
- **文件监听与快照**：`notify` 仅作脏提示，权威快照以临时索引 `tree_oid` 为准；Windows 目录删除优先原子改名入隔离区再退避重试，防句柄占用与 Junction 误删宿主共享目录。

---

# 七、极简前端边界与外置视图扩展声明

为避免视图高频迭代污染微内核规约，原 v1.0 多视图矩阵与具体 UI 组件库选型已剥离为独立前端设计文档（`[P2-后置扩展]`）。微内核仅锁定以下前端交互边界：

1. **Phase 1 最小交付界面**：默认仅交付**集中拍板收件箱（Arbiter Inbox，消费统一 `AttentionRequired` 事件）+ 只读文件/Diff 预览（含 `ActionManifest` 渲染与受保护路径高亮）+ 一键拉起外部编辑器（区分只读/接管）**。
2. **读写物理分离**：前端只读视图消费 `Snapshot + Throttled Delta`（`50~100ms` 合批，带游标区间）；所有控制动作必须通过认证裁决通道以 `KernelCommand` 回流内核。
3. **可扩展视图（`[P2-后置扩展]`）**：看板、Bot 阵列宫格、DAG 依赖拓扑与耗时泳道均通过新增只读 `ViewProjector` 插件接入，增删视图零修改 `ade-kernel` 与 `ade-policy`。
4. **`[v2.2 · B55]` v2.2 的宿主与界面事项（`[P2-后置扩展]`，全部不进内核）**：
   - **H04 关键词路由退场**：宿主计划器里按关键词、Bot 名称子串、并行线索词、步骤顺序词做的路由全部删除。执行 Bot 和依赖关系由模型在结构化计划里给出，宿主只做模式校验。请求体的步骤数上限只作大小保护，不作语义上限，扇出上限由 `RootBudget.spawns` 承担。宿主不得引入「最多返修 N 轮」这类内容规则，返修消耗 `RootBudget`。
   - **H05 内置技能**：`tomo-clarify` 给出提问方法，`tomo-recover` 给出中断后的判断方法。两者是技能文件，可以按 Bot 禁用，内核不读取它们。
   - **界面**：授权卡、规则页（「规则」与「偏好」2 个独立分区，不得合并显示）、提问卡、中断卡只使用官方 shadcn/ui 组件，并通过 `pnpm --dir web run lint:shadcn`。中断卡由 `Card`、`Badge`、`Button`、`Collapsible`、`Tooltip`、`Separator` 组合实现。它是新的组合实现，实施时必须向人类维护者报备，并追加到 `AGENTS.md` 第四节的已报备清单。新增文案同步 8 个语言文件，并通过 `pnpm --dir web run lint:i18n`。
   - 默认焦点、Bot 说明文字的分区、规则页提示长期未用的规则、`AUTONOMY.md` 的物化格式、集成分支工作流示例都属于本条。

---

# 八、开源组件选型、Phase 0 形式化验证门禁与分阶段路线图

## 8.1 开源组件拼装清单

- **形式化验证层（Phase 0 主线）**：`Quint`（状态机建模、类型检查、模拟与不变量校验）、`TLC`（小规模完整可达图、死锁与弱公平活性检验，需 Java Runtime）、`Kani`（`ade-policy` 权限格/棘轮/令牌绑定符号验证）、`proptest`（属性测试）、`trybuild`（负向编译失败测试）。`[v2.1]` `Lean 4`（无界归纳证明与正向可达性见证，零 `sorry` / `admit` / `axiom`）是 Phase 0 强制门禁；`Apalache` 归为 `[P2-后置扩展]`。
- **Rust 微内核层**：`tokio`、`sqlx`（SQLite WAL）、`serde`/`serde_json`、`sha2`、`notify`/`notify-debouncer-full`（脏提示）、`windows-sys`/`nix`、`axum`（只读查询与认证分离），可选薄 `Tauri v2` 桌面壳。
- **协议与沙箱层**：`agent-client-protocol (ACP)`、`rmcp`（Rust MCP SDK）、Claude Code/Codex 薄适配器；Tier 1 轻量沙箱（macOS Seatbelt/`srt`、Linux `bwrap`/Landlock、Windows AppContainer/WSL2 轻量插件）与 Tier 2（Docker/Podman/SSH 中继）。

## 8.2 四阶段路线图（先跑通形式化证核，再开发实现）

1. **Phase 0：形式化证核与关键可行性闭环（零业务源码，`crates/` 保持空置）**
   - 按 `specs/README.md` 完成 **4+1 核心模型（M1~M5）** 的 Quint / TLC 验证（涵盖 T1~T9、失败传播、冷却上限、父子槽位/逆序死锁、零验证合入阻断、两阶段崩溃对账与游标等价）。
   - 完成 Trace Validation 精化脚本与反向守卫变异检验（至少 8 条守卫删除必现反例）。
   - `[v2.1]` 在原有 8 条 Quint 变异之外新增 5 条：`adopt_with_diff`、`deferred_relaunch_active`、`taint_dropped`、`sibling_cancel_no_resolve`、`stale_repo_instance`。13 条变异都必须命中各自预期的不变量名称（判定标准见 §4.4）。
   - `[v2.1]` 完成 §4.1.1 的 11 条子引理（T1.3~T9.5）和 5 条正向可达性见证。
   - 在独立验证夹具中通过 `CapSet` 权限格/实时父子棘轮/令牌绑定 Kani 证明与 4 类凭证 `trybuild` 负向编译测试（不写入 `crates/` 业务代码）。
   - 执行 3 项现实前提实验（Tier 1 轻量沙箱嵌套、独立 `GIT_DIR` 无 Hook 私有集成仓合并、内核代执行 `ActionManifest`）与 `A1~A8` 对抗用例实录。
   - **硬准出门禁**：`G1~G10` 全部绿灯（见 [reviews/synthesis.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/synthesis.md) §5.3）。
   - **`[v2.2 · B56]` Phase 0.2**：v2.2 的模型改动、60 条变异、32 条正向见证和准出条件见 §8.3。Phase 0.2 准出之前，`crates/` 和 `web/` 不得开始 v2.2 改动。v2.2 的 Rust 与前端实施分 10 个阶段，顺序见 §8.3.4。
2. **Phase 1：全闭环 MVP（含原生 `ScopedGrant` 与可插拔沙箱）**
   - 打通 `GitHub / 本地工单 JSON-RPC 连接器` → `独立 GIT_DIR (CoW/alternates) + 私有集成仓` → `主力 CLI + Tier 0/1 可插拔沙箱` → `L0 三分授权（含 ScopedGrant）+ 认证裁决通道` → `两阶段效果账本 + SQLite WAL` → `极简收件箱 + 只读 Diff + 外部编辑器`。
   - **准出标准**：真实投喂 3~5 个开发工单，常规步骤依托 `ScopedGrant` 高自治完成，受保护路径/受保护分支/越界操作精准冻结，强制杀进程无孤儿双写。
3. **Phase 2：多 Bot 协同、黑板信任传播与串行合并队列**
   - 接入第二种/第三种异构 CLI 适配器，启用完整 CAS 黑板信任传播、队首集成权合并队列（保留验证槽位 + 四值结果 + 基线对照复跑锚点）与 `SessionRef` 三级长挂起恢复。
   - **准出标准**：并行 5+ 工单无冲突破坏、无饿死、无假阴性造假。
4. **Phase 3：生态连接器与外置视图扩展**
   - 挂载 `Linear`/`Jira` 连接器、外置 `WorkspaceProvisioner`、Tier 2 远程/容器沙箱中继、多视图 `ViewProjector` 插件及 P2 分析/跨仓编排器。
   - **准出标准**：新增平台、视图或沙箱插件时，`ade-kernel` 与 `ade-policy` 已验证核心零修改。

## 8.3 `[v2.2 · B56]` Phase 0.2 形式化证核门禁与分阶段实施顺序

Phase 0.2 准出之前，`crates/` 和 `web/` 不得开始 v2.2 改动（`AGENTS.md` 第一节第 4 条）。全程不改动 5 个清单文件的 `version`（保持 `0.1.0`）。

### 8.3.1 `specs/` 改动清单

**`specs/lean/ADEProofs/`**

| 文件 | 操作 | 内容 |
| :--- | :--- | :--- |
| `CoreKernelInvariants.lean` | 改 | `TurnOutcome` 分支；`policyCompleteNonCode`（T1.5）；`spawnWorkers k`；`resumeFromChildren` 新守卫；T4 的 4 个来源与 `ExactlyOne`；补 3 个既有缺口（过期规格启动、祖先深度、`Integrating` 后继）；T3 新上界 |
| `Audit.lean` | 改 | 主体域加入 `Policy`；`AuthorizationSource` |
| `TrustTaint.lean` | 改 | 记忆与应答折叠；`HumanAnswered` 信任单调 |
| `ProjectionDeterminism.lean` | 改 | 键改为 `AttentionKey`；首次关闭冻结 |
| `PermissionAlgebra.lean`、`DeferredLaunch.lean` | 重跑 | 命题不变 |
| `PolicyDeps.lean` | 新增 | `policy_deps_sound`；`rule_create_preserves_unrelated`；`revoke_invalidates_dependents`；`tighten_invalidates_dependents` |
| `AuthorizationTiers.lean` | 新增 | T4.8（a）~（f）；`generalize_within_displayed_scope`；`ΔAuto` 义务；K9 不可表达 |
| `AutonomyNonInterference.lean` | 新增 | T4.6（a）（b）（c），双运行关系证明 |
| `AutonomyBudget.lean` | 新增 | T6.3（a）（b）（f）（g）的良基证明 |
| `AutoMerge.lean` | 新增 | T7.5（a）（b）（c） |
| `InterruptionResume.lean` | 新增 | T5.2（a）~（d）；`resume_frame_condition`；`resume_never_human_unless_command` |
| `MigrationNoForge.lean` | 新增 | T4.7（c）；v3 `ScopedGrant` 全部失效 |
| `ADEProofs.lean` | 改 | 导入 7 个新文件 |

**`specs/quint/`**

| 文件 | 内容 |
| :--- | :--- |
| `m1_orchestration.qnt` | `turn_outcome`、`spawn_workers(k)`、`policy_complete_noncode`、`interrupt`、`resume_interrupted`、`Owns`、`dispatch_origin` |
| `m2_lease_resources_recovery.qnt` | `RootBudget` 预留与结算、退避计数、恢复不增预算 |
| `m3_auth_and_effects.qnt` | 主体与命令绑定、分节策略与 `policy_deps`、规则、三档裁决、`ApproveAndAmend`、Tx2 重检、在场挑战抽象、软偏好自组合 |
| `m4_merge_and_projection.qnt` | 合并意图、`ReviewProof`、规范化目标、入队与 CAS 双时点、重验额度不重置 |
| `m5_cross_domain_regression.qnt` | 注入 → 污点 → 自主动作禁用；记忆洗白；CAS 与 WAL 窗口；中断 → 归属者续接 → 兄弟不变 |
| `mutations.qnt` | 见 8.3.2 |

状态空间使用有限抽象：策略节抽象为 `Same | Changed`，容量抽象为 `Empty | BelowLimit | AtLimit | Overflow`，信任 4 值，沙箱档位 3 值，认证强度 2 值。模型不构造 50 条任意规则或 20 条任意文本的笛卡尔积。容量抽象保持计数守卫和并发提交性质这一点必须另行证明。

**`specs/tla/`**

- `M1_Orchestration.tla`：T5 在 `Continue`、中断、父唤醒新守卫下重证；T5.2（e）。
- `M2_Resources_Recovery.tla`：T6.3（d）（e）。
- `M3_Auth_Effects.tla`：撤销与分发竞争；稳定恢复活性。
- `M4_Merge_Projection.tla`：队首在策略反复变化下的响应。
- `M5_CrossDomain.tla`：CAS 成功后崩溃的 4 种恢复情形。
- 新增 8 个变异配置：`M1_Mut_ResumeNotOwner`、`M1_Mut_YieldNoObject`、`M2_Mut_ResumeNoBackoff`、`M2_Mut_RecoveryResetsBudget`、`M3_Mut_RevokedIntentDispatch`、`M3_Mut_DepsIgnored`、`M4_Mut_EnqueueOnlyCheck`、`M4_Mut_ReverifyBudgetReset`。既有配置 `M2_Mut_Infinite429` 必须仍被杀死（域 6 B15）。

**`specs/rust-verify/`**

- `src/policy.rs`、`src/kani_proofs.rs`：§5.2 列出的 6 项 Kani 验证。
- `tests/compile_fail.rs` 与 `tests/ui/`：§5.2「类型层保证」的 6 条。
- `tests/exhaustive_proofs.rs`：K1a~K5 × 信任 4 值 × Tier 3 值的档位矩阵。

**`specs/traces/`**

- `samples/valid/`、`samples/invalid/` 加入 v4 运行迹（§4.4）。
- 新增 `TLA_TraceCheck_ValidV4.cfg`、`TLA_TraceCheck_InvalidV4.cfg`。
- `trace_validator.mjs`：未映射的安全相关事件直接失败；合法终点加入非合并完结和中断暂挂。

**脚本**

- `specs/run-phase0.sh`：更新 Quint 和 TLC 变异的固定计数。
- `scripts/lint-contracts.mjs`：v4 契约检查。
- `scripts/lint-formal-guard.mjs`：指纹文件集合加入 7 个新 Lean 文件。

### 8.3.2 变异测试（共 60 条）

每条变异必须命中它预期的不变量名称（判定标准见 §4.4）。

**第 1 组：取自 v2.2 草案 5.4，共 22 条。**

| 编号 | 变异 | 必须违反 |
| :--- | :--- | :--- |
| D01 | `AutoMerge` 去掉受保护路径条件 | T7.5 |
| D02 | `AutoMerge` 配方摘要取自候选 | T7.5 |
| D03 | `AmendPolicy` 把 `main` 移出受保护分支集 | T7.5（c） |
| D04 | 污点尝试允许自主完结 | T1.5 |
| D05 | 多候选工单允许自主完结 | T1.5 |
| D06 | 内核守卫读取软偏好集合 | T4.6 |
| D07 | `offered_tiers` 读取软偏好集合 | T4.6 |
| D08 | 后台路径产生 `Human` 主体事件 | T4.7 |
| D09 | 受保护路径动作的卡片提供 `Always` | T4.8（b） |
| D10 | 污点尝试的 K4 或 K5 卡片提供 `Session` | T4.8（b） |
| D11 | `EnforcedIsolation` 不成立时污点尝试的卡片提供 `Session` | T4.8（b） |
| D12 | 裁决不重新计算 `offered_tiers` | T4.8（a） |
| D13 | K1c、K4、K5 规则写入不要求在场证明 | T4.8（c） |
| D14 | `AllBots` 规则写入不要求在场证明 | T4.8（c） |
| D15 | 规则匹配时不检查受保护集合 | T4.8（d） |
| D16 | 已撤销规则仍然放行 | T4.8（d） |
| D17 | 污点尝试扣减 `taint_ack = false` 的 `ScopedGrant` | T4.8（e） |
| D18 | `HumanAnswered` 铸造令牌或修改 `PolicyEnvelope` | T4.7（e） |
| D19 | 另一工单的尝试扣减 `ScopedGrant` | T4.8（e） |
| D20 | 重启后 `ScopedGrant` 仍可扣减 | T4.8（e） |
| D21 | `Policy` 主体补充预算 | T6.3（f） |
| D22 | `Continue` 不扣减回合 | T6.3（b）、T5 |

D11、D13 按 v2.2 的类划分改写：草案原文的「Tier 0」改为 `EnforcedIsolation` 不成立，「K4、K5、K9」改为 K1c、K4、K5（K9 规则在 v2.2 不可表达）。

**第 2 组：取自 `reviews/v2.2-astra-6.3.md` 8.2，共 29 条。**

| 编号 | 变异 | 必须违反 |
| :--- | :--- | :--- |
| M01 | 子尝试允许 `PolicyComplete` | T1.3、T1.5 |
| M02 | 非代码完结忽略实时工作树 | F09、T1.5 |
| M03 | 非代码完结忽略未确认写者、未终结效果 | T2、T8 |
| M04 | 单候选检查与赢家提交分离 | T1、T1.5 |
| M05 | 失效请求仍可进入 `Once` 批准 | T4、T4.5 |
| M06 | 人类命令 ID 相同但主体不同 | T4.7（a） |
| M07 | 同一认证命令重复产生授权事务 | T4.7（b） |
| M08 | 允许 `HumanAnswered` 修改授权、规则或信任 | T4.4、T4.7（e） |
| M09 | K9 允许 `StandingRule` 持续放行 | T4 棘轮 |
| M10 | 多分类交集改为任意低分类命中 | T4.8（b）（e） |
| M13 | 规则创建只检查总量，不检查 `AllBots` 上限 | T4.8（c） |
| M16 | 授权忽略依赖摘要失效、终态、撤销或漂移 | T4.8（e） |
| M17 | 签发后实际隔离降级，仍允许污点授权 | T4.3、T4.8（e） |
| M18 | 跨工单授权只检查父 ID | `InScope` |
| M19 | 策略撤销后已有 `Intent` 直接分发 | T4.8（f） |
| M20 | 历史提议确认重新执行原请求 | T1、T8 |
| M21 | 拒绝记录按单次请求摘要去重 | 域 5 B32 第 6 项 |
| M22 | v3 授权被填入默认 `scope` | A13 |
| M23 | v3 `Human` 历史被用于签发新规则 | T4.7（c）、A13 |
| M24 | 恢复时预算或重验次数恢复为默认值 | T6.3（e）、T8 |
| M25 | 新建根工单重置同一派发计划的总预算 | T3、T6.3 |
| M26 | `Yield` 无真实等待对象 | T5 |
| M27 | 批量派生失败后留下部分子尝试 | T3、T6.2 |
| M28 | 评审证明忽略 rebase 后的 OID 或依赖摘要 | T7.5 |
| M29 | 自动合并只检查入队，不检查 CAS 时的保护状态 | T7.5 |
| M30 | 自动合并事件误记 `Kernel` 且不带授权来源，绕过 `Policy` 前件 | T4 第 1 式 |
| M31 | 验证结果和候选尝试错配 | T7、T7.5 |
| M32 | 合并资格失效无限重置重验额度 | T5 |
| M34 | 2 个尝试相同的注意力字符串键互相覆盖 | T9.5 |

Astra 清单里的 M11、M12、M14、M15、M33、M35 检验真实文件系统、SQLite 条件更新和运行迹导出，简化模型杀不死真实缺陷。这 6 条改为 Rust 集成测试和故障注入，不计入上表。

**第 3 组：取自 `reviews/v2.2-synthesis.md` 5.2，共 9 条。**

| 编号 | 变异 | 必须违反 |
| :--- | :--- | :--- |
| S01 | 依赖键表漏掉 `Protected` | `policy_deps_sound` |
| S02 | 规则撤销不改变 `Rule(r)` 节摘要 | T4.8（d）（f） |
| S03 | 新建规则使无关 `VerifiedCandidate` 失效 | `rule_create_preserves_unrelated` |
| S04 | 非归属 Bot 续接成功 | T5.2（c） |
| S05 | 存在 `Unknown` 效果时续接成功 | T5.2（c） |
| S06 | 续接关闭待批授权卡 | T5.2（c）、T4.7（d） |
| S07 | 非人类续接跳过退避 | T6.3（g） |
| S08 | 中断时取消健康兄弟尝试 | T5.2（b） |
| S09 | 续接守卫按 `normalized_reason` 分支 | T5.2（d） |

### 8.3.3 Phase 0.2 准出条件

以下 5 条全部满足后，Phase 0.2 才算准出：

1. `docs/ade-spec.md` 已更新到 v2.2，并经人类维护者确认。
2. 8.3.1 的全部模型改动完成。
3. 新增的 7 条子引理（T1.5、T4.6、T4.7、T4.8、T5.2、T6.3、T7.5）和修改的 T3、T4、T7（含 T7.2）各有安全性证明和至少 1 条正向可达性见证。§4.1.2 的 32 条见证全部通过。
4. 8.3.2 的 60 条变异全部命中预期的不变量名称。
5. `bash scripts/lint-all.sh --full` 全绿，印章更新。Lean 文件没有 `sorry`、`admit`、`axiom`。

### 8.3.4 Rust 与前端实施顺序

每个阶段的通用准出门禁相同：提交前 `bash scripts/lint-all.sh --fast`，推送前 `--strict`，阶段结束时 `--full` 并更新印章。

| 阶段 | 内容 | 性质 | 阶段专属准出 |
| :--- | :--- | :--- | :--- |
| 1 | 主体与证明类型收紧（B07、B09、B34、B35、B52）；统一 v4 解码与迁移（B43）；注意力键（B40）；§5.2 所列 v2.1 精化缺陷的回归测试 | 只收紧 | 后台路径不产生 `Human` 事件；v3 与 v4 混合 WAL 重放通过 |
| 2 | `RootBudget` 预留与结算、计划总额、无进展熔断（B11~B14） | 只收紧 | 并发 `k` 个子尝试时预算恒非负；崩溃后预算不增 |
| 3 | `policy_deps`（B25）；`ScopedGrant` 绑定工单（B31）；`Deny` 终态与事务重检（B27、B42）；记忆信任与 `.git` 只读（B08、B18）；强制能力上报（B16、B17、B53）；受保护分支下限（B20 的下限部分） | 只收紧 | W27、W28 的集成测试通过 |
| 4 | 中断现场保留与 `ResumeInterrupted`（B03、B05、B10、B15、B39）；中断卡前端 | 新能力，受预算和围栏约束 | W29~W32 的集成测试通过；非归属续接被拒 |
| 5 | 在场挑战（B33、B54）；三档授权卡与 `StandingRule`（B26、B28~B30、B32）；规则页「规则」分区 | 放宽 | 伪造在场证据被拒；改 `package.json` 后规则不匹配 |
| 6 | `TurnOutcome`、自主完结、`HumanAnswered`（B04、B24、B38）；提问卡 | 放宽 | 8.3.2 中「必须违反」一列含 T1.5 的全部变异在 Rust 测试中被拒 |
| 7 | `AutonomyGrant`、`AUTONOMY.md` 投影、规则页「偏好」分区（B36） | 放宽 | 软偏好文本不同时，固定 manifest 的裁决相同 |
| 8 | `ask_teammate`、`spawn_workers(k)`（B02、B19） | 放宽 | 批量派生原子性；应答回合不写记忆 |
| 9 | `AutoMerge` 与合并意图（B20~B23、B46） | 放宽 | CAS 后崩溃恢复只记 1 次赢家；`Main` 别名被拒 |
| 10 | 删除 §7 第 4 条 H04 所列的启发式补丁 | 清理 | `chat.rs` 无关键词路由 |

顺序理由：阶段 1~3 只收紧。阶段 4 排在所有放宽之前，因为人类维护者把团队韧性列为首要诉求，并且它只依赖阶段 1~3 的主体、预算和依赖摘要。

## 8.4 `[v2.2]` 未定

以下各项在本版没有锁定值。每项注明由谁补齐。

- 【待定：数值确认】`MaxResumes = 3`、退避 30 秒起 30 分钟封顶、在场挑战有效期 120 秒、污点 `Session` 10 次 1 小时。这 4 组是工程判断，没有实测数据。「存在上界」已锁定，数值由人类维护者确认或调整。
- 【待定：`DispatchApprovedPlan` 的依赖键】`reviews/v2.2-synthesis.md` 的依赖键表没有给出 `PolicyDecisionProof(DispatchApprovedPlan)` 的 `DepKeys`，`Autonomy` 节也没有「自动派发」开关字段。由人类维护者裁决。补齐之前，该证明只能在签发它的同一事务内消费，不得跨事务存续。
- 【待定：档位的最小能力集合】Tier 1 和 Tier 2 各自要求哪些强制能力位。由 Phase 0.2 的 Kani 穷举（3 个档位 × 4 个能力位）定稿。补齐之前，4 个能力位不全为真的驱动一律按 Tier 0 处理。
- 【待定：外部接口核对】Orca 的 `follow_up` / `reopened` 与 Alma 线程账本的实际接口没有核对。实施阶段 4 开始之前由实施人核对 1 次。
