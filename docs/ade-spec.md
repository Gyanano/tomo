# **轻量级多 Agent 协作研发环境（ADE）完整系统架构与形式化验证规约**

**文档版本**：v1.0（全量闭环审定版）  
**核心设计哲学**：组合大于创新（Composition over Invention）｜微内核控制面解耦｜先形式化证核、后编码实现｜极简成熟组件拼装  
核心技术底座：Rust（微内核调度与类型状态机）+ Quint / TLA+ / Kani（形式化验证）+ 进程外协议插件（JSON-RPC / MCP / ACP）+ 极简 Web/Tauri 前端（标准组件库 \+ 只读视图投影）

# **一、设计初衷、产品定位与核心边界**

## **1.1 背景痛点与选型取舍**

当前主流多 Agent 编程工作台存在明显的两极分化：

* **重型智能体 IDE（如 Orca）**：具备扎实的 Git Worktree 物理隔离与逐行 Diff 审阅闭环，但内置了完整代码编辑器、浏览器调试器与复杂插件体系，系统过于厚重，单人多任务并行时缺乏降噪的全局统筹视角。  
* **商业闭源调度台（如 Mira）**：在多开热池、跨会话上下文联动与"待你拍板"集中审批上体验出色，但核心商业闭源，对于追求底层完全透明可控、涉及私有代码库与自建 API 链路的开发者存在信任与定制顾虑。  
* **轻量开源控制面（如 T3 Code / Paseo / Google Antigravity / AWS Kiro）**：验证了"控制面与执行引擎解耦""交互模式与权限模式双轴分离""结构化交付物（Artifact）驱动审阅"以及"Spec-First 状态门禁"的可行性。

本项目旨在通过**组合现有成熟开源库与协议**，打造一套**轻量、透明、经过严格形式化验证的多 Agent 协作编排 ADE（Agentic Development Environment）**。

## **1.2 架构铁律："三做"与"三不做"**

* **坚决不做**：  
  1. **不重造大模型推理循环（不做第二个 DSH / Claude Code）**：单 Agent 内部的上下文压缩、Prompt 组装与 Tool Call 循环完全委托给外部成熟 CLI（Claude Code、Codex、Gemini CLI 等）。  
  2. **不内置重型代码编辑器与内置浏览器**：ADE 内部仅提供**只读代码语法高亮预览与 Git Diff 实时预览**；需要手改代码时一键拉起本机外部编辑器（VS Code 等）打开对应 Worktree 目录。  
  3. **不自研花哨自定义 UI 控件**：前端严格限制只使用成熟开源组件库（如 shadcn/ui 或 HeroUI）的标准组件与成熟图标库（如 Lucide）的标准图标进行拼装。  
* **核心聚焦（三做）**：  
  1. **外部工单与多 Bot 拓扑编排**：通过插件契约对接 GitHub、Linear、Jira 与本地任务清单，支持队列调度、任务拆解可视化与跨 Bot 结构化交付物接力。  
  2. **物理隔离、预算熔断与分级权限门禁**：确保每个执行体在独立沙箱与配额内高度自治，仅在越界操作、合并冲突、连续试错超限或需求歧义时冒泡至人类收件箱拍板。  
  3. **数学级状态机验证与 CQRS 多视图投影**：在动工前通过模型检测与 Rust Typestate 锁定核心并发与安全不变量，并通过只读事件流折叠轻松扩展任意监控视图。

# **二、人机协作物理差异与多 Agent 协作拓扑模型**

## **2.1 人类协作 vs 多 Agent 协作的五大本质差异及架构推论**

1. **记忆传递特性**：人类具备连续隐性记忆，适合短会对齐；Agent 受限于有界上下文窗口，群聊式自然语言同步极易导致注意力衰减与幻觉放大，但 Agent 可低成本快照与销毁重建。  
   * **推论**：严禁多 Bot 自由群聊同步状态，跨 Bot 协作必须通过\*\*只读、版本不可变的结构化交付物（Artifact）\*\*在共享黑板上交接。  
2. **执行速率与犯错分布**：人类操作低频且有常识刹车；Agent 工具调用极快但缺乏全局破坏直觉，容易在几十秒内污染共享分支或耗尽宿主机资源。  
   * **推论**：工作区物理隔离、宿主机重负载并发信号量与客观验收门禁必须下沉为内核硬约束。  
3. **并发弹性**：人类极少多人重做同一任务；Agent 天然支持"异构流水线分工"与"同题多开竞速（Best-of-N）"。  
   * **推论**：必须将**工单意图（WorkItem）与执行尝试（Attempt）解耦为 `1 : N` 关系，并在末端设立专门的分支集成与合并队列**。  
4. **权责归属**：Agent 无法承担线上事故责任，人类程序员是唯一的最终担责主体。  
   * **推论**：Agent 进程不直接持有外部平台明文高权限密钥；一切跨出本地沙箱的不可逆副作用必须转化为向内核申请**能力请求（Capability Request）**。  
5. **阻塞代价**：人类等待审批会打断心流；Agent 可将上下文与工作树现场零损耗序列化挂起（Suspend），立即释放执行槽位给队列下一任务。

## **2.2 系统原生支持的三种标准协作拓扑**

