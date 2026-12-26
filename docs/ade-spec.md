# 轻量级多 Agent 协作研发环境（ADE）完整系统架构与形式化验证规约

**文档版本**：v2.0（双模型盲测收敛冻结版）  
**修订谱系**：`docs/ade-spec.md` v1.0 → 独立盲测评审（[reviews/opus-5.6.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/opus-5.6.md)、[reviews/astra-6.3.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/astra-6.3.md)）→ 交叉收敛裁决（[reviews/synthesis.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/synthesis.md)）→ 人类维护者拍板冻结（2026-12-26）  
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
4. **权责归属**：人类程序员是唯一担责主体。外部平台令牌不注入 Bot 进程；高危副作用只能由 Bot 提交动作意图，**经认证的人类仲裁通道**（或有效 `ScopedGrant`）授权后，由内核从冻结内容代执行，并写入两阶段效果账本。
5. **阻塞代价（v2.0 修正）**：**废弃“零损耗序列化挂起黑盒 CLI 进程内工具调用”的不实假设**。改用**回合边界冻结 + 内核代执行 `ActionManifest`**：触发需审批动作时，内核立即向 CLI 返回受理号并要求结束当前回合，随即释放执行槽位；批准后由内核从冻结 `tree_oid` 物化只读副本代执行，结果在下一回合注入。

## 2.2 三种标准协作拓扑（约束加固）

- **拓扑 A：Spec-First 异构流水线（Pipeline）**：规划 Bot 产出 `Plan Artifact`（继承上游最低信任级别）→（可选人类拍板）→ 编码 Bot 绑定独立隔离工作区产出变更集 → **内核在无凭据沙箱中亲自执行验证并构造 `VerifiedCandidate`** → 审查 Bot 只读评审（结论仅作参考，不替代验证门禁）→ 合并队列条件更新推进目标引用。
- **拓扑 B：父子层级委派树（Hierarchical Delegation）**：主控 Bot 派生子任务须满足四条硬约束：① 无环父指针（发布后不可改写）；② 深度 `depth ≤ D_max`；③ 根工单**总派生预算 `TotalSpawns(root) ≤ InitialSpawnBudget(root)`**（原子扣减，不可通过新建 Attempt 重置）；④ 有效权限**实时与父级求交** `EffectiveCap(child) = LocalCap ⊓ EffectiveCap(parent) ⊓ ResourceBound`。父任务进入 `WaitingChildren` 时必须释放执行槽位，严禁持槽等待。
- **拓扑 C：同题多开竞速（Best-of-N Racing）**：同一 `WorkItem` 在目标 `(RepoId, TargetRef)` 下最多允许一个赢家 `winner_attempt_id` 被采纳。选定赢家、撤销其他候选合并资格及持久化选择结果须构成原子条件更新；禁止双重合入，对已分发的不可逆副作用按 T8 对账。自动择优评分器外置为 `[P2-后置扩展]`。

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
- **租约主体、物理身份与安全 GC `[P0-前置锁定]`**：
  - 租约绑定 `Lease { repo_id, workspace_id, physical_identity, holder: Principal, generation, epoch }`，其中 `Principal = Human(UserId) | Attempt(AttemptId) | Kernel | Connector(ConnectorId)`。
  - 人类点击“在外部编辑器中打开”显式区分**只读查看**与**回合边界接管**；归还时生成 `HumanEdit` 交付物并注入下一回合。每回合边界比对工作树 `tree_oid`，无主变动发出 `ForeignWriteDetected` 并使受影响的待批证据失效。
  - 工作空间完整状态：`Absent | Provisioning | Idle | Leased | Revoking | Retained | Reclaiming | Deleting | Quarantined`。`Revoking`/`Reclaiming`/`Deleting`/`Quarantined` 态禁止重新授权。
  - **GC 安全铁律**：终态且 `active_lease_count == 0` 且确认无存活/待定物理写者，**GC 前必须把含未跟踪文件的现场快照写入内核私有引用（失败即禁删）**；进入 `Deleting` 时原子冻结 `generation` 与物理对象身份防重用竞态。Windows 遇编辑器/杀软占句柄时先原子改名入隔离区（`Reclaiming`）再退避重试，完成前禁止复用 `workspace_id`。
