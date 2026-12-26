# ADE 规约交叉收敛与冲突裁决报告（Synthesis → v2.0 修订蓝图）

| 项目 | 内容 |
| :--- | :--- |
| 角色 | 首席架构裁决官（Principal Architect & Formal Systems Chair） |
| 裁决日期 | 2026-12-26 |
| 输入基线 | [AGENTS.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/AGENTS.md)、[docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md)（v1.0）、[reviews/opus-5.6.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/opus-5.6.md)、[reviews/astra-6.3.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/reviews/astra-6.3.md) |
| 总体裁决 | **维持暂缓 v2.0 冻结与业务编码**。先按本清单完成 `[P0-前置锁定]` 规约修订，并通过 **Phase 0a（现实可行性探针）+ Phase 0b（4+1 形式化模型与最小契约证核）** 全部硬门禁后，再准入 Phase 1。 |
| 基线状态 | 本报告仅产出收敛蓝图，**未修改** `docs/ade-spec.md` 与 `crates/`。 |

---

## 1. 高置信共识清单（Cross-Model Consensus）

两份独立盲测报告在零信息共享前提下，收敛到 **11 条跨模型高置信根因**（10 条阻塞内核地基，1 条共同裁减证明工具膨胀）。其中多个红队攻击链与形式化反例击穿的是同一条 v1.0 核心假设。

| 共识编号 | 分级 | 根因摘要 | 击穿的 v1.0 章节 / 定理 | Opus 来源 | Astra 来源 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **C-01** | `[P0-前置锁定]` | **零验证合入与 T7 内容/CAS 缺口**：`acquire_lease` 初始即置 `verified_base = HEAD`，`consume_token_and_exec` 跳过验证直接进 `ReadyToMerge`；验证未绑定内容树/测试策略/权威引用，存在“验证 C1 合入 C2”与伪造报告风险 | §2.2 拓扑 A、§3 域 7、§4.1 T7、§4.2 | `F3`, `A6`, `1.2.2`, `R-05` | `§0.1`（5 步 `[M]` 枚举反例）, `F19`, `F20`, `F21` |
| **C-02** | `[P0-前置锁定]` | **授权边界与执行边界脱节**：风险分级与摘要依赖黑盒 CLI 自报，批准后未冻结实际执行内容（TOCTOU），本地 REST 缺认证易遭自我审批；沙箱为“可选组合”而非强制前置条件，导致 T4 仅约束诚实 Bot | §3 域 3/5/8、§4.1 T4、§5.2、§6.2/6.3 | `A1`, `A4`, `A5`, `1.4.1`, `1.6.2`, `4.6`, `R-01~R-03` | `F07`, `F08`, `F10`, `F30`, `F31`, `A01`, `A04` |
| **C-03** | `[P0-前置锁定]` | **形式化蓝本不可证核、模型-Rust 精化断层与 Typestate/WAL 绕过**：§4.2 缺 `step`/`Next`/`TypeOK`，注释与不变量错位（T4/T7 实为信号量与预算非负），T2 文本截断；`consume_token_and_exec → ReadyToMerge` 与 Rust `resume_with_approval → Executing` 矛盾；公开字段与未受控 WAL 重建可无令牌/无验证构造终态 | §4.1 T2/T4/T7、§4.2、§5.1、§5.2 | `F1`, `F2`, `F4`, `F5`, `F6`, `R-08`, `R-09` | `F00`, `F04`, `F28`, `F29`, `F32`, `V01~V03` |
| **C-04** | `[P0-前置锁定]` | **本地 WAL 无法单独保证外部恰好一次**：在 `WAL append`、`OS exec`、Git 引用推进、外部工单回写之间崩溃时，单纯重放必然面临“重复执行”或“丢失执行”不可区分性；必须引入两阶段外部效果账本与 `Unknown` 安全态 | §3 域 8、§4.1 T8、§5.2 | `§3.1 R-06`, `4.3` | `F23`, `F24`, `A08`, `A11` |
| **C-05** | `[P0-前置锁定]` | **逻辑租约与物理写者脱钩**：`worktree_id` 唯一性无法覆盖 Unix 残留进程、PID 复用、容器脱离进程树、人类编辑器共编、心跳失联脑裂、GC 并发重用与异步 Future Drop 泄漏；`KillRequested` ≠ `ProcessStopped` | §3 域 2/3、§4.1 T2/T8、§6.3 | `1.3.1`, `1.3.2`, `A8`, `4.3`, `4.5`, `R-07` | `F04`, `F18`, `F25`, `F34`, `A03`, `A06`, `A10` |
| **C-06** | `[P0-前置锁定]` | **缺少双层任务模型与唯一赢家约束**：无 `WorkItem` 层级状态机与依赖 `Succeeded` 守卫；Best-of-N 竞速允许两个就绪 Attempt 双重合入；DAG 前置失败或成环会导致下游永久卡死在 `Blocked` | §2.2 拓扑 A/C、§3 域 1/7、§4.1 T1/T5 | `1.1.2`, `1.1.4`, `R-10`, `R-11` | `F01`, `F02`, `F12`, `S01` |
| **C-07** | `[P0-前置锁定]` | **活性闭环缺失（饥饿/震荡/交互死角）**：合并队列无队首集成权与独立重验预算导致饿死/活锁；429 冷却缺重试上限与绝对期限可无限震荡；`Reject`/`Steer`/规格漂移无转移及待批失效规则；收件箱未覆盖全部阻塞原因 | §3 域 6/7/8、§4.1 T5、§7.1 | `1.1.1`, `1.6.3`, `1.6.4`, `R-10`, `R-26` | `F11`, `F13`, `F14`, `F15`, `F22`, `S04` |
| **C-08** | `[P0-前置锁定]` | **黑板版本竞争、外部注入传播与不可逆脱敏缺陷**：`ArtifactRef(id, version)` 缺内容哈希与父版本条件提交；外部工单 Prompt Injection 可经黑板横向污染下游高权限 Bot；确定性正则脱敏不能防分片外传，且改写补丁会损坏代码 | §2.1 推论 1、§3 域 4/5、§4.1 T3、§6.2 | `1.1.3`, `A2`, `R-13`, `R-17` | `F05`, `A12` |
| **C-09** | `[P0-前置锁定]` | **身份、因果序与幂等契约缺口**：隐含单仓单分支；`EventEnvelope` 缺 `span_id`/`repo_id`/`target_ref`/`principal`/状态版本与去重键；`ActorHandler` 缺轮次与代际导致跨轮次串帧；回写幂等键 `hash(工单, 状态, 版本)` 会吞掉状态往返变更且无法防版本覆盖 | §3 域 1/3/8、§4.1 T1、§5.2 | `1.2.1`, `R-15`, `R-25` | `F03`, `F33`, `F35`, `V01`, `H05`, `H06` |
| **C-10** | `[P0-前置锁定]` + `[P1-预留锚点]` | **资源调度边界互补**：父任务占槽等子任务与“租约 ↔ 重载许可”逆序获取会直接死锁，且仅限深度无法限制派生总数（P0）；内核信号量管不到黑盒 CLI 内部构建，需收窄 T6 承诺并给合并队列保留专用槽位（P1） | §2.2 拓扑 B、§3 域 6/7、§4.1 T3/T6 | `1.1.5`, `1.1.6`, `R-19` | `F06`, `F16`, `F17`, `F18` |
| **C-11** | `[P2-后置扩展]` | **Phase 0 剔除 Lean 4 强制依赖**：深度上限与无环约束只需计数器/图检查与 Kani/`proptest`，引入 Lean 4 工程化收益极低且严重拖慢 Phase 0 | §4.1 T3、§8.1 | `R-29` | `§8.3`, `X06` |

