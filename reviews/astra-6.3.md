# ADE v1.0 独立盲测评审报告 — 形式化验证、反例审计与 Rust 精化断层

| 项目 | 内容 |
|---|---|
| 评审角色 | GPT Astra 6.3，形式化方法与 Rust 系统架构审计 |
| 评审日期 | 2026-12-26 |
| 唯一评审基线 | `docs/ade-spec.md` v1.0 |
| 重点范围 | §3 九大原语域、§4.1 T1～T9、§4.2 Quint 蓝本、§5.2 Rust 契约 |
| 关联范围 | §1.2、§2.1～2.2、§6、§7.1、§8.2 |
| 评审结论 | **暂缓冻结 v2.0，当前规约未满足 Phase 0 准出条件** |
| 归档目标 | `reviews/astra-6.3.md` |

---

## 0. 审计结论与证据边界

### 0.1 核心裁决

当前最危险的缺陷是**模型允许未经验证的合并，同时现有全部显式不变量仍然成立**。

§4.2 存在以下五步可达轨迹。

```text
S0  HEAD=1, A.state=Queued, A.budget=3

 --[acquire_lease(A,1)]-->
S1  Executing, base=1, verified_base=1

 --[request_high_risk(A,7)]-->
S2  SuspendedHuman, budget=2, pending=7

 --[human_approve(A)]-->
S3  issued_tokens={(A,7)}

 --[consume_token_and_exec(A)]-->
S4  ReadyToMerge, verified_base=1

 --[merge_and_release(A)]-->
S5  Integrated, HEAD=2
```

全过程没有测试执行、测试通过、候选提交身份确认、验收证据生成或真实合并结果确认。

终态仍然满足：

```text
inv_worktree_mutual_exclusion = TRUE
inv_heavy_semaphore_bound     = TRUE
inv_budget_non_negative       = TRUE
```

**[P0-前置锁定]** §4.2 的三个现有不变量不能推出 §4.1 的九大定理。即使模型检测全部返回成功，也不能据此声明 T1～T9 已验证。

此外，当前模型把事务性内核状态、操作系统真实状态、Git 引用状态、外部服务状态压缩在极少数原子跃迁中，隐藏了最需要验证的中间失败窗口。

### 0.2 证据分类

为避免把缺失模型与真实可达反例混为一谈，以下统一使用四种证据标识。

| 标识 | 含义 |
|---|---|
| `[M]` | 按 §4.2 已给出的初态与动作语义直接构造的可达轨迹 |
| `[E]` | 按 §3、§6 声明的目标行为补入必要环境动作后得到的反例 |
| `[R]` | §5.2 Rust 类型或接口允许的精化断层 |
| `[G]` | 性质或状态缺失，当前规约无法表达或证明对应结论 |

`[E]` 轨迹用于证明当前契约不足以排除特定实现，不能冒充原 Quint 蓝本已经产生的模型检测反例。

### 0.3 本轮实际执行的有限枚举

本轮依据 §4.2 手工转写等价的有限状态转移关系，在内存中进行广度优先枚举。保留原始两个 Attempt、初始预算、HEAD 与六个动作的更新逻辑，仅收缩参数域。

```text
AttemptId    = {1,2}
WorktreeId   = {1,2}
ActionHash   = {7}
InitialHEAD  = 1
InitialBudget= 3
MAX_HEAVY_OPS= 2
```

| 枚举结果 | 数值 |
|---|---:|
| 可达状态 | 91 |
| 有向跃迁，含自环 | 168 |
| 自环跃迁 | 28 |
| 无后继状态 | 4 |
| 非终态无后继状态 | 0 |
| 存在 ReadyToMerge 的状态 | 30 |
| 存在基线落后候选的状态 | 4 |
| 合并跃迁 | 28 |
| 预算归零的状态 | 0 |
| 重负载计数非零的状态 | 0 |
| 现有三个不变量的违反次数 | 0 |
| 最短无测试证据合并轨迹 | 5 步 |

可达预算值仅为 `{3,2,1}`，`active_heavy_ops` 仅取 `0`。

另实施了两个独立的资源等待有限模型和一个四原子权限代数枚举，结果见 §2.6 与 §5。

**验证边界**：以上属于独立语义枚举。未实际运行 Quint 编译器、TLC、Apalache、Kani 或 Rust 测试程序，未执行真实 Git、SQLite、CLI 或 OS 故障注入。本文中的修订模型与证明代码均为待验证设计草案。

---

## 1. 九大定理覆盖矩阵

### 1.1 §4.1 与 §4.2 对照

| 定理 | 当前可检查内容 | 关键缺口 | 裁决 |
|---|---|---|---|
| T1 | `work_item_id` 字段 | 无 WorkItem 状态、依赖图、版本、回写动作及幂等历史 | [P0-前置锁定] |
| T2 | 非 `-1` 的 `worktree_id` 两两不同 | 定理正文截断，无物理写者、代际、GC、恢复及重用协议 | [P0-前置锁定] |
| T3 | 无 | 无 Artifact 映射、发布动作、委派树、深度与派生预算 | [P0-前置锁定] |
| T4 | 令牌集合与消费动作 | 无真正的 T4 不变量，无过期、请求身份、权限格及执行边界 | [P0-前置锁定] |
| T5 | 两个挂起相关动作 | 无收件箱、超时、依赖传播、冷却、拒绝、公平性与时序公式 | [P0-前置锁定] |
| T6 | 预算非负、重载计数上下界 | 无重载获取释放、槽位、父子等待、取消及崩溃回收 | [P0-前置锁定] |
| T7 | 合并时检查整数基线相等 | 无验证证据、候选身份、真实队列、冲突、CAS 历史 | [P0-前置锁定] |
| T8 | 无 | 无 WAL、崩溃、恢复、进程组、外部效果执行与对账 | [P0-前置锁定] |
| T9 | 无 | 无投影状态、事件序列、快照、增量及非干扰关系 | [P0-前置锁定] |

### 1.2 [P0-前置锁定] F00 — 蓝本缺少完整可检查的行为规约

**依据**：§4.2，L144～300。

现有模块给出 `init` 与六个参数化动作，未给出完整的 `step` / `Next`、动作参数选择域、时序规约、公平性约束或待检查性质集合。

以下两处尤其容易制造错误的验证结论。

- L176～179 的注释声明 T4，实际定义 `inv_heavy_semaphore_bound`。
- L181～183 的注释声明 T7，实际定义 `inv_budget_non_negative`。

`GateDecision` 从未参与动作守卫。`Blocked`、`Cooldown`、`Aborted` 不可达。`active_heavy_ops` 初始为零，所有动作都保持不变。

因此，重负载不变量在当前模型中成立的原因可以直接由归纳得到。

```text
Init ⇒ active_heavy_ops = 0

∀ action ∈ Actions:
    active_heavy_ops' = active_heavy_ops

故 □(active_heavy_ops = 0)
```

它没有覆盖实际重负载操作。

**最小修订**

1. 为每个子模型显式定义有限参数域、`Init`、`Next`、`TypeOK` 和待检查性质。
2. 单独维护可达性覆盖目标，要求至少存在获取重载许可、预算耗尽、撤销令牌、失败恢复等见证轨迹。
3. 在 CI 中加入故意删除守卫的变异模型，确认对应性质确实能够发现错误。
4. 区分正常终态静止、真实死锁和允许环境等待的状态。

---

## 2. T1～T9 逐条审计与反例

### 2.1 T1 — DAG 拓扑序与外部回写幂等

#### [P0-前置锁定] F01 — 工单与执行尝试未形成两层状态机

**依据**：§2.1 第 3 项、§2.2 拓扑 A/C、§3 域 1、§4.1 T1、§4.2 L145～163。

§4.2 仅有 `Attempt`，其中的 `work_item_id` 没有关联到任何工单状态。

**反例 T1-A `[E]`**

```text
S0  WorkItem A=Running
    WorkItem B=Blocked
    Deps(B)={A}
    Attempt b.work_item_id=B
    Attempt b.state=Queued
    Worktree 1 空闲

 --[acquire_lease(b,1)]-->
S1  b.state=Executing
    A.state=Running
```

`acquire_lease` 的守卫只检查 Attempt 状态、工作树编号与占用情况。

终态违反：

```text
Executing(b) ⇒ ∀d ∈ Deps(WorkOf(b)): Succeeded(d)
```

另外，现有定义中的“完成”没有区分成功、失败与取消。若 `Failed` 被实现为统一的 `Done`，依赖安全同样会失效。

**最小修订**

```text
DepsSatisfied(w) ≜
    ∀d ∈ Deps(w): Work[d].state = Succeeded

CanStart(a) ≜
    Work[owner(a)].state ∈ {Runnable, Running}
    ∧ DepsSatisfied(owner(a))
    ∧ a.spec_revision = Work[owner(a)].accepted_revision
```

DAG 新增边必须拒绝使目标节点可达自身的修改。运行中的规格漂移应创建明确的冻结、重新接受或失效决策，不能直接覆盖当前 Attempt 的输入。

#### [P0-前置锁定] F02 — Best-of-N 没有唯一赢家与失败候选隔离

**依据**：§2.2 拓扑 C、§3 域 7、T1/T7。

**反例 T1-B `[E]`**

```text
S0  WorkItem W
    Attempts(W)={A,B}
    A=ReadyToMerge
    B=ReadyToMerge
    HEAD=h0

 --[Merge(A)]-->
S1  HEAD=h1, A=Integrated

 --[Rebase(B,h1)]-->
S2  B=ReadyToMerge, verified_base=h1

 --[Merge(B)]-->
S3  HEAD=h2
    A=Integrated ∧ B=Integrated
```

即使两个 Attempt 的结果均经过真实验证，仍然违反拓扑 C 的择优采纳语义。

```text
Mode(w)=BestOfN ⇒
    Cardinality({a ∈ Attempts(w): Accepted(a)}) ≤ 1
```

**最小修订**

工单持有不可重复分配的 `winner_attempt_id`。赢家选择、撤销其他候选的合并资格及持久化选择结果构成一次条件更新。对已经启动的不可逆副作用，另行执行 T8 对账。

#### [P0-前置锁定] F03 — 幂等键无法独立保证并发版本一致性

**依据**：§3 域 1、§4.1 T1、§5.2 L455～462。

`idempotency_key = hash(work_item_id + target_state + revision)` 没有明确租户、提供方、外部对象、操作类别、输入版本与返回版本的关系。

**反例 T1-C `[E]`**

```text
S0  remote_revision=10
    local.accepted_revision=10

 --[PushStatus(k, expected_revision=10)]-->
S1  外部平台已执行，remote_revision=11
    响应丢失

 --[HumanEditRemoteTicket]-->
S2  remote_revision=12

 --[RetryPushStatus(k)]-->
S3  无条件覆盖 revision=12 的人工修改
```

如果远端没有持久幂等记录，或重试未附带版本前置条件，同一请求可能重复触发通知、评论或工作流。

**最小修订**

```text
LogicalOperation =
    (provider, account_scope, external_id,
     operation_id, operation_kind, payload_digest,
     expected_remote_revision)
```

- 同一逻辑操作的重试沿用原有 `operation_id`。
- 相同键携带不同参数时拒绝。
- 区分 `Applied(receipt)`、`AlreadyApplied(receipt)`、`Conflict`、`Unknown`。
- 发生版本漂移时，进入显式冲突流程。
- 不支持远端幂等或结果查询时，禁止对未知结果自动重发。

修订后的幂等性质应约束外部可观察效果及其历史，不能仅比较本地最终状态字符串。

---

### 2.2 T2 — 工作区排他写与安全 GC

#### [P0-前置锁定] F04 — 定理正文破损，逻辑编号唯一性没有覆盖实际写者

**依据**：§3 域 2、§4.1 L132、§4.2 L167～174、L197～215。

T2 的表格行在 `Writers(w,t)` 附近截断。形式化命题、GC 条件与验证方式均不完整。

现有 `acquire_lease` 确实检查 `wid > 0` 和编号空闲，不能据此构造两个正常 `acquire_lease` 同时成功占用同一正整数编号的原模型反例。

但其不变量实际只表达：

```text
∀i≠j:
    worktree_id(i) ≠ -1 ⇒
    worktree_id(i) ≠ worktree_id(j)
```

以下状态均没有被约束。

- 工作树是否已经创建并由指定仓库管理。
- 两个编号是否指向同一物理目录。
- 正整数编号是否仍属于当前租约代际。
- 租约释放后是否还有真实写进程。
- 目录是否正被 Bootstrap、GC 或恢复操作占用。
- 已终止 Attempt 是否遗留非空工作树引用。

#### 反例 T2-A `[E]` — 心跳丢失导致脑裂双写

```text
S0  Tree X.generation=5
    Lease(X)=(A,5)
    Process PA=Running
    PhysicalWriters(X)={PA}

 --[SuspendHostOrLoseHeartbeat(A)]-->
S1  PA 仍保留目录写权限
    heartbeat(A)=Expired

 --[RecoverAndClearLease(A)]-->
S2  Lease(X)=None

 --[Acquire(B,X)]-->
S3  Lease(X)=(B,6)
    PB=Running

 --[ResumeProcess(PA)]-->
S4  PhysicalWriters(X)={PA,PB}
```

`S4` 的逻辑租约计数仍为 1，实际写者计数为 2。

违反：

```text
□(∀x: Cardinality(PhysicalWriters(x)) ≤ 1)
```

单独递增 `generation` 只能拒绝经过内核校验的陈旧命令。能够直接写目录的遗留进程不会自动遵守该编号。

#### 反例 T2-B `[E]` — GC 检查与删除之间发生工作树重用

```text
S0  Tree X=Retained
    owner=A, A=Cancelled
    retention_expired=true
    active_lease_count=0

 --[GCCheckEligible(X)]-->
S1  GcPlan=(X,generation=5)

 --[ReuseTree(B,X)]-->
S2  Tree X.generation=6
    Lease(X)=(B,6)
    PB=Running

 --[GCDeleteByPath(X)]-->
S3  B 的活跃工作目录被删除
```

违反：

```text
Delete(x,g) ⇒
    CurrentGeneration(x)=g
    ∧ ActiveLeaseCount(x)=0
    ∧ PhysicalWriters(x)=∅
```

#### 反例 T2-C `[E]` — 租约释放与物理清理脱钩

```text
S0  A=Executing, lease=(X,5)
    build_process=Running

 --[CancelAttempt(A)]-->
S1  A=Aborted
    worktree_id=-1
    active_lease_count=0

 --[GC(X)]-->
S2  build_process 仍存活
    Tree X=Deleting
```

当前 §3 域 2 的终态与计数条件都可能成立，仍无法证明删除安全。

**最小修订**

```text
TreeState =
    Absent | Provisioning | Idle | Leased |
    Revoking | Retained | Deleting | Quarantined

Lease =
    (repo_id, tree_id, physical_identity,
     generation, holder_attempt_id, holder_epoch)
```

必须满足：

```text
T2.1  ∀x: Cardinality(LogicalOwners(x)) ≤ 1

T2.2  ∀p,x:
          CanWrite(p,x) ⇒
          CurrentLease(x)=BoundLease(p)

T2.3  ∀x:
          State(x)=Deleting ⇒
          NoLease(x) ∧ NoLiveWriter(x)
          ∧ NoPendingWriter(x)
          ∧ EligibleForGC(x)

T2.4  Grant(x,g_new) ⇒
          g_new > PreviousGeneration(x)

T2.5  State(x) ∈ {Revoking,Deleting,Quarantined}
          ⇒ ¬CanGrant(x)
```

