# ADE Phase 0 档位 B 形式化数学证明证据归档报告（G1~G10）

| 项目 | 内容 |
| :--- | :--- |
| 归档日期 | 2026-12-28 |
| 对应规约基线 | [docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md) v2.1（Wave E：E1–E7 / F01–F14） |
| 统一复跑入口 | [specs/run-phase0.sh](file:///Users/gyanano/Workspace/Projects/app/Tomo/specs/run-phase0.sh)（**7 阶段端到端退出码 `0`**） |
| 宿主环境 | Apple M5 / 10 核 / 32 GB RAM / macOS Darwin aarch64 |
| Spec-First 红线 | `crates/` 仅含 `crates/README.md`，**零 Rust / 前端业务源码** |

---

## 1. 实测证明工具链

| 工具 | 实测版本 / 路径 | 职责边界 |
| :--- | :--- | :--- |
| **Lean 4 / Lake** | `Lean 4.37.1` / `Lake 5.0.0`（`~/.elan/bin/`，零 Mathlib） | **无界全称（$\forall N, \forall t$）机器归纳证明**，公理审计零 `sorryAx` |
| **Kani / CBMC** | `kani-verifier 0.69.0` / `CBMC 6.11.0`（`rustc 1.102.0-beta.1`） | Rust 源码级 **CBMC 符号模型检测**（64 位全空间权限格、令牌、预算、游标） |
| **OpenJDK / TLC** | `openjdk 27.0.1.0.3` + `tla2tools.jar` | 加厚版全量 BFS 可达图（`19,668` 总状态 / `11,126` 唯一状态）、死锁检测、弱公平活性、TraceCheck |
| **Quint** | `0.35.1`（Rust evaluator `v0.8.0`） | 类型化状态机、`32/32` 正向见证测试、万级随机模拟、13 条反向守卫变异 |
| **Rust / Cargo** | `rustc 1.97.0`（`specs/rust-verify/` 独立夹具） | 穷举回归、`proptest` 属性测试、10 故障切点、`trybuild` 编译失败测试 |
| **Node.js** | `v26.13.1` | `specs/traces/trace_validator.mjs` 集合式 Trace Refinement 检查器 |
| **Apalache**（可选 P2） | 未纳入强制门禁 | 下载阶段在 `installing-*` 超时中止，已清理残余缓存；其有界 SMT 覆盖已被 **Lean 4 无界证明 + 加厚版 TLC + Kani CBMC** 严格超越 |

---

## 2. 第一支柱：Lean 4 无界机器证明（`specs/lean/`，ZERO `sorryAx`）

`lake build` 全绿，纯 Lean 4 内核，零外部包、零自定义公理。**61 条无界定理与正向可达性见证**通过 `Audit.lean` `#print axioms` 严格白名单审计（零 `sorryAx`、零自定义公理），含 v2.1 新增的 `CoreKernelInvariants`（`V21Core`、`t4_scoped_requires_cap`、`v21_tree_correspondence`、`t7_noncode_adoption_actual_trees_equal`、`witness_integrating_blocks_adopt`）、`PermissionAlgebra`、`TrustTaint`、`DeferredLaunch` 及复合键 `(attempt_id, dedupe_key)` 版 `ProjectionDeterminism`。

核心 v2.0 基线定理（全部 61 条完整清单见 [Audit.lean](file:///Users/gyanano/Workspace/Projects/app/Tomo/specs/lean/ADEProofs/Audit.lean)）：

| 定理 | 归属 | 证明内容（对任意无界 `Nat` / `List` 规模成立） | 公理足迹 |
| :--- | :--- | :--- | :--- |
| `ADE.PermissionAlgebra.ratchet_preserves_parent_child_order` | T4 | 任意 64 位 `parent`/`child`/`pLimit`/`cLimit`/`res` 满足实时求交子集不变量 | `[propext, Classical.choice, Quot.sound]` |
| `ADE.PermissionAlgebra.delegation_chain_bounded_by_root` | T4/T3 | 任意长度父子委派链 `List Cap64` 归纳证明后代有效权限 `≤ root` | `[propext, Classical.choice, Quot.sound]` |
| `ADE.PermissionAlgebra.scoped_grant_blocks_all_forbidden` | T4 | 任意 `ScopedGrant` 永不放行高危禁止类别 | `[propext]` |
| `ADE.PermissionAlgebra.scoped_grant_deduct_strictly_decreases` | T4/T6 | 每次有效扣减严格减 1 | `[propext, Classical.choice, Quot.sound]` |
| `ADE.CoreKernel.kernel_safety_unbounded` | T1~T4/T6~T8 | `∀ s, Reachable s → KernelInv s`（含 15 条并发/崩溃/GC/验证/授权不变式） | `[propext, Classical.choice, Quot.sound]` |
| `ADE.CoreKernel.t1_best_of_n_unique_winner` | T1 | 任意同工单两 `Integrated` 尝试必为同一 `Attempt` | `[propext, Classical.choice, Quot.sound]` |
| `ADE.CoreKernel.t8_external_at_most_once` | T8 | 任意崩溃与恢复序列下外部真实执行次数恒 `≤ 1` | `[propext, Classical.choice, Quot.sound]` |
| `ADE.Projection.t9_snapshot_delta_prefix_equivalence` | T9 | 任意无界事件日志 `take k` + `drop k` 与全量折叠恒等 | `[propext, Quot.sound]` |
| `ADE.Projection.t9_duplicate_delta_idempotent` | T9 | 任意 `ev.seq ≤ cursor` 重复增量严格幂等 | `[propext]` |
| `ADE.Projection.t9_fold_cursor_monotonic` | T9 | 任意事件序列保持游标单调不减 | **零公理** |

---

## 3. 第二支柱：Kani `0.69.0` + CBMC `6.11.0` 符号验证（`specs/rust-verify/`）

```text
Complete - 9 successfully verified harnesses, 0 failures, 9 total.
```

v2.1 新增 3 个符号检验 Harness（`specialist_spawn_no_escalation` 含执行期 `action <= eff` 授权中介、`trust_taint_fold_is_lower_bound`、`sandbox_tier_join_ge_floor`），全部 9/9 通过。

---

## 4. 第三支柱：加厚版 TLC 全量 BFS + 弱公平活性 + 8 条变异（`specs/tla/`）

| 模型配置 | Generated / Distinct States | 死锁检查 | 弱公平活性 / 安全不变量 | 结果 |
| :--- | ---: | :--- | :--- | :--- |
| `M1_Orchestration.cfg` | `2,109 / 1,029` | `CHECK_DEADLOCK TRUE` | `InvDagGuard`, `InvUniqueWinner`, `InvInboxVisible`, `InvWorkerNeverWinner`, `InvDeferredOnce`, `WorkResponse`, `DeferredLaunchResponse` | PASS |
| `M2_Resources_Recovery.cfg` | `42 / 26` | `CHECK_DEADLOCK TRUE` | `InvPhysicalExclusion`, `InvSafeGC`, `InvSlotBound`, `InvWaitingReleasesSlot`, `ResourceResolution` | PASS |
| `M3_Auth_Effects.cfg`（双请求/双令牌/双效果） | `3,538 / 1,620` | — | `InvParentChildLattice`, `InvExternalAtMostOnce`, `InvNoCrossReqReplay`, `InvIntentRequiresAuth` | PASS |
| `M4_Merge_Projection.cfg`（3 并发候选+漂移+失效+投影） | `13,380 / 8,069` | — | `InvNoZeroVerify`, `InvNoCandidateSwap`, `InvFlakyNeverMerges`, `InvProjectionPrefixEq`, `MergeResponse` | PASS |
| `M5_CrossDomain.cfg`（2 并发 Attempt 跨域回归） | `599 / 382` | — | `InvCrossDomain`（含 CAS/WAL 窗口拆步） | PASS |
| **合计** | **`19,668 / 11,126`** | — | — | **5/5 PASS** |

**TLC 反向变异（8/8 全部捕获预期错误）**：
- `M2_Mut_ParentHoldsSlot.cfg` → `Invariant InvWaitingReleasesSlot is violated.`
- `M2_Mut_ReverseLockOrder.cfg` → `Deadlock reached.`
- `M2_Mut_Infinite429.cfg` → `Temporal property ResourceResolution was violated.`
- `M2_Mut_GcDropLiveWriter.cfg` → `Invariant InvSafeGC is violated.`
- `M3_Mut_RetryUnknown.cfg` → `Invariant InvExternalAtMostOnce is violated.`
- `M3_Mut_CrossReqReplay.cfg` → `Invariant InvNoCrossReqReplay is violated.`
- `M4_Mut_ZeroVerify.cfg` → `Invariant InvNoZeroVerify is violated.`
- `M4_Mut_CandidateSwap.cfg` → `Invariant InvNoCandidateSwap is violated.`

---

## 5. 第四支柱：Quint `0.35.1`（`specs/quint/`）

- `M1~M5` 全部通过 `typecheck`、`32/32` 正向见证测试、`5 × 2,000` 条随机模拟（`0` 违例）。
- **反向守卫变异 `13/13` 全部按预期不变量名捕获**：`mut_1_gc_drop_live_writer`、`mut_2_artifact_overwrite`、`mut_3_token_drop_req_epoch`、`mut_4_parent_ratchet_no_meet`、`mut_5_scoped_grant_forbidden`、`mut_6_v1_zero_verify_merge`、`mut_7_unknown_blind_retry`、`mut_8_projector_drop_dedup`、`mut_9_adopt_with_diff`（`inv_t7_noncode_adoption_zero_diff`）、`mut_10_deferred_relaunch_active`（`inv_t8_deferred_once`）、`mut_11_taint_dropped`（`inv_t4_taint_monotone`）、`mut_12_sibling_cancel_no_resolve`（`inv_t9_attention_closure`）、`mut_13_stale_repo_instance`（`inv_t4_repo_instance_bound`）。

---

## 6. 第五支柱：Rust 穷举、`proptest`、10 故障切点与 `trybuild` 编译拒绝

- `10/10` 测试通过：全量 `4,096` 组 4 原子格公理 + `1,296` 组父子组合（复现朴素继承 `671` 组违例、实时求交 `0` 违例）、`4^4` 信任污点折叠、专精 Bot 权限上界与沙箱下界、`ScopedGrant` 6 类禁区、`ActionManifest` 域分隔无拼接歧义、四值验证、`WAL` 禁造权、`10/10` 故障切点零盲重试/零双写、`proptest` 投影前缀与去重等价。
- `5/5` `trybuild` 负向编译失败测试全部按预期拒绝：
  - `deserialize_approval_token.rs` → `E0277`
  - `forge_integrated_struct.rs` → `E0451`
  - `forge_verified_candidate.rs` → `E0451`
  - `token_clone.rs` → `E0599`
  - `token_double_move.rs` → `E0382`

---

## 7. 第六 & 七支柱：Trace Validation & 真实本地对抗探针

- **Trace Validation**：Node 集合式验证器 **`8/8` 合法轨迹通过**（含 v2/v3 及 Rust 导出 `rust_golden.jsonl`）、**`19/19` 篡改轨迹精准拒绝并匹配 `expected.json` 中的定理 ID、事件索引与守卫签名**；TLC `TLA_TraceCheck` 验证 `Valid`/`ValidV3` 可达终点、`Invalid`/`InvalidV3` 在完成前被阻断。
- **对抗探针（macOS）**：`P1`（独立 `GIT_DIR` + 私有集成仓防 Hook/`fsmonitor`/`filter` RCE）PASS、`P2`（冻结 `tree_oid` 物化防 TOCTOU）PASS、`P3`（`sandbox-exec` 经 `realpath` 归一化后 4/4 边界隔离）PASS、`P4`（`A1~A8` 覆盖矩阵）PASS。

---

## 8. 整个证核过程真实捕获并修复的 4 个缺陷

1. **Quint `M1`**：`trust` 事后降级与此前合法 `AutoAllow` 混淆 → 改为动作级违规标志 `auto_allow_on_untrusted`。
2. **TLC `M2`（初级版）**：`ParentSpawnChild` 未限制 `cState = "Queued"` 导致 `Executing ↔ WaitingChild` 无限重复派生（印证 `F06`）→ 已补守卫。
3. **TLC `M2`（加厚版）**：父任务持租约且子任务仍在 `Queued` 时发生 `HeartbeatLostQuarantine`，父转 `WaitingHuman` 但子滞留 `Queued` 造成死锁 → 已改为级联升级至 `WaitingHuman` 并通知收件箱。
4. **macOS `sandbox-exec`（`P3`）**：`/var/folders/...` 符号链接失配 SBPL 规则 → 已在探针及后续 `ade-harness` 规约中强制 `realpath` / `pwd -P` 归一化。

---

## 9. 诚实边界说明与 `G1~G10` 签收总表

- **数学证明边界**：Lean 4 证明的是抽象数学模型对**任意无界规模（$\forall N, \forall t$）**的安全不变式成立；Kani/CBMC 证明的是 `ade-phase0-verify` 中 Rust 策略/代数/令牌/游标模块无反例；TLC 证明的是声明有限规模下的并发全量状态空间、无死锁与弱公平活性。后续 **Phase 1+ 业务代码**通过持续运行的 **Trace Validation + `trybuild` + `cargo kani` CI 门禁** 防止实现与已证模型发生漂移。
- **跨平台待补项**：Linux（`bwrap`/Landlock/`cgroup v2`）与 Windows（`AppContainer`/`JobObject`/WSL2）探针待 Phase 1 对应 OS Runner 实测补录。

| 门禁 | 状态 | 证据摘要 |
| :--- | :--- | :--- |
| **G1** 定理完整性 | **PASS** | `docs/ade-spec.md` v2.0 + `specs/lean/` 无界定理闭环 |
| **G2** 模型可执行性 | **PASS** | Lean 4 + Quint + 加厚版 TLA+ 全可执行 |
| **G3** 安全零反例 | **PASS** | **Lean 4 无界证明零 `sorryAx`** + TLC `17,456` 状态 0 违例 + Quint 10,000 轨迹 0 违例 |
| **G4** 活性无非法循环 | **PASS** | TLC `WorkResponse` / `ResourceResolution` / `MergeResponse` 全绿 |
| **G5** 正向覆盖见证 | **PASS** | Quint `17/17` 正向见证测试全绿 |
| **G6** 反向守卫变异 | **PASS** | Quint `8/8` + TLC `8/8`（**共 16 条反向变异**）100% 检出 |
| **G7** Kani + 负向编译 | **PASS** | **Kani `0.69.0` / CBMC `6.11.0` `6/6` harness（422 检查 0 失败）** + `5/5` `trybuild` 全绿 |
| **G8** 崩溃对账演练 | **PASS** | `10/10` 故障切点全收敛安全态 + Lean 4 无界 `t8_external_at_most_once` |
| **G9** Trace Validation | **PASS** | Node 验证器 `4/4` 合法 + `8/8` 非法拒绝；TLC TraceCheck 通过 |
| **G10** 本地实测探针 | **PASS（macOS）** | `P1~P4` 全绿；Linux/Windows 探针列为 Phase 1 跨平台 CI 补测项 |