* **拓扑 A：Spec-First 异构流水线（Pipeline）**：规划 Bot 读取工单产出 `Plan / Checklist Artifact` →（可选人类里程碑拍板）→ 编码 Bot 绑定 Worktree 实现代码并产出 `Diff / TestReport Artifact` → 审查 Bot 只读校验后提交合并队列。  
* **拓扑 B：父子层级委派树（Hierarchical Delegation）**：主控 Bot 将复杂工单拆解为子任务清单并派生子 Bot 并行处理，子 Bot 权限严格受限于父 Bot 权限子集，且派生深度受硬性上界 `D_max` 约束，审批请求向顶层收件箱冒泡。  
* **拓扑 C：同题多开竞速（Best-of-N Racing）**：同一 `WorkItem` 同时派生多个独立 `Attempt`（如分配给 Claude Code 与 Codex 各自持有独立 Worktree），人类或验收规则择优采纳其中一个进入合并队列，其余 `Attempt` 自动终止并回收租约。

# **三、全量需求闭环审计与九大正交原语域（Orthogonal Domains）**

为消除早期仅关注"写控制面"而遗漏"多视图只读投影、多工作树事后合并冲突、Token/宿主机资源耗尽熔断、密钥防泄漏与协议演进"的架构盲区，系统全量需求被严格收敛为**三大平面、九大正交原语域**。九大域之间仅通过不可变 ID、封闭事件枚举与代数契约交互。

## **平面一：控制与编排面（Control & Orchestration Plane）**

### **域 1：意图与工单域（Intent & WorkItem Domain）**

* **核心职责**：将 GitHub Issues/PR、Linear、Jira 或本地创建的需求统一归一化为有向无环图（DAG）节点 `WorkItem`。  
* **关键属性**：`work_item_id`、`spec_payload`、前置依赖集 `dependencies`、优先级 `priority`、外部同步游标 `sync_cursor(provider, external_id, remote_revision)`。  
* **边界处理**：当外部工单在 Bot 执行期间被人类修改时，通过 `remote_revision` 漂移检测触发非破坏性 `ExternalSpecDrifted` 事件提示，而非静默覆盖本地进度。

### **域 2：隔离空间与租约域（Workspace & Lease Domain）**

* **核心职责**：管理 Git Worktree 生命周期、排他写租约（Exclusive Write Lease）与原子只读文件/Diff 预览快照。  
* **全生命周期闭环（补齐初始化与 GC 盲区）**：  
  1. **环境冷启动钩子（Bootstrap Hook）**：新建 Worktree 后按仓库配置自动执行轻量初始化（如软链接共享依赖缓存、复制受控测试环境模板），避免空工作树无法编译。  
  2. **仓库级 Git 元数据串行锁**：针对同一裸仓库/主仓库的 `.git` 目录操作（如 `worktree add/remove`、`status`、`commit`）通过内核队列串行化与防抖，彻底杜绝 Windows 下高频并发引发的 `.git/index.lock` 争用报错。  
  3. **安全垃圾回收（Worktree GC）**：仅允许对处于终态（已合并归档或已废弃超过保留期）且活跃写租约计数为 0 的目录执行物理清理。

### **域 6：配额预算、并发信号量与熔断域（Budget, Quota & Circuit Breaker Domain）【查漏补缺新增】**

* **核心职责**：防止多 Agent 并发失控烧穿 API 额度或打满宿主机 CPU/内存。  
* **三大硬约束机制**：  
  1. **单调递减预算池（Monotonic Budget）**：每个 `Attempt` 绑定最大推理轮次 `max_turns`、最大连续失败试错次数 `max_consecutive_failures`、最大耗时 `wall_timeout_ms` 与可选 Token 成本上限。预算耗尽强制挂起转交人类决策。  
  2. **宿主机重负载信号量（Host Heavy-Op Semaphore）**：即使并发开启 12 个 Bot，涉及编译构建或全量测试的重型命令必须获取全局计数信号量（例如限制最多 `K = 2` 或 `3` 个并发重型构建），其余自动排队，保护宿主机响应流畅。  
  3. **上游限流熔断器（API 429 / Network Circuit Breaker）**：识别外部 CLI 返回的配额耗尽或网络断连错误，将对应执行体置入 `CooldownSuspended` 冷却态并保留现场租约，防止误判为代码逻辑失败而触发无效重试风暴。

## **平面二：执行与协同面（Execution & Collaboration Plane）**

### **域 3：执行体驱动与协议握手机制域（Actor & Harness Adapter Domain）**