- **锁收窄、监听降级、环境供给与磁盘水位 `[P1-预留锚点]`**：
  - 仓库锁细化为 `GitOpClass { SharedMeta, WorktreeLocal, ReadOnly }`；只读命令强制 `--no-optional-locks`，禁用自动 `gc`，对外部 Git 客户端导致的瞬时锁忙做有界重试。
  - **`notify` 降级为“脏提示”**：排除依赖目录与真实 Git 元数据目录，溢出即标脏全量扫描；权威快照以临时索引生成的 `tree_oid` 为准。
  - **外置 `WorkspaceProvisioner` + `ProvisionReceipt`**：包管理器缓存、端口段、`COMPOSE_PROJECT_NAME`、短路径 socket（规避 macOS 104B / Linux 108B 上限）与数据库隔离交由外置供给器执行，**严禁共享可写构建产物（如 Cargo `target/`），pnpm/uv 使用 clone/copy 导入防硬链接交叉污染**。
  - 预留磁盘低/危急水位策略（低水位停建新工作区、危急水位停全部运行中 Attempt）。

### 域 6：配额预算、并发信号量与熔断域（Budget, Quota & Circuit Breaker Domain）

- **多维单调预算与总派生上限 `[P0-前置锁定]`**：
  - 单次 `Attempt` 绑定 `max_turns`、`max_consecutive_failures`、`active_wall_timeout_ms`（**仅累计活跃执行时间，扣除人类等待与冷却时长**）、可选 Token 成本上限、`max_cooldown_retries` 与**绝对冷却期限**（防止持续 429 在 `Executing ↔ Cooldown` 无限震荡）。
  - 根工单绑定 `InitialSpawnBudget`，子任务派生与预算划扣原子发生。预算耗尽必须转入 `WaitingHuman` 并推送收件箱，严禁静默卡死。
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
- **带代际与轮次的封闭事件信封 `[P0-前置锁定]`**：
  - 统一修正 v1.0 “文字 6 类 vs Rust 7 类”矛盾，`ActorEvent` 正式包含 **7 类封闭代数事件**：`PlanProposed`、`ProgressUpdated`、`ArtifactEmitted`、`CapabilityRequested`、`ClarificationNeeded`、`RateLimitedOrOffline`、`TurnTerminated`。
  - `ActorHandler::poll_domain_event()` 必须返回 `ActorEventEnvelope`，携带 `(attempt_id, attempt_epoch, turn_id, driver_instance_id, source_seq, caused_by_command, applied_command_seq)`。仅接受匹配当前 `(epoch, turn_id, driver_instance_id)` 且满足去重/顺序要求的帧；旧轮次迟到帧一律拒收。无法可靠关联轮次的黑盒 CLI 须以独立进程实例绑定单轮。
- **长会话挂起恢复 `[P1-预留锚点]`**：
  - 记录 `SessionRef { harness, cli_version, session_id, last_turn }`。恢复按顺序降级：① 原生会话恢复 → ② 基于规格、最新 Diff 与未决评论冷启动新会话 → ③ 转人工。认证过期归为 `AuthExpired`，不计入失败预算。

### 域 4：交付物与共享黑板域（Artifact & Blackboard Domain）

- **不可覆盖条件发布与信任传播 `[P0-前置锁定]`**：
  - 区分逻辑引用 `ArtifactRef { id, version, content_hash }` 与内容对象 `content_id`。发布采用带 `expected_parent` 的不可覆盖原子插入：同引用同内容幂等确认，同引用异内容返回冲突。
  - 每个 Artifact 由**内核计算并持久化** `producer: Principal`、`derived_from: Vec<ArtifactRef>`、`trust: TrustLevel`（`TrustedKernel | HumanAuthored | InternalDerived | UntrustedExternal`）。派生信任度取全部输入的最低值；**受 `UntrustedExternal` 影响的 Attempt 严禁 `AutoAllow` 出网、依赖安装与受保护路径写入**。