### 必须一并纳入的单模型高价值 `[P0-前置锁定]` 补充项

以下条目虽仅由单一模型深入展开，但均经核验命中真实内核缺陷，无冲突且必须合入 v2.0 地基：

- **来自 Opus 的 4 项独有 P0**：
  1. **`A3` / `R-04`（共享 `.git` 元数据与树内 Hook RCE）**：标准 `git worktree` 共享主仓 `.git` 目录，Bot 可写 `core.fsmonitor` / `filter.*` / `.husky/*` 在宿主侧执行代码，并可直接 `update-ref` 绕过合并队列（见 §2 `D-03` 裁决）。
  2. **`A7` / `R-12`（受保护路径集防持久化劫持）**：`.claude`、`.mcp.json`、编辑器配置、CI 定义、Hook 目录与验证脚本需单独审阅，且启动 CLI 时的项目级配置只取自目标分支基线。
  3. **`R-01`（裁决通道独立认证）**：`axum` 本地 REST 与 WebSocket 查询通道必须物理/逻辑分离，强制独立会话认证、`Host`/`Origin` 校验与沙箱禁连内核端口，防 Bot 自我审批及恶意网页 DNS 重绑定。
  4. **`R-16`（Flaky 测试四值结果）**：避免偶发失败触发 Bot 改代码甚至诱导造假（详见 §2 `D-04` 裁决）。
- **来自 Astra 的 3 项独有 P0**：
  1. **`F09` / `P01`（权限格实时父子求交）**：4 原子枚举证实父权限收紧后若继续沿用旧子权限，存在 **671 组输入**破坏 `Perms(Child) ⊆ Perms(Parent)`；必须将有效权限定义为与当前父权限及宿主上限的实时交集，并配 Kani harness。
  2. **`F26` / `F27`（`ViewProjector` 非干扰与游标前缀一致性）**：写平面严禁阻塞在慢消费者通道；增量 Delta 必须携带 `(projector_version, from_cursor_exclusive, to_cursor_inclusive)`，丢失或缺口时回退快照重建。
  3. **`V01~V03`（Rust JSONL 运行迹 ↔ Quint/TLC Trace Validation）**：建立最小侵入的规范化事件映射与 CI 防漂移门禁，防止实现演进后与形式化模型脱节。

---

## 2. 分歧点逐条裁决（Conflict Adjudication）

