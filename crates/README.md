# Rust Workspace 规划说明（`crates/`）

> **Phase 1 准入已达成**：Phase 0 Tier-B 形式化证明与 `G1~G10` 门禁已全部通过（见 [specs/PHASE0_EVIDENCE.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/specs/PHASE0_EVIDENCE.md)），本目录严格遵循 [docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md) v2.0 第 5.1 节的六 Crate 单向无环分层推进 Phase 1 实现。

## 规划 Crate 分层（对应 `docs/ade-spec.md` v2.0 第 5.1 节，零新增）

| Crate | 职责边界（v2.0 修订） | 允许依赖的下层 |
| :--- | :--- | :--- |
| `ade-proto` | 零业务逻辑纯契约：`RepoId`/`TargetRef`/`Principal`/代际与因果 ID、`EventEnvelope`、`ActorEventEnvelope`、`ActionManifest`、效果账本状态、运行迹 DTO 与进程外 JSON-RPC 插件 Schema（已移除重复的 `TicketConnector` Rust Trait） | 无（纯契约） |
| `ade-policy` | 纯函数权限格 `CapSet`、实时父子求交、受保护路径集、风险分级、Phase 1 原生 L0 三分授权（`OneShotApproval` / `ScopedGrant` / `AmendPolicy`）与 **`ApprovalToken` 唯一受控签发边界**（接入 `Kani` / `trybuild` / `proptest`） | `ade-proto` |
| `ade-workspace` | 独立 `GIT_DIR`（APFS/btrfs/xfs 首选 CoW reflink，`alternates` 回退）+ 内核私有集成仓（禁用 Hook/`fsmonitor`/`filter.*`）、`GitOpClass` 锁、租约状态机（含人类/隔离/GC 前私有快照）与外置 `WorkspaceProvisioner` 接口 | `ade-proto` |
| `ade-harness` | Driver + Handler 双层非阻塞执行体、三层可插拔 `SandboxProvider`（`LocalTrusted` / `NativeLightweight` / `ContainerOrRemote`）、跨平台进程监督（`(boot_id, pid, start_time)`）、`SessionRef` 恢复与 CLI 错误归一化 | `ade-proto` |
| `ade-kernel` | `WorkItem`/`Attempt` 双层调度、DAG 守卫、唯一赢家、队首集成权合并队列、`VerifiedCandidate` 沙箱验证（四值 `VerifyOutcome`）、两阶段外部效果账本、认证裁决入口、监督者重型许可账本与 4 阶段受控 WAL 恢复 | `ade-proto`、`ade-policy`、`ade-workspace`、`ade-harness` |
| `ade-projector` | 纯只读 `ViewProjector`（无副作用、写平面非阻塞、`(projector_version, from_cursor_exclusive, to_cursor_inclusive]` 游标前缀一致性） | `ade-proto`（严禁逆向依赖内核可变状态） |

## 准入条件

1. `specs/` 下 Phase 0 形式化验证与 `G1~G10` 门禁全部绿灯（见 [specs/README.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/specs/README.md)）；
2. 进入实现后，优先落地 `ade-proto` 与 `ade-policy` 的最小类型契约、4 类不可伪造凭证（`ExclusiveWorktreeLease`、`ApprovalToken`、`VerifiedCandidate`、`MergeReceipt`）与 Kani/`trybuild` 测试，再逐阶段推进 Phase 1+ 业务实现。