GC 采用 `Retained → Deleting → Absent` 的条件跃迁。在进入 `Deleting` 时原子冻结代际与物理对象身份，禁止并发重用。

无法确定旧进程已停止写入时，必须隔离旧目录。可使用新的物理工作树继续其他安全任务。

---

### 2.3 T3 — 交付物不可变与派生有界终止

#### [P0-前置锁定] F05 — 内容寻址没有定义版本映射的不可变提交规则

**依据**：§2.1 第 1 项、§3 域 4、§4.1 T3。

采用内容寻址存储仍需确保 `ArtifactRef(id,v)` 到内容对象的映射只能创建一次。

**反例 T3-A `[E]`**

```text
S0  Ref[(R,1)]=None

 --[PublisherA.CheckAbsent(R,1)]-->
S1  A 准备发布内容 C1

 --[PublisherB.CheckAbsent(R,1)]-->
S2  B 准备发布内容 C2

 --[PublishA(R,1,C1)]-->
S3  Ref[(R,1)]=C1

 --[PublishB(R,1,C2)]-->
S4  Ref[(R,1)]=C2
```

两个内容对象可以各自保持不可变，引用映射仍然发生了变化。

违反：

```text
Published(r) ⇒ □(ContentOf(r)=PublishedContent(r))
```

**最小修订**

- 明确 `artifact_id` 是逻辑交付物身份，`content_id` 是具体内容身份。
- 发布采用不可覆盖的条件插入。
- 同一引用、相同内容允许幂等确认。
- 同一引用、不同内容必须冲突。
- 发布前确认内容对象已完整持久化。
- 版本分配使用上一版本条件检查，禁止并发覆盖。
- 验证报告绑定真实候选提交、测试策略版本和执行结果。

#### [P0-前置锁定] F06 — 委派深度有界不能推出派生总数有界

**依据**：§2.2 拓扑 B、§4.1 T3、§3 域 6。

**反例 T3-B `[E]`**

```text
S0  depth(P)=0, D_max=1

 --[Spawn(P,C1)]-->
S1  depth(C1)=1

 --[Complete(C1)]-->
S2  P 仍可派生

 --[Spawn(P,C2)]-->
S3  depth(C2)=1

 --[Complete(C2)]-->
...

 --[Spawn(P,Cn)]--> ...
```

任意时刻都没有违反深度限制，也没有形成循环，但整个派生过程可以无限执行。

**最小修订**

区分三个独立性质。

```text
DepthBound ≜
    ∀a: depth(a) ≤ D_max

AcyclicDelegation ≜
    ∀a: a ∉ Ancestors(a)

SpawnBound ≜
    ∀root: TotalSpawns(root) ≤ InitialSpawnBudget(root)
```

子任务必须使用新身份，父指针发布后不允许任意改写。派生和预算转移必须原子发生，不能通过反复新建 Attempt 重置根工单的资源上限。

---

### 2.4 T4 — 高危副作用不可绕过与权限单调收紧

#### [P0-前置锁定] F07 — “执行当且仅当消费令牌”混淆必要条件与执行成功

**依据**：§3 域 5、§4.1 T4、§4.2 L238～265。

原命题将令牌消费作为真实动作执行的充要条件。

**反例 T4-A `[E]`**

```text
S0  ValidToken(t,A,q)=true
    Effect(q)=NotStarted

 --[ConsumeToken(t)]-->
S1  Token(t)=Consumed

 --[HostCrash]-->
S2  Effect(q)=NotStarted
```

即使令牌完全合法，进程也可能启动失败、外部服务拒绝请求或宿主机掉电。

因此：

```text
ConsumeToken(t) ⇒ ExternalEffectSucceeded(q)
```

不能成立。

**修订建议**

将安全、授权提交与效果完成拆开。

```text
T4.AuthorizationSafety ≜
    □(DispatchHighRisk(e) ⇒
        ∃!t:
            AuthorizedFor(t,e)
            ∧ ConsumedFor(t)=e
            ∧ ValidAtAuthorization(t,e))

T4.SingleUse ≜
    ∀t: Cardinality(AuthorizedLogicalEffects(t)) ≤ 1

T4.AtomicAuthorization ≜
    AuthorizeAndRecordIntent(e)
        ⇔ ValidApproval(e)
           ∧ CurrentPolicyPermits(e)
           ∧ AllExecutionPreconditionsHold(e)
           ∧ AuthorizationTransactionCommits(e)
```

外部动作是否完成归入 T8。

#### [P0-前置锁定] F08 — `(attempt_id, action_hash)` 缺少请求身份与代际

**依据**：§4.2 L162～163、L219～265、§5.2 L334～369。

现有蓝本允许：

```text
S0  A=SuspendedHuman, pending=7

 --[human_approve(A)]-->
S1  issued_tokens={(A,7)}

 --[human_approve(A)]-->
S2  issued_tokens={(A,7)}

 --[human_approve(A)]-->
S3  issued_tokens={(A,7)}
```

这是 `[M]` 可达自环。

集合避免了同一元组的数量增长，但同时丢失了多次签发、撤销、请求来源和消费历史。

原蓝本中，消费后直接进入 `ReadyToMerge`，没有返回下一轮执行的动作。因此当前蓝本本身无法表达跨轮次重放。真实产品要求的恢复执行路径会引入该风险。

**反例 T4-B `[E]` — 同 Attempt 跨轮次重放**

```text
S0  A.epoch=3, turn=8
    request=q1, digest=d
    issued_tokens={(A,d)}

 --[CancelPendingRequest(q1)]-->
S1  q1=Cancelled
    issued_tokens 仍含 (A,d)

 --[StartNewTurn(A,9)]-->
S2  A.turn=9

 --[RequestHighRisk(q2,d)]-->
S3  q2 ≠ q1
    pending_digest=d

 --[Consume(A,d)]-->
S4  q2 在没有独立审批的情况下获得执行资格
```

**反例 T4-C `[E]` — 审批之后目标状态发生漂移**

```text
S0  A 操作 Tree X, generation=5
    candidate_oid=c1
    request_digest=d
    人类审阅证据对应 c1

 --[Approve(d)]-->
S1  token 已签发

 --[ModifyWorkspace]-->
S2  candidate_oid=c2
    工具名、参数和 worktree_id 均未变化

 --[ConsumeToken(d)]-->
S3  实际执行对象为 c2
```

§5.2 的摘要注释仅包含工具名、规范化参数和工作树编号，不能证明操作对象仍然等于审批时审阅的对象。

**反例 T4-D `[R]` — 过期校验由调用者控制**

```text
S0  token.expires_at_ms=1000
    actual_time=1200

 --[resume_with_approval(token, now_ms=900)]-->
S1  Token 校验成功
    A=Executing
```

调用者提供较小的时间值即可通过当前比较。`now_ms == expires_at_ms` 时是否有效也未明确定义。

**最小修订**

```text
ApprovalBinding = {
    token_id,
    request_id,
    attempt_id,
    attempt_epoch,
    turn_id,
    worktree_id,
    fencing_token,
    policy_revision,
    action_digest,
    resource_snapshot,
    expires_at,
    grant_scope
}
```

- 请求 ID 和令牌 ID 分离。
- 一次审批绑定一个明确请求与一项逻辑效果。
- 消费需要原子检查当前请求、当前权限、资源快照、代际和令牌状态。
- 令牌过期、撤销、拒绝、Abort、重新规划与权限变化均有显式失效语义。
- 对需要重新验证的操作，在实际分发前重新检查执行条件。
- 跨重启无法可靠恢复有效期时，使未消费授权失效并重新请求确认。
- 令牌消费与不可逆动作 `Intent` 同事务提交。

#### [P0-前置锁定] F09 — 权限子集与单调棘轮完全未建模

**依据**：§2.2 拓扑 B、§3 域 5 L105～110、§4.1 T4。

**反例 T4-E `[E]`**

```text
S0  Cap(P)={Read,Write,Network}
    Cap(C)={Read,Network}
    Cap(C) ⊆ Cap(P)

 --[Ratchet(P,{Read,Write})]-->
S1  Cap(P)={Read,Write}
    Cap(C)={Read,Network}
```

`S1` 出现：

```text
Network ∈ Cap(C)
Network ∉ Cap(P)
```

若子权限仅在派生时检查一次，父级后续收紧会使子集关系失效。

**最小修订**

有效权限按当前父级权限动态求交，或在同一授权事务内完成后代撤销与版本屏障。正在进行的受控操作必须定义撤销后的行为。

具体代数定义与 Kani 方案见 §5。

#### [P0-前置锁定] F10 — 门禁依赖 CLI 主动申报，无法建立完整执行边界

**依据**：§1.2、§2.1 第 4 项、§3 域 3/5、§6。

**反例 T4-F `[E]`**

```text
S0  Bot 进程具有某项高危操作的直接 OS 权限
    issued_tokens=∅

 --[CLI performs direct side effect]-->
S1  ExternalEffect=Applied
    CapabilityRequested 从未发生
    executed_high_risk=∅
```

内核事件历史看起来完全合规，真实环境已发生未授权操作。

**最小修订**

将风险动作分成三类。

| 类别 | 执行边界 |
|---|---|
| 沙箱内部的受限动作 | 由已验证的沙箱能力限制 |
| Git 引用推进、外部写入、凭证使用等 | 只能通过持有相应权能的受控执行器 |
| 在当前宿主环境无法可靠限制的动作 | 禁用该能力，或将执行环境标记为不满足对应安全保证 |

`ActorEvent::CapabilityRequested` 负责提交请求，其存在不能被当作所有实际副作用都经过审批的证明。

---

### 2.5 T5 — 无静默黑洞与冒泡可达性

#### [P0-前置锁定] F11 — 时序公式缺少工单身份、可见性与公平性作用域

**依据**：§4.1 T5、§4.2、§3 域 8/9。

`□◇` 只是一组时序算子，不能独立表达每个工单的响应义务。

例如：

```text
□◇(∃w: Terminal(w) ∨ VisibleSuspended(w))
```

允许某个工单持续取得进展，另一个工单永久饥饿。

推荐对每个提交周期定义：

```tla
Resolved(w,g) ==
    Terminal(w,g) \/ VisibleAtRootInbox(w,g)

T5Response ==
    \A w \in WorkItems:
      \A g \in Generations:
        Admitted(w,g) ~> Resolved(w,g)
```

其中 `VisibleAtRootInbox` 必须是持久化且能从权威状态查询的事实。仅设置 `Attempt.state=SuspendedHuman` 不足以满足该条件。

恢复、打回或重新排队应产生新的响应义务，防止沿用历史一次冒泡记录永久满足 T5。

#### [P0-前置锁定] F12 — DAG 前置失败导致下游永久 Blocked

**依据**：§3 域 1、§4.1 T1/T5。

**反例 T5-A `[E]`**

```text
S0  A=Running
    B=Blocked, Deps(B)={A}
    C=Blocked, Deps(C)={B}

 --[Fail(A)]-->
S1  A=Failed
    B=Blocked
    C=Blocked

 --[SchedulerTick]-->
S2  DepsSatisfied(B)=false
    DepsSatisfied(C)=false

 --[SchedulerTick]--> S2
 --[SchedulerTick]--> S2
 ...
```

取消前置任务时存在同类轨迹。

若 A 挂起并等待人类，B 和 C 也可能永久无法启动，且顶层收件箱没有记录其阻塞影响。

终态循环违反：

```text
Admitted(B) ~> Terminal(B) ∨ VisibleAtRootInbox(B)
```

弱公平性不能使一个守卫永远为假的动作执行。

**最小修订**

| 前置状态 | 下游最小处理 |
|---|---|
| `Succeeded` | 重新计算依赖，可满足时进入 Runnable |
| `Failed` | 进入 DependencyFailed，或提交明确的人工决策 |
| `Cancelled` | 传播取消，或提交依赖替换决策 |
| `WaitingHuman` | 建立可查询的阻塞链，超过期限后显式冒泡 |
| `SpecDrifted` | 冻结对旧规格的自动启动资格 |

失败传播使用持久化待处理集合。恢复时可以重新计算，避免依赖某一次易丢失的通知。

#### [P0-前置锁定] F13 — 429 冷却无限震荡

**依据**：§3 域 6 L74～76、§4.2 L145、§5.2 L451。

**反例 T5-B `[E]`**

```text
S0  A=Executing
    budget_left=3
    retry_count 未建模
    lease=X

 --[RateLimitedOrOffline]-->
S1  A=Cooldown
    budget_left=3

 --[CooldownElapsed]-->
S2  A=Executing
    budget_left=3

 --[RateLimitedOrOffline]-->
S3  A=Cooldown
    budget_left=3

 --[CooldownElapsed]-->
S4  A=Executing
    budget_left=3
 ...
```

模式可无限重复：

```text
(Executing → Cooldown → Executing)^ω
```

每个冷却动作都得到调度，每次冷却也都能结束，弱公平调度仍然成立。

违反：

```text
Admitted(A) ~> Terminal(A) ∨ VisibleAtRootInbox(A)
```

**最小修订**

```text
CooldownState = {
    retry_count,
    retry_limit,
    retry_not_before,
    absolute_deadline,
    cause,
    budget_reservation
}
```

```text
EnterCooldown(a):
    retry_count' = retry_count + 1
    release_execution_slot(a)
    release_heavy_after_process_stops(a)

ResumeCooldown(a):
    now ≥ retry_not_before
    ∧ retry_count < retry_limit
    ∧ now < absolute_deadline
    ∧ remaining_budget > 0

ExhaustCooldown(a):
    retry_count ≥ retry_limit
    ∨ now ≥ absolute_deadline
    ⇒ SuspendVisible(a, RateLimitExhausted)
```

允许保留隔离工作树现场。禁止在冷却期间继续占用无实际工作的执行槽位与可释放重载许可。

退避算法及不同提供方的限流分类属于后续适配器策略。重试上限与最终去向必须现在锁定。

#### [P0-前置锁定] F14 — 审批自环、拒绝路径与预算耗尽没有闭环

**依据**：§3 域 6/8、§4.2 L218～265。

**反例 T5-C `[M]` — 重复审批自环**

```text
S0 --[acquire_lease(A,1)]-->
S1 --[request_high_risk(A,7)]-->
S2 --[human_approve(A)]-->
S3  A=SuspendedHuman, issued={(A,7)}

 --[human_approve(A)]--> S3
 --[human_approve(A)]--> S3
 ...
```

若只对整个 `Next` 施加弱公平，无法排除此类自环。对每个已经持续可用的 `consume` 动作附加公平性可以排除该特定循环。

此外，`SuspendedHuman` 是否满足原 T5，仍取决于冒泡是否真正可见，当前模型无法判断。

**反例 T5-D `[E]` — 人类拒绝后无可执行路径**

```text
S0  A=SuspendedHuman
    pending=q
    budget_left=0

 --[CommentAndReject(q)]-->
S1  pending=None
    token 未签发
    budget_left=0
    人工请求已关闭

 --[TryResume]-->
S2  因预算不足无法回到 Executing

 --[TryConsume]-->
S3  因没有令牌无法消费
```

进入“审批已处理、任务未恢复、没有待决请求”的静默状态。

**反例 T5-E `[E]` — 无人响应**