- **墓碑删除与补丁禁改写铁律 `[P0-前置锁定]`**：
  - 允许带审计记录的墓碑删除以清理误入密钥或超额空间；T3 收敛为“对象存在期间内容映射恒定不变”。
  - **补丁类 Artifact 严禁脱敏改写**：检测命中敏感特征时执行“隔离并上报收件箱”，绝不将代码文本替换为 `[REDACTED]` 破坏补丁可用性。

### 域 7：分支集成与合并队列域（Integration & Merge Queue Domain）

- **强制内核沙箱验证与四值结果 `[P0-前置锁定]`**：
  - **废除任何零验证合入路径**：每次合入（无论目标分支是否前进）必须经由内核在**无凭据、默认断网、不挂载 Bot 可写缓存**的沙箱中亲自执行验证。验证命令取自目标分支基线或仓库外配置，严禁取自候选变更。
  - 验证结果采用四值枚举 `VerifyOutcome = Passed | Failed | Flaky | InfraError`。仅 `Passed` 可由合并仲裁器构造私有字段 `VerifiedCandidate { repo, target_ref, base_oid, head_oid, tree_oid, recipe_hash, policy_revision, verification_env_id, evidence_ref }`；`Flaky` 与 `InfraError` **禁止自动唤醒 Bot 改代码**。用例数减少、新增 `skip` 或测试配置变动强制人工审阅。
  - Bot 自行产出的 `TestReport Artifact` 与审查 Bot 结论仅作辅助参考，不赋予合并资格。
- **CAS 线性化、防饿死与扩展锚点 `[P0-前置锁定]` / `[P1-预留锚点]`**：
  - 明确权威引用（远端为权威时须远端条件更新成功方可记 `Integrated`）。合并线性化点为权威引用条件更新成功瞬间，满足 `old_oid == HEAD_pre(target_ref) == proof.base_oid` 且 `new_oid == proof.candidate_oid`（候选/基线/策略/环境任一变更即失效）。
  - 按 `(RepoId, TargetRef)` 维护串行合并队列：**队首持有集成权**直至成功、失败或超期（禁止后到短候选无限超车）；重验消耗**独立集成预算**与绝对期限，耗尽转入 `WaitingHuman(ReverifyExhausted | MergeConflict)`。
  - `[P1-预留锚点]` 预留 `IntegrationBackend`（本地引用 / 托管平台 PR 与合并队列）、`batch_id`/`speculative_base`（投机批处理后置）及 `verify_retry_budget`/`baseline_rerun_ref`（自动基线对照复跑后置）。

## 平面三：治理、持久化与可观测面（Governance, Persistence & Observability Plane）

### 域 5：策略、权限门禁、凭证隔离与裁决认证域（Policy, StopGate, Secret Broker & Auth Domain）

- **能力原子权限格与实时父子棘轮 `[P0-前置锁定]`**：
  - 以完整授权原子 `U = {(operation, resource_scope, constraints)}`（禁止工具/路径/网络各自独立求交后取笛卡尔积）构建幂集格 `CapSet = 𝒫(U)`，满足 `⊑ = ⊆`、`⊓ = ∩`、`⊔ = ∪`、`⊥ = ∅`、`⊤ = U`。
  - 实时有效权限定义为：`EffectiveCap(root, t) = LocalCap(root, t) ⊓ HostMaximum(t)`；`EffectiveCap(child, t) = LocalCap(child, t) ⊓ EffectiveCap(parent(child), t) ⊓ ResourceBound(child, t)`。父级收紧时子级立即受新父级约束，消除“旧子权限越界”。
  - L1 单调棘轮允许运行期收紧；**Bot 发起的收紧仅作用于自身及其子树**，防止被注入 Bot 收紧全局规则造成 DoS。
