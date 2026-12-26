# ADE Phase 0 形式化验证证据归档报告（G1~G10）

| 项目 | 内容 |
| :--- | :--- |
| 归档日期 | 2026-12-26 |
| 对应规约基线 | [docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md) v2.0（冻结 commit `94eaaac`） |
| 统一复跑入口 | [specs/run-phase0.sh](file:///Users/gyanano/Workspace/Projects/app/Tomo/specs/run-phase0.sh)（端到端退出码 `0`，耗时 `22s`） |
| Spec-First 红线检查 | `crates/` 仅含 `crates/README.md`，**零 Rust / 前端业务源码** |

---

## 1. 实测工具链版本

| 工具 | 实测版本 / 路径 | 用途 |
| :--- | :--- | :--- |
| Quint | `0.35.1`（Rust evaluator `v0.8.0`，缓存于 `~/.cache/ade-phase0-tools/quint-node/`） | 类型检查、正向见证测试、万级随机模拟、反向守卫变异 |
| OpenJDK / TLC | `openjdk 27.0.1.0.3`（`/opt/homebrew/opt/openjdk/bin/java`）+ `tla2tools.jar` | 小规模全量 BFS 可达图、死锁检测、弱公平活性（`□◇`/`~>`）、TraceCheck |
| Rust / Cargo | `rustc 1.97.0`（`specs/rust-verify/` 独立夹具，未触碰 `crates/`） | 权限格穷举、`proptest` 属性测试、10 故障切点模拟、`trybuild` 负向编译失败 |
| Kani | `cargo-kani` **本机暂未安装** | `specs/rust-verify/src/kani_proofs.rs` 已编写 3 个 `#[cfg(kani)]` harness（无警告通过 `check-cfg`）；4 原子格全空间已通过 `cargo test` 等价穷举 |
| Node.js | `v26.13.1` | `specs/traces/trace_validator.mjs` 集合式 Trace Refinement 检查器 |
| OS / 探针 | macOS（Darwin aarch64）、`git`、`sandbox-exec` | `P1~P4` 真实本地对抗探针 |

---

## 2. Phase 0 验证过程实际捕获并修复的 3 个真实缺陷

1. **Quint `M1` 信任传播不变量表述缺陷**：初始 `inv_trust_no_auto_allow_untrusted` 写成状态不变量 `trust == 0 implies not auto_allow_used`，Quint Rust evaluator（10,476 traces/s）在 6 步内给出真实反例：Attempt 1 在 `trust=2` 时合法触发 `AutoAllow`，随后读取 `trust=0` 外部交付物导致事后降级。**修复**：改为动作级历史违规标志 `auto_allow_on_untrusted`。
2. **TLC `M2` 父子重复派生无限震荡活锁（印证 `F06`）**：初始 `ParentSpawnChild` 未检查子任务状态 `cState = "Queued"`，TLC 在 9 步反例轨迹中捕获 `Executing ↔ WaitingChild` 无限重复派生，导致弱公平活性 `ResourceResolution` 失败。**修复**：锁定 `cState = "Queued"`（对应总派生预算消耗不可重复派生）。
3. **macOS `sandbox-exec` 路径符号链接失配**：`P3` 探针实测发现 macOS `$TMPDIR`（`/var/folders/...`）是指向 `/private/var/folders/...` 的符号链接，SBPL 规则未做 `realpath` 归一化时 `(subpath "/var/folders/...")` **无法匹配真实路径**，导致允许写目录与拒读文件同时失效。**修复**：在探针（及后续 `ade-harness` macOS Tier 1 后端）强制执行 `realpath` / `pwd -P` 归一化。

> 另注：本机全局 Cargo 镜像 `rsproxy.cn` 期间返回 HTTP 502/504，已在独立验证夹具 `specs/rust-verify/.cargo/config.toml` 配置清华 TUNA 镜像（不修改用户全局 `~/.cargo/config.toml`）。

---

## 3. Quint `4+1` 模型与 8 条反向守卫变异结果

| 模型 | 覆盖定理 | `typecheck` | `quint test` 正向见证 | `quint run`（2,000 samples × 25 steps） |
| :--- | :--- | :--- | :--- | :--- |
| `m1_orchestration.qnt` | T1, T3, T5 | PASS | `4 passing` | `[ok] No violation found`（`12,821 traces/s`） |
| `m2_lease_resources_recovery.qnt` | T2, T5, T6, T8 | PASS | `4 passing` | `[ok] No violation found`（`18,868 traces/s`） |
| `m3_auth_and_effects.qnt` | T4, T8 | PASS | `3 passing` | `[ok] No violation found`（`23,256 traces/s`） |
| `m4_merge_and_projection.qnt` | T5, T7, T9 | PASS | `3 passing` | `[ok] No violation found`（`14,493 traces/s`） |
| `m5_cross_domain_regression.qnt` | T2, T4, T6, T7, T8 | PASS | `3 passing` | `[ok] No violation found`（`16,260 traces/s`） |

**反向守卫变异（`specs/quint/mutations.qnt`，8/8 全部捕获预期违例）**：
- `mut_1_gc_drop_live_writer`（T2）→ **CAUGHT**
- `mut_2_artifact_overwrite`（T3）→ **CAUGHT**
- `mut_3_token_drop_req_epoch`（T4）→ **CAUGHT**
- `mut_4_parent_ratchet_no_meet`（T4，复现 Astra 671 组反例）→ **CAUGHT**
- `mut_5_scoped_grant_forbidden`（T4）→ **CAUGHT**
- `mut_6_v1_zero_verify_merge`（T7，复现 v1.0 零验证合入）→ **CAUGHT**
- `mut_7_unknown_blind_retry`（T8）→ **CAUGHT**
- `mut_8_projector_drop_dedup`（T9）→ **CAUGHT**

---

## 4. TLC 全量 BFS、死锁检测与弱公平活性结果

| 模型配置 | Generated / Distinct States | 死锁检查 | 关键不变量 & 弱公平活性 | 结果 |
| :--- | :--- | :--- | :--- | :--- |
| `M1_Orchestration.cfg` | `37 / 22`（3 branches, 66 temporal states） | `CHECK_DEADLOCK TRUE` | `InvDagGuard`, `InvUniqueWinner`, `InvInboxVisible`, `WorkResponse` | PASS |
| `M2_Resources_Recovery.cfg` | `16 / 12` | `CHECK_DEADLOCK TRUE` | `InvSlotBound`, `InvWaitingReleasesSlot`, `ResourceResolution` | PASS |
| `M3_Auth_Effects.cfg` | `216 / 108` | — | `InvParentChildLattice`, `InvExternalAtMostOnce`, `InvIntentRequiresAuth` | PASS |
| `M4_Merge_Projection.cfg` | `33 / 21` | `CHECK_DEADLOCK TRUE` | `InvNoZeroVerify`, `InvFlakyNeverMerges`, `InvProjectionPrefixEq`, `MergeResponse` | PASS |
| `M5_CrossDomain.cfg` | `78 / 44` | — | `InvCrossDomain` | PASS |

**TLC 反向变异（5/5 全部捕获预期错误）**：
- `M2_Mut_ParentHoldsSlot.cfg` → `Error: Invariant InvWaitingReleasesSlot is violated.`
- `M2_Mut_ReverseLockOrder.cfg` → `Error: Deadlock reached.`
- `M2_Mut_Infinite429.cfg` → `Error: Temporal property ResourceResolution was violated.`
- `M3_Mut_RetryUnknown.cfg` → `Error: Invariant InvExternalAtMostOnce is violated.`
- `M4_Mut_ZeroVerify.cfg` → `Error: Invariant InvNoZeroVerify is violated.`

---

## 5. 独立 Rust 证明夹具（`specs/rust-verify/`）

- **穷举与属性测试（`8 passed; 0 failed`）**：
  - `exhaustive_4_atom_lattice_and_parent_child_671_regression`：校验全部 `4,096` 组 `(A,B,C)` 格公理、`1,296` 组父子组合，精确复现朴素继承 `671` 组违例、实时求交 `0` 组违例；
  - `scoped_grant_hard_blocks_forbidden_classes`：6 类高危动作全部硬编码拒绝；
  - `token_binding_exact_and_four_value_verify`：精确摘要/代际/策略/时间绑定，`Failed`/`Flaky`/`InfraError` 均禁止构造 `VerifiedCandidate`；
  - `wal_recovery_never_forges_credentials`：旧版本与缺证据事件禁止直造运行时凭证；
  - `all_10_fault_cutpoints_converge_safely_and_export_trace`：`10/10` 崩溃/竞态切点全部收敛安全态（`blind_retries=0`, `double_writes=0`），并导出 `rust_golden.jsonl`（7 events）；
  - `writeback_idempotency_roundtrip_and_conflict`：A→B→A 往返不吞单、同键异参拒绝、版本漂移报 `Conflict`；
  - `prop_action_manifest_no_concat_ambiguity` & `prop_projector_prefix_and_dedup_equivalence`（`proptest` 随机性质验证通过）。
- **负向编译失败测试（`trybuild`，5/5 真实 `rustc` 拒绝通过）**：
  - `deserialize_approval_token.rs` → `error[E0277]: ApprovalToken: serde::Deserialize<'de> is not satisfied`
  - `forge_integrated_struct.rs` → `error[E0451]: fields of struct AttemptMachine are private`
  - `forge_verified_candidate.rs` → `error[E0451]: fields of struct VerifiedCandidate are private`
  - `token_clone.rs` → `error[E0599]: no method named clone found for struct ApprovalToken`
  - `token_double_move.rs` → `error[E0382]: use of moved value: tok`

---

## 6. Trace Validation（`G9`）

- **`specs/traces/trace_validator.mjs`**：
  - 合法轨迹 **4/4 PASS**：`01_verified_merge_and_gc.jsonl` (6 events)、`02_scoped_unknown_and_dedup.jsonl` (5 events)、`03_flaky_escalates.jsonl` (3 events)、Rust 实时导出的 `rust_golden.jsonl` (7 events)。
  - 非法篡改轨迹 **8/8 精准拒绝并定位首个失效事件与定理 ID**：
    - `01_zero_verify_merge.jsonl` → `event#2 [T7]`
    - `02_candidate_swapped.jsonl` → `event#4 [T7]`
    - `03_stale_epoch_frame.jsonl` → `event#2 [F33]`
    - `04_token_double_consume.jsonl` → `event#5 [T4]`
    - `05_unknown_blind_retry.jsonl` → `event#4 [T8]`
    - `06_scoped_grant_protected_branch.jsonl` → `event#1 [T4]`
    - `07_gc_leased_tree.jsonl` → `event#2 [T2]`
    - `08_duplicate_delta_double_apply.jsonl` → `event#2 [T9]`
- **`specs/traces/TLA_TraceCheck.tla`（TLC 端）**：
  - `Valid` 轨迹可达 `cursor = Len(Trace)` 且 `merged = TRUE`（refinement witnessed）；
  - `InvalidZeroVerify` 轨迹在 `2 states` 处被卡断（未到达终点）。

---

## 7. 真实本地对抗探针（`G10`，`specs/probes/run_probes.sh`）

- **P1（A3 Git 隔离）**：PASS — Attempt 独立 `clone --local --no-hardlinks` 仓内植入 `.git/hooks/*`、`.husky/pre-commit`、`core.fsmonitor`、`filter.evil.clean` 并篡改自身 `refs/heads/main`；内核私有集成仓以 `GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null -c core.hooksPath=/dev/null -c core.fsmonitor=false -c transfer.fsckObjects=true` 拉取快进合并后，**0 植入代码执行**，主仓引用保持不变。
- **P2（A5 TOCTOU 防护）**：PASS — 批准后篡改实时工作树脚本，内核仅从冻结 `tree_oid` 物化副本执行，严格输出 `APPROVED_VERSION_V1`。
- **P3（macOS Tier 1 `sandbox-exec`）**：PASS — `realpath` 归一化后 `write_worktree=PASS`、`deny_read_secret=PASS`、`deny_write_outside=PASS`、`deny_egress=PASS`。
- **P4（A1~A8 覆盖矩阵）**：已全部映射至对应模型/单测/探针。
- **剩余跨平台验证项（待对应 OS Runner）**：Linux Tier 1（`bwrap` / Landlock + 出网代理 + `cgroup v2`）与 Windows Tier 1（`AppContainer` / 挂起创建入 `JobObject` / WSL2 微环境）以及真实第三方 CLI 嵌套沙箱集成实测，将在 Phase 1 CI 与 `ade-harness` 阶段补充实录。

---

## 8. `G1~G10` 准出门禁总表

| 门禁 | 状态 | 证据摘要 |
| :--- | :--- | :--- |
| **G1** 定理完整性 | PASS | `docs/ade-spec.md` v2.0 §4.1~§4.2 锁定 T1~T9 与 `A01~A15` |
| **G2** 模型可执行性 | PASS | `M1~M5` Quint 与 TLA+ 均含显式有限域、`Init`/`Next`/`TypeOK` |
| **G3** 安全零反例 | PASS | Quint 5×2,000 轨迹 + TLC 5 个完整 BFS 均 0 违例 |
| **G4** 活性无非法循环 | PASS | TLC `WorkResponse` / `ResourceResolution` / `MergeResponse` 全绿 |
| **G5** 正向覆盖见证 | PASS | Quint `17/17` 正向见证测试全绿（含失败传播、429、GC、`Flaky`、`Unknown`） |
| **G6** 反向守卫变异 | PASS | Quint `8/8` + TLC `5/5`（共 13 条反向变异）全部捕获预期反例 |
| **G7** 权限格/令牌证明与负向编译 | PASS（注） | Rust 穷举 `4,096`/`1,296` + `proptest` + `5/5` `trybuild` 全绿；`#[cfg(kani)]` harness 已就绪（待安装 `cargo-kani` 的 CI 执行符号验证） |
| **G8** 崩溃对账演练 | PASS | `10/10` 故障切点全收敛安全态，零盲目重试、零双写 |
| **G9** Trace Validation | PASS | Node 验证器 `4/4` 合法通过（含 Rust 导出）+ `8/8` 非法拒绝；TLC TraceCheck 通过 |
| **G10** 本地实测探针 | PASS（macOS） | `P1~P4` 全绿；Linux/Windows 探针列为 Phase 1 跨平台 CI 补测项 |

**结论：Phase 0 形式化验证门禁已具备进入 Phase 1（`crates/ade-proto` 与 `crates/ade-policy` 起步实现）的条件。**