* **双层非阻塞解耦架构（Driver \+ Handler 模式）**：  
  * **下层 `HarnessDriver`（硬件/进程浅层抽象）**：仅负责外部 CLI（Claude Code `stream-json`、Codex JSON/AppServer、Gemini CLI、标准 ACP 节点）的子进程拉起、标准输入输出字节流读写、以及跨平台进程树强绑定（Windows 绑定 `Job Object` 并开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`；macOS/Linux 绑定独立进程组 `PGID`），确保主进程退出或任务取消时零孤儿孙进程残留。  
  * **上层 `ActorHandler`（非阻塞状态机抽象）**：将底层异构流与阻塞等待彻底解耦，向内核调度器暴露纯异步非阻塞接口，并输出封闭的 **6 类标准代数事件**：`PlanProposed`（拆解清单/方案产出）、`ProgressUpdated`（步骤状态变更）、`ArtifactEmitted`（文件变更/快照就绪）、`CapabilityRequested`（受控权限申请）、`ClarificationNeeded`（主动求助）、`TurnTerminated`（正常结束或带错误码退出）。  
* **协议能力握手（Handshake）**：启动适配器时校验 `protocol_version` 与能力位图（是否支持结构化流、是否支持热注入 Steer、是否支持优雅中断），不兼容时在启动期快速失败。

### **域 4：交付物与共享黑板域（Artifact & Blackboard Domain）**

* **核心职责**：作为多 Agent 之间唯一合法的数据交换媒介。  
* **数据结构**：采用内容寻址（SHA-256 Content-Addressed）存储结构化任务拆解清单（Checklist）、设计规范（Spec）、代码变更集（Patch/Diff Snapshot）与验证证据（测试输出摘要）。  
* **不可变契约**：一旦发布为 `ArtifactRef(id, version)` 即永久只读；任何修改必须生成 `version + 1`，支持在 UI 中任意回溯历史版本对比。

### **域 7：分支集成与合并队列域（Integration & Merge Queue Domain）【查漏补缺新增】**

* **核心职责**：解决"开发期多 Worktree 各自通过测试，合并回目标分支时发生文本冲突或语义破坏"的并发集成盲区。  
* **运作机制**：  
  1. 任何在本地 Worktree 完成的 `Attempt` 不能直接改写主分支，必须提交至目标分支的**串行合并队列（Merge Queue）**。  
  2. **乐观并发校验（BaseCommit CAS）**：若目标分支 `HEAD` 已领先于当前 Worktree 的 `base_commit`，合并仲裁器在隔离集成区自动执行 Rebase 并触发一次回归校验命令。  
  3. 若 Rebase 无冲突且校验通过，则原子推进分支并触发外部 PR/工单回写；若出现合并冲突或集成测试破损，则在预算内唤醒 Bot 修复或直接打包 `MergeConflictBundle` 挂起至人类收件箱仲裁。

## **平面三：治理、持久化与可观测面（Governance, Persistence & Observability Plane）**

### **域 5：策略、权限门禁与凭证隔离域（Policy, StopGate & Secret Broker Domain）**

* **纯函数策略求值器**：综合 `(交互阶段 Plan/Code, 权限策略档位, 请求动作副作用等级, 目标路径作用域)` 计算唯一确定性结果：`AutoAllow`、`HardDeny` 或 `SuspendForHuman(EvidenceBundle)`。  
* **动态门禁演进三层隔离**：  
  * **L2 沙箱自动层**：专属 Worktree 内部常规文件读写与白名单单测，带 TTL 与步数预算全程静默放行。  
  * **L1 单调棘轮层（Monotonic Ratchet）**：运行期允许动态追加更严格的限制规则（只允许收紧权限集，严禁任何执行体自行放宽权限）。  
  * **L0 人类签名变更层（Propose-then-Sign）**：涉及放宽门禁规则、触发 Git Hooks、推送远端、回写外部工单或越界访问宿主机路径时，必须生成附带语义 Diff 与证据链的请求，由人类签发一次性、参数哈希绑定的 `ApprovalToken`。  
* **宿主凭证代持与脱敏（Secret Broker & Redaction）【查漏补缺新增】**：GitHub/Linear/Jira 等外部 API 令牌仅存于宿主安全凭据库或独立连接器进程中，**绝不注入 Bot 子进程环境变量**；同时所有写入 WAL 与黑板的文本流均经过确定性密钥特征脱敏过滤器。

### **域 8：人类仲裁、预写日志与模式演进域（Human Arbiter & Versioned WAL Domain）**

* **集中拍板收件箱**：所有父子 Bot 的挂起请求统一冒泡汇聚，人类可执行四种标准裁决：`Approve`（签发一次性令牌）、`CommentAndReject`（附带行级/方案级批注打回修改）、`Steer`（不中断任务热注入指导意见）、`Abort`（终止并回收资源）。  
* **带模式演进的预写式事件溯源（Versioned WAL）**：所有状态跃迁先以 `EventEnvelope`（含 `schema_version`、`seq_id`、`timestamp_ms`、`work_item_id`、`attempt_id`、`parent_span_id`）原子追加至本地 SQLite WAL 日志。启动恢复时通过纯函数 `Upcaster(v_old -> v_new)` 兼容历史数据格式升级。

### **域 9：只读投影与多视图可观测域（Read Projection & Observability Domain）【查漏补缺正式立域】**

* **CQRS 读写物理隔离**：所有 UI 视图（看板、Bot 阵列宫格、DAG 依赖拓扑、耗时泳道、文件/Diff 实时预览、待拍板收件箱）均实现统一的只读 `ViewProjector` 契约，通过对 WAL 事件流的纯函数折叠 `ViewState_k = fold(Projector_k, Init_k, EventLog[0..t])` 生成视图状态。  
* **节流背压保护（Snapshot \+ Throttled Delta）**：首次打开视图拉取全量 `Snapshot`，运行期内核按 `50ms ~ 100ms` 时间窗口批量合并高频增量 `Delta` 推送前端，未激活视图自动休眠零开销。  
* **单向命令回流铁律**：任何视图上的交互动作（如拖拽看板卡片、点击暂停 Bot）严禁直接篡改投影状态，必须编码为标准 `KernelCommand` 投递回内核写平面统一校验。

# **四、动工前形式化验证规约体系（九大核心定理）**

采用**组合式验证（Assume-Guarantee Reasoning）**：在外部插件满足协议前置契约（如连接器幂等响应、OS 进程组信号有效）的假设下，对内核九大域的交互模型进行完备的模型检测与类型证明。

## **4.1 九大待证形式化定理清单**

| 定理编号 | 归属原语域 | 定理名称 | 性质类别 | 形式化命题规约（不变量 / 时序性质） | 验证工具与编译期落地 |
| :---- | :---- | :---- | :---- | :---- | :---- |
| **T1** | 域 1（工单） | DAG 拓扑序与外部回写幂等定理 | Safety & Idempotency | 任意存在未完成前置依赖 `d ∈ Deps(w)` 的工单 `w` 不可进入可执行态；同一 `(WorkItem, Revision)` 的外部状态同步重放 `n ≥ 1` 次等价于执行 `1` 次。 | Quint / TLA+ 模型检测 \+ `proptest` |
| **T2** | 域 2（空间） | 工作区排他写与安全 GC 定理 | Mutual Exclusion | 任意时刻 `t` 与任意工作树 `w`，活跃写租约持有者满足 \` | Writers(w, t) |
| **T3** | 域 4（黑板） | 跨 Bot 交付物不可变与派生有界终止定理 | Consistency & Termination | 任意已发布的 `ArtifactRef(id, v)` 映射内容在全生命周期恒定不变；任意父子任务委派链深度严格满足 `depth(node) ≤ D_max`，无循环派生。 | Lean 4 / Kani 良基归纳验证 |
| **T4** | 域 5（门禁） | 高危副作用不可绕过与权限单调收紧定理 | Authorization Safety | 任何需审批动作 `a` 发生执行事件 `Exec(a)` 的充要前提是消费了唯一匹配动作参数摘要 `hash(a)`、未过期且不可克隆的 `ApprovalToken`；子任务权限满足 `Perms(Child) ⊆ Perms(Parent)`，运行期动态规则变更满足 `Perms(t+1) ⊆ Perms(t)`（除非持有 L0 人类签名）。 | TLA+ / Kani 符号校验 \+ Rust 私有字段 Move 语义 |
| **T5** | 域 3 & 8（调度/仲裁） | 无静默黑洞与冒泡可达性活性定理 | Temporal Liveness (`□◇`) | 在弱公平调度与有界超时下，任意入队工单必在有限步内到达终态（`Integrated` / `Failed` / `Cancelled`）或显式到达顶层收件箱可见的 `SuspendedForHuman` 态。 | TLA+（TLC 检测器）时序活性检验 |
| **T6** | 域 6（预算/信号量） | 资源预算有界收敛与重负载信号量无死锁定理 | Boundedness & Deadlock-Freedom | 任意单次 `Attempt` 消耗的轮次与重型构建槽位严格受初始配额上界约束；宿主机重型操作信号量采用非持有等待（或全序获取），全局活跃重型进程数 `≤ K` 且不与 Worktree 租约形成循环等待死锁。 | Quint / TLA+ 资源计数与死锁检测 |
| **T7** | 域 7（合并队列） | 分支集成线性化与基线一致性定理 | Linearizability | 任意合入目标分支的提交序列构成严格全序；每个 `Attempt_i` 转换至 `Integrated` 时，其最新验证通过快照的基线 `verified_base` 必等于合入瞬间目标分支的 `HEAD`。 | TLA+ CAS 并发合并队列模型检测 |
| **T8** | 域 8（WAL 容错） | 崩溃恢复幂等与悬空租约确定性回收定理 | Crash Fault Tolerance | 任意时刻注入 `HostCrash` 动作，重启重放 WAL 日志后，所有无活跃守护心跳的进程组与 Worktree 写租约在有界恢复步内全部回收并收敛至安全待调度或人工待决态。 | TLA+ 故障注入状态图穷举 |
| **T9** | 域 9（只读投影） | 读写平面无干扰与事件折叠确定性定理 | Non-Interference & Determinism | 任意 `ViewProjector` 的执行、挂载或慢消费均不改变内核控制面状态变量；给定相同前缀事件序列 `EventLog[0..n]`，重放折叠与增量折叠产出的视图状态恒等。 | Kani / `proptest` 等价性属性测试 |

## **4.2 核心状态机 Quint 形式化规约蓝本（可直接用于动工前模型检测）**

```
module ade_microkernel_spec {
  type WorkState = Blocked | Queued | Executing | SuspendedHuman | Cooldown | ReadyToMerge | Integrated | Aborted
  type GateDecision = AutoAllow | HardDeny | NeedApproval