- **Phase 1 原生 L0 三分授权模型（激进探索拍板）`[P0-前置锁定]`**：
  1. **`OneShotApproval`**：Bot 仅提交意图，内核解析生成带域分隔规范编码的 `ActionManifest`（绑定 `request_id`、`attempt_id`、`lease_epoch`、真实可执行文件及哈希、`argv`、相对 `cwd`、`env_hash`、`tree_oid`、目标资源及 `expected_old`、`policy_revision`），由 `ade-policy` 独立计算风险等级（废弃 Bot 自报风险与摘要）。批准签发一次性 `ApprovalToken`，消费与创建效果 `Intent` 同事务原子提交；执行不经 Shell 拼接。
  2. **`ScopedGrant`（Phase 1 默认启用）**：人类签名限域授权 `{ grant_id, action_class, target_pattern, max_uses, expires_at, policy_revision, issued_by }`，适用于常规工单回写与非受保护分支推送（如 `ade/*`），缓解审批疲劳；**硬编码禁止覆盖**：受保护分支、策略放宽、受保护路径、凭据/沙箱放宽、破坏性删除与未知外部写操作。每次扣减仍与 `EffectIntent` 原子落盘并留痕。
  3. **`AmendPolicy`**：持续放宽策略须提供完整 L0 证明义务（`old_revision` 匹配、`delta = Cap_after \ Cap_before`、`scope` 覆盖、`Cap_after ⊆ HostMaximum`、不违反宿主隔离边界），且要求 OS 级人类在场确认（如 Touch ID / Windows Hello）。
- **受保护路径集与防持久化劫持 `[P0-前置锁定]`**：
  - 定义受保护路径集（`.claude/**`、`.mcp.json`、`.vscode/**`、`.github/workflows/**`、`.husky/**`、`.gitattributes`、`.gitmodules` 及仓库验证命令定义文件）。命中变更必须单独审阅，不得随普通 Diff 混批通过；CLI 启动时项目级配置只读取目标分支基线，打开外部编辑器前提示受保护路径变更并隔离信任目录。
- **裁决通道独立认证与零信任凭据 `[P0-前置锁定]`**：
  - **物理/逻辑分离查询通道与裁决通道**：裁决入口强制独立会话密钥（仅经 Tauri IPC 或继承 FD 交给受信任前端），严格校验 `Host` 与 `Origin`，Bot 沙箱默认禁连内核端口（防同 UID 伪造与 DNS 重绑定）。所有裁决记录 `principal` 与认证方式。
  - **零信任凭据**：连接器令牌经 stdin 或句柄传递（禁用环境变量，防 `/proc/<pid>/environ`）；前端 CSP 严禁加载远程资源（防 Markdown 图片外传）；WAL 仅允许落盘结构化事实字段（禁原样永久存原始字节流）；脱敏规则包外置（预留 `redaction_ruleset_id`，`[P2-后置扩展]`），定位为事后兜底而非安全边界。

### 域 8：人类仲裁、两阶段效果账本与版本化 WAL 域（Human Arbiter, Effect Ledger & Versioned WAL Domain）

- **仲裁闭环与统一收件箱 `[P0-前置锁定]` / `[P1-预留锚点]`**：
  - 完整定义四类人工裁决后继：`Approve`（按 `OneShotApproval` / `AmendPolicy`）、`CommentAndReject`（附批注使原待批失效并回流 `Executing` 或转 `Failed`）、`Steer`（使原待批失效并递增 `command_seq`；CLI 不支持热注入时排队至下回合且界面明示“未送达”）、`Abort`（进入 `Cancelling` 经确认回收后转 `Cancelled`）。规格漂移同样使原待批失效。
  - `[P1-预留锚点]` 统一使用 `AttentionRequired { reason, dedupe_key, blocking }` 将审批、澄清、依赖失败、预算耗尽、冷却超限、合并冲突、规格漂移、`Flaky`/`InfraError` 与恢复 `Unknown` 全部投递至收件箱。
- **两阶段外部效果账本 `[P0-前置锁定]`**：
  - 承认 SQLite、Git 与外部 SaaS 之间无跨系统原子事务，放弃“WAL 重放即恰好一次”假设，引入显式效果状态机：
    `EffectPhase = Intent | Dispatching | Committed | FailedProven | Unknown | CancelledBeforeDispatch`
  - **标准协议**：`Tx1`（校验权限/代际/审批 → 原子消费 `ApprovalToken` 或扣减 `ScopedGrant` → 写入不可变 `EffectRecord(Intent)`）→ `Tx2`（切为 `Dispatching`）→ 执行外部 IO → `Tx3`（凭可靠回执写 `Committed` 或 `FailedProven`）。**WAL 追加失败立即停止一切副作用**。
  - **崩溃恢复**：`Intent` 未分发可重检调度；`Dispatching` / `Unknown` 先执行目标状态探测/对账，**无法证实结果时锁定为 `Unknown` 并上报收件箱，严禁盲目重试**。