```text
S0  A=SuspendedHuman
    RootInbox(A)=Visible

 --[NoHumanResponse]--> S0
 --[NoHumanResponse]--> S0
 ...
```

若只要求首次显式冒泡，该轨迹满足原 T5。它不满足自动终止，也可能长期占用工作树。

因此必须区分：

```text
T5a  入队最终到达终态或可见待决态
T5b  每个已接受的人工裁决最终产生确定性后继
T5c  挂起后执行资源在有界步骤内释放
```

不能在不假设人类最终响应的情况下证明所有任务最终终止。

**最小修订**

- `Approve` 创建限时授权，不直接宣告执行成功。
- `CommentAndReject` 在预算允许时创建新轮次，否则显式进入预算待决。
- `Steer` 使用当前轮次及因果序号，不重新初始化绝对期限。
- `Abort` 进入 `Cancelling`，完成回收或隔离后才能进入 `Cancelled`。
- 人工未响应期间保留可查询请求，并释放计算资源。
- 预算追加必须是显式、持久化、可审计的人工变更。

---

### 2.6 T6 — 预算有界收敛与重负载信号量无死锁

#### [P0-前置锁定] F15 — 预算非负无法证明有界收敛

**依据**：§3 域 6、§4.1 T6、§4.2 L182～183。

```text
□(budget_left ≥ 0)
```

不蕴含：

```text
Executing ~> Terminal ∨ SuspendedVisible
```

原模型只在请求高危动作及基线重验证时扣减预算。没有正常轮次、连续失败、重负载启动、API 消耗或时间推进动作。

**反例 T6-A `[E]`**

```text
S0  A=Executing, budget_left=3

 --[TurnCompletedSuccessfully]-->
S1  A=Executing, budget_left=3

 --[DispatchNextTurn]-->
S2  A=Executing, budget_left=3

 --[TurnCompletedSuccessfully]--> S1
 ...
```

**最小修订**

```text
Budget = {
    turns_remaining,
    consecutive_failures,
    max_consecutive_failures,
    retry_remaining,
    reverify_remaining,
    spawn_remaining,
    absolute_deadline,
    cost_remaining?
}
```

连续失败计数允许在满足规定的成功条件后重置。它应与只减不增的总轮次、总成本及绝对期限分离。

每个可能使系统再次执行相同工作周期的环路，都必须减少某个有限计数、触发不可逆进展，或受一个不会被该环路重置的期限约束。

成本上限若要求严格保证，需要在请求发出前预留可接受的最大成本。只有事后上报数据时，应降低保证等级。

#### [P0-前置锁定] F16 — 父子委派执行槽位循环等待

**依据**：§2.2 拓扑 B、§3 域 6、§4.1 T6。

**反例 T6-B `[E]`**

```text
S0  ExecutionSlots=1
    AvailableSlots=1
    P=Queued

 --[Dispatch(P)]-->
S1  P=Executing
    HeldSlots={P}
    AvailableSlots=0

 --[SpawnChild(P,C)]-->
S2  C=Queued
    P=WaitingChildren
    HeldSlots={P}

 --[TryDispatch(C)]-->
S3  AvailableSlots=0
    C 无法启动

 --[TryComplete(P)]-->
S4  C 未完成
    P 无法完成
```

等待图：

```text
P → ChildCompletion(C)
C → ExecutionSlot
ExecutionSlot → P
```

该死锁无需不公平调度即可出现。

独立有限枚举结果：

| 单槽、单父子模型 | 可达状态 | 非终态死锁 | 可达完成态 |
|---|---:|---:|---:|
| 父任务持槽等待 | 3 | 1 | 0 |
| 父任务挂起并归还槽位 | 6 | 0 | 1 |

**最小修订**

```text
WaitingChildren(p) ⇒ ¬HoldsExecutionSlot(p)
WaitingHuman(p)    ⇒ ¬HoldsExecutionSlot(p)
Cooldown(p)        ⇒ ¬HoldsExecutionSlot(p)
```

父任务等待子任务时，保存可恢复的协调状态。子任务结束后，父任务重新参与公平调度。

如父子必须共享工作树，应使用显式所有权转交或不可变 Artifact 交接，禁止子任务依赖父任务等待期间持有的独占写资源。

#### [P0-前置锁定] F17 — 工作树租约与重负载许可逆序获取

**依据**：§3 域 2/6、§4.1 T6。

当前文字允许非持有等待或全序获取，但没有给出统一顺序、持有区间与异常处理规则。

**反例 T6-C `[E]`**

设 `K=2`，工作树为 X、Y。

```text
S0  X=Free, Y=Free, HeavyFree=2

 --[A.Acquire(X)]-->
S1  X=A

 --[B.Acquire(Y)]-->
S2  Y=B

 --[C.AcquireHeavy]-->
S3  HeavyFree=1

 --[D.AcquireHeavy]-->
S4  HeavyFree=0

 --[A.WaitHeavy]-->
S5  A 等待 Heavy

 --[B.WaitHeavy]-->
S6  B 等待 Heavy

 --[C.WaitX]-->
S7  C 等待 A

 --[D.WaitY]-->
S8  D 等待 B
```

等待关系：

```text
A → Heavy → C → X → A
B → Heavy → D → Y → B
```

独立有限枚举采用四个任务，每个任务依次获取两项资源，完成后同时释放。未引入取消与崩溃动作。

| 获取顺序 | 可达状态 | 非终态死锁 |
|---|---:|---:|
| `XH, YH, HX, HY` | 181 | 1 |
| `XH, YH, XH, YH` | 144 | 0 |

**最小修订**

规定全局资源顺序，至少满足：

```text
WorkspaceLease < HeavyPermit
```

禁止持有重载许可等待工作树。仓库级 Git Actor、合并分支队列及其他独占资源也必须纳入等待关系分析。

对可能持续较久的 Git 锁，应采用短事务。持锁区间禁止等待外部 CLI、人工审批、重载许可或远程网络响应。

#### [P0-前置锁定] F18 — Cancel、Drop 与崩溃导致真实进程和计数分离

**依据**：§3 域 3/6、§5.2 L425～442、§6。

**反例 T6-D `[E/R]` — 许可提前释放**

```text
S0  K=1
    PermitOwner=A
    build_process_A=Running

 --[TimeoutDropsFuture(A)]-->
S1  RAII permit 已归还
    build_process_A 仍运行

 --[StartBuild(B)]-->
S2  PermitOwner=B
    build_process_A=Running
    build_process_B=Running
```

违反：

```text
Cardinality(PhysicalHeavyOperations) ≤ K
```

即使 `Semaphore.available_permits()` 完全正确，仍可能超限。

**反例 T6-E `[E]` — 许可泄漏**

```text
S0  K=2
    ActiveHeavy={A,B}

 --[A panics before unregister]-->
S1  A 进程已结束
    ActiveHeavy={A,B}

 --[HostCrashDuringCleanup(B)]-->
S2  B 进程已结束
    持久计数仍为 2

 --[Recover]-->
S3  HeavyFree=0
    新任务永久排队
```

**最小修订**

```text
HeavyReservation =
    (permit_id, attempt_id, epoch, process_identity, phase)

HeavyPhase =
    Reserved | Starting | Running |
    Stopping | ConfirmedStopped | Unknown
```

```text
ActiveHeavyCount =
    Cardinality({r: r.phase ∈
        {Reserved,Starting,Running,Stopping,Unknown}})
```

许可由独立监督者持有。调用 Future 被丢弃只发出取消意图。确认真实操作停止后才归还许可。

崩溃恢复时先对账真实进程，再重建可用容量。无法确认已停止的操作继续占用保守容量，并触发人工处理。

---

### 2.7 T7 — 分支集成线性化与基线一致性

#### [P0-前置锁定] F19 — 零验证合入为原模型直接可达反例

**依据**：§3 域 7、§4.1 T7、§4.2 L196～215、L252～298。

见 §0.1 的五步 `[M]` 轨迹。

根因有三处：

1. `acquire_lease` 将 `verified_base` 初始化为当前 HEAD。
2. `consume_token_and_exec` 直接进入 `ReadyToMerge`。
3. `merge_and_release` 只检查 `verified_base == target_branch_head`。

因此，当前模型可以在没有任何测试动作的情况下合并。

**反例 T7-A `[M]` — 无真实重验证合入**

以下使用缩写：

```text
L = acquire_lease
Q = request_high_risk
P = human_approve
C = consume_token_and_exec
M = merge_and_release
R = rebase_and_reverify
```

```text
S0  HEAD=1

 --[L(A,1),Q(A,7),P(A),C(A)]-->
S1  A=ReadyToMerge, verified_A=1

 --[L(B,2)]-->
S2  B=Executing, verified_B=1

 --[M(A)]-->
S3  HEAD=2

 --[Q(B,7),P(B),C(B)]-->
S4  B=ReadyToMerge, verified_B=1

 --[R(B)]-->
S5  B=ReadyToMerge, verified_B=2

 --[M(B)]-->
S6  B=Integrated, HEAD=3
```

`R(B)` 不包含 Rebase 成功、冲突、测试失败或产物身份检查。它直接把字段改成最新 HEAD。

终态违反真实验证要求。

**最小修订**

```text
AcquireLease:
    base_oid := CurrentHEAD
    verification := None

ConsumeApproval:
    state := Executing
    创建受控动作 Intent
    不创建验证证据

VerifyPassed:
    verification := Some(VerificationProof)

ReadyToMerge:
    仅由满足门禁条件的验证成功事件构造
```

#### [P0-前置锁定] F20 — 验证基线相等仍允许候选提交被替换

**依据**：§3 域 4/7、§4.1 T7、§5.2 L380。

**反例 T7-B `[E]`**

```text
S0  HEAD=h0
    candidate=c1
    verified_base=h0
    TestsPassed(c1)=true

 --[ModifyCandidate]-->
S1  candidate=c2
    verified_base=h0

 --[MergeCAS(expected=h0,new=c2)]-->
S2  HEAD=c2
```

`verified_base == HEAD_pre` 成立，但真正合入的候选没有通过验证。

**最小修订**

```text
VerificationProof = {
    target_ref,
    base_oid,
    candidate_oid,
    candidate_tree_oid,
    test_policy_revision,
    verification_environment_id,
    result,
    evidence_ref
}
```

候选、基线、验收策略或关键环境变化后，原证明不再赋予合并资格。

若合并算法会生成新的最终提交，应验证实际准备写入目标引用的提交或等价结果树，并显式定义允许的等价关系。

#### [P0-前置锁定] F21 — 合并线性化点未连接真实 Git 引用更新

**依据**：§3 域 7、§4.1 T7、§4.2 L267～279。

原定理中的“合入瞬间 HEAD”需要明确为成功条件更新之前的 `HEAD_pre`。合并完成后的 `HEAD_post` 通常已经改变。

**反例 T7-C `[E]`**

```text
S0  HEAD=h0
    A.proof.base=h0
    B.proof.base=h0

 --[A.CheckHead(h0)]-->
S1  A 的检查成功

 --[B.CheckHead(h0)]-->
S2  B 的检查成功

 --[A.UpdateRef(hA)]-->
S3  HEAD=hA

 --[B.UpdateRef(hB)]-->
S4  HEAD=hB
```

若检查与写入分离，B 可能覆盖 A 的最新更新。

**修订不变量**

```text
MergeCommit(e) ⇒
    e.old_oid = HEAD_pre(e.target_ref)
    ∧ e.new_oid = e.proof.candidate_oid
    ∧ e.proof.base_oid = e.old_oid
    ∧ e.proof.result = Passed
    ∧ e.proof.policy_revision = RequiredPolicy(e)
    ∧ HEAD_post(e.target_ref) = e.new_oid
```

每个目标引用上的成功条件更新构成线性化历史。对于必须区分引用回退和重新指向相同 OID 的需求，增加受控引用代际，或明确规定哪些外部写者被排除。

真实 OID 使用相等性和明确的版本关系，不能沿用整数 `<` 来推断 Git 历史拓扑。

#### [P0-前置锁定] F22 — 合并队列饥饿与预算耗尽

**依据**：§3 域 7、§4.1 T5/T6/T7、§4.2 L281～298。

当前有限蓝本只有两个 Attempt，且每个最多合入一次。在该配置中，不能构造目标分支持续无限推进的轨迹。

真实队列允许增加任务或外部更新后，以下反例成立。

**反例 T7-D `[E]`**

```text
S0  HEAD=h0
    A=ReadyToMerge
    A.verified=h0
    A.reverify_remaining=2

 --[ShortTask B merges]-->
S1  HEAD=h1
    A 基线落后

 --[A rebase + verify on h1]-->
S2  A.verified=h1
    remaining=1

 --[ShortTask C merges]-->
S3  HEAD=h2

 --[A rebase + verify on h2]-->
S4  A.verified=h2
    remaining=0

 --[ShortTask D merges]-->
S5  HEAD=h3
    A.verified=h2
    remaining=0
```

此时：

```text
CanMerge(A)=false
CanReverify(A)=false
```

若没有预算耗尽处理，A 永久停留在 `ReadyToMerge`。

若允许无界重验证，则可能出现无限超车活锁。单纯对 `Merge(A)` 施加弱公平也不足以解决，因为该动作未持续保持可用。

**最小修订**

- 按 `target_ref` 建立有明确队列顺序的合并仲裁器。
- 队首正在重验证时，不允许无限次被后到的内部候选超越。
- 外部分支变化仍使用真实 CAS 处理。
- 合并排队、验证、冲突修复分别受有界预算或绝对期限约束。
- 预算耗尽进入持久化可见的 `MergeConflict` 或 `ReverifyExhausted`。
- 允许人工取消或重新排序，但重排事件不能无限重置候选等待期限。

修订活性：

```text
MergeEnqueued(a) ~>
    Integrated(a)
    ∨ Failed(a)
    ∨ Cancelled(a)
    ∨ MergeDecisionVisible(a)
```

在目标引用持续受到外部更新的环境下，无法无条件保证某个候选最终成功合入。

---

### 2.8 T8 — 崩溃恢复、WAL 与外部副作用

#### [P0-前置锁定] F23 — 本地 WAL 无法单独提供跨系统恰好一次执行

**依据**：§3 域 8、§4.1 T8、§5.2 L465～474、§6。

当前蓝本没有 WAL、外部世界、进程、`HostCrash` 或 `Recover` 动作。T8 目前无法检查。

##### 反例 T8-A `[E]` — 外部执行成功，本地完成记录缺失

```text
S0  WAL=[]
    ExternalCount(k)=0

 --[WAL.Append(Intent(k))]-->
S1  WAL=[Intent(k)]

 --[ExternalWrite(k)]-->
S2  ExternalCount(k)=1

 --[HostCrash]-->
S3  WAL=[Intent(k)]
    ExternalCount(k)=1

 --[ReplayAndRetry(k)]-->
S4  ExternalCount(k)=2
```

当外部操作没有持久幂等支持时，产生重复执行。

##### 反例 T8-B `[E]` — 本地先记完成，外部动作丢失

```text
S0  WAL=[]
    ExternalCount(k)=0

 --[WAL.Append(Committed(k))]-->
S1  WAL=[Committed(k)]

 --[HostCrashBeforeExternalWrite]-->
S2  ExternalCount(k)=0

 --[ReplaySkipCommitted(k)]-->
S3  ExternalCount(k)=0
```