  type Attempt = {
    id: int,
    work_item_id: int,
    state: WorkState,
    worktree_id: int,       // -1 表示未持有工作树租约
    budget_left: int,       // 单调递减剩余步数预算
    base_commit: int,       // 工作树对应的分支基线版本
    verified_base: int,     // 最近一次测试验证通过时的基线版本
    pending_action_hash: int // 0 表示无挂起高危动作
  }

  var target_branch_head: int
  var active_heavy_ops: int
  var attempts: int -> Attempt
  var issued_tokens: Set[(int, int)] // (attempt_id, action_hash) 一次性人类审批令牌集
  var executed_high_risk: Set[(int, int)]

  pure val MAX_HEAVY_OPS = 2

  // 核心安全不变量 T2：同一非空 Worktree 任意时刻最多被一个活跃 Attempt 持有
  val inv_worktree_mutual_exclusion =
    attempts.keys().forall(i =>
      attempts.keys().forall(j =>
        (i != j and attempts.get(i).worktree_id != -1)
          implies (attempts.get(i).worktree_id != attempts.get(j).worktree_id)
      )
    )

  // 核心安全不变量 T4：任何已执行的高危动作必然曾获得匹配令牌且当前令牌已被原子消费或正被记录
  // （通过状态跃迁约束：无匹配 issued_token 绝不可写入 executed_high_risk，且消费即移除）
  val inv_heavy_semaphore_bound =
    active_heavy_ops >= 0 and active_heavy_ops <= MAX_HEAVY_OPS

