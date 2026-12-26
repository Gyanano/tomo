# Rust Workspace 规划说明（`crates/`）

> **Spec-First 禁令**：在 `docs/ade-spec.md` v2.0 冻结且 `specs/` 下 Phase 0 形式化模型验证全部通过之前，**严禁在本目录下创建 `Cargo.toml` 或任何 `.rs` 业务实现代码**。本文件仅用于锁定架构分层与依赖方向。

## 规划 Crate 分层（对应 `docs/ade-spec.md` 第 5.1 节）

| Crate | 职责边界 | 允许依赖的下层 |
| :--- | :--- | :--- |
| `ade-proto` | 零业务逻辑的数据契约层：强类型 ID、`EventEnvelope`、`KernelCommand`、JSON-RPC/MCP/ACP 协议消息与能力位图 | 无（纯契约） |
| `ade-policy` | 纯函数策略求值器、权限偏序格（`⊆`）、单调棘轮与一次性哈希绑定 `ApprovalToken`（接入 `Kani` 与 `proptest`） | `ade-proto` |
| `ade-workspace` | Git Worktree 池、仓库级 `.git` 串行队列、Bootstrap 初始化钩子、只读快照与安全 GC | `ade-proto` |
| `ade-harness` | Driver + Handler 双层非阻塞执行体契约：OS 进程树强绑定（JobObject / PGID）、stdio 帧解析与超时/心跳解耦 | `ade-proto` |
| `ade-kernel` | DAG 调度器、预算/重负载信号量、CAS 共享黑板、串行合并队列、人类仲裁与 SQLite WAL 事件溯源引擎 | `ade-proto`、`ade-policy`、`ade-workspace`、`ade-harness` |
| `ade-projector` | 只读 `ViewProjector` 投影集（收件箱、看板、Bot 阵列宫格、只读预览、DAG/泳道）与节流 delta 推送器 | `ade-proto`（严禁逆向依赖内核可变状态） |

## 准入条件

1. Phase 0 形式化验证全部绿灯（见 `specs/README.md`）；
2. 优先落地 `ade-proto` 与 `ade-policy` 的最小类型契约、Typestate 签名与 Kani Proof Harness，通过编译期与符号验证门禁后，再逐阶段推进 Phase 1+ 业务实现。