| 编号 | 议题 | Opus 立场 | Astra 立场 | 最终裁决 | 架构依据与落地契约 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **D-01** | **限域授权 `ScopedGrant` vs 严格 L0 逐次签名** | **引入限域授权**（`1.6.1`, `R-14`）：严格逐次签名会导致每张工单至少 3 次弹窗引发审批疲劳，且与域 7 合入后自动回写自相矛盾 | **严格区分单次授权与策略变更**（`§5.4`, `P02`）：`OneShotEffect` 不扩权，`AmendPolicy` 必须满足完整 L0 证明义务 | **折中融合** | 将 L0 拆为三类正交授权：① `OneShotApproval`（绑定 `ActionManifest` + 消费即原子写 `Intent`）；② `ScopedGrant`（仅限常规工单回写与非受保护分支推送，约束 `action_class + target_pattern + max_uses + expires_at + policy_revision`，**硬编码禁止覆盖受保护分支、门禁放宽、受保护路径与凭据/沙箱放宽**，每次扣减仍原子记录效果 `Intent`）；③ `AmendPolicy`（严格执行 Astra `§5.4` 的 L0 例外证明义务与人类在场确认）。兼顾 Day-2 可用性与 T4 安全性。 |
| **D-02** | **Phase 0 组织方式：8 子模型 + 3 工具 vs 3 项真实 CLI 探针优先** | **先验现实可行性**（`§5` 准出 4）：沙箱、Git 隔离、内核代执行三项决定架构存亡，应先于九大定理完整证明用真实 CLI 验证 | **8 子模型 M1~M8 + Quint/TLC/Apalache 全栈证核**（`§8.2~8.3`）：保证局部与跨域组合无漏洞 | **分阶段串并结合** | 拆为 **Phase 0a（现实可行性探针）**：先用真实 CLI 在目标平台实证 OS 沙箱嵌套、独立 `GIT_DIR` 无 Hook 合并与内核代执行 `ActionManifest`；再进 **Phase 0b（4+1 正交核心模型）**：将 M1~M8 合并收敛为 5 个精简模型，工具栈锁定 **Quint + TLC + Kani + `proptest`**（Apalache 降级为 `[P2-后置扩展]`）。避免在不可行的底层假设上空转建模。 |
| **D-03** | **Attempt Git 隔离：独立 `GIT_DIR` + 私有集成仓 vs 传统 Worktree + 仓库锁** | **放弃共享 `.git` 的标准 Worktree**（`A3`, `R-04`）：每个 Attempt 使用独立 `GIT_DIR`（只读 alternates）+ 内核私有集成仓，只加载内核自有配置 | **保留工作树概念并加固引用 CAS 与外部漂移容错**（`F04`, `F21`, `A05`） | **采纳 Opus `R-04` 叠加 Astra `F04/F21`** | 标准 `git worktree` 共享 `.git/config`、hooks 与 `refs`，无法满足“沙箱内可提交且不可逃逸至宿主”这一基本前提（§6.3 本身自相矛盾）。改为每 Attempt 独立 `GIT_DIR`（只读 alternates 或 `clone --local`/CoW reflink，待人类拍板 §5.4 决策 3）+ 内核私有集成仓（禁 Hook/fsmonitor/filter）+ 真实权威引用 CAS。 |
| **D-04** | **Flaky 测试四值结果与基线复跑归级** | **整体列为 `[P0-前置锁定]`**（`1.5`, `R-16`）：含四值结果、基线对照复跑与独立复跑预算 | **验收分析倾向 `[P2-后置扩展]`**（`X05`），内核仅要求绑定真实验证证据与策略版本 | **分层折中** | **`VerifyOutcome = Passed \| Failed \| Flaky \| InfraError`**（仅 `Passed` 可构造 `VerifiedCandidate`，`Flaky`/`InfraError` 禁止自动唤醒 Bot 改代码）列为 **`[P0-前置锁定]`**，防止假阴性诱发测试造假；**自动基线对照复跑编排**降级为 **`[P1-预留锚点]`**（预留 `verify_retry_budget` 与 `baseline_rerun_ref`），Phase 1 可先由策略人工触发。 |
| **D-05** | **补丁脱敏策略与受保护路径** | **补丁严禁改写（检测隔离）+ 受保护路径集**（`R-12`, `R-17`） | **源头隔离凭据 + WAL 仅落结构化事实，禁永久保存原始字节流**（`A12`） | **全量融合** | 无冲突、强互补：源头凭据隔离 + WAL 结构化白名单（禁裸存原始输出）+ 补丁类 Artifact 检测命中即隔离拦截（严禁替换为 `[REDACTED]` 破坏代码）+ 受保护路径集均为 **`[P0-前置锁定]`**；具体正则检测规则包外置为 **`[P2-后置扩展]`**（预留 `redaction_ruleset_id`）。 |
| **D-06** | **Rust Typestate 粒度：全状态泛型 vs 聚焦高风险凭证** | **严格私有字段与受控跃迁入口**（`F5`, `R-09`） | **不要求为 13×6 正交状态全建泛型 Typestate**（`§7.1`），聚焦高风险边界 | **采纳 Astra `§7.1` + Opus `R-09`** | 核心聚合结构体采用私有字段 + 封闭状态枚举（零 `pub` 裸字段），**仅对 4 类不可伪造安全凭证**实施强 Typestate/能力令牌约束：`ExclusiveWorktreeLease`、`ApprovalToken`、`VerifiedCandidate`、`MergeReceipt`。WAL 恢复强制走 4 阶段重建管线（`ValidatedHistoricalEvent → ReplayedLogicalState → ReconcileExternalResources → RevalidatedRuntimeState`），严禁历史 DTO 直接构造运行时权能。 |
| **D-07** | **跨平台沙箱不足时的启动策略** | **能力不足一律拒绝启动**（`R-03`, `4.6`）：否则 T4 不成立 | **按能力位声明保证，缺失时关闭相应权限**（`A04`, `§4.3`, `§8.5`） | **融合为“能力位门禁 + 外部工单硬拒启”** | `HarnessDriver::handshake()` 上报 `PlatformIsolationCapabilities`。缺失基础进程树或写边界时**默认拒启**（仅允许人类显式开启本地受信开发模式豁免，且硬禁外部工单与任何 `AutoAllow`）；具备写边界但缺失读/出网隔离时自动降级为 `LocalTrustedOnly`（外部来源与高危工具全部强制人工审批）。 |

---

## 3. 微内核防膨胀裁剪（Scope & Anti-Bloat Guard）

严格对照 [docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md) §1.2 “三做三不做”与“组合大于创新”原则，剔除或降级以下过重设计，避免为修补漏洞而把微内核膨胀成重型 IDE 或证明工程。

### 3.1 明确驳回或降级的过重设计

| 来源建议 | 处置 | 最终分级 | 裁决理由 |
| :--- | :--- | :--- | :--- |
| §4.1 T3 引入 Lean 4 做归纳证明 | **剔除** | `[P2-后置扩展]` | 深度上界与无环约束仅需计数器/图校验 + Kani/`proptest`（`R-29`/`X06`）；避免引入第三种验证语言拖垮 Phase 0 |
| Astra `§8.3` 将 Apalache 设为 Phase 0 强制工具 | **降级** | `[P2-后置扩展]` | Phase 0 锁定 **Quint + TLC + Kani + `proptest`** 四件套即可覆盖枚举、活性、代数与运行迹校验，无需双 TLA+ 后端并行维护 |
| Astra `§8.2` 拆出 8 个独立模型（M1~M8） | **合并裁剪** | Phase 0b 内部优化 | 合并为 **4+1 正交核心模型**（见 §5.2），保留跨域组合回归 M5，显著降低规约重复与同步漂移成本 |
| 把 §7.1 全量 `13 × 6` 正交状态编码为 Rust 泛型 Typestate | **驳回** | 不采纳 | 会造成签名爆炸与极高维护成本；仅对 4 个安全凭证使用 Typestate/能力令牌，其余状态用私有字段枚举收敛 |
| 内核直接拦截黑盒 CLI 内部子 Shell 的重型命令 | **驳回** | 不采纳 | 违反“不重造大模型推理循环/不做 CLI 内部侵入式改造”；T6 收窄为内核托管重型操作 + OS 级 cgroup/Job 资源上限 |
| §7 多视图矩阵与前端组件选型写入内核规约 | **移出内核规约** | `[P2-后置扩展]` | 视图演进频率与内核完全不同，移至独立前端设计文档；Phase 1 默认仅交付收件箱与只读 Diff（`R-27`/`X04`） |
| 域 2 内核 Bootstrap Hook 软链接包管理器缓存 | **外置** | `[P1-预留锚点]` | 包管理器/端口/Docker 知识属于环境层，外置为 `WorkspaceProvisioner`（`R-20`），避免污染内核并杜绝共享缓存投毒 |
| 域 6 内核直接解析 429/断网文本与专属退避算法 | **下沉适配器/插件** | `[P1-预留锚点]` / `[P2-后置扩展]` | 内核仅持有重试上限、绝对期限与冷却退出状态；错误格式解析与退避曲线下沉至 CLI 适配器/策略插件（Opus `§3.2`, Astra `X02/X03`） |
| 热点文件预测、Flaky 历史统计、竞速评分器、变异测试、跨仓 SAGA 编排、正则脱敏规则包 | **全部外置** | `[P2-后置扩展]` | 均可通过订阅事件与提交建议命令/外部插件完成，严禁进入微内核（`R-28~R-30`, `X01/X05/X07`） |

### 3.2 六 Crate 微内核正交性复核

**Crate 总数保持 6 个零新增**，单向依赖无环，职责边界更清晰：