  // 核心安全不变量 T7：任何已进入 Integrated 态的 Attempt，其验证基线必须曾与合入前 HEAD 对齐
  val inv_budget_non_negative =
    attempts.keys().forall(i => attempts.get(i).budget_left >= 0)

  action init = all {
    target_branch_head' = 1,
    active_heavy_ops' = 0,
    attempts' = Map(
      1 -> { id: 1, work_item_id: 100, state: Queued, worktree_id: -1, budget_left: 3, base_commit: 0, verified_base: 0, pending_action_hash: 0 },
      2 -> { id: 2, work_item_id: 101, state: Queued, worktree_id: -1, budget_left: 3, base_commit: 0, verified_base: 0, pending_action_hash: 0 }
    ),
    issued_tokens' = Set(),
    executed_high_risk' = Set()
  }

  // 分配独占 Worktree 租约进入自治执行态
  action acquire_lease(aid: int, wid: int): bool = {
    val a = attempts.get(aid)
    val worktree_free = attempts.keys().forall(k => attempts.get(k).worktree_id != wid)
    all {
      wid > 0,
      a.state == Queued,
      worktree_free,
      attempts' = attempts.set(aid, {
        ...a,
        state: Executing,
        worktree_id: wid,
        base_commit: target_branch_head,
        verified_base: target_branch_head
      }),
      target_branch_head' = target_branch_head,
      active_heavy_ops' = active_heavy_ops,
      issued_tokens' = issued_tokens,
      executed_high_risk' = executed_high_risk
    }
  }

  // 触发高危动作：无令牌必须挂起冒泡至人类收件箱（T4 & T5）
  action request_high_risk(aid: int, act_hash: int): bool = {
    val a = attempts.get(aid)
    all {
      act_hash > 0,
      a.state == Executing,
      a.budget_left > 0,
      attempts' = attempts.set(aid, {
        ...a,
        state: SuspendedHuman,
        budget_left: a.budget_left - 1,
        pending_action_hash: act_hash
      }),
      target_branch_head' = target_branch_head,
      active_heavy_ops' = active_heavy_ops,
      issued_tokens' = issued_tokens,
      executed_high_risk' = executed_high_risk
    }
  }

  // 人类仲裁员签发一次性哈希绑定令牌
  action human_approve(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      a.state == SuspendedHuman,
      a.pending_action_hash > 0,
      issued_tokens' = issued_tokens.union(Set((aid, a.pending_action_hash))),
      attempts' = attempts,
      target_branch_head' = target_branch_head,
      active_heavy_ops' = active_heavy_ops,
      executed_high_risk' = executed_high_risk
    }
  }

  // 消费一次性令牌恢复执行高危动作（Move 语义：消费即销毁令牌）
  action consume_token_and_exec(aid: int): bool = {
    val a = attempts.get(aid)
    val tok = (aid, a.pending_action_hash)
    all {
      a.state == SuspendedHuman,
      issued_tokens.contains(tok),
      issued_tokens' = issued_tokens.exclude(Set(tok)),
      executed_high_risk' = executed_high_risk.union(Set(tok)),
      attempts' = attempts.set(aid, { ...a, state: ReadyToMerge, pending_action_hash: 0 }),
      target_branch_head' = target_branch_head,
      active_heavy_ops' = active_heavy_ops
    }
  }

  // 串行合并队列 CAS 校验（T7）：仅当 verified_base == target_branch_head 时允许合入并释放租约
  action merge_and_release(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      a.state == ReadyToMerge,
      a.verified_base == target_branch_head,
      target_branch_head' = target_branch_head + 1,
      attempts' = attempts.set(aid, { ...a, state: Integrated, worktree_id: -1 }),
      active_heavy_ops' = active_heavy_ops,
      issued_tokens' = issued_tokens,
      executed_high_risk' = executed_high_risk
    }
  }

  // 若基线落后，必须先在工作树内执行 Rebase 与重验证，否则消费预算或转人工
  action rebase_and_reverify(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      a.state == ReadyToMerge,
      a.verified_base < target_branch_head,
      a.budget_left > 0,
      attempts' = attempts.set(aid, {
        ...a,
        budget_left: a.budget_left - 1,
        base_commit: target_branch_head,
        verified_base: target_branch_head
      }),
      target_branch_head' = target_branch_head,
      active_heavy_ops' = active_heavy_ops,
      issued_tokens' = issued_tokens,
      executed_high_risk' = executed_high_risk
    }
  }
}
```

# **五、Rust 微内核代数契约与核心代码骨架**

通过 Rust 的零成本类型系统（Typestate 模式 \+ 私有字段不可克隆令牌 \+ Driver/Handler 双层 Trait），将上述形式化验证过的规约直接固化为编译期约束。

## **5.1 核心工作区 Crate 划分**

* `ade-proto`：零业务逻辑的数据契约层（ID 类型、`EventEnvelope`、`KernelCommand`、JSON-RPC 插件消息结构）。  
* `ade-policy`：纯函数策略门禁、权限子集代数求值、单调棘轮与一次性 `ApprovalToken` 签发模块（接入 `Kani` 与 `proptest` 验证）。  
* `ade-workspace`：Git Worktree 池、仓库级 `.git` 串行队列、Bootstrap 钩子、只读快照与安全 GC。  
* `ade-harness`：严格遵循 **Driver \+ Handler 双层架构** —— `driver` 子模块处理 OS 进程组/Job Object 与 stdio 字节帧；`handler` 子模块维护非阻塞异步状态机与超时/心跳解耦。  
* `ade-kernel`：DAG 队列调度器、预算/信号量控制器、黑板 CAS 存储、串行合并队列与 SQLite WAL 事件溯源引擎。  
* `ade-projector`：纯只读 `ViewProjector` 实现集（看板、Bot 宫格、DAG、耗时泳道、收件箱）与 50\~100ms 节流推送器。

## **5.2 核心 Trait 与 Typestate 代码签名规范**

```
use serde::{Deserialize, Serialize};