- **版本化事件信封与 4 阶段受控重建 `[P0-前置锁定]`**：
  - `EventEnvelope` 必填：`schema_version`、`event_id`、`seq_id`、`command_id`、`causation_id`、`transaction_id`、`span_id`、`parent_span_id`、`principal`、`repo_id`、`target_ref`、`timestamp_ms`、`state_revision_from/to`、`payload`；`work_item_id` 与 `attempt_id` 改为可选以承载系统级事件；预留 `correlation_id` 与版本化依赖变更事件（`[P1-预留锚点]`）。
  - **4 阶段 WAL 恢复管线**：`SerializedEvent → ValidatedHistoricalEvent → ReplayedLogicalState → ReconcileExternalResources → RevalidatedRuntimeState`。严禁 `Upcaster` 用默认值补造审批令牌、租约或 `VerifiedCandidate`；遇到未知安全相关事件阻止聚合恢复执行并上报收件箱。
  - `[P1-预留锚点]` 预留 WAL 空间余量、日志归档与投影快照断点。

### 域 9：只读投影与多视图可观测域（Read Projection & Observability Domain）

- **纯函数非干扰与非阻塞投递 `[P0-前置锁定]`**：
  - `ViewProjector` 仅接收不可变事件与只读 Artifact，严禁持有可写内核句柄、依赖墙钟/随机数或执行外部 I/O。写平面提交**严禁等待慢消费者**。
- **统一前缀游标语义 `[P0-前置锁定]`**：
  - Snapshot 与 Delta 批次绑定 `(projector_version, from_cursor_exclusive, to_cursor_inclusive)`；满足 `F(Snapshot(k), L[k+1..n]) = F(Init, L[1..n])`。过滤未产出 UI 变化的事件仍须推进水位；重复区间幂等跳过；出现缺口自动回退快照加尾部补齐。
  - `[P1-预留锚点]` 预留 `projector_id` / `projector_version` 兼容性协议；多视图 UI 矩阵与诊断工具外置（`[P2-后置扩展]`）。

---

# 四、动工前形式化验证规约体系

采用**显式假设-保证组合验证（Assume-Guarantee Reasoning）**，主线工具栈收敛为 **Quint + TLC + Kani + `proptest` + `trybuild`**（Lean 4 与 Apalache 均降级为 `[P2-后置扩展]`，不作为 Phase 0 强制依赖）。

## 4.1 修订后的九大核心定理清单（T1~T9）

> 表格单元格内禁止使用未转义竖线字符，集合基数统一写作 `Cardinality(...)`。