| Crate | 职责修订（净效应） | 允许依赖 |
| :--- | :--- | :--- |
| `ade-proto` | **小幅增重（纯类型）**：补齐 `RepoId`/`TargetRef`/`Principal`/`span_id`/`epoch`/`turn_id`/`ActionManifest`/效果账本状态/运行迹规范化 DTO 与 JSON-RPC 插件线协议；**删除**重复的 `TicketConnector` Rust Trait | 无 |
| `ade-policy` | **聚焦强化（纯函数）**：新增 `CapSet` 权限格、实时父子求交、受保护路径集、L0 三分授权求值与 **`ApprovalToken` 唯一受控签发边界**（修正原 `pub(crate)` 跨 crate 歧义，通过显式认证决策对象调用）；脱敏规则包外置 | `ade-proto` |
| `ade-workspace` | **语义更干净**：用独立 `GIT_DIR` + 内核私有集成仓取代共享 `.git` Worktree；锁收窄为 `GitOpClass`；新增 `Revoking/Reclaiming/Deleting/Quarantined` 与 GC 前私有保护快照；剥离 Bootstrap Hook 至外置 `WorkspaceProvisioner` 接口 | `ade-proto` |
| `ade-harness` | **能力显式化**：`Driver` 增设 `PlatformIsolationCapabilities` 握手与 `(boot_id, pid, start_time)` 监督；`Handler` 输出带代际/轮次的 `ActorEventEnvelope`；吸收 429/断网文本识别与 `SessionRef` | `ade-proto` |
| `ade-kernel` | **核心收敛（只留编排与事务）**：双层状态机、DAG 守卫、唯一赢家、队首集成权合并队列、`VerifiedCandidate` 内核沙箱验证、两阶段外部效果账本、受控 4 阶段 WAL 恢复、裁决通道认证边界与独立资源监督者 | `ade-proto`、`ade-policy`、`ade-workspace`、`ade-harness` |
| `ade-projector` | **彻底去耦**：只读消费游标化 `(projector_version, from, to)` 批次并支持快照回补；严禁阻塞写平面或逆向依赖内核可变状态 | `ade-proto` |

---

## 4. `docs/ade-spec.md` v2.0 精确修订清单（按 P0 / P1 / P2 分级）

### 4.1 `[P0-前置锁定]`（20 项，编码与冻结前必须写入主规约）