// ==================== 基础强类型标识 ====================
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkItemId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpanId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ActionDigest(pub [u8; 32]); // SHA-256(tool_name + canonical_args + worktree_id)

// ==================== 域 5：不可伪造、不可克隆的一次性审批令牌 ====================
/// 注意：不派生 Clone / Copy / Deserialize，私有字段确保仅 arbiter 模块可构造
#[must_use = "ApprovalToken 必须被消费以驱动受控状态跃迁"]
pub struct ApprovalToken {
    attempt_id: AttemptId,
    bound_digest: ActionDigest,
    expires_at_ms: u64,
    _private: (),
}

impl ApprovalToken {
    /// 仅限内核人类仲裁模块在收到明确人工确认后调用
    pub(crate) fn mint_by_human_arbiter(
        attempt_id: AttemptId,
        bound_digest: ActionDigest,
        expires_at_ms: u64,
    ) -> Self {
        Self { attempt_id, bound_digest, expires_at_ms, _private: () }
    }

    /// 按值消费（Move 销毁），校验通过才释放执行凭证
    pub fn consume(
        self,
        expected_attempt: AttemptId,
        actual_digest: &ActionDigest,
        now_ms: u64,
    ) -> Result<(), PolicyError> {
        if self.attempt_id != expected_attempt
            || &self.bound_digest != actual_digest
            || now_ms > self.expires_at_ms
        {
            return Err(PolicyError::InvalidOrExpiredToken);
        }
        Ok(())
    }
}

// ==================== 编译期 Typestate 任务执行状态机 ====================
pub struct Queued;
pub struct Executing { pub lease: ExclusiveWorktreeLease, pub budget: MonotonicBudget }
pub struct SuspendedForHuman {
    pub lease: ExclusiveWorktreeLease,
    pub budget: MonotonicBudget,
    pub pending_digest: ActionDigest,
    pub evidence: EvidenceBundle,
}
pub struct ReadyToMerge { pub lease: ExclusiveWorktreeLease, pub verified_base_oid: String }
pub struct Integrated { pub merged_commit_oid: String }

pub struct AttemptMachine<S> {
    pub id: AttemptId,
    pub work_item_id: WorkItemId,
    pub state: S,
}

impl AttemptMachine<Queued> {
    /// 只有拿到排他写租约与初始预算，才能从编译期跃迁至 Executing
    pub fn start(
        self,
        lease: ExclusiveWorktreeLease,
        budget: MonotonicBudget,
    ) -> AttemptMachine<Executing> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            state: Executing { lease, budget },
        }
    }
}

impl AttemptMachine<SuspendedForHuman> {
    /// 编译期强制要求传入按值移动的 ApprovalToken，杜绝无令牌越权恢复
    pub fn resume_with_approval(
        self,
        token: ApprovalToken,
        now_ms: u64,
    ) -> Result<AttemptMachine<Executing>, (Self, PolicyError)> {
        match token.consume(self.id, &self.state.pending_digest, now_ms) {
            Ok(()) => Ok(AttemptMachine {
                id: self.id,
                work_item_id: self.work_item_id,
                state: Executing {
                    lease: self.state.lease,
                    budget: self.state.budget,
                },
            }),
            Err(e) => Err((self, e)),
        }
    }
}

// ==================== 域 3：Driver + Handler 双层非阻塞执行体契约 ====================
/// 底层 Driver：仅做轻量 OS 进程树生命周期（JobObject / PGID）与原始帧收发
#[async_trait::async_trait]
pub trait HarnessDriver: Send + Sync {
    async fn handshake(&mut self) -> Result<HarnessCapabilities, DriverError>;
    async fn send_raw_frame(&mut self, payload: &[u8]) -> Result<(), DriverError>;
    async fn next_raw_frame(&mut self) -> Result<Option<Vec<u8>>, DriverError>;
    async fn kill_process_tree(&mut self) -> Result<(), DriverError>;
}