| 编号 | 归属域 | 定理名称 | 性质类别 | 形式化命题（明确拆分条件与保证） | 验证载体 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **T1** | 域 1 | 双层 DAG 守卫、唯一赢家与条件回写幂等 | Safety & Idempotency | `Executing(a) ⇒ (∀d ∈ Deps(Owner(a)): Work[d].state = Succeeded) ∧ a.spec_rev = Work[Owner(a)].accepted_rev`；`Cardinality({a ∈ Attempts(w): Accepted(a)}) ≤ 1`；同一 `operation_id` 携带一致参数与 `expected_remote_revision` 重试至多产生一次远端变更（异参拒绝、版本漂移报 `Conflict`）。 | Quint（M1）+ `proptest` |
| **T2** | 域 2 | 物理排他写、代际防脑裂与安全 GC | Mutual Exclusion | `∀x: Cardinality(LogicalOwners(x)) ≤ 1`；在隔离前提 `A03/A04` 下 `∀x: Cardinality(PhysicalWriters(x)) ≤ 1`；`Grant(x, g_new) ⇒ g_new > PrevGen(x)`；`State(x) ∈ {Revoking, Reclaiming, Deleting, Quarantined} ⇒ ¬CanGrant(x)`；`State(x) = Deleting ⇒ NoLease(x) ∧ NoLiveWriter(x) ∧ SnapshotBackedUp(x) ∧ EligibleForGC(x)`。 | Quint/TLC（M2）+ 故障注入 |
| **T3** | 域 4 | 交付物版本不可覆盖与派生总预算有界 | Consistency & Boundedness | 存在期内 `Published(r) ⇒ □(ContentOf(r) = PublishedContent(r))`（允许带审计墓碑删除）；`∀a: a ∉ Ancestors(a) ∧ depth(a) ≤ D_max`；`∀root: TotalSpawns(root) ≤ InitialSpawnBudget(root)`。 | Quint（M1）+ Kani/`proptest` |
| **T4** | 域 5 | 必要授权、权限格单调棘轮与 L0 边界 | Authorization Safety | 任何内核受控高危动作 `Exec(a)` 必先原子消费唯一匹配的 `ApprovalToken` 或扣减未越界 `ScopedGrant` 并写入 `EffectIntent`（**必要非充分**；对黑盒 CLI 内部旁路抵抗条件性依赖 Tier 1+ 沙箱 `A01/A04`）；无 `AmendPolicy` 时 `EffectiveCap(a, t+1) ⊑ EffectiveCap(a, t)` 且恒满足 `EffectiveCap(child, t) ⊑ EffectiveCap(parent, t)`。 | Quint/TLC（M3）+ Kani + `trybuild` |
| **T5** | 域 1/3/6/7/8 | 周期响应活性与无静默黑洞 | Conditional Liveness (`□◇`) | 在弱公平调度、有限超时与 `A14` 边界下，对每个已准入周期：`Admitted(w, g) ~> Terminal(w, g) ∨ VisibleAtRootInbox(w, g)`；且 `MergeEnqueued(a) ~> Integrated(a) ∨ Failed(a) ∨ Cancelled(a) ∨ MergeDecisionVisible(a)`。不假设人类必批或远端永不失败。 | TLC（M1/M2/M4 弱公平性） |
| **T6** | 域 6 | 内核重负载有界、槽位释放与无循环等待 | Boundedness & Deadlock-Freedom | 多维预算恒非负且所有重试环严格受上限/绝对期限约束；`WaitingChildren ∨ WaitingHuman ∨ Cooldown ⇒ ¬HoldsExecutionSlot`；资源严格按 `WorkspaceLease < HeavyPermit` 获取；`Cardinality(ReservedOrLiveHeavy) ≤ K` 且仅 `ConfirmedStopped` 可释放许可。 | Quint/TLC（M2）+ Kani |
| **T7** | 域 7 | 真实验证绑定与权威引用 CAS 线性化 | Linearizability | `MergeCommit(e) ⇒ e.old_oid = HEAD_pre(e.target_ref) ∧ e.new_oid = e.proof.candidate_oid ∧ e.proof.base_oid = e.old_oid ∧ e.proof.tree_oid = TreeOf(e.new_oid) ∧ e.proof.outcome = Passed ∧ e.proof.policy_rev = RequiredPolicy(e) ∧ HEAD_post(e.target_ref) = e.new_oid`。 | Quint/TLC（M4）+ Git 实验 |
| **T8** | 域 8 | 两阶段效果对账与有条件崩溃恢复 | Crash Fault Tolerance | 任意注入 `HostCrash` 后重建：不重用未确认停止资源（`OldWriterStoppedOrQuarantined`）；`Dispatching`/`Unknown` 先探测对账，禁止把 `Unknown` 自动转为 `FailedProven` 重试；稳定恢复窗口下 `PendingRecovery ~> Recovered ∨ Quarantined ∨ VisibleManualDecision`。 | TLC（M2/M3/M5）+ 故障注入 |
| **T9** | 域 9 | 读写平面非干扰与前缀游标折叠确定性 | Non-Interference & Determinism | 投影执行/慢消费不改变控制状态且不阻塞写面；`∀0 ≤ k ≤ n: Fold(Snapshot(k), L[k+1..n]) = Fold(Init, L[1..n])`（绑定 `projector_version` 与 `(from_exclusive, to_inclusive]`）。 | Quint（M4）+ `proptest` |

## 4.2 Assume-Guarantee 环境假设矩阵（A01~A15）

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

## 4.3 修订后核心状态集与可执行 Quint 蓝本

### 核心状态集合（Model 层语义真值）