| 编号 | 分级 | 目标章节 | 操作 | 具体修订内容 | 来源 | 验收判准 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **V2-P0-01** | `[P0-前置锁定]` | §2.1、§3 域 3 | 改 | 删除黑盒 CLI“零损耗挂起进程内调用”承诺；改为回合边界冻结、立即向 CLI 返回受理号，批准后由内核按冻结 `ActionManifest` 代执行并在下回合注入结果 | 共识 `C-02`（Opus `1.4.1`/`R-02`） | 挂起后重启 CLI 会话，待批动作执行内容与原批示字节级一致，不产生二次审批死循环 |
| **V2-P0-02** | `[P0-前置锁定]` | §2.2、§3 域 1 | 增/改 | 建立 `WorkItem` + `Attempt` 双层状态机；定义依赖 `Succeeded` 守卫、同步入口 DAG 环检测、`DependencyUnsatisfiable` 失败传播；增加 Best-of-N 唯一赢家 `winner_attempt_id` 原子选择与其余候选撤销 | 共识 `C-06`（Opus `R-10`/`R-11`, Astra `F01`/`F02`/`F12`） | 并发提交同工单两候选至多 1 个合入；前置失败下游必离 `Blocked` 并进收件箱 |
| **V2-P0-03** | `[P0-前置锁定]` | §3 域 1、§5.2 | 改 | 外部回写幂等键由 `hash(工单, 状态, 版本)` 改为稳定 `operation_id/request_id`，绑定 `provider/account_scope/external_id/payload_digest/expected_remote_revision`；回执区分 `Applied`/`AlreadyApplied`/`Conflict`/`Unknown`，记录回写后远端版本防回声漂移 | 共识 `C-09`（Opus `R-25`, Astra `F03`） | 状态 A→B→A 往返切换均生效；响应丢失且人工改单后重试返回 `Conflict` 不覆盖 |
| **V2-P0-04** | `[P0-前置锁定]` | §3 域 2、§6.3 | 改 | 弃用共享 `.git` 元数据的标准 Worktree；每个 Attempt 使用独立 `GIT_DIR`（只读 alternates/clone），内核维护 Bot 不可见的私有集成仓，所有内核 Git 操作仅加载自有配置并禁用 Hook/`fsmonitor`/外部 diff/`filter.*` | Opus `A3`/`R-04`（裁决 `D-03`） | 在仓库植入 Hook/`fsmonitor`/`filter`/`.husky` 后执行完整合并，宿主机零植入代码执行 |
| **V2-P0-05** | `[P0-前置锁定]` | §3 域 2/域 3、§6.3 | 增/改 | 租约主体扩展为 `Principal(Human\|Attempt\|Kernel\|Connector)`，绑定物理目录身份与单调 `epoch/generation`；增设 `Revoking/Reclaiming/Deleting/Quarantined` 状态；Unix 引入独立监督进程、Linux cgroup v2、Windows 挂起创建入 Job，进程身份采用 `(boot_id, pid, start_time)`；GC 前强制写入私有保护快照，禁删活跃或未确认停止目录 | 共识 `C-05`（Opus `1.3.1`/`1.3.2`/`A8`/`R-07`, Astra `F04`/`F18`/`F25`/`F34`） | 强杀内核后无双写者；人类未提交改动可恢复；PID 复用不误杀；句柄占用下 GC 最终收敛 |
| **V2-P0-06** | `[P0-前置锁定]` | §3 域 3、§5.2 | 改 | 引入 `ActorEventEnvelope` 携带 `(attempt_id, attempt_epoch, turn_id, driver_instance_id, source_seq, caused_by_command)` 并严格校验当前代际/轮次；统一“6 类 vs 7 类”事件数矛盾（正式纳入 `RateLimitedOrOffline`） | Astra `F33`/`H01`, Opus `F4` | 取消或重启后旧进程迟到帧被 100% 拒收，不污染当前轮次状态 |
| **V2-P0-07** | `[P0-前置锁定]` | §3 域 4 | 增/改 | `ArtifactRef` 绑定 `content_hash`，发布改为携带 `expected_parent` 的不可覆盖条件提交（同内容幂等、异内容冲突）；内核计算并传播 `producer/derived_from/trust`（取输入最低信任级别），受外部内容影响的 Attempt 禁自动放行高危操作；允许带审计墓碑删除 | 共识 `C-08`（Opus `1.1.3`/`A2`/`R-13`/`R-21`, Astra `F05`） | 并发发布同版本仅一成功；外部 Issue 注入计划后无法静默触发 `AutoAllow` 写/网操作 |
| **V2-P0-08** | `[P0-前置锁定]` | §3 域 5、§6.2 | 改 | 沙箱改为强制能力并在握手上报 `PlatformIsolationCapabilities`（缺基础隔离拒启，缺读/网隔离降级为 `LocalTrustedOnly`）；连接器凭据经 stdin/句柄传递禁环境变量；前端 CSP 禁加载远程资源；**WAL 仅落结构化事实，补丁类 Artifact 检测命中即隔离禁改写，脱敏仅作用于日志与展示文本** | 共识 `C-02`/`C-08`（Opus `A4`/`R-03`/`R-17`, Astra `A01`/`A04`/`A12`） | 沙箱内读取宿主凭据/连非白名单地址/访问容器 socket 失败；含假密钥补丁往返字节一致或被隔离 |
| **V2-P0-09** | `[P0-前置锁定]` | §3 域 5/域 8、§8.1 | 增 | 物理/逻辑分离查询通道与裁决通道；裁决入口强制独立会话密钥认证、`Host`/`Origin` 校验，Bot 沙箱禁连内核监听端口；门禁放宽要求系统级在场确认；裁决事件强制记录 `principal` 与认证方式 | Opus `A1`/`R-01` | Bot 子进程或恶意网页提交 `ApproveAction` 均被拒绝并留痕 |
| **V2-P0-10** | `[P0-前置锁定]` | §3 域 5 | 增/改 | 定义完整 `(operation, resource_scope, constraints)` 能力原子构成的 `CapSet` 权限格与实时父子求交公式 `EffectiveCap(child) = Local ⊓ EffectiveCap(parent) ⊓ ResourceBound`；L0 三分为 `OneShotApproval` / 受限 `ScopedGrant`（禁覆盖高危类别）/ `AmendPolicy`（附证明义务）；定义受保护路径集（`.claude`/`.mcp.json`/CI/Hook/验证配置/编辑器配置），单独审阅且项目级 CLI 配置取自基线 | 共识 `C-02`（Opus `A7`/`R-12`/`R-14`, Astra `F09`/`P01`/`P02`, 裁决 `D-01`） | 父权限收紧后 `child ⊆ parent` 零违例（Kani 绿）；受保护路径植入不会自动加载或混批通过 |
| **V2-P0-11** | `[P0-前置锁定]` | §3 域 6 | 增/改 | 补全多维预算（含总派生预算 `InitialSpawnBudget`、冷却重试上限与绝对期限）；锁定资源全局获取全序 `WorkspaceLease < HeavyPermit`；强制 `WaitingChildren`/`WaitingHuman`/`Cooldown` 释放执行槽位；重型许可由独立监督者按 `HeavyReservation` 账本在确认退出后归还 | 共识 `C-07`/`C-10`（Astra `F06`/`F13`/`F15~F18`） | 单槽父子模型与逆序压力模型零死锁；持续 429 有限步后转人工可见；取消未退进程不归还许可 |
| **V2-P0-12** | `[P0-前置锁定]` | §3 域 7 | 增/改 | 每次合入必经内核在无凭据断网沙箱执行的验证（命令取自目标分支基线，禁挂载 Bot 可写缓存）；引入四值 `VerifyOutcome = Passed\|Failed\|Flaky\|InfraError`（仅 `Passed` 可构造 `VerifiedCandidate`，`Flaky`/`InfraError` 禁唤醒 Bot 改代码）；明确权威引用 CAS 线性化点（`HEAD_pre`）；队首持有集成权并配独立重验预算，耗尽转收件箱 | 共识 `C-01`/`C-07`（Opus `R-05`/`R-10`/`R-16`, Astra `F19~F22`, 裁决 `D-04`） | 伪造报告、改写测试命令、验证后追加提交均被拒；4+ 候选竞争不饿死 |
| **V2-P0-13** | `[P0-前置锁定]` | §3 域 8 | 增/改 | 建立统一两阶段外部效果账本（`Intent → Dispatching → Committed \| FailedProven \| Unknown \| CancelledBeforeDispatch`），令牌消费/`ScopedGrant` 扣减与 `Intent` 同事务提交，WAL 追加失败立即停止副作用；补全 `Reject`/`Steer`/规格漂移使待批失效语义；`EventEnvelope` 新增 `repo_id`/`target_ref`/`span_id`/`principal`/`event_id`/`command_id`/`causation_id`/`transaction_id`/`state_revision_from/to`（`work_item_id` 改可选） | 共识 `C-04`/`C-09`（Opus `R-06`/`R-10`/`R-15`, Astra `F14`/`F23`/`F24`/`F35`） | 各崩溃切点注入后外部副作用无盲重试，`Unknown` 进入收件箱；系统级事件无需伪造工单 ID |
| **V2-P0-14** | `[P0-前置锁定]` | §3 域 9 | 改 | 明确 `ViewProjector` 纯函数无副作用、仅访问不可变事件与只读 Artifact，写平面投递严禁等待慢消费者；Snapshot 与 Delta 统一绑定 `(projector_version, from_cursor_exclusive, to_cursor_inclusive)`，过滤后仍推进水位，重复/缺口自动去重或快照回补 | Astra `F26`/`F27` | 慢消费者不阻塞调度与审批；重复/乱序/丢失 Delta 最终投影状态与全量折叠恒等 |
| **V2-P0-15** | `[P0-前置锁定]` | §4.1 | 改 | 修复 T2 截断公式并补齐 GC 约束；全面重写 T1~T9 形式化命题，明确区分状态不变量、动作不变量与条件性定理；T4 改为必要授权条件与权限格不变量；T5 明确每个提交周期响应活性公式与公平性范围；T6 收窄至内核托管重型操作 | 共识 `C-03`/`C-07`/`C-10`（Opus `F6`/`R-08`, Astra `F00`/`F04`/`F07`/`F11`/`S03`/`S04`） | T1~T9 每条均有完整公式、前置环境假设、证据工具归属与无歧义终态定义 |
| **V2-P0-16** | `[P0-前置锁定]` | §4.2 | 改 | 重写可执行 Quint/TLA+ 蓝本：补全 `Init`/`Next`/`TypeOK`、参数域、双层状态、失败/崩溃/人类写者/效果账本、真正对应的 T4/T7 不变量与 `consume_token_and_exec` 正确后继态（→ `Executing`/可调度，不跳过验证）；修正错位注释 | 共识 `C-03`（Opus `F1~F4`/`R-08`, Astra `F00`/`S01`/`S02`） | 删除任一核心守卫均产生可复现反例；预算归零/冷却/拒绝/未知结果等状态均可达成见证 |
| **V2-P0-17** | `[P0-前置锁定]` | §5.1、§5.2 | 改 | 收缩 Rust `AttemptMachine` 与 4 类不可伪造凭证（`ExclusiveWorktreeLease`、`ApprovalToken`、`VerifiedCandidate`、`MergeReceipt`）所有字段为私有，统一 `ade-policy` 受控签发边界；定义带域分隔的规范化 `ActionManifest` 摘要；明确受控 4 阶段 WAL 恢复重建管线，禁 Upcaster 补默认值造权 | 共识 `C-03`（Opus `F5`/`R-09`, Astra `F28~F32`/`A13`, 裁决 `D-06`） | 负向编译失败测试拦截所有绕过构造；旧格式缺证据事件恢复后只能转 `NeedsRevalidation`/`Unknown` |
| **V2-P0-18** | `[P0-前置锁定]` | §4/§5（新增小节） | 增 | 固化规范化运行迹（JSONL）↔ Quint/TLC Trace Validation 精化映射表（覆盖 `fencing_token`/`action_name`/`effect_phase`/`base_oid`/`verified_oid` 等字段，显式登记允许隐藏的 τ 动作）与 CI 防漂移门禁 | Astra `V01~V03` | 合法样例轨迹全部接受；注入非法跳步/缺证据样本均被精准定位到首个失效事件 |
| **V2-P0-19** | `[P0-前置锁定]` | §4、§6 | 增 | 增加显式 Assume-Guarantee 环境假设矩阵（`A01~A14`），区分可机械保证性质与现实不可靠假设（进程停止、外部引用漂移、时钟回拨、心跳失联、存储掉电与跨卷 rename 非原子），将后者下沉为容错状态与条件性保证 | Astra `A01~A14`, Opus `§4.5`/`§4.6` | 无隐含未声明的环境信任假设；关键失效模式均有对应状态与恢复动作 |
| **V2-P0-20** | `[P0-前置锁定]` | §8.2 | 改 | 重写 Phase 0 路线图为 **Phase 0a（现实可行性探针）+ Phase 0b（4+1 核心模型与最小契约证核）**，废止“一周全量跑通九大定理”不切实际排期，接入本报告 §5.3 的 G1~G10 硬门禁 | 裁决 `D-02`（Opus `§5`, Astra `§8.1`/`§8.5`） | 准出标准每条均可客观复验、含环境版本与反向变异记录 |