本地历史与外部真实状态永久不一致。

##### 不可区分性论证

考虑以下两段历史。

```text
H0 = Append(Intent(k)) → Crash

H1 = Append(Intent(k)) → ExternalSucceeded(k) → Crash
```

若无法查询外部结果，恢复程序看到的两份本地 WAL 相同。

```text
ObserveLocal(H0)=ObserveLocal(H1)
```

恢复程序选择重试，会在 H1 上产生重复风险。选择跳过，会在 H0 上产生丢失风险。

**结论**：仅依靠本地 WAL，不存在对所有不可查询、非幂等外部动作同时保证不重复与不丢失的恢复算法。

#### [P0-前置锁定] F24 — 不同副作用缺少独立的崩溃切点与对账协议

**依据**：§3 域 2/3/7/8、§4.1 T7/T8。

| 崩溃切点 | 可达外部状态 | 错误恢复行为 | 必须采取的处理 |
|---|---|---|---|
| Intent 持久化前 | 未执行 | 假定已执行 | 禁止无 Intent 分发 |
| Intent 后、OS exec 前 | 未启动 | 永久跳过 | 确认未分发后重新调度 |
| OS exec 后、记录进程身份前 | 进程可能存活 | 重启相同任务 | 通过受监督的启动协议查找或隔离 |
| 外部工单已写入、响应丢失 | 已产生效果 | 无条件重复回写 | 同键查询或幂等重送 |
| `git push` 远端接受后 | 远端引用已改变 | 盲目重推 | 查询目标引用及远端操作回执 |
| 本地引用 CAS 后、WAL 提交前 | 分支已推进 | 再次合并或再次 Rebase | 根据预期旧值、目标值及操作证据对账 |
| 本地 `Integrated` 后、远端回写前 | 本地已集成，外部未同步 | 误报全链路成功 | 独立持久化回写状态 |
| 清理旧工作树后、GC 回执前 | 目录已不存在 | 按旧路径删除新目录 | 校验对象身份和代际 |

**反例 T8-C `[E]` — 本地 Git 已成功推进**

```text
S0  HEAD=h0
    WAL=[MergeIntent(k,h0,h1)]

 --[GitCAS(h0,h1)]-->
S1  HEAD=h1

 --[HostCrash]-->
S2  WAL=[MergeIntent(k,h0,h1)]

 --[RecoverAndRebaseAgain]-->
S3  旧候选被错误地作为未合并请求再次处理
```

如果恢复时发现 `HEAD` 已进一步推进到 `h2`，仅检查当前 HEAD 是否等于 `h1` 也无法判断原操作是否曾经成功。

**最小修订**

引入统一效果账本。

```text
EffectPhase =
    Intent
    | Dispatching
    | Committed
    | FailedProven
    | Unknown
    | CancelledBeforeDispatch
```

```text
EffectRecord = {
    effect_id,
    operation_kind,
    attempt_id,
    attempt_epoch,
    request_id?,
    token_id?,
    idempotency_key,
    expected_resource_version,
    payload_reference,
    phase,
    receipt?,
    reconciliation_evidence?
}
```

执行协议：

```text
Tx1  校验权限、资源代际与审批
     消费令牌
     写入不可变 Intent
     提交

Tx2  将 Intent 转为 Dispatching
     提交

IO   执行外部动作

Tx3  根据可靠回执写入 Committed / FailedProven
     提交
```

恢复协议：

```text
Intent        → 未分发时重新检查后调度
Dispatching   → Reconcile
Committed     → 幂等确认，不重复执行
FailedProven  → 按明确策略重新申请或重试
Unknown       → 查询、对账或人工仲裁
```

`Unknown` 是必要的安全状态。禁止将其自动转换为 `FailedProven`。

本协议属于持久化意图与结果对账。它不假设 SQLite、Git 与外部 SaaS 之间存在统一原子事务。

#### [P0-前置锁定] F25 — 心跳失联不能作为确定性回收证明

**依据**：§3 域 3、§4.1 T8、§6 L492～495。

**反例 T8-D `[E]`**

```text
S0  Process A=Running
    Lease=(X,5)

 --[HeartbeatChannelFailure]-->
S1  Heartbeat(A)=Missing
    Process A=Running

 --[RecoverByTimeout]-->
S2  Lease(X)=Free

 --[Reassign(X,B)]-->
S3  A 与 B 均可写入 X
```

该轨迹同时击穿 T2 与 T8。

**修订性质**

```text
RecoverySafe ≜
    □(Reassign(x,g_new) ⇒
        OldWriterStoppedOrPhysicallyIsolated(x,g_old))
```

```text
RecoveryProgress ≜
    StableRecoveryWindow
    ∧ BoundedInventory
    ∧ ResponsiveSupervisor
    ⇒ PendingRecovery ~>
        Recovered ∨ Quarantined ∨ VisibleManualDecision
```

有界恢复必须明确上界随待恢复对象数量的变化，以及哪些环境动作需要在限定时间内返回。

无限次宿主崩溃、无法停止的进程和永久不可访问的磁盘环境下，不能承诺所有资源都在固定步数内成功物理回收。

---

### 2.9 T9 — CQRS 非干扰与事件折叠确定性

#### [P0-前置锁定] F26 — `ViewProjector` 的 Trait 不保证纯函数或非干扰

**依据**：§3 域 9、§4.1 T9、§5.2 L476～482。

```rust
fn apply(&mut self, event: &EventEnvelope) -> Option<Self::Delta>;
```

该签名允许实现依赖可变全局状态、时间、随机数、外部 I/O 或可写内核句柄。

**反例 T9-A `[R]`**

```text
S0  EventLog=[e1,e2]

 --[ReplayAtTime(t1)]-->
S1  Snapshot.last_seen=t1

 --[ReplayAtTime(t2)]-->
S2  Snapshot.last_seen=t2

t1 ≠ t2 ⇒ S1 ≠ S2
```

**反例 T9-B `[E/R]`**

```text
S0  Writer 完成状态提交
    projector_channel 已满

 --[Writer awaits projector send]-->
S1  内核停止处理预算 Tick 和审批命令

 --[SlowConsumerNeverDrains]-->
S2  任务超时与回收动作无法推进
```

即使投影没有直接修改内核变量，也可能通过同步背压破坏 T5/T8。

**最小修订**

- 投影只能获得不可变事件及只读 Artifact 访问能力。
- 写平面提交不等待慢消费者。
- 事件折叠使用明确的初始状态及版本化确定性归约器。
- 丢失增量后通过快照加尾部事件恢复。
- 非确定性展示信息在投影外层计算。
- 对第三方投影使用受限执行边界，不能仅凭 Rust Trait 推导无副作用。

#### [P0-前置锁定] F27 — Snapshot 与 Delta 缺少统一前缀语义

**依据**：§3 域 9、§5.2 L465～482、§7.1。

**反例 T9-C `[E]`**

```text
S0  Projector.cursor=10
    Snapshot=Fold(events[1..10])

 --[PublishSnapshot]-->
S1  UI 收到包含第 10 个事件的状态

 --[RedeliverDelta(10)]-->
S2  UI 再次应用第 10 个累加型更新
```

导致：

```text
UIState ≠ Fold(events[1..10])
```

**修订公式**

令 `F` 为确定性折叠，`L` 为权威事件序列。

```text
Snapshot(k) = F(Init,L[1..k])

∀0≤k≤n:
    F(Snapshot(k),L[k+1..n]) = F(Init,L[1..n])
```

增量批次必须包含：

```text
projector_version
from_cursor_exclusive
to_cursor_inclusive
delta
```

重复区间不得二次应用。出现缺口时执行补偿读取或重新加载快照。

过滤后的投影也必须推进输入水位，不能把未产生显示变化的事件误判为事件丢失。

---

## 3. Quint 与 Rust 精化断层

### 3.1 [P0-前置锁定] F28 — 状态集合不一致

**依据**：§4.2 L145、§5.2 L371～423。

| Quint `WorkState` | Rust Typestate | 精化问题 |
|---|---|---|
| `Blocked` | 缺失 | 依赖阻塞没有类型承载者 |
| `Queued` | `Queued` | 未绑定已满足的工单前置条件 |
| `Executing` | `Executing` | 无轮次、代际、作用域与执行槽位身份 |
| `SuspendedHuman` | `SuspendedForHuman` | 无明确请求 ID 与审批生命周期 |
| `Cooldown` | 缺失 | Rust 事件存在，目标状态缺失 |
| `ReadyToMerge` | `ReadyToMerge` | 缺候选证明、预算及冲突恢复信息 |
| `Integrated` | `Integrated` | 缺真实提交回执与效果账本关联 |
| `Aborted` | 缺失 | 无法表达取消与资源回收完成 |

§4.1 T5 又使用 `Failed`、`Cancelled`，这两个终态没有出现在上述任一集合中。

**核心矛盾**

```text
Quint:
    SuspendedHuman
      --consume_token_and_exec-->
    ReadyToMerge

Rust:
    SuspendedForHuman
      --resume_with_approval-->
    Executing
```

令 `α` 为 Rust 到模型状态的抽象函数，当前不存在保持这些状态名称和门禁含义的直接单步精化映射。

修订后应满足：

```text
∀r,r':
    RustStep(r,r') ⇒
        ModelNext(α(r),α(r'))
        ∨ AllowedInternalStutter(r,r')
```

若一次 Rust 操作对应多个形式化步骤，应提供明确的中间事件与允许的有限步骤序列。

### 3.2 [P0-前置锁定] F29 — `pub` 字段允许跳过 Typestate 构造路径

**依据**：§5.2 L372～387。

当前接口允许持有一个工作树租约的调用代码直接构造：

```rust
let forged = AttemptMachine {
    id: AttemptId(42),
    work_item_id: WorkItemId(100),
    state: ReadyToMerge {
        lease,
        verified_base_oid: arbitrary_oid.to_owned(),
    },
};
```

不需要任何 `VerifyPassed` 证据。

构造 `Integrated` 更不需要租约或真实 Git 回执。

```rust
let forged = AttemptMachine {
    id: AttemptId(42),
    work_item_id: WorkItemId(100),
    state: Integrated {
        merged_commit_oid: arbitrary_oid.to_owned(),
    },
};
```

这不需要 `unsafe`。

类似地，调用者可以修改 `AttemptMachine.id`、`work_item_id` 或 `pending_digest`，破坏令牌与实际资源的关联。

**最小修订**

```rust
pub struct AttemptMachine<S> {
    identity: AttemptIdentity,
    revision: StateRevision,
    state: S,
}

pub struct ReadyToMerge {
    lease: ExclusiveWorktreeLease,
    proof: VerifiedCandidate,
    budget: RemainingBudget,
}

pub struct VerifiedCandidate {
    binding: VerificationBinding,
    evidence: EvidenceRef,
    // 私有字段，仅验证成功路径能够构造
}
```

外部模块仅获得只读访问器与受限跃迁接口。

`ExclusiveWorktreeLease`、`VerifiedCandidate`、`ApprovalToken` 和 `MergeReceipt` 均需明确可信构造边界。

`start` 应验证租约绑定的 Attempt、工作树代际与当前工单版本。单纯传入两个正确类型的值无法证明它们彼此匹配。

### 3.3 [P0-前置锁定] F30 — `ApprovalToken` 的 Move 语义仅提供局部按值消费

**依据**：§5.1、§5.2 L334～369。

当前声明不派生 `Clone`、`Copy`、`Deserialize`，可以限制通过普通 Rust 所有权复制同一令牌值。

以下性质仍然没有被覆盖。

| 目标 | 当前能否证明 |
|---|---|
| 同一 Rust 值在按值消费后再次使用 | 可通过编译期限制 |
| 同一审批请求只能签发一次 | 否 |
| 同一逻辑令牌跨重启只能消费一次 | 否 |
| 令牌只由人类仲裁入口签发 | 否 |
| 令牌对应真实执行对象 | 否 |
| 令牌必须被使用 | 否 |
| 消费成功后一定执行对应副作用 | 否 |

`#[must_use]` 主要产生诊断，Rust 所有权允许合法丢弃值，因此这里是 affine 使用约束。

另外，`pub(crate) fn mint_by_human_arbiter` 允许所属 crate 内其他模块调用。§5.1 将签发功能分配到 `ade-policy`，若仲裁器位于 `ade-kernel`，原有可见性还会导致跨 crate 调用与注释意图不一致。

**最小修订**

- 将签发函数收缩到真正的仲裁模块边界。
- 仲裁模块仅接收已经通过身份、请求状态与证据检查的决策。
- 不对外暴露可独立调用并仅返回 `()` 的授权消费路径。
- 通过一次事务将令牌状态推进与效果意图创建绑定。
- 对 `token_id` 和 `effect_id` 设置持久化唯一性约束。
- 将未经验证的日志 DTO 与具有权限的运行时对象严格分离。

### 3.4 [P0-前置锁定] F31 — `ActionDigest` 缺少规范化契约与可信输入来源

**依据**：§5.2 L331～332、L449。

当前注释未定义：

- 参数的类型、字段顺序、编码及缺省值规则。
- 不同路径表示、相对路径与实际目标对象的关系。
- 工具身份、命令执行环境以及实际生效配置。
- 输入工件和候选提交版本。
- 当前工作树代际及策略版本。
- 由谁从真实执行请求生成并重新验证摘要。

当前 `ActionDigest(pub [u8; 32])` 允许任意调用者提供一个摘要值，不能独立作为请求真实性证明。

**最小修订**

使用版本化、带类型且字段边界清晰的动作描述。

```text
CanonicalActionV1 = {
    schema_version,
    operation_kind,
    tool_identity,
    typed_arguments,
    resolved_resource_identity,
    relevant_input_versions,
    execution_context,
    target_scope
}
```

由受控执行器从实际动作计算摘要。审批证据、令牌绑定和最终分发必须使用同一规范化规则。

遇到无法稳定解析的参数、未知规范化版本、资源身份变化或无法确认的目标路径时拒绝执行。

该项要求针对请求编码的语义一致性。无需对底层标准摘要算法建立新的数学假设或分析。

### 3.5 [P0-前置锁定] F32 — WAL 重建可以绕过所有正常 Typestate 跃迁

**依据**：§3 域 8、§5.2 L371～423、L465～474。

当前 `AttemptMachine` 本身没有派生 `Deserialize`，该点不能被描述成已经存在的直接反序列化漏洞。

真正的缺口是没有定义恢复过程中如何从日志 DTO 重建具有权限的运行时类型。

**反例 `[E/R]`**

```text
S0  WAL 中存在旧格式 ReadyToMerge 事件
    仅带 verified_base_oid
    没有候选提交与测试证据

 --[UpcastOldEvent]-->
S1  新字段使用默认值补齐

 --[RestoreTypestate]-->
S2  得到具有合并资格的 ReadyToMerge

 --[Merge]-->
S3  缺失真实验证证据的候选被合入
```

**最小修订**

```text
SerializedEvent
    → ValidatedHistoricalEvent
    → ReplayedLogicalState
    → ReconcileExternalResources
    → RevalidatedRuntimeState
```

历史事件不能直接构造活跃写租约、未消费审批令牌、有效验证证明或运行中进程句柄。

证据不足时转入 `Recovering`、`NeedsRevalidation` 或 `Unknown`。

### 3.6 [P0-前置锁定] F33 — 异步事件缺少身份、代际与因果序

**依据**：§3 域 3、§5.2 L435～453。