- **`WorkState`（8 态）**：`Blocked | Runnable | Running | WaitingHuman | IntegrationPending | Succeeded | Failed | Cancelled`
- **`AttemptState`（13 态）**：`Queued | Executing | WaitingChildren | WaitingHuman | Cooldown | Verifying | ReadyToMerge | Integrating | Cancelling | Recovering | Integrated | Failed | Cancelled`
- **正交子状态**：
  - `WaitReason = Approval | Clarification | DependencyFailure | BudgetExhausted | RateLimitExhausted | MergeConflict | ReverifyExhausted | ExternalSpecDrift | RecoveryUnknown | FlakyOrInfra | AuthExpired`
  - `VerifyOutcome = None | Pending | Passed | Failed | Flaky | InfraError | Invalidated`
  - `ProcessState = Absent | Starting | Running | Stopping | Stopped | Unknown`
  - `WorkspaceState = Absent | Provisioning | Idle | Leased | Revoking | Retained | Reclaiming | Deleting | Quarantined`
  - `EffectPhase = Intent | Dispatching | Committed | FailedProven | Unknown | CancelledBeforeDispatch`

> Rust 层无需为 `13 × 6` 组合全量构建泛型 Typestate，仅对 4 类核心凭证实施强 Typestate 约束（见 §5.2）。

### 修正版核心 Quint 蓝本（含 `init` / `step` / 真实不变量 / 无零验证合入）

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
    policy_revision: u64,
}

/// 私有字段 + 无 Clone/Copy/Deserialize；仅 ade-policy::arbiter 在认证人类裁决后签发
#[must_use]
pub struct ApprovalToken {
    token_id: u64,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    request_id: RequestId,
    manifest_digest: [u8; 32],
    fence: u64,
    policy_revision: u64,
    expires_at_ms: u64,
    _private: (),
}