### 4.2 `[P1-预留锚点]`（10 项，现阶段预留最小正交协议/字段，功能后置）

| 编号 | 分级 | 目标章节 | 操作 | 具体修订内容 | 来源 | 验收判准 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **V2-P1-01** | `[P1-预留锚点]` | §3 域 3/域 6 | 增 | 预留 `SessionRef { harness, cli_version, session_id, last_turn }` 与三级恢复降级（原生恢复 → 冷启动重建 → 转人工）；认证失败单列 `AuthExpired`；`wall_timeout_ms` 仅累计活跃执行时间 | Opus `R-18` | 删除会话文件/升级 CLI 后仍可冷启动继续；跨天挂起不误触超时 |
| **V2-P1-02** | `[P1-预留锚点]` | §3 域 3、§6 | 增 | 适配器握手能力位图补充 `Steer` 回执语义、取消语义、轮次关联能力、成本计量单位、限流作用域与建议重试时间字段 | Astra `H02`/`H04` | 握手准确拒绝不兼容或未声明能力；异构 CLI 计量可归一记录 |
| **V2-P1-03** | `[P1-预留锚点]` | §3 域 1、§5.2、§6.1 | 删/改 | 删除与 §6.1 重复的 `TicketConnector` Rust Trait（含不适配动态插件的 `&'static str`），统一收敛为进程外 JSON-RPC schema + `protocol_version`，并声明幂等、结果查询、条件更新能力位 | Opus `§3.2`, Astra `H03`/`A15` | 内核只维护单一线协议契约，无双轨定义 |
| **V2-P1-04** | `[P1-预留锚点]` | §3 域 2 | 改 | 将内核 Bootstrap Hook 外置为 `WorkspaceProvisioner` + `ProvisionReceipt` 契约，预留端口段、`COMPOSE_PROJECT_NAME`、短路径 socket、数据库名及只读/clone 依赖缓存挂载清单（禁共享可写构建产物） | Opus `R-20`, `§4.1`/`§4.2` | 10 个并发工作树启动服务与安装依赖无端口/缓存串扰 |
| **V2-P1-05** | `[P1-预留锚点]` | §3 域 2、§6.3 | 改 | 将仓库级串行锁细化为 `GitOpClass { SharedMeta, WorktreeLocal, ReadOnly }`；只读命令强制 `--no-optional-locks`；禁用自动 `gc`；对外部客户端导致的锁忙做有界重试 | Opus `R-23`, `§4.4` | 并发提交不再全仓串行化；瞬时锁忙不直接终止任务 |
| **V2-P1-06** | `[P1-预留锚点]` | §3 域 2/域 9、§6.3 | 改 | 将 `notify` 降级为“脏提示”而非事实来源；权威快照以临时索引计算的 `tree_oid` 为准；监听溢出标脏重扫，排除依赖目录与真实 Git 元数据目录 | Opus `R-22`, `§4.4` | 人为丢弃事件后快照仍与磁盘内容一致，无索引反馈环 |
| **V2-P1-07** | `[P1-预留锚点]` | §3 域 6/域 7 | 增 | 合并队列保留至少 1 个重型验证槽位，排队超时不计 Attempt 失败；队列项预留 `batch_id`/`speculative_base`；验证契约预留 `verify_retry_budget` 与 `baseline_rerun_ref` | Opus `R-19`, 裁决 `D-04` | Bot 满载编译时合并验证仍可启动，排队等待不烧失败次数 |
| **V2-P1-08** | `[P1-预留锚点]` | §3 域 1/域 7 | 增 | 预留 `IntegrationBackend`（区分本地引用与平台 PR/合并队列）及 `ChangeSet { members }`（首期长度限定 1）；首期显式检测并拒绝含 Git 子模块的 Worktree | Opus `R-24` | 替换为 PR 后端时内核零修改；子模块场景 fail-fast 无 `--force` 隐患 |
| **V2-P1-09** | `[P1-预留锚点]` | §3 域 2/域 4/域 8 | 增 | 预留磁盘低/危急水位策略（低停建、危停运行）、WAL 空间预留、日志归档与投影快照断点协议 | Opus `R-21` | 磁盘逼近上限时不丢失已提交事件，触发可控挂起 |
| **V2-P1-10** | `[P1-预留锚点]` | §3 域 8/域 9、§7.1 | 增 | 定义统一 `AttentionRequired { reason, dedupe_key, blocking }` 收件箱事件；`EventEnvelope` 预留 `correlation_id`、版本化依赖变更事件、验证环境身份与 `projector_version` | Opus `R-26`, Astra `H05~H08` | 所有挂起/阻塞原因均映射到收件箱用例；DAG 视图不依赖未定义字段 |