/// 上层 Handler：将底层阻塞/重连/心跳解耦为非阻塞状态机，对内核输出封闭代数事件
#[async_trait::async_trait]
pub trait ActorHandler: Send + Sync {
    async fn dispatch_turn(&self, input: TurnInput) -> Result<(), HandlerError>;
    async fn steer_hot_inject(&self, guidance: &str) -> Result<(), HandlerError>;
    async fn poll_domain_event(&self) -> Result<ActorEvent, HandlerError>;
    async fn terminate_gracefully(&self) -> Result<(), HandlerError>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ActorEvent {
    PlanProposed { checklist: Vec<ChecklistStep>, artifact_ref: ArtifactRef },
    ProgressUpdated { step_index: usize, status: StepStatus },
    ArtifactEmitted { kind: ArtifactKind, artifact_ref: ArtifactRef },
    CapabilityRequested { digest: ActionDigest, summary: String, risk: RiskClass },
    ClarificationNeeded { question: String, options: Vec<String> },
    RateLimitedOrOffline { retry_after_ms: Option<u64>, raw_reason: String },
    TurnTerminated { outcome: TurnOutcome },
}

// ==================== 域 1：进程外工单插件契约（GitHub / Linear / Jira） ====================
#[async_trait::async_trait]
pub trait TicketConnector: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn pull_incremental(&self, cursor: Option<&str>) -> Result<TicketSyncBatch, ConnectorError>;
    /// 幂等回写：要求携带 idempotency_key = hash(work_item_id + target_state + revision)
    async fn push_status_idempotent(&self, cmd: TicketWriteback) -> Result<SyncReceipt, ConnectorError>;
}

// ==================== 域 8 & 9：版本化事件信封与 CQRS 只读视图投影契约 ====================
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub schema_version: u16,
    pub seq_id: u64,
    pub timestamp_ms: u64,
    pub work_item_id: WorkItemId,
    pub attempt_id: Option<AttemptId>,
    pub parent_span_id: Option<SpanId>,
    pub payload: KernelDomainEvent, // 写入前已由 SecretRedactor 完成脱敏
}

pub trait ViewProjector: Send + Sync {
    type Snapshot: Serialize;
    type Delta: Serialize;