`ActorHandler::poll_domain_event()` 返回裸 `ActorEvent`，没有携带轮次、进程代际、来源序号与命令因果关系。

**反例 R-A — 跨轮次迟到结束帧**

```text
S0  A.epoch=1, turn=7, process=P7

 --[CancelTurn(7)]-->
S1  turn=7 已取消

 --[DispatchTurn(8)]-->
S2  A.epoch=1, turn=8, process=P8

 --[LateFrame(P7,TurnTerminated(Success))]-->
S3  当前 turn=8 被错误标记成功
```

**反例 R-B — Steer 与旧输出乱序**

```text
S0  turn=8, applied_command_seq=10

 --[Steer(seq=11)]-->
S1  指令已发出

 --[ReceiveArtifactProducedBeforeSteer]-->
S2  旧交付物被错误解释为已响应 seq=11
```

**反例 R-C — 崩溃重启后的旧子进程回包**

```text
S0  epoch=3, process=P3

 --[HostCrash,Recover]-->
S1  epoch=4, process=P4

 --[LateCapabilityRequested(P3)]-->
S2  旧进程的能力请求进入新执行周期
```

**最小修订**

```rust
pub struct ActorEventEnvelope {
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub driver_instance_id: DriverInstanceId,
    pub source_seq: u64,
    pub caused_by_command: Option<CommandId>,
    pub applied_command_seq: Option<u64>,
    pub payload: ActorEvent,
}
```

接收规则：

```text
AcceptFrame(f) ⇒
    f.attempt_epoch = CurrentEpoch(f.attempt_id)
    ∧ f.turn_id = CurrentTurn(f.attempt_id)
    ∧ f.driver_instance_id = CurrentDriver(f.attempt_id)
    ∧ f.source_seq 满足去重与顺序要求
```

涉及写资源的请求继续校验 `fencing_token`。

重复事件幂等处理。序号缺口必须触发重同步、有限缓冲或明确的协议失败。

无法提供可靠轮次关联的黑盒 CLI，需要通过独立进程实例及不可复用的数据通道绑定轮次。

### 3.7 [P0-前置锁定] F34 — Future 析构不是异步资源回收协议

**依据**：§5.2 L371～442、§6、§8.1。

以下情况都可能在正常返回之前结束 Future 生命周期。

- `select!` 中其他分支先完成。
- 超时取消。
- 调度任务被终止。
- Panic。
- 宿主进程直接崩溃。

不能依赖 `Drop` 完成需要 `.await` 的进程终止、文件系统清理或持久化提交。

**最小修订**

```text
运行任务拥有 CancelHandle
监督者拥有 ProcessHandle、Lease、HeavyReservation
持久账本记录资源生命周期
```

```text
CancelRequested
    → StopRequested
    → ProcessStoppedConfirmed
    → PermitReleased
    → LeaseRevoked
    → Retained / Deleted
```

未确认停止时进入 `Quarantined` 或 `Unknown`。

`Drop` 可以发送尽力而为的取消通知。安全性必须在该通知未成功发送的情况下仍然成立。

### 3.8 [P0-前置锁定] F35 — EventEnvelope 缺少状态版本、去重与因果契约

**依据**：§3 域 8、§5.2 L465～474。

现有 `seq_id`、`timestamp_ms` 与 `parent_span_id` 无法完整表达：

- 同一命令的重复提交。
- 同一状态版本上的并发竞争。
- 同一逻辑副作用的不同分发尝试。
- 状态转换前后条件。
- 崩溃后旧代际事件的拒绝。
- 令牌消费与授权事务的原子关联。
- 外部动作提交结果不确定的状态。

最小字段与 Trace Validation 方案见 §6。

---

## 4. Assume–Guarantee 环境假设审计

### 4.1 风险分级方法

以下失效可能性为架构层面的定性判断，未使用生产事故统计数据。

- **高**：常规运行、并发、升级或恢复过程中即可遇到。
- **中**：需要特定环境组合，正常工程实践中仍应覆盖。
- **条件性**：取决于插件可信性、平台能力或部署约束。

### 4.2 环境假设矩阵

| 编号 | 分级 | 隐含或明示假设 | 失效可能性 | 击穿后果 | 最小容错设计 |
|---|---|---|---|---|---|
| A01 | [P0-前置锁定] | CLI 完整报告所有工具与副作用 | 条件性，高影响 | T4 完整性失效 | 从执行权限层限制直接动作，受控能力代理 |
| A02 | [P0-前置锁定] | CLI 退出码与错误分类正确 | 高 | 错误合入、无限冷却 | 独立验收结果、未知错误与有界重试 |
| A03 | [P0-前置锁定] | 进程组终止等价于完整进程树停止 | 中 | 孤儿进程与双写 | 启动监督、退出确认、隔离未知进程 |
| A04 | [P0-前置锁定] | 不同 OS 沙箱提供同等文件与网络边界 | 条件性 | T2/T4 跨平台失效 | 按能力位声明保证，缺失时关闭相应权限 |
| A05 | [P0-前置锁定] | Git Actor 是唯一 `.git` 写者 | 高 | 引用竞争、外部锁冲突 | 真实 CAS、外部漂移检测、有限重试 |
| A06 | [P0-前置锁定] | 文件检查和实际操作对象始终相同 | 中 | 误写、误删或审批对象漂移 | 绑定物理对象身份，操作时再次确认 |
| A07 | [P0-前置锁定] | 目录替换、跨卷移动及删除始终原子成功 | 中 | 半初始化、半清理 | 临时对象、完成标记、恢复扫描 |
| A08 | [P0-前置锁定] | SQLite WAL 开启即代表任意掉电后持久 | 中 | 消费记录或 Intent 丢失 | 定义提交与持久化假设，执行断电恢复测试 |
| A09 | [P0-前置锁定] | 墙钟单调、跨重启可直接复用时间 | 高 | 授权过期绕过、超时失效 | 单调计时、跨启动时间策略、失效关闭 |
| A10 | [P0-前置锁定] | 心跳缺失等价于进程死亡 | 高 | T2/T8 脑裂 | 心跳仅触发怀疑，随后撤销、确认或隔离 |
| A11 | [P0-前置锁定] | 外部请求超时代表未执行 | 高 | 重复工单、重复推送 | `Unknown` 与幂等对账 |
| A12 | [P0-前置锁定] | SecretRedactor 能识别所有密钥 | 条件性，高影响 | WAL、Artifact 与前端泄漏 | 最小化原始输入落盘，结构化白名单与隔离 |
| A13 | [P0-前置锁定] | Upcaster 对所有历史事件都可无损升级 | 中 | 重放语义漂移、错误授权 | 版本化迁移、未知事件隔离、重验证 |
| A14 | [P0-前置锁定] | 人类最终一定响应 | 高 | 全局终止性无法证明 | 将可见待决定义为独立响应结果 |
| A15 | [P1-预留锚点] | 提供方支持同样的幂等、查询与修订能力 | 高 | 连接器语义不一致 | 握手声明幂等、查询、条件更新能力 |

### 4.3 [P0-前置锁定] A03/A04 — 平台进程监督与安全保证需要拆分

**依据**：§3 域 3、§6 L492～495。

§6 中的进程组、Job Object 与目录沙箱分别承担不同职责。

形式化模型至少应区分：

```text
CanContainProcessTree
CanConfirmProcessExit
CanRestrictFilesystemWrites
CanRestrictFilesystemReads
CanRestrictNetwork
CanRestrictChildCapabilities
CanReconcileAfterCrash
```

必须允许环境产生以下状态。

```text
SpawnedButNotYetContained
TerminationRequested
ChildStillAlive
ContainmentUnavailable
ContainmentLost
ProcessIdentityUnknown
```

严禁在模型中将 `KillRequested` 直接等同于 `ProcessStopped`。

Windows 文件锁、外部扫描软件占用、Unix 进程脱离原有监督范围等作为独立故障注入条件。平台支持不足时应明确降低可执行能力。

### 4.4 [P0-前置锁定] A05～A08 — Git、文件系统与本地持久化

**依据**：§3 域 2/7/8、§6、§8.1。

仓库级串行队列只能序列化经过该队列的操作。§1.2 允许外部编辑器参与，外部 Git 客户端也可能修改共享资源。

需要建模：

```text
ExternalRefChanged
GitLockBusy
PartialBootstrap
PartialDeletion
FilesystemObjectReplaced
DurableCommitFailed
RecoveryInventoryMismatch
```

文件系统在线性化证明中仅可提供明确声明的原语。例如同一受支持文件系统中的某种条件替换操作，不能把所有跨卷操作统一抽象成不可失败的原子 `rename`。

持久化契约必须区分：

```text
MemoryUpdated
TransactionCommitted
DurabilityConfirmedUnderDeclaredStorageModel
ExternalStateReconciled
```

在没有真实故障测试之前，不应把进程崩溃恢复的结果推广为任意物理掉电、存储损坏或底层设备违约下的保证。

### 4.5 [P0-前置锁定] A12/A13 — 脱敏和模式演进具有不可逆性

**依据**：§3 域 5/8、§6 L489～491。

**反例 A12-A**

```text
S0  event1.raw_text 含敏感内容的第一部分
    event2.raw_text 含剩余部分

 --[RedactEachEventIndependently]-->
S1  两个事件均未命中特征

 --[ProjectorConcatenatesText]-->
S2  敏感文本在投影中重新出现
```

确定性只保证相同输入产生相同输出，不保证识别完备。

**反例 A13-A**

```text
S0  legacy_event=Approved(attempt_id,digest)
    缺少 epoch、request_id、policy_revision

 --[UpcastWithDefaultValues]-->
S1  新格式审批对象被误判为当前有效授权
```

**最小修订**

- 高权限凭证从源头隔离，默认不进入普通事件文本。
- WAL 使用允许落盘的结构化字段，原始字节流默认不永久保存。
- 区分可重放业务事实与展示用脱敏文本。
- 审批所需实际参数应有受控的不可变引用，不能依赖不可逆的展示文本恢复。
- Upcaster 必须保持历史事实，不得凭空补造安全证明。
- 未知的安全相关事件应阻止该聚合继续获得执行资格，并输出明确错误。
- 历史重放后重新建立运行时权限、租约和验证资格。

---

## 5. 权限代数与 Kani 验证方案

### 5.1 [P0-前置锁定] P01 — 权限格定义

**依据**：§2.2 拓扑 B、§3 域 5、§4.1 T4、§5.1。

定义有限或可判定的能力原子全集：

```text
U = {
    (operation, resource_scope, constraints)
}
```

能力原子覆盖路径、动作、网络目标、工具、凭证用途及外部服务操作。

推荐将互相关联的操作与资源表示为完整能力原子，例如：

```text
(Read, WorkspaceX)
(Write, WorkspaceX)
(Execute, ToolT, WorkspaceX)
(Network, EndpointE)
(Push, RepositoryR, RefB)
(TicketWrite, ProviderP, TicketW)
```

不能将工具集合、路径集合、网络集合独立合并后自动取笛卡尔积，否则可能引入原先没有授权的组合。

令：

```text
L = 𝒫(U)
```

定义：

```text
A ⊑ B  ≜ A ⊆ B
A ⊓ B  ≜ A ∩ B
A ⊔ B  ≜ A ∪ B
⊥      ≜ ∅
⊤      ≜ U
```

若采用多个相互独立的能力维度，可使用直积格，并逐维求交、求并。存在跨维约束时，应对完整授权关系求交。

### 5.2 必须验证的代数公理

```text
偏序

∀A:       A ⊑ A
∀A,B:     A ⊑ B ∧ B ⊑ A ⇒ A = B
∀A,B,C:   A ⊑ B ∧ B ⊑ C ⇒ A ⊑ C

幂等

A ⊓ A = A
A ⊔ A = A

交换

A ⊓ B = B ⊓ A
A ⊔ B = B ⊔ A

结合

(A ⊓ B) ⊓ C = A ⊓ (B ⊓ C)
(A ⊔ B) ⊔ C = A ⊔ (B ⊔ C)

吸收

A ⊓ (A ⊔ B) = A
A ⊔ (A ⊓ B) = A

上下界

A ⊓ ⊤ = A
A ⊔ ⊥ = A
A ⊓ ⊥ = ⊥
A ⊔ ⊤ = ⊤

交的下界

A ⊓ B ⊑ A
A ⊓ B ⊑ B

并的上界

A ⊑ A ⊔ B
B ⊑ A ⊔ B
```

### 5.3 单调棘轮与父子权限

```text
LocalCap(a, t+1) =
    LocalCap(a,t) ⊓ Restriction(a,t)
```

```text
EffectiveCap(root,t) =
    LocalCap(root,t) ⊓ HostMaximum(t)

EffectiveCap(child,t) =
    LocalCap(child,t)
    ⊓ EffectiveCap(parent(child),t)
    ⊓ ResourceBound(child,t)
```

在没有人类签名放宽、资源作用域扩张或环境权能扩张的步骤中：

```text
∀a,t:
    EffectiveCap(a,t+1) ⊑ EffectiveCap(a,t)
```

始终要求：

```text
∀child,t:
    EffectiveCap(child,t)
        ⊑ EffectiveCap(parent(child),t)
```

父级重新放宽权限时，需要明确是否允许子级重新获得历史上被撤销的权能。默认使用独立授权变更，避免父级一次签名隐式扩大全部后代的权限。

### 5.4 L0 例外证明义务

**[P0-前置锁定]** L0 应区分单次效果授权与持续策略变更。

```text
GrantKind =
    OneShotEffect(effect_id)
    | AmendPolicy(scope, old_revision, new_revision)
```

单次授权：

```text
OneShotEffect(e) ⇒
    Cap_after = Cap_before
```

它只为明确绑定的效果打开一次受控执行资格。

永久放宽：

```text
Cap_after ⊄ Cap_before ⇒
    ∃approval:
        ValidHumanDecision(approval)
        ∧ approval.kind = AmendPolicy
        ∧ approval.old_revision = CurrentRevision
        ∧ approval.delta = Cap_after \ Cap_before
        ∧ approval.scope covers ChangedScope
        ∧ Cap_after ⊆ HostMaximum
        ∧ ParentConstraintPreserved
```

`HardDeny` 是否可以由 L0 覆盖必须单独定义。宿主不具备的隔离能力、无权访问的资源及无法执行的安全保证，不能通过审批凭空获得。

### 5.5 Rust 类型草图

以下为有限能力全集的验证草图，可置于 Phase 0 独立验证环境。

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CapSet(u8);

impl CapSet {
    const BOTTOM: Self = Self(0);
    const TOP: Self = Self(u8::MAX);