### 4.3 `[P2-后置扩展]`（7 项，严禁塞入微内核或阻塞 Phase 0/1）

| 编号 | 分级 | 目标章节 | 操作 | 具体修订内容 | 来源 | 验收判准 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **V2-P2-01** | `[P2-后置扩展]` | §7、§8.1 | 移出 | 将多视图矩阵与前端组件库选型剥离至独立前端设计文档；Phase 1 默认仅交付集中拍板收件箱与只读 Diff 预览 | Opus `R-27`, Astra `X04` | 增删视图零修改内核与策略 Crate |
| **V2-P2-02** | `[P2-后置扩展]` | §4.1、§8.1 | 删 | 从主线验证工具移除 Lean 4 与 Apalache 强制依赖，留作后续按需独立证明工程 | 共识 `C-11`, Opus `R-29`, Astra `X06` | Phase 0 不依赖 Lean 4/Apalache 工具链即可闭环 |
| **V2-P2-03** | `[P2-后置扩展]` | §3 域 5 | 改 | `SecretRedactor` 检测正则/熵规则包外置（内核仅预留 `redaction_ruleset_id`） | Opus `R-29` | 更新规则包无需重编发布微内核 |
| **V2-P2-04** | `[P2-后置扩展]` | §3 域 6/域 7、拓扑 C | 剥离 | 热点文件预测调度、Flaky 历史统计与隔离名单、Best-of-N 自动评分器、变异测试辅助分析均通过外部插件实现 | Opus `R-28`, Astra `X05` | 禁用所有外置插件后内核核心流依然正确 |
| **V2-P2-05** | `[P2-后置扩展]` | §3 域 1/域 7 | 剥离 | 跨仓协同合入与补偿 SAGA 编排基于 `ChangeSet` 由外部编排器实现 | Opus `R-30` | 单仓内核语义零膨胀，部分失败可见 |
| **V2-P2-06** | `[P2-后置扩展]` | §3 域 1/域 3/域 6 | 剥离 | 各工单平台字段映射、CLI 专属错误文本解析与提供方退避优化算法全部留在连接器/适配器插件中 | Astra `X01~X03` | 新增平台/CLI 无需修改核心调度器 |
| **V2-P2-07** | `[P2-后置扩展]` | §3 域 9 | 剥离 | Trace 图形化对比、耗时泳道诊断与性能剖析作为独立外部分析工具 | Astra `X07` | 基于导出的脱敏 JSONL 独立运行 |

---

## 5. Phase 0 落地清单与准出门禁

> **Spec-First 红线**：Phase 0a 与 Phase 0b 全部门禁绿灯前，严禁在 `crates/` 中写入任何业务源码，也严禁初始化前端工程。探针实验统一使用隔离的临时夹具程序验证。

### 5.1 Phase 0a：架构可行性探针（先于全量建模，约 2~3 天）

验证三条决定架构存亡的物理前提，避免“纸面证明完备但现实平台跑不通”：

1. **真实 CLI OS 沙箱与嵌套兼容性探针**：在目标平台实测默认拒绝读主目录凭据、默认断网/代理白名单、禁访问容器 socket 与嵌套沙箱（如 macOS Seatbelt、Linux Landlock + netns、Windows 目标方案），输出真实能力位矩阵。
2. **独立 `GIT_DIR` + 私有集成仓无 Hook 合并探针**：验证 Attempt 独立提交不碰主仓 `.git`，私有集成仓在植入 Hook / `fsmonitor` / `filter.*` / `.husky` 情况下完成 Rebase + 验证 + CAS 更新且零植入代码执行。
3. **内核代执行 `ActionManifest` 探针**：验证真实 CLI 在回合边界接收“已受理编号 N，请结束回合”后，由内核从冻结 `tree_oid` 物化副本无 Shell 拼接代执行，并将结果安全注入下一回合。
4. **A1~A8 对抗用例脚本框架**：搭建可自动化复跑的最小对抗脚本（覆盖自我审批、工单注入、Git 元数据逃逸、凭据侧信道、TOCTOU、测试造假、受保护路径持久化、守护进程脱离进程树）。

### 5.2 Phase 0b：形式化模型（4+1）与最小契约证核

#### A. `specs/quint/` & `specs/tla/` 4+1 核心模型（由原 M1~M8 合并收敛）

| 模型 | 覆盖原语域与定理 | 合并自 | 最小规模建议 | 核心检验目标 |
| :--- | :--- | :--- | :--- | :--- |
| **M1 编排与派生** | T1、T3、T5（`WorkItem` + `Attempt`） | 原 M1 + 黑板版本 | 3 工单、3~4 Attempt、深度 2、2 发布者 | 依赖成功守卫、失败传播、唯一赢家、总派生预算、CAS 条件版本发布 |
| **M2 租约、资源与恢复** | T2、T6、T8 | 原 M2 + M4 | 2 Attempt、1~2 棵树、2 代际、K=1/2、1~2 槽位 | 脑裂双写、GC 竞态、父子槽位死锁、逆序锁死锁、429 震荡、句柄/进程确认回收 |
| **M3 授权与外部效果** | T4、T8 | 原 M3 + M6 | 2 Attempt、2 轮、2 请求/令牌、2 效果 | 令牌串单/重放/过期、原子消费写 `Intent`、父子实时求交、`Unknown` 不盲重试 |
| **M4 合并队列与投影** | T7、T5、T9 | 原 M5 + M7 | 1 引用、3~4 候选、有限外部推进、短事件序列 | 零验证合入、候选替换、真实 CAS、队首集成权与防饿死、游标前缀等价 |
| **M5 跨域组合回归** | T2/T4/T6/T7/T8 | 原 M8 | 2 Attempt、1 树、1 重载许可、1 外部效果 | 审批后取消、重载期间崩溃、合并后回写崩溃的跨域假设一致性 |