/// Phase 1 原生限域授权；硬编码拒绝覆盖受保护分支、策略放宽、受保护路径与沙箱/凭据弱化
pub struct ScopedGrant {
    grant_id: u64,
    action_class: GrantableActionClass,
    target_pattern: String,
    remaining_uses: u32,
    expires_at_ms: u64,
    policy_revision: u64,
    issued_by: Principal,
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
    policy_revision: u64,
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

### 受控 4 阶段 WAL 恢复与 Kani / `trybuild` 义务
- **WAL 恢复管线**：`SerializedEvent → ValidatedHistoricalEvent → ReplayedLogicalState → ReconcileExternalResources → RevalidatedRuntimeState`。历史事件绝不直接产出活跃 `ExclusiveWorktreeLease`、未消费 `ApprovalToken` 或 `VerifiedCandidate`；缺证据时强制转入 `Recovering` / `NeedsRevalidation` / `Unknown`。
- **Kani 验证**：`CapSet` 全部格公理、父权限收紧后子权限实时求交不变式（回归原 671 组反例）、`ApprovalToken` 精确绑定与单次消费、多维预算算术非负边界。
- **`trybuild` 负向编译测试**：拦截从模块外直接构造 `AttemptMachine` / 4 类凭证、重复 Move 消费 `ApprovalToken`、序列化绕过 `VerifiedCandidate` 等全部行为。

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

- **优雅降级铁律**：若配置为处理 `UntrustedExternal` 工单但当前环境仅为 Tier 0，内核默认拒绝自动放行所有写/网/工具操作，并提示一键挂载 Tier 1 轻量插件或切换 Tier 2 中继。

## 6.3 零信任凭据隔离与裁决通道安全

- **连接器密钥零环境变量**：GitHub/Linear/Jira 令牌经 stdin 或匿名句柄注入连接器，绝不写入子进程环境变量（按平台保留最小 `env_clear()` 白名单，如 Windows 必留 `SystemRoot`/`PATHEXT`/`TEMP`/`APPDATA`）。
- **前端防外传**：只读 Markdown/Diff 预览配置严格 CSP，默认禁止加载外部图片、脚本与字体 URL。
- **裁决通道隔离**：查询流（只读 WS）与裁决通道（IPC / 带会话密钥的认证通道）分离，强制校验 `Host`/`Origin`，Bot 沙箱禁止访问内核端口；门禁放宽（`AmendPolicy`）要求系统级在场确认。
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

---

# 八、开源组件选型、Phase 0 形式化验证门禁与分阶段路线图

## 8.1 开源组件拼装清单

- **形式化验证层（Phase 0 主线）**：`Quint`（状态机建模、类型检查、模拟与不变量校验）、`TLC`（小规模完整可达图、死锁与弱公平活性检验，需 Java Runtime）、`Kani`（`ade-policy` 权限格/棘轮/令牌绑定符号验证）、`proptest`（属性测试）、`trybuild`（负向编译失败测试）。`Lean 4` 与 `Apalache` 归为 `[P2-后置扩展]`。
- **Rust 微内核层**：`tokio`、`sqlx`（SQLite WAL）、`serde`/`serde_json`、`sha2`、`notify`/`notify-debouncer-full`（脏提示）、`windows-sys`/`nix`、`axum`（只读查询与认证分离），可选薄 `Tauri v2` 桌面壳。
- **协议与沙箱层**：`agent-client-protocol (ACP)`、`rmcp`（Rust MCP SDK）、Claude Code/Codex 薄适配器；Tier 1 轻量沙箱（macOS Seatbelt/`srt`、Linux `bwrap`/Landlock、Windows AppContainer/WSL2 轻量插件）与 Tier 2（Docker/Podman/SSH 中继）。

## 8.2 四阶段路线图（先跑通形式化证核，再开发实现）

1. **Phase 0：形式化证核与关键可行性闭环（零业务源码，`crates/` 保持空置）**
   - 按 `specs/README.md` 完成 **4+1 核心模型（M1~M5）** 的 Quint / TLC 验证（涵盖 T1~T9、失败传播、冷却上限、父子槽位/逆序死锁、零验证合入阻断、两阶段崩溃对账与游标等价）。
   - 完成 Trace Validation 精化脚本与反向守卫变异检验（至少 8 条守卫删除必现反例）。
   - 在独立验证夹具中通过 `CapSet` 权限格/实时父子棘轮/令牌绑定 Kani 证明与 4 类凭证 `trybuild` 负向编译测试（不写入 `crates/` 业务代码）。
   - 执行 3 项现实前提实验（Tier 1 轻量沙箱嵌套、独立 `GIT_DIR` 无 Hook 私有集成仓合并、内核代执行 `ActionManifest`）与 `A1~A8` 对抗用例实录。
   - **硬准出门禁**：`G1~G10` 全部绿灯（见 [reviews/synthesis.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/synthesis.md) §5.3）。
2. **Phase 1：全闭环 MVP（含原生 `ScopedGrant` 与可插拔沙箱）**
   - 打通 `GitHub / 本地工单 JSON-RPC 连接器` → `独立 GIT_DIR (CoW/alternates) + 私有集成仓` → `主力 CLI + Tier 0/1 可插拔沙箱` → `L0 三分授权（含 ScopedGrant）+ 认证裁决通道` → `两阶段效果账本 + SQLite WAL` → `极简收件箱 + 只读 Diff + 外部编辑器`。
   - **准出标准**：真实投喂 3~5 个开发工单，常规步骤依托 `ScopedGrant` 高自治完成，受保护路径/受保护分支/越界操作精准冻结，强制杀进程无孤儿双写。
3. **Phase 2：多 Bot 协同、黑板信任传播与串行合并队列**
   - 接入第二种/第三种异构 CLI 适配器，启用完整 CAS 黑板信任传播、队首集成权合并队列（保留验证槽位 + 四值结果 + 基线对照复跑锚点）与 `SessionRef` 三级长挂起恢复。
   - **准出标准**：并行 5+ 工单无冲突破坏、无饿死、无假阴性造假。
4. **Phase 3：生态连接器与外置视图扩展**
   - 挂载 `Linear`/`Jira` 连接器、外置 `WorkspaceProvisioner`、Tier 2 远程/容器沙箱中继、多视图 `ViewProjector` 插件及 P2 分析/跨仓编排器。
   - **准出标准**：新增平台、视图或沙箱插件时，`ade-kernel` 与 `ade-policy` 已验证核心零修改。