    fn le(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    fn meet(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn ratchet(self, restriction: Self) -> Self {
        self.meet(restriction)
    }

    fn effective_child(
        requested: Self,
        parent: Self,
        resource: Self,
    ) -> Self {
        requested.meet(parent).meet(resource)
    }
}
```

该表示只适用于已经被规范化为相互独立能力原子的有限全集。生产路径策略、网络作用域与工具参数将具体请求映射到能力原子的过程，需要独立验证其保守性。

### 5.6 Kani 权限偏序与格证明草图

```rust
#[cfg(kani)]
#[kani::proof]
fn lattice_laws() {
    let a = CapSet(kani::any());
    let b = CapSet(kani::any());
    let c = CapSet(kani::any());

    assert!(a.le(a));

    if a.le(b) && b.le(a) {
        assert_eq!(a, b);
    }

    if a.le(b) && b.le(c) {
        assert!(a.le(c));
    }

    assert_eq!(a.meet(a), a);
    assert_eq!(a.join(a), a);

    assert_eq!(a.meet(b), b.meet(a));
    assert_eq!(a.join(b), b.join(a));

    assert_eq!(
        a.meet(b).meet(c),
        a.meet(b.meet(c))
    );

    assert_eq!(
        a.join(b).join(c),
        a.join(b.join(c))
    );

    assert_eq!(a.meet(a.join(b)), a);
    assert_eq!(a.join(a.meet(b)), a);

    assert_eq!(a.meet(CapSet::TOP), a);
    assert_eq!(a.join(CapSet::BOTTOM), a);

    assert_eq!(a.meet(CapSet::BOTTOM), CapSet::BOTTOM);
    assert_eq!(a.join(CapSet::TOP), CapSet::TOP);

    assert!(a.meet(b).le(a));
    assert!(a.meet(b).le(b));
    assert!(a.le(a.join(b)));
    assert!(b.le(a.join(b)));
}
```

```rust
#[cfg(kani)]
#[kani::proof]
fn ratchet_preserves_parent_child_order() {
    let parent = CapSet(kani::any());
    let child = CapSet(kani::any());
    let parent_limit = CapSet(kani::any());
    let child_limit = CapSet(kani::any());

    kani::assume(child.le(parent));

    let next_parent = parent.ratchet(parent_limit);

    let next_child = child
        .ratchet(child_limit)
        .meet(next_parent);

    assert!(next_parent.le(parent));
    assert!(next_child.le(child));
    assert!(next_child.le(next_parent));
}
```

#### 本轮有限枚举交叉检查

使用四个能力原子，共 16 种权限集合。

| 项目 | 枚举结果 |
|---|---:|
| `(A,B,C)` 全部组合 | 4,096 |
| 已检查基本格运算与棘轮条件反例 | 0 |
| 满足初始 `child ⊆ parent` 的三元组 | 1,296 |
| 父权限收紧后直接沿用旧子权限的违反次数 | 671 |
| 子权限重新与新父权限求交的违反次数 | 0 |

最小违反实例：

```text
Parent={Read}
Child={Read}
Restriction=∅

Parent' = Parent ∩ Restriction = ∅
Child'  = Child = {Read}

Child' ⊄ Parent'
```

该结果仅覆盖有限位集语义，不能代替真实路径求值与 Kani 源码级验证。

### 5.7 [P0-前置锁定] P02 — ApprovalToken 一次性语义的验证分层

需要分别验证编译期约束、运行期匹配和持久化并发消费。

#### 第一层：编译期负向测试

要求以下程序编译失败。

```rust
let first = token;
let second = token;
```

```rust
let copied = token.clone();
```

```rust
let forged = ApprovalToken {
    // 从可信构造模块外部填写私有字段
};
```

```rust
let forged = ReadyToMerge {
    // 缺少受控构造的验证证明
};
```

还应检查运行时权限对象不能由外部序列化输入直接构造。

#### 第二层：Kani 匹配与消费模型

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding {
    attempt: u8,
    epoch: u8,
    request: u8,
    digest_id: u8,
    fence: u8,
    policy_revision: u8,
}

struct TokenRecord {
    binding: Binding,
    expires_at: u16,
    spent: bool,
    revoked: bool,
}

fn try_consume(
    token: &mut TokenRecord,
    actual: Binding,
    trusted_now: u16,
) -> bool {
    if token.spent
        || token.revoked
        || token.binding != actual
        || trusted_now >= token.expires_at
    {
        return false;
    }

    token.spent = true;
    true
}
```

```rust
#[cfg(kani)]
#[kani::proof]
fn token_exact_binding_and_single_use() {
    let binding = Binding {
        attempt: kani::any(),
        epoch: kani::any(),
        request: kani::any(),
        digest_id: kani::any(),
        fence: kani::any(),
        policy_revision: kani::any(),
    };

    let actual = Binding {
        attempt: kani::any(),
        epoch: kani::any(),
        request: kani::any(),
        digest_id: kani::any(),
        fence: kani::any(),
        policy_revision: kani::any(),
    };

    let now: u16 = kani::any();
    let expiry: u16 = kani::any();
    let already_spent: bool = kani::any();
    let revoked: bool = kani::any();

    let mut token = TokenRecord {
        binding,
        expires_at: expiry,
        spent: already_spent,
        revoked,
    };

    let first = try_consume(&mut token, actual, now);

    assert_eq!(
        first,
        binding == actual
            && now < expiry
            && !already_spent
            && !revoked
    );

    if first {
        let second = try_consume(&mut token, actual, now);
        assert!(!second);
    }
}
```

`digest_id` 在此作为已确定的请求身份抽象。该 harness 验证绑定比较与消费状态，不证明请求规范化实现及外部执行器的可信性。

#### 第三层：并发与崩溃验证

Kani 的顺序消费证明不足以覆盖两个事务同时读取 `Unspent` 的竞争。需要由 Quint/TLA+ 验证：

```text
A.ReadUnspent
B.ReadUnspent
A.CommitConsumption
B.CommitConsumption
```

禁止两次提交都成功。

数据库验证应覆盖：

```text
ConditionalConsume(token_id, expected_state=Issued)
+ InsertEffectIntent(effect_id)
+ AppendTransitionEvent(...)
```

三者必须在同一事务中成功或回滚。

---

## 6. Rust 运行迹与 Quint / TLA+ Trace Validation

### 6.1 [P0-前置锁定] V01 — 定义规范化状态迁移事件

**依据**：§3 域 8、§4.2、§5.2 L465～474。

建议将生产事件信封、类型化事件载荷与测试 Trace 投影分开。仅将业务恢复及安全验证必需的字段持久化。

| 字段 | 用途 | 分级 |
|---|---|---|
| `schema_version` | 历史事件解释规则 | [P0-前置锁定] |
| `event_id` | 事件唯一身份 | [P0-前置锁定] |
| `seq_id` | 明确作用域的提交顺序 | [P0-前置锁定] |
| `command_id` | 重试命令去重 | [P0-前置锁定] |
| `causation_id` | 直接因果关系 | [P0-前置锁定] |
| `transaction_id` | 关联同一原子提交 | [P0-前置锁定] |
| `work_item_id` | 工单身份 | [P0-前置锁定] |
| `work_revision` | 规格版本 | [P0-前置锁定] |
| `attempt_id` | 执行尝试身份 | [P0-前置锁定] |
| `attempt_epoch` | 恢复及重新执行代际 | [P0-前置锁定] |
| `turn_id`、`source_seq` | 流式事件去重与因果顺序 | [P0-前置锁定] |
| `state_revision_from/to` | 乐观并发前置条件 | [P0-前置锁定] |
| `state_from/to`、`action_name` | 状态机映射 | [P0-前置锁定] |
| `worktree_id`、`fencing_token` | 租约绑定 | [P0-前置锁定] |
| `base_oid`、`candidate_oid`、`verified_oid` | 验证与合并身份 | [P0-前置锁定] |
| `verification_id`、`policy_revision` | 验证证据与策略状态 | [P0-前置锁定] |
| `request_id`、`token_id` | 审批关联 | [P0-前置锁定] |
| `effect_id`、`effect_phase` | 外部效果恢复 | [P0-前置锁定] |
| `resource_id`、`permit_id` | 资源账本 | [P0-前置锁定] |
| `correlation_id`、`span_id` | 跨任务诊断与追踪 | [P1-预留锚点] |
| `adapter_protocol_version` | 外部适配器语义版本 | [P1-预留锚点] |

上表字段应按照事件变体出现。例如 `MergeCommitted` 的提交身份为必填字段，普通进度事件不需要携带空的合并字段。

`token_id` 仅表示非秘密身份。不得将原始审批凭证或外部 API 密钥纳入运行迹。

### 6.2 规范化 JSONL 示例

```jsonl
{"seq_id":1,"action_name":"AcquireLease","work_item_id":100,"attempt_id":1,"attempt_epoch":1,"worktree_id":1,"fencing_token":5,"state_from":"Queued","state_to":"Executing","base_oid":"h0","state_revision_from":0,"state_revision_to":1}
{"seq_id":2,"action_name":"SubmitCandidate","attempt_id":1,"attempt_epoch":1,"candidate_oid":"c1","state_from":"Executing","state_to":"Verifying","state_revision_from":1,"state_revision_to":2}
{"seq_id":3,"action_name":"VerifyPassed","attempt_id":1,"attempt_epoch":1,"base_oid":"h0","verified_oid":"c1","verification_id":"v1","policy_revision":3,"state_from":"Verifying","state_to":"ReadyToMerge","state_revision_from":2,"state_revision_to":3}
{"seq_id":4,"action_name":"MergeIntent","attempt_id":1,"effect_id":"m1","effect_phase":"Intent","base_oid":"h0","candidate_oid":"c1","verification_id":"v1","state_from":"ReadyToMerge","state_to":"Integrating","state_revision_from":3,"state_revision_to":4}
{"seq_id":5,"action_name":"MergeCommitted","attempt_id":1,"effect_id":"m1","effect_phase":"Committed","old_oid":"h0","new_oid":"c1","verification_id":"v1","state_from":"Integrating","state_to":"Integrated","state_revision_from":4,"state_revision_to":5}
```

示例为测试投影的简化形式，省略与该轨迹无关的字段。实际输入需要包含初始化状态和模型版本。

### 6.3 [P0-前置锁定] V02 — 精化映射

定义：

```text
R     = Rust 真实状态空间
M     = 形式化状态空间
α     = R → M 的抽象函数
π     = Rust 事件 → 模型动作及参数
τ     = 允许隐藏的内部动作
```

典型映射：

| Rust / WAL 事件 | 模型动作 |
|---|---|
| `LeaseAcquired` | `AcquireLease` |
| `TurnDispatched` | `DispatchTurn` |
| `GateSuspended` | `RequestApproval` |
| `ApprovalIssued` | `IssueToken` |
| `AuthorizationCommitted` | `ConsumeAndRecordIntent` |
| `RateLimitObserved` | `EnterCooldown` |
| `HeavyPermitReserved` | `ReserveHeavy` |
| `ProcessExitConfirmed` | `ConfirmStopped` |
| `CandidateVerified` | `VerifyPassed` |
| `MergeRefUpdated` | `CasRef` |
| `EffectOutcomeUnknown` | `MarkUnknown` |
| `RecoveryStarted` | `RecoverStart` |
| `LeaseQuarantined` | `QuarantineTree` |
| `ViewDeltaPublished` | 读平面动作或受允许的内部静止 |

允许隐藏的动作必须显式登记。

```text
Hideable(e) ⇒
    α(StateBefore(e)) = α(StateAfter(e))
```

任何预算扣减、权限变化、租约变化、令牌消费、外部效果分发、候选更新及合并动作均不得因映射缺失而被自动忽略。

### 6.4 Trace Refinement 检查算法

对具体运行迹：

```text
Trace = [e1,e2,...,en]
```

维护可能与该前缀匹配的抽象状态集合。

```text
R0 = {
    s | Init(s) ∧ MatchesInitialSnapshot(s)
}

Ri+1 = {
    s' |
        ∃s ∈ Ri:
            ModelNext(s,s')
            ∧ MatchesAction(s,ei+1,s')
            ∧ MatchesObservedState(ei+1,s')
}
```

接受条件：

```text
∀i ∈ 0..n: Ri ≠ ∅
```

对于允许的内部步骤，可对 `Ri` 计算规定范围内的静止闭包。

使用集合的原因是模型中可能存在未被 Rust 事件完整观察的环境选择。只选择第一个匹配分支可能错误拒绝合法运行迹。

当 `Ri+1=∅` 时，输出：

```text
first_invalid_event
previous_matching_states
observed_action
expected_action_set
failed_guards
state_field_diff
related_theorem_ids
minimal_reproducible_prefix
```

### 6.5 Quint、Apalache 与 TLC 接入

**[P0-前置锁定]**

推荐保留一套规范化动作词汇及事件映射表，按工具生成受运行迹约束的检查包装层。

#### A. Quint

```text
TraceInit = Init ∧ cursor=0

TraceNext =
    cursor < TraceLength
    ∧ Next
    ∧ Match(Trace[cursor], state, state')
    ∧ cursor' = cursor + 1
```

通过测试驱动器或转换生成有限轨迹参数，检查是否存在完整匹配路径，并在每个前缀检查独立安全性质。

#### B. Apalache

对长度为 `n` 的规范化轨迹构造有界约束：

```text
Init(S0)
∧ MatchInitial(S0)
∧ ∧ i∈1..n:
    Next(Si-1,Si)
    ∧ Match(ei,Si-1,Si)
```

- 存在满足赋值表示该轨迹存在模型解释。
- 不可满足表示至少一个观察与模型不一致。
- 通过前缀二分或递增检查定位首个无法匹配的事件。

若使用额外内部步骤，应明确最大展开深度以及对应的 τ 动作集合。

#### C. TLC

将 JSONL 转换为有限 TLA+ 常量序列，使用 `cursor` 约束逐步匹配。检查目标状态 `cursor=Len(Trace)` 是否可达。

不能只检查 `TraceNext` 下的不变量，因为某条轨迹可能在第一条非法事件处停止，随后因没有后继而产生虚假的安全通过。

可以使用完整路径见证或显式维护可匹配状态集合的确定性驱动器判断接受。

### 6.6 [P0-前置锁定] V03 — CI 防漂移门禁

```text
1. 检查事件 Schema 与动作映射完整性
2. 编译形式化模型并检查 TypeOK
3. 执行缩小参数域的完整枚举
4. 执行关键并发与崩溃场景
5. 执行 Kani 权限代数及令牌证明
6. 执行编译失败测试
7. 执行 proptest 生成的命令序列
8. 导出正常运行、取消、崩溃恢复 JSONL
9. 执行 Trace Refinement
10. 保存失败轨迹与最小复现输入
```

必须包含以下反向测试。

| 故意制造的错误 | 应触发性质 |
|---|---|
| 删除 GC 代际检查 | T2 |
| 重复发布相同版本的不同 Artifact | T3 |
| 忽略审批请求 ID | T4 |
| 删除冷却上限 | T5/T6 |
| 父任务持槽等待子任务 | T6 |
| 授予未经验证的 ReadyToMerge | T7 |
| 把 Unknown 当作未执行 | T8 |
| 重复应用同一 Delta | T9 |

`Trace Refinement` 只能证明已观察运行迹与模型兼容。实现对所有可能输入的完整精化仍需要类型、契约、模型检查和持续故障测试共同支持。

---

## 7. 修订后的核心状态机与形式化性质草案

### 7.1 [P0-前置锁定] S01 — WorkItem 与 Attempt 双层状态

```text
WorkState =
    Blocked
    | Runnable
    | Running
    | WaitingHuman
    | IntegrationPending
    | Succeeded
    | Failed
    | Cancelled

AttemptState =
    Queued
    | Executing
    | WaitingChildren
    | WaitingHuman
    | Cooldown
    | Verifying
    | ReadyToMerge
    | Integrating
    | Cancelling
    | Recovering
    | Integrated
    | Failed
    | Cancelled
```

为控制状态空间，以下信息使用正交子状态承载。

```text
WaitReason =
    Approval
    | Clarification
    | DependencyFailure
    | BudgetExhausted
    | RateLimitExhausted
    | MergeConflict
    | ExternalSpecDrift
    | RecoveryUnknown

VerificationState =
    None | Pending | Passed | Failed | Invalidated

ProcessState =
    Absent | Starting | Running |
    Stopping | Stopped | Unknown

LeaseState =
    Idle | Active | Revoking |
    Retained | Deleting | Quarantined

EffectPhase =
    Intent | Dispatching | Committed |
    FailedProven | Unknown | CancelledBeforeDispatch
```

不要求 Rust 为全部组合构造独立泛型类型。Typestate 优先保护资源取得、权限消费、验证成功及合并提交等高风险边界。

### 7.2 核心状态变量

```tla
VARIABLES
    work,
    deps,
    attempts,
    parents,
    winners,

    trees,
    leases,
    generations,
    processes,

    budgets,
    executionSlots,
    heavyReservations,

    policy,
    requests,
    approvals,
    inbox,

    artifacts,
    verification,
    mergeQueues,
    refs,

    effects,
    durableLog,
    externalWorld,

    hostState,
    epoch,
    logicalTime
```

`externalWorld` 至少独立于 WAL 与内核逻辑状态，才能表达 T8 的部分成功和未知结果。

### 7.3 [P0-前置锁定] S02 — 关键动作草案

以下为 TLA+ 风格伪代码，省略无关字段保持不变的完整 `UNCHANGED` 列表。正式模型必须对每个变量提供明确更新或保持条件。

#### AcquireLease

```tla
AcquireLease(a,x) ==
    /\ attempts[a].state = "Queued"
    /\ DependenciesSatisfied(Owner(a))
    /\ EligibleForExecution(a)
    /\ trees[x].state = "Idle"
    /\ leases[x] = None
    /\ NoPhysicalWriter(x)
    /\ generations'[x] = generations[x] + 1
    /\ leases'[x] =
         [ holder |-> a,
           epoch  |-> attempts[a].epoch,
           fence  |-> generations[x] + 1 ]
    /\ attempts'[a].state = "Executing"
    /\ attempts'[a].base = refs[Target(a)]
    /\ verification'[a] = None
```

#### RequestApproval 与 IssueApproval

```tla
RequestApproval(a,q) ==
    /\ attempts[a].state = "Executing"
    /\ GateDecision(a,q) = "NeedApproval"
    /\ FreshRequest(q)
    /\ requests'[q] = PendingRequest(a,q)
    /\ inbox' = AddRootRequest(inbox,q)
    /\ attempts'[a].state = "WaitingHuman"
    /\ ReleaseExecutionSlot(a)
```

```tla
IssueApproval(q,t) ==
    /\ requests[q].state = "Pending"
    /\ ValidHumanDecision(q)
    /\ FreshToken(t)
    /\ CurrentRequestBinding(q)
    /\ approvals'[t] = BoundApproval(q)
    /\ requests'[q].state = "Approved"
```

#### ConsumeAndRecordIntent

```tla
ConsumeAndRecordIntent(a,q,t,e) ==
    /\ attempts[a].state = "WaitingHuman"
    /\ requests[q].state = "Approved"
    /\ approvals[t].state = "Issued"
    /\ ExactBinding(a,q,t,e)
    /\ CurrentFence(a)
    /\ ValidAtTrustedTime(t)
    /\ PolicyStillAllows(a,e)
    /\ ResourceSnapshotMatches(e)
    /\ FreshEffect(e)
    /\ approvals'[t].state = "Consumed"
    /\ approvals'[t].effect = e
    /\ effects'[e] = EffectIntent(a,q,t)
    /\ DurableAtomicCommit(t,e)
    /\ attempts'[a].state = "Executing"
```

若执行槽位未取得，应先进入可调度状态，不能在状态上宣告正在运行。

#### ReserveHeavy 与 ConfirmStopped

```tla
ReserveHeavy(a,r) ==
    /\ CurrentLease(a)
    /\ EligibleForHeavyOperation(a)
    /\ Cardinality(ReservedOrLiveHeavy) < K
    /\ FreshReservation(r)
    /\ heavyReservations'[r] =
         [ holder |-> a, phase |-> "Reserved" ]
```

```tla
ConfirmStopped(r) ==
    /\ ConfirmedNoLiveProcess(r)
    /\ heavyReservations'[r].phase = "ConfirmedStopped"
    /\ ReleaseReservation(r)
```

#### VerifyPassed 与失效

```tla
VerifyPassed(a,v) ==
    /\ attempts[a].state = "Verifying"
    /\ TrustedVerificationResult(v)
    /\ v.result = "Passed"
    /\ v.candidate = CurrentCandidate(a)
    /\ v.base = CandidateBase(a)
    /\ v.policy = RequiredTestPolicy(a)
    /\ verification'[a] = v
    /\ attempts'[a].state = "ReadyToMerge"
```

```tla
InvalidateVerification(a) ==
    /\ CandidateChanged(a)
       \/ BaseChanged(a)
       \/ PolicyChanged(a)
    /\ verification'[a] = None
    /\ RequeueOrEscalate(a)
```

#### Merge 与真实引用 CAS

```tla
BeginMerge(a,e) ==
    /\ attempts[a].state = "ReadyToMerge"
    /\ QueueHead(Target(a)) = a
    /\ WinnerPermits(a)
    /\ ValidVerification(a)
    /\ CurrentFence(a)
    /\ FreshEffect(e)
    /\ effects'[e] = MergeIntent(a)
    /\ attempts'[a].state = "Integrating"
```

```tla
CasRef(e) ==
    /\ effects[e].phase = "Dispatching"
    /\ refs[Target(e)] = OldOid(e)
    /\ Proof(e).base = OldOid(e)
    /\ Proof(e).candidate = NewOid(e)
    /\ Proof(e).result = "Passed"
    /\ refs'[Target(e)] = NewOid(e)
    /\ externalWorld' = RecordRefSuccess(e)
```

```tla
RecordMergeCommitted(e) ==
    /\ ConfirmedRefUpdate(e)
    /\ effects'[e].phase = "Committed"
    /\ attempts'[Owner(e)].state = "Integrated"
    /\ DurableMergeReceipt(e)
```

`CasRef` 与 `RecordMergeCommitted` 之间必须允许 `HostCrash`。

#### Crash 与 Recovery

```tla
HostCrash ==
    /\ hostState = "Running"
    /\ hostState' = "Crashed"
    /\ volatileState' = Empty
    /\ UNCHANGED <<durableLog, externalWorld, refs>>
```

真实进程的存活或结束由独立环境动作表示，不能由 `HostCrash` 强制全部结束。

```tla
RecoverStart ==
    /\ hostState = "Crashed"
    /\ hostState' = "Reconciling"
    /\ epoch' = epoch + 1
    /\ RestoreDurableFacts
    /\ MarkUncertainResources
```

```tla
ReconcileEffect(e) ==
    /\ effects[e].phase \in {"Dispatching","Unknown"}
    /\ CASE
         ProvenApplied(e) ->
             RecordCommitted(e)
       [] ProvenNotApplied(e) ->
             RecordFailedOrRetryable(e)
       [] OTHER ->
             MarkUnknownAndEscalate(e)
```

#### 安全 GC

```tla
BeginGC(x,g) ==
    /\ trees[x].state = "Retained"
    /\ generations[x] = g
    /\ EligibleTerminalOwner(x)
    /\ RetentionExpiredIfRequired(x)
    /\ leases[x] = None
    /\ NoPhysicalWriter(x)
    /\ NoPendingWriter(x)
    /\ trees'[x].state = "Deleting"
```

```tla
FinishGC(x,g) ==
    /\ trees[x].state = "Deleting"
    /\ generations[x] = g
    /\ SamePhysicalObject(x,g)
    /\ ConfirmedDeleted(x,g)
    /\ trees'[x].state = "Absent"
```

### 7.4 [P0-前置锁定] S03 — 修订后的 T1～T9 性质集合

| 定理 | 建议拆分后的性质 |
|---|---|
| T1 | DAG 无环、启动前依赖成功、工单版本一致、Best-of-N 唯一赢家、外部操作幂等 |
| T2 | 逻辑租约唯一、物理写者受当前代际约束、GC 排他、旧代际不得复用 |
| T3 | 引用映射不可变、交付物发布原子、委派无环、深度上限、总派生预算 |
| T4 | 高危执行具有唯一授权、不可跨请求重放、父子权限子集、棘轮单调、L0 例外受限 |
| T5 | 每个提交周期最终响应、依赖失败传播、裁决后续可达、待决状态持久可见 |
| T6 | 各项预算上界、真实重载数量上界、资源等待无环、异常回收、冷却有限 |
| T7 | 验证证据绑定准确、引用条件更新线性化、唯一采纳、队列可响应 |
| T8 | 持久事实可恢复、效果对账、未知结果不盲重试、悬空资源隔离、有条件恢复进展 |
| T9 | 读操作不改变控制状态、前缀折叠确定、快照增量等价、慢消费者不阻塞写面 |

核心安全公式：

```tla
Safety ==
    TypeOK
    /\ DependencySafety
    /\ UniqueWinner
    /\ LeaseExclusion
    /\ PhysicalWriterSafety
    /\ SafeGC
    /\ ArtifactImmutability
    /\ DelegationBound
    /\ AuthorizationSafety
    /\ SingleUseApproval
    /\ ParentPermissionBound
    /\ RatchetSafety
    /\ BudgetBound
    /\ HeavyBound
    /\ VerificationBinding
    /\ MergeLinearization
    /\ RecoverySafety
    /\ EffectConsistency
    /\ ProjectionNonInterference
```

状态不变量应与动作不变量区分。例如权限单调、GC 条件、引用 CAS 及交付物不可变通常需要比较前后状态，或者通过不可变历史变量转化为状态不变量。

### 7.5 [P0-前置锁定] S04 — 公平性、超时与活性

建议首先建立：

```tla
Spec ==
    Init
    /\ [][Next]_vars
    /\ SchedulerFairness
    /\ TimeoutFairness
    /\ RecoveryFairness
```

公平性按受控动作实例施加。

```tla
SchedulerFairness ==
    \A a \in Attempts:
        WF_vars(Dispatch(a))
        /\ WF_vars(PropagateFailure(a))
        /\ WF_vars(EscalateExpired(a))
```

```tla
TimeoutFairness ==
    WF_vars(AdvanceLogicalTime)
```

对于只间歇可用的动作，简单弱公平可能无效。优先设计持久化排队资格，使合格的队首动作在资源可用后保持可用。仅在无法做到时才考虑针对特定动作引入强公平。

不应通过假设以下环境动作必然发生来消除真实故障。

```text
HumanEventuallyApproves
ExternalAPIEventuallySucceeds
EveryProcessAlwaysTerminates
TargetBranchEventuallyStopsChanging
```

若某项保证确实依赖这些条件，应将其列为独立的条件性定理。

建议输出至少三项活性结论：

```tla
WorkResponse ==
    \A w \in WorkItems:
      \A g \in Generations:
        Admitted(w,g) ~>
          (Terminal(w,g) \/ VisibleAtRootInbox(w,g))
```

```tla
ResourceResolution ==
    \A r \in Resources:
        ReleaseRequested(r) ~>
          (Released(r) \/ QuarantinedAndVisible(r))
```

```tla
MergeResponse ==
    \A a \in Attempts:
        MergeEnqueued(a) ~>
          (Integrated(a)
           \/ Failed(a)
           \/ Cancelled(a)
           \/ MergeDecisionVisible(a))
```

若目标要求固定步数或固定时间上界，必须增加显式计数器与超限状态。普通 `~>` 无法提供统一数值上界。

---

## 8. Phase 0 最小完备验证方案

### 8.1 验证范围裁决

**[P0-前置锁定]** §8.2 的“一周、九大定理完整跑通、模型检测零反例”缺少明确的状态空间、环境假设和覆盖条件，无法成为可复验的准出标准。

建议将“最小完备”限定为：

> 每项 P0 性质均有明确的模型、假设、有限检查范围、正向见证、反向变异用例以及可追溯的实现验证计划。

有限模型零反例不能外推为任意规模、任意平台、任意插件环境下的无条件正确性。

### 8.2 模型拆分

避免将九个域的全部变量直接放入一个完整笛卡尔积状态空间。

| 模型 | 覆盖定理 | 最小建议规模 | 核心检查 |
|---|---|---|---|
| M1 工单与派生 | T1、T3、T5 | 3 个工单、3～4 个 Attempt、深度 2 | 依赖链、失败传播、父子等待、唯一赢家 |
| M2 租约与恢复 | T2、T8 | 2 个 Attempt、1～2 棵工作树、2～3 个代际 | 双写、陈旧进程、GC、重用、崩溃 |
| M3 审批与权限 | T4、T8 | 2 个 Attempt、2 轮、2 个请求、2 个令牌 | 串单、重放、撤销、策略变化、原子消费 |
| M4 资源与冷却 | T5、T6 | 1～2 个槽位、K=1/2、2～4 个任务 | 资源逆序、父子死锁、429、异常清理 |
| M5 合并队列 | T7、T5、T8 | 1 个目标引用、3～4 个候选、有限外部推进 | 无验证合入、候选替换、CAS、饥饿 |
| M6 外部效果 | T1、T4、T8 | 1～2 个效果、明确响应与未知响应 | WAL 切点、重复执行、丢失执行、恢复 |
| M7 黑板与投影 | T3、T9 | 2 个发布者、2 个版本、短事件序列 | 并发发布、重复事件、快照恢复 |
| M8 组合回归 | T2、T4、T6、T7、T8 | 2 个 Attempt、1 棵工作树、1 个重载许可、1 个外部效果 | 审批后取消、重载期间崩溃、合并后恢复 |

每个模型只保留能影响目标性质的变量。模型之间使用相同的事件身份、代际、状态和效果协议。

M8 必须保留。仅靠独立子模型，无法发现跨域交互破坏局部假设的问题。

### 8.3 验证工具分工

| 工具 | 主要职责 | 不应承担的结论 |
|---|---|---|
| Quint | 类型化状态机、有限域探索、随机模拟、短反例生成 | 真实平台已安全 |
| TLC | 小规模完整可达图、死锁、公平性与活性循环 | 无界系统的一般定理 |
| Apalache | 有界并发历史、CAS、崩溃前缀与运行迹约束 | 超出检查深度的活性保证 |
| Kani | Rust 有限权限代数、匹配守卫、局部状态转换与算术边界 | 外部进程行为、数据库原子性 |
| Rust 编译失败测试 | 私有构造、Move、不可直接构造授权状态 | 持久化一次性语义 |
| `proptest` | 任意命令序列、重放等价、规范化、错误恢复 | 状态空间穷举 |
| 故障注入 | SQLite、Git、进程监督与外部适配器实际行为 | 未覆盖平台的运行保证 |

**[P2-后置扩展]** §4.1 T3 所列 Lean 4 可用于更一般的结构归纳证明。如果 Phase 0 已采用有限模型、简单归纳论证和 Rust 局部验证覆盖当前约束，不建议将额外证明语言及其完整工程化作为本轮强制准出依赖。

### 8.4 最小故障注入清单

**[P0-前置锁定]**

| 场景 | 注入位置 | 期望结果 |
|---|---|---|
| 租约取得后立即崩溃 | 资源登记与进程启动之间 | 不重用未对账资源 |
| 进程启动后崩溃 | 启动与回执记录之间 | 查找或隔离未知进程 |
| 审批消费后崩溃 | Intent 提交之后 | 不重复消费 |
| 外部写入响应丢失 | 外部成功之后 | 同键对账或 Unknown |
| Git 引用更新后崩溃 | CAS 与 WAL 回执之间 | 恢复真实合并结果 |
| Future 被取消 | 重载进程运行期间 | 未确认退出前不归还许可 |
| 心跳中断 | 原执行体仍存活时 | 不向同一目录授予新写者 |
| GC 与重用并发 | GC 资格确认之后 | 代际失效阻止误删 |
| 429 持续返回 | 每次冷却结束后 | 有限重试后可见挂起 |
| 人工拒绝 | 最后一个预算单位后 | 不进入静默等待 |
| 父任务委派 | 所有执行槽位占满时 | 父任务释放槽位 |
| 旧事件迟到 | 新轮次启动后 | 旧事件被拒绝或隔离 |
| 未知 WAL 版本 | 恢复时 | 不构造未经证明的运行时授权 |
| Delta 重复或丢失 | 快照恢复期间 | 最终投影等于权威前缀折叠 |

Phase 0 可使用独立验证夹具、模拟提供方及最小 OS/Git/SQLite 试验程序执行关键实验。遵守先证核后编码边界，不在 `crates/` 中提前构建业务实现，也不初始化前端。

### 8.5 Phase 0 准出门禁

**[P0-前置锁定]**

| 门禁 | 准出标准 |
|---|---|
| G1 定理完整性 | T1～T9 每项具备唯一编号、精确公式、环境假设和验证归属 |
| G2 模型可执行性 | 所有模型具有完整初态、后继关系、参数域与 `TypeOK` |
| G3 不变量 | 声明的有限域内无安全反例 |
| G4 活性 | 给定公平性和时间假设下无违反响应义务的循环 |
| G5 覆盖 | 每个关键成功与失败状态均有见证，特别是预算归零、Unknown、GC、真实验证失败 |
| G6 反向变异 | 删除关键守卫后，验证器能发现预期错误 |
| G7 Kani | 权限格、棘轮、父子关系、令牌绑定及算术边界证明通过 |
| G8 编译期约束 | 未经授权构造、重复消费、伪造验证状态的负向测试失败 |
| G9 恢复 | 每类外部效果的关键崩溃切点有明确且可验证的恢复结果 |
| G10 精化 | 规范化事件映射完整，合法样本可接受，非法样本可拒绝并定位 |
| G11 组合验证 | 跨域最小组合模型通过，局部保证与环境假设没有循环依赖 |
| G12 证据归档 | 记录模型版本、参数域、检查深度、状态数、工具结果、反例及剩余假设 |

平台不具备某项保证时，可将相应能力明确关闭，并在后续平台适配完成后单独解除限制。不得将未实现或不可用的能力记载成验证通过。

---

## 9. 分级修订清单

### 9.1 P0 — 编码前必须锁定

| 编号 | 分级 | 影响章节/定理 | 问题摘要 | 最小修订方案 | 验证方式 |
|---|---|---|---|---|---|
| F00 | [P0-前置锁定] | §4.2、T1～T9 | 缺完整行为规约，注释与不变量错位 | 定义 Init、Next、TypeOK、参数域与覆盖目标 | Quint、TLC、变异测试 |
| F01 | [P0-前置锁定] | 域1、T1 | WorkItem 与 Attempt 未分层 | 双层状态、依赖成功守卫、版本冻结 | M1 |
| F02 | [P0-前置锁定] | §2.2、T1/T7 | Best-of-N 无唯一赢家 | 条件选择赢家并撤销其他候选 | M1、M5 |
| F03 | [P0-前置锁定] | 域1、T1/T8 | 幂等键未绑定版本竞争语义 | 稳定操作 ID、条件更新、冲突与未知结果 | M6、proptest |
| F04 | [P0-前置锁定] | 域2、T2/T8 | T2 截断，租约与真实写者脱钩 | 物理身份、代际、撤销、隔离及 GC 状态 | M2、故障注入 |
| F05 | [P0-前置锁定] | 域4、T3 | Artifact 引用可被覆盖 | 不可覆盖的版本映射与原子发布 | M7、proptest |
| F06 | [P0-前置锁定] | §2.2、T3/T6 | 深度限制不能保证总派生有界 | 无环父指针、深度及总派生预算 | M1 |
| F07 | [P0-前置锁定] | 域5、T4 | 令牌消费与执行成功混淆 | 拆分授权安全、消费及外部结果 | M3、M6 |
| F08 | [P0-前置锁定] | T4、§5.2 | 审批串单、过期与目标漂移 | 请求 ID、代际、资源快照、可信时间 | M3、Kani |
| F09 | [P0-前置锁定] | 域5、T4 | 父级收紧后子级仍持旧权限 | 当前有效权限求交及 L0 边界 | Kani、M3 |
| F10 | [P0-前置锁定] | 域3/5、T4 | 门禁依赖 CLI 诚实申报 | 物理隔离与受控效果执行器 | 平台故障注入 |
| F11 | [P0-前置锁定] | T5 | 活性缺工单及周期量化 | 每个提交周期建立响应义务 | TLC |
| F12 | [P0-前置锁定] | 域1、T1/T5 | 依赖失败永久阻塞 | 持久失败传播与阻塞冒泡 | M1 |
| F13 | [P0-前置锁定] | 域6、T5/T6 | 429 冷却无限震荡 | 有限重试、绝对期限及退出动作 | M4、TLC |
| F14 | [P0-前置锁定] | 域8、T5 | 审批、拒绝、Abort 无闭环 | 请求状态机和决策后继 | M3、M4 |
| F15 | [P0-前置锁定] | 域6、T6 | 预算非负无法证明收敛 | 多维预算及每个循环的进展约束 | M4、Kani |
| F16 | [P0-前置锁定] | §2.2、T6 | 父任务占槽等待子任务 | 等待期间释放执行槽位 | M1、M4 |
| F17 | [P0-前置锁定] | 域2/6、T6 | 资源逆序获取导致循环等待 | 全序获取及短事务 | M4、TLC |
| F18 | [P0-前置锁定] | 域3/6、T6/T8 | Drop 和崩溃导致许可泄漏或提前释放 | 独立进程监督及许可账本 | M4、M8、故障注入 |
| F19 | [P0-前置锁定] | §4.2、T7 | 原模型允许零验证合入 | 初始无证明，仅验证成功赋予合并资格 | M5 |
| F20 | [P0-前置锁定] | 域4/7、T7 | 候选替换后沿用旧验证 | 绑定候选、基线、环境和策略版本 | M5 |
| F21 | [P0-前置锁定] | 域7、T7/T8 | 线性化未关联真实 Git CAS | 将成功引用条件更新定义为线性化点 | M5、Git 实验 |
| F22 | [P0-前置锁定] | 域7、T5/T6/T7 | 长任务饥饿及预算耗尽卡死 | 队列顺序、绝对期限、有界重验证 | M5、TLC |
| F23 | [P0-前置锁定] | 域8、T8 | WAL 无法单独保证外部恰好一次 | 效果账本、Intent、Committed、Unknown | M6 |
| F24 | [P0-前置锁定] | 域7/8、T7/T8 | Git、OS、工单缺独立恢复语义 | 逐种效果定义切点与对账证据 | M6、M8、故障注入 |
| F25 | [P0-前置锁定] | 域2/3、T2/T8 | 将心跳失联等同于进程死亡 | 怀疑、确认、撤销或物理隔离 | M2 |
| F26 | [P0-前置锁定] | 域9、T9 | 投影可产生副作用或阻塞内核 | 限制可见能力、异步隔离与错误处理 | M7、proptest |
| F27 | [P0-前置锁定] | 域9、T9 | Snapshot/Delta 缺前缀一致性 | 游标区间、重复处理与缺口恢复 | M7、proptest |
| F28 | [P0-前置锁定] | §4.2/§5.2 | Rust 与模型状态跃迁不一致 | 统一语义状态及抽象映射 | Trace Validation |
| F29 | [P0-前置锁定] | §5.2、T2/T7 | 公开字段允许伪造状态 | 私有构造、验证证明与受控跃迁 | 编译失败测试 |
| F30 | [P0-前置锁定] | §5.1/§5.2、T4 | Move 无法保证逻辑一次性 | 收紧签发边界和持久化条件消费 | Kani、M3 |
| F31 | [P0-前置锁定] | §5.2、T4 | 动作摘要缺规范化及可信生成 | 版本化动作输入和最终资源重验证 | proptest、Kani |
| F32 | [P0-前置锁定] | 域8、T4/T7/T8 | 重放可能构造未验证运行时权能 | 分层恢复、资源对账、重新验证 | M6、重放测试 |
| F33 | [P0-前置锁定] | 域3、§5.2 | 事件跨轮次串帧、乱序与重复 | Attempt epoch、turn、来源序号与因果 ID | M8、流事件测试 |
| F34 | [P0-前置锁定] | §5.2、T2/T6/T8 | Drop 无法承担异步清理 | 独立监督者和持久回收协议 | 取消及崩溃注入 |
| F35 | [P0-前置锁定] | 域8、§5.2 | 信封缺幂等、因果与状态版本 | 类型化事件、事务身份、版本前置条件 | Trace Validation |
| A01～A14 | [P0-前置锁定] | §4～6 | 多项环境假设无法由内核直接保证 | 能力边界、故障状态、条件性定理 | 平台试验及模型组合 |
| P01～P02 | [P0-前置锁定] | 域5、T4 | 权限与审批缺可执行证明对象 | 权限格、令牌匹配、一次性消费 | Kani、编译失败测试 |
| V01～V03 | [P0-前置锁定] | §4/§5 | 模型与实现缺持续一致性检查 | 规范运行迹、抽象映射与 CI 门禁 | Quint、Apalache、TLC |
| S01～S04 | [P0-前置锁定] | §4.1/§4.2 | 核心性质及公平性定义不完整 | 双层状态、正交资源状态、时序公式 | M1～M8 |

### 9.2 P1 — 当前预留最小协议锚点

| 编号 | 分级 | 影响章节/定理 | 问题摘要 | 最小修订方案 | 验证方式 |
|---|---|---|---|---|---|
| H01 | [P1-预留锚点] | 域3、§5.2 | 文字声明六类事件，Rust 实际七类 | 统一事件注册表及协议版本，包含限流事件 | Schema 完整性测试 |
| H02 | [P1-预留锚点] | 域3、§6 | 不同 CLI 的热注入与取消语义不同 | 声明轮次关联、Steer 回执及取消能力 | 握手兼容性测试 |
| H03 | [P1-预留锚点] | 域1、T1/T8 | 连接器能力差异 | 声明幂等、结果查询及条件更新能力 | 连接器契约测试 |
| H04 | [P1-预留锚点] | 域6 | 不同提供方预算与限流计量差异 | 预留成本单位、限流作用域、建议重试时间 | 适配器属性测试 |
| H05 | [P1-预留锚点] | 域8/9、§7.1 | `parent_span_id` 缺少自身 span 与完整因果关系 | 增加关联及追踪身份 | Trace 完整性测试 |
| H06 | [P1-预留锚点] | 域1/9、§7.1 | DAG 视图引用未定义的信封 dependencies | 通过版本化依赖变更事件提供数据 | 投影重放测试 |
| H07 | [P1-预留锚点] | 域4/7 | 验证证据可能来自不同执行环境 | 预留验证环境与证据类型身份 | 证据兼容性测试 |
| H08 | [P1-预留锚点] | 域9 | 未来投影实现的游标和版本兼容 | 预留 projector ID、版本与快照恢复协议 | 兼容性测试 |

### 9.3 P2 — 仅允许后置扩展

| 编号 | 分级 | 影响章节/定理 | 问题摘要 | 最小修订方案 | 验证方式 |
|---|---|---|---|---|---|
| X01 | [P2-后置扩展] | 域1、§6 | 各工单平台字段及工作流差异 | 进程外连接器实现 | 插件契约测试 |
| X02 | [P2-后置扩展] | 域3 | CLI 特定错误文本和解析规则 | Driver/Handler 适配器实现 | 录制流回放 |
| X03 | [P2-后置扩展] | 域6 | 提供方专属退避与额度优化算法 | 在已锁定的上限内实现策略插件 | 属性测试 |
| X04 | [P2-后置扩展] | 域9、§7 | 看板、泳道、关系图及其他监控视图 | 独立 ViewProjector | 前缀折叠测试 |
| X05 | [P2-后置扩展] | 域4/7 | 更复杂的验收分析及测试报告展示 | 外部验证器与只读报告投影 | 插件兼容性测试 |
| X06 | [P2-后置扩展] | §4.1 T3 | 更一般规模的递归结构数学证明 | 独立 Lean 等证明工程 | 后续独立证明 |
| X07 | [P2-后置扩展] | 域9、§7 | Trace 图形化对比与性能诊断 | 外部分析工具 | 样本轨迹回放 |

---

## 10. 最终裁决

### 10.1 [P0-前置锁定] v2.0 最小冻结条件

当前规约至少需要完成以下八项语义修订。

1. **双层任务模型**  
   明确 WorkItem、Attempt、依赖成功、唯一赢家、失败传播及派生边界。

2. **物理资源与逻辑资源分离**  
   引入工作树代际、真实进程身份、写入撤销、重载许可账本及安全 GC。

3. **授权与执行分离**  
   审批绑定请求、代际、真实动作和当前策略。令牌消费原子创建效果意图。

4. **验证与合并分离**  
   初始验证资格为空，真实验收产生不可伪造的候选证明，引用条件更新具有明确线性化点。

5. **预算与活性闭环**  
   所有可重复路径均有有限预算、独立期限或明确退出动作。人工待决具有可查询的持久事实。

6. **崩溃恢复与外部效果对账**  
   明确 `Intent / Dispatching / Committed / FailedProven / Unknown`，禁止对不确定的不可逆效果盲目重试。

7. **Rust 与模型统一契约**  
   收紧 Typestate 构造边界，统一审批后继、异步事件代际和恢复重建路径。

8. **可证伪的 Phase 0 门禁**  
   每个定理具有明确公式、可达见证、反向变异、检查边界和实现运行迹映射。

### 10.2 当前不能签署的结论

| 结论 | 审计状态 |
|---|---|
| §4.2 可直接完整检验九大定理 | 不成立 |
| 现有三个不变量足以保证核心安全 | 已有直接反例 |
| 未经验证的候选无法合入 | 已有五步直接反例 |
| 权限与审批不可绕过 | 缺少完整执行边界及持久化消费语义 |
| 父子委派与重负载调度无死锁 | 缺少完整模型，补充模型存在反例 |
| WAL 重放可以独立保证外部恰好一次 | 一般条件下不成立 |
| Rust Typestate 已禁止伪造状态 | 公开字段允许直接构造 |
| 无静默黑洞已经获得活性证明 | 缺少时序规约、公平性与关键故障动作 |
| Phase 0 当前满足准出要求 | 未满足 |

**最终建议：暂缓 v2.0 冻结与业务编码。优先收敛 T2、T4、T7、T8 的资源、授权、验证与恢复语义，同时补全 T1、T5、T6 的跨任务进展约束。完成上述 P0 修订并通过具备反例发现能力的 Phase 0 门禁后，再进入业务实现。**