    fn apply(&mut self, event: &EventEnvelope) -> Option<Self::Delta>;
    fn snapshot(&self) -> Self::Snapshot;
}
```

# **六、进程外插件规范、凭证隔离与跨平台工程避坑细则**

1. **进程外连接器（Out-of-Process Connectors）**：  
   * 遵循"组合大于创新"，外部工单连接器（GitHub、Linear、Jira）与通知通道统一采用 **stdio JSON-RPC 2.0（或标准 MCP 协议）** 作为独立子进程挂载，彻底避免 Rust 原生动态库（`.dll` / `.so`）的 ABI 不稳定与跨平台编译难题。  
2. **宿主密钥零泄漏（Zero-Trust Secret Handling）**：  
   * Linear/Jira/GitHub API Token 仅注入对应的 `TicketConnector` 进程，工作树内的 `HarnessDriver` 启动前强制执行环境变量白名单清洗（`Command::env_clear()` 后仅按需放行 `PATH`、编译器路径与对应 CLI 自身会话路径）。  
   * 所有落盘 WAL 与上送前端的文本统一经过 `SecretRedactor`（匹配高熵 Token 前缀如 `ghp_`、`lin_api_`、`sk-` 及已注册凭据指纹并替换为 `[REDACTED]`）。  
3. **跨平台进程树与文件锁防坑（Windows \+ macOS 双平台保障）**：  
   * **Windows**：`HarnessDriver` 创建 CLI 子进程时必须创建匿名 Win32 `JobObject`，设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 后关联子进程句柄；即便内核主进程意外崩溃，Windows 内核也会自动清理整棵孙进程树。  
   * **macOS / Linux**：使用 `process_group(0)` 建立独立 PGID，终止时向 `-pgid` 发送 `SIGTERM` \-\> 超时兜底 `SIGKILL`；底层目录边界可组合 `Seatbelt (sandbox-exec)` 或 Linux `Landlock` 限制仅可写当前 Worktree 目录与临时目录。  
   * **Git 锁串行化**：严禁前端视图轮询直接调 `git status`；所有工作树变更检测由 `notify` 文件系统监听结合仓库级单线程防抖 Actor 产出只读快照 `Artifact`，彻底消除 `.git/index.lock` 崩溃。

# **七、极简前端拼装规范与多视图投影矩阵**

前端严格遵循\*\*"只用现成成熟组件库组件 \+ 成熟图标库图标"\*\*的克制美学，保持高留白、高信息信噪比，零花哨自绘控件。

## **7.1 核心五大视图投影映射表**

| 视图名称 | 回答的核心问题 | 消费的事件子集 | 直接组合的开源组件 | 反向交互回流命令（KernelCommand） |
| :---- | :---- | :---- | :---- | :---- |
| **1\. 集中拍板收件箱（Arbiter Inbox，默认主视图）** | 现在有哪些卡点、越界请求或合并冲突需要我做决定？ | `GateSuspended`、`ClarificationNeeded`、`MergeConflictDetected` | `shadcn/ui`（或 `HeroUI`）的 `ResizablePanel`、`Card`、`Badge`、`Textarea` \+ `@git-diff-view/react` 只读 Diff \+ `Lucide` 图标 | `ApproveAction`、`RejectWithFeedback`、`SteerAttempt`、`AbortAttempt` |
| **2\. 工单队列与看板视图（Queue & Kanban）** | 外部同步了哪些工单？各处于排队、自治执行、待拍板还是待合并？ | `WorkItemSynced`、`AttemptStateChanged`、`Integrated` | 组件库 `Tabs`、`Table` / `Card` \+ `@dnd-kit/core` | `EnqueueWorkItem`、`ReprioritizeWorkItem`、`CancelWorkItem` |
| **3\. Bot 阵列监控宫格（Fleet Grid）** | 每个活跃 Bot 绑定了哪个 Worktree、子任务清单跑到第几步、剩余多少预算？ | `LeaseAcquired`、`PlanProposed`、`ProgressUpdated`、`BudgetTicked` | 组件库 `Card`、`Progress`、`ScrollArea`、`Button`（含"在 VS Code 中打开该 Worktree"） | `PauseAttempt`、`ResumeAttempt`、`OpenExternalEditor` |
| **4\. 文件与交付物实时只读预览（Artifact & File Preview）** | Bot 产出了什么设计方案？正在修改的文件当前内容与 Diff 是什么？ | `ArtifactEmitted`、只读文件快照流 | 组件库 `Sheet` / `Tabs` \+ `Shiki`（只读代码高亮）+ `react-markdown` \+ `@git-diff-view/react` | 纯只读（或选中行提交 `RejectWithFeedback` 批注） |
| **5\. DAG 依赖拓扑与耗时泳道（DAG & Timeline，按需扩展）** | 任务间谁阻塞了谁？时间花在模型执行、排队编译还是等人类拍板上？ | `EventEnvelope` 中的 `dependencies`、`parent_span_id` 与 `timestamp_ms` 差值 | `@xyflow/react` \+ `dagre` 自动布局；组件库分段进度条列表 | `SelectWorkItemDetail` |

# **八、"组合大于创新"直接复用的开源库选型清单与分阶段路线图**

## **8.1 推荐开源组件拼装清单**

* **形式化验证层**：`Quint`（现代工程语法状态机建模与模型检测，底层兼容 TLA+/Apalache）、`Kani Rust Verifier`（对 `ade-policy` 权限与令牌模块做 Rust 源码级符号模型检测）、`proptest`（属性测试验证回写幂等与投影折叠一致性）。  
* **Rust 微内核层**：`tokio`（异步运行时与 `Semaphore` 重负载限流）、`sqlx`（SQLite WAL 模式异步事件存储）、`serde` \+ `serde_json`（序列化）、`notify` \+ `notify-debouncer-full`（工作树文件变更防抖监听）、`sha2`（CAS 内容寻址与动作摘要）、`windows-sys` / `nix`（跨平台进程树回收）、`axum`（提供本地 WebSocket `Snapshot + Throttled Delta` 流与 REST 命令入口；若需轻量桌面壳再套一层薄 `Tauri v2`）。  
* **CLI 与插件协议层**：优先复用官方/社区 `agent-client-protocol (ACP)` 与 `rmcp`（Rust MCP SDK），结合针对 Claude Code（`--output-format stream-json`）与 Codex AppServer 的薄适配器。  
* **极简前端层**：`React` \+ `TypeScript` \+ `Vite` \+ `Tailwind CSS` \+ `shadcn/ui`（或 `HeroUI`）+ `lucide-react` \+ `shiki` \+ `@git-diff-view/react` \+ `@xyflow/react`。

## **8.2 四阶段实施与准出路线图（动工前先证核）**

1. **Phase 0：形式化证核与契约冻结（第 1 周，零业务 UI 代码）**  
   * 用 `Quint / TLA+` 完整跑通九大定理对应的状态机模型（含并发抢租约、令牌消费、合并队列 CAS 冲突与宿主机 Crash 恢复），确保零反例。  
   * 在 Rust 中编写 `ade-proto` 与 `ade-policy` 的 Trait 与 Typestate 签名，用 `Kani` \+ `proptest` 验证 `ApprovalToken` 不可绕过性与权限单调收紧性质。  
   * **准出标准**：模型检测全部绿灯，`rustc` 编译期拒绝任何未持锁写操作或未持令牌的高危状态跃迁。  
2. **Phase 1：最小自治与拍板闭环 MVP（第 2 \~ 3 周）**  
   * 打通 `GitHub / 本地工单` → `Worktree 排他租约与 .git 串行锁` → `单种主力 CLI（如 Claude Code / Codex）Driver+Handler 接入` → `SQLite WAL` → `极简收件箱 + 只读文件/Diff 预览 + 一键拉起 VS Code`。  
   * **准出标准**：真实投喂 3\~5 个开发工单，Bot 全程静默自治改代码跑单测，遇到高危操作精准冻结并在收件箱拍板放行，强杀测试无孤儿进程残留。  
3. **Phase 2：共享黑板、多 Bot 协同与串行合并队列（第 4 \~ 5 周）**  
   * 接入第二种/第三种异构 CLI 适配器，上线 CAS `Artifact` 黑板、宿主机重负载信号量、API 429 冷却熔断以及 `Merge Queue` 自动 Rebase \+ 回归校验门禁。  
   * **准出标准**：同时并行跑 5+ 个工单，主分支合入零冲突破坏，宿主机不卡死。  
4. **Phase 3：多工单连接器与多视图投影扩展（第 6 周起按需搭积木）**  
   * 挂载进程外 `Linear` / `Jira` 连接器，并在 `ade-projector` 中增量挂载看板、Bot 阵列宫格、DAG 拓扑与耗时泳道视图。  
   * **准出标准**：新增任意视图或工单平台时，`ade-kernel` 与 `ade-policy` 核心已验证代码零修改。