#### B. `specs/traces/` Trace Validation 闭环
- 固化 JSONL 规范化运行迹 schema（覆盖 `V2-P0-18` 字段）；
- 编写基于 `quint` / TLC `cursor` 的精化检查驱动器与反向失效样例集（含前缀状态diff 定位报告）。

#### C. `ade-proto` / `ade-policy` 最小契约验证与核心故障注入
- **Kani Harness**：权限格 `CapSet` 全部代数公理、实时父子棘轮不变式（回归原 671 组反例）、`ApprovalToken` 精确绑定与单次消费、算术/预算非负边界；
- **Rust 编译失败测试（`trybuild` 等）**：覆盖 4 类不可伪造凭证（`ExclusiveWorktreeLease`、`ApprovalToken`、`VerifiedCandidate`、`MergeReceipt`）的私有构造、重复 Move 与未验证直造；
- **`proptest` 属性测试**：`ActionManifest` 规范化无歧义、回写幂等与冲突语义、Snapshot/Delta 前缀折叠等价；
- **最小故障注入（10 个最高危切点）**：租约登记↔启动、启动↔回执、审批消费 `Intent` 后、外部写入响应丢失、Git CAS↔WAL 回执、重载期间 Future 取消、心跳丢失但进程存活、GC 资格确认↔重用、持续 429 与末次预算被拒、旧轮次事件迟到 + 未知 WAL 版本恢复。

### 5.3 Phase 0 量化准出门禁（G1~G10）

| 门禁 | 硬指标 |
| :--- | :--- |
| **G1 定理完整性** | T1~T9 均具备唯一编号、精确公式、环境假设矩阵归属（`A01~A14`）与验证载体 |
| **G2 模型可执行性** | M1~M5 均含显式有限参数域、`Init`/`Next`/`TypeOK` 与可复跑命令 |
| **G3 安全零反例** | M1~M5 在声明有限域内对全部安全不变量与动作不变量零反例 |
| **G4 活性无非法循环** | TLC 在弱公平 + 有限超时假设下对 `WorkResponse`/`ResourceResolution`/`MergeResponse` 零反例 |
| **G5 正向覆盖见证** | 预算归零、`Cooldown` 退出、拒绝、GC、`VerifyFailed`/`Flaky`、`Unknown` 均有可达见证 |
| **G6 反向守卫变异** | 故意删除至少 8 条关键守卫（GC 代际、版本条件、请求 ID、冷却上限、父子释槽、验证证明、`Unknown` 禁重试、Delta 去重）时检测器均成功抓出反例 |
| **G7 Kani + 编译期负向测试** | 权限格、棘轮、令牌绑定 Kani 证明全绿；4 类凭证绕过负向测试全部按预期编译失败 |
| **G8 崩溃对账演练** | 10 个核心故障切点全部收敛至安全态（`Committed` / `FailedProven` / `Quarantined` / `Unknown`），零盲目重放 |
| **G9 Trace Validation 门禁** | 合法运行迹 100% 接受；篡改/跳步/缺证据样本 100% 拒绝并精准定位首个失效事件 |
| **G10 Phase 0a 实录归档** | 真实 CLI 沙箱、独立 `GIT_DIR` 无 Hook 合并、代执行 `ActionManifest` 与 A1~A8 对抗用例均有可复核实测记录（未支持的平台能力明确标记降级边界） |

### 5.4 仍待人类维护者拍板的开放决策点（4 项）

在将本清单正式落盘为 `docs/ade-spec.md` v2.0 之前，请对以下 4 个产品/工程边界做最终拍板：

1. **Windows 首期沙箱基线**：首期是强制依赖 **WSL2 / AppContainer** 以对齐 macOS/Linux 安全等级，还是允许原生 Windows 首期自动降级为 `LocalTrustedOnly`（硬禁外部来源工单与自动放行）？
2. **Phase 1 是否启用受限 `ScopedGrant`**：Phase 1 MVP 默认开启“常规工单回写 + 非受保护分支推送”的限域授权以降低审批疲劳，还是 Phase 1 保持全量单次签名、Phase 2 再放开 `ScopedGrant`？
3. **Attempt 独立 `GIT_DIR` 对象复用策略**：采用只读 `alternates`（省空间，但必须严禁主仓自动 `gc` / `repack` 误删共享对象），还是优先采用 `clone --local` / CoW reflink（macOS APFS / Linux btrfs/xfs 低开销且物理隔离更彻底，Windows 回退标准硬链接/拷贝）？
4. **下一步执行顺序**：先按本清单将 `docs/ade-spec.md` 修订为 v2.0 草案并再跑 Phase 0a 探针，还是**先跑 Phase 0a 三项真实 CLI 实测**、把实测能力边界一并写入再一次性冻结 v2.0？

### 5.5 人类维护者终审拍板记录（2026-12-26）

1. **可插拔轻量沙箱（参考 Orca / T3 Code）**：不强制重型虚拟化或一刀切硬拒启。采用三层可插拔 `SandboxProvider`：`Tier 0 LocalTrusted`（零配置即用，外部工单禁自动放行）→ `Tier 1 NativeLightweight`（推荐可下载/按需启用的轻量插件：macOS Seatbelt/`srt`、Linux `bwrap`/Landlock+代理、Windows AppContainer/WSL2 微环境）→ `Tier 2 ContainerOrRemote`（Docker/Podman/SSH 中继）。握手如实上报 `IsolationCapabilities`。
2. **Phase 1 原生启用 `ScopedGrant`**：本项目定位为探索型新架构，Phase 1 MVP 直接启用完整 L0 三分授权（`OneShotApproval` + `ScopedGrant` + `AmendPolicy`），同时硬编码保留高危禁止覆盖清单（受保护分支、策略放宽、受保护路径、凭据/沙箱弱化）。
3. **Git 隔离策略（参考 Orca / T3 Code）**：弃用共享主仓 `.git` 的标准 Worktree，按 Attempt 使用独立 `GIT_DIR`：macOS APFS / Linux btrfs/xfs 首选异步 `clone --local --no-hardlinks` / CoW reflink（物理隔离彻底且主仓可正常 `gc`）；非 CoW 大仓与 Windows NTFS 回退只读 `alternates`（禁用主仓自动 `gc`）。合并始终在内核私有集成仓完成并禁用 Hook/`fsmonitor`/`filter.*`。
4. **执行顺序**：先锁定并冻结 `docs/ade-spec.md` v2.0 → 紧接着在 `specs/` 中编写并跑通 Phase 0 形式化证明 → 全部通过后才进入 `crates/` 编码实现。

> 以上拍板与本报告 §4 全部修订项已落盘至 [docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md)（v2.0 冻结版）。
