# Phase 0 形式化规约目录（`specs/`）

> **当前状态**：[docs/ade-spec.md](file:///Users/gyanano/Workspace/Projects/app/Tomo/docs/ade-spec.md) **v2.1（Wave E：E1–E7）** 形式化验证门禁已全量通过（61 条 Lean 4 无界定理零 `sorryAx`、13/13 Quint 变异、8/8 TLC 变异、9/9 Kani、8/19 Trace 精确校验、P1–P4 实测探针全绿）。

## 目录结构规划

- `quint/`：主状态机与安全/计数不变量模型（`.qnt`），基于 Quint 工具链执行类型检查、有限域模拟、不变量校验与反向守卫变异检验。
- `tla/`：需要 **TLC** 执行完整可达图、死锁与弱公平活性（`□◇`）穷举检验的规约与配置（`.tla` / `.cfg`）。（需要本地 Java Runtime。）
- `traces/`：Rust 微内核规范化运行迹（JSONL）↔ Quint/TLC 状态机的 **Trace Validation** 映射表、精化检查脚本与正/反回归样例。（临时运行输出由 `.gitignore` 忽略。）
- （Lean 4 与 Apalache 已按 v2.0 裁决降级为 `[P2-后置扩展]`，不作为 Phase 0 强制依赖。）

## Phase 0 `4+1` 核心模型矩阵（对应 v2.0 §4 & `reviews/synthesis.md` §5.2）

| 模型 | 覆盖定理 | 最小规模建议 | 核心检查目标 |
| :--- | :--- | :--- | :--- |
| **M1 编排与派生** | T1、T3、T5 | 3 工单、3~4 Attempt、深度 2、2 发布者 | 依赖 `Succeeded` 守卫、失败传播、Best-of-N 唯一赢家、总派生预算、CAS 条件版本发布 |
| **M2 租约、资源与恢复** | T2、T6、T8 | 2 Attempt、1~2 棵树、2 代际、K=1/2、1~2 槽位 | 脑裂双写、GC 代际竞态、父子槽位死锁、逆序锁死锁、429 冷却上限、进程退出确认回收 |
| **M3 授权与外部效果** | T4、T8 | 2 Attempt、2 轮、2 请求/令牌、2 效果 | 令牌串单/重放/过期、`ScopedGrant` 硬拒边界、原子消费写 `Intent`、父子权限实时求交、`Unknown` 禁盲重试 |
| **M4 合并队列与投影** | T7、T5、T9 | 1 引用、3~4 候选、有限外部推进、短事件序列 | 零验证合入阻断、候选替换、权威引用 CAS、队首集成权与防饿死、`(version, from, to]` 游标等价 |
| **M5 跨域组合回归** | T2/T4/T6/T7/T8 | 2 Attempt、1 树、1 重载许可、1 外部效果 | 审批后取消、重载期间崩溃、合并后回写崩溃的跨域假设一致性 |

## 工具链分工

- **Quint**：类型化状态机、参数化探索、正向覆盖见证、反向守卫变异检验；
- **TLC**：小规模全量状态空间、死锁、弱公平活性（`WorkResponse`/`ResourceResolution`/`MergeResponse`）；
- **Kani**（独立验证夹具，不入 `crates/` 业务源码）：`CapSet` 权限格、实时父子棘轮、`ApprovalToken` 精确绑定与单次消费；
- **`proptest` / `trybuild`**：`ActionManifest` 规范化、回写幂等、折叠等价、4 类不可伪造凭证负向编译失败测试。

## Phase 0 准出门禁（G1~G10）

1. **G1** T1~T9 均含唯一编号、精确公式、环境假设矩阵归属（`A01~A15`）与验证载体；
2. **G2** M1~M5 均含显式有限参数域、`Init`/`Next`/`TypeOK` 与可复跑命令；
3. **G3** M1~M5 全部安全/动作不变量在声明有限域内零反例；
4. **G4** TLC 在弱公平 + 有限超时假设下对核心响应活性零反例；
5. **G5** 预算归零、`Cooldown` 退出、拒绝、GC、`VerifyFailed`/`Flaky`、`Unknown` 均有可达正向见证；
6. **G6** 故意删除至少 8 条关键守卫（GC 代际、版本条件、请求 ID、冷却上限、父子释槽、验证证明、`Unknown` 禁重试、Delta 去重）均被检测出反例；
7. **G7** 权限格、实时棘轮、令牌绑定 Kani 证明全绿，4 类凭证绕过负向编译测试全按预期失败；
8. **G8** 10 个核心崩溃/竞态故障切点全部收敛至安全态，零盲目重放；
9. **G9** Trace Validation 合法运行迹 100% 接受，非法/跳步/缺证据样本 100% 拒绝并精准定位首个失效事件；
10. **G10** Tier 1 轻量沙箱、独立 `GIT_DIR` 无 Hook 私有集成仓合并、内核代执行 `ActionManifest` 与 `A1~A8` 对抗用例完成实测归档。
