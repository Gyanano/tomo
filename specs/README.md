# Phase 0 形式化规约目录（`specs/`）

本目录用于存放 ADE 微内核的 Phase 0 形式化验证模型与一致性校验资产。

> **Spec-First 约束**：在 `docs/ade-spec.md` 完成双模型盲测、交叉收敛（`reviews/synthesis.md`）并冻结为 **v2.0** 之前，本目录仅保留规划说明，暂不写入正式模型文件。

## 规划子目录

- `quint/`：核心微内核状态机与安全/计数不变量模型（`.qnt`），优先覆盖状态跃迁、租约互斥、令牌消费、预算/信号量与合并队列 CAS 校验。
- `tla/`：需要 TLC / Apalache 进行强时序活性检验（`□◇`）、死锁/活锁排查及故障注入穷举的规约与配置（`.tla` / `.cfg`）。
- `traces/`：Rust 微内核运行迹（WAL / `EventEnvelope` 归一化 JSONL）与 Quint/TLA+ 状态机之间的 **Trace Validation** 映射脚本与回归样例（仅保留最小脱敏样例；运行期临时输出已被 `.gitignore` 忽略）。

## 与主规约定理（T1~T9）的映射

| 定理 | 核心性质 | 规划验证载体 |
| :--- | :--- | :--- |
| T1 | DAG 拓扑序与外部回写幂等 | `quint/` + `proptest` |
| T2 | 工作区排他写与安全 GC | `quint/` / `tla/` |
| T3 | 交付物不可变与派生有界终止 | `quint/` + `Kani` / 良基归纳 |
| T4 | 高危副作用不可绕过与权限单调收紧 | `tla/` + `Kani`（权限格与令牌） |
| T5 | 无静默黑洞与冒泡可达性活性 | `tla/`（TLC 公平性检验） |
| T6 | 预算有界收敛与重负载信号量无死锁 | `quint/` / `tla/` |
| T7 | 分支集成线性化与基线一致性 | `tla/`（合并队列 CAS 模型） |
| T8 | 崩溃恢复幂等与悬空租约确定性回收 | `tla/`（`HostCrash` 故障注入） |
| T9 | 读写平面无干扰与事件折叠确定性 | `Kani` / `proptest` 等价性测试 |

（具体定理修正与验证分工以最终冻结的 `docs/ade-spec.md` v2.0 为准。）

## Phase 0 准出门禁

1. `docs/ade-spec.md` v2.0 正式冻结且完成双模型盲测 P0 项闭环；
2. `specs/quint/` 与 `specs/tla/` 对核心安全、活性与崩溃恢复模型检测零反例；
3. Trace Validation 验证脚本就绪，确保后续 Rust 内核运行迹可与形式化模型自动对齐；
4. 涉及权限格、单调棘轮与一次性审批令牌的 Rust 契约通过 Kani 符号校验。
