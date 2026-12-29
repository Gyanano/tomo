--------------------------- MODULE TLA_TraceCheck ---------------------------
EXTENDS Naturals, Sequences, TLC

\* G9: TLC 端 Trace Refinement 校验包装器
\* 断言合法运行迹可达 cursor = Len(Trace)，篡改的运行迹不可达 cursor = Len(Trace)
\* v2.1 增量：v3 运行迹（SpawnWorker / ChildReturned / ResumeFromChildren 与 Returned 状态），
\*           以及"Worker 胜出"的非法运行迹
\* v2.2 增量：v4 运行迹（ApproveAndAmend、规则放行、中断与归属者续接、非代码自主完结），
\*           以及"非归属者续接"的非法运行迹
CONSTANTS Mode
\* Mode \in {"Valid", "InvalidZeroVerify", "ValidV3Worker", "InvalidV3WorkerWins",
\*           "ValidV4OwnerResume", "InvalidV4NonOwnerResume"}

VARIABLES cursor, aState, verified, merged, cState, v4

ValidTrace == <<
    "AcquireLease",
    "SubmitCandidate",
    "VerifyPassed",
    "MergeCasCommitted"
>>

InvalidTrace == <<
    "AcquireLease",
    "MergeCasCommitted"
>>

\* v3：父尝试派生子尝试，子尝试返回，父尝试唤醒并经验证合并胜出
ValidV3Trace == <<
    "AcquireLease",
    "SpawnWorker",
    "ChildStart",
    "ChildReturned",
    "ResumeFromChildren",
    "SubmitCandidate",
    "VerifyPassed",
    "MergeCasCommitted"
>>

\* v3 非法：子尝试（Worker）试图直接合并胜出
InvalidV3Trace == <<
    "AcquireLease",
    "SpawnWorker",
    "ChildStart",
    "ChildMergeCasCommitted"
>>

\* v4：卡片选择 Always 并由规则放行；子尝试中断后由父尝试（归属者）续接；父尝试以非代码方式自主完结
ValidV4Trace == <<
    "AcquireLease",
    "CardRaised",
    "ApproveAndAmend",
    "RuleIntent",
    "RuleDispatch",
    "RuleEffectCommitted",
    "SpawnWorker",
    "ChildStart",
    "ChildInterrupted",
    "ResumeFromInterruptedChild",
    "ReserveBudget",
    "OwnerResumeChild",
    "ChildReturned",
    "PolicyCompleteNonCode"
>>

\* v4 非法：不是归属者的尝试请求续接中断的子尝试
InvalidV4Trace == <<
    "AcquireLease",
    "SpawnWorker",
    "ChildStart",
    "ChildInterrupted",
    "ResumeFromInterruptedChild",
    "ReserveBudget",
    "NonOwnerResumeChild",
    "ChildReturned",
    "PolicyCompleteNonCode"
>>

Trace ==
    CASE Mode = "Valid" -> ValidTrace
      [] Mode = "InvalidZeroVerify" -> InvalidTrace
      [] Mode = "ValidV3Worker" -> ValidV3Trace
      [] Mode = "InvalidV3WorkerWins" -> InvalidV3Trace
      [] Mode = "ValidV4OwnerResume" -> ValidV4Trace
      [] Mode = "InvalidV4NonOwnerResume" -> InvalidV4Trace

\* 子尝试的父尝试编号，以及每个续接动作的调用者编号（取自会话绑定）
ParentId == 1
ResumeCaller(act) == IF act = "OwnerResumeChild" THEN 1 ELSE 3

V4Actions == {
    "CardRaised", "ApproveAndAmend", "RuleIntent", "RuleDispatch", "RuleEffectCommitted",
    "ChildInterrupted", "ResumeFromInterruptedChild", "ReserveBudget",
    "OwnerResumeChild", "NonOwnerResumeChild", "PolicyCompleteNonCode" }

Init ==
    /\ cursor = 0
    /\ aState = "Queued"
    /\ verified = FALSE
    /\ merged = FALSE
    /\ cState = "None"
    /\ v4 = [rule |-> FALSE, effect |-> "None", visible |-> FALSE, reserved |-> FALSE, noncode |-> FALSE]

V4Step(act) ==
    \/ (act = "CardRaised" /\ aState = "Executing" /\ aState' = "WaitingHuman" /\ UNCHANGED <<verified, merged, cState, v4>>)
    \* ApproveAndAmend：规则写入与请求关闭在同一步完成
    \/ (act = "ApproveAndAmend" /\ aState = "WaitingHuman" /\ aState' = "Executing" /\ v4' = [v4 EXCEPT !.rule = TRUE] /\ UNCHANGED <<verified, merged, cState>>)
    \/ (act = "RuleIntent" /\ aState = "Executing" /\ v4.rule /\ v4.effect = "None" /\ v4' = [v4 EXCEPT !.effect = "Intent"] /\ UNCHANGED <<aState, verified, merged, cState>>)
    \* T4.8(f)：Tx2 重检规则仍然有效
    \/ (act = "RuleDispatch" /\ v4.rule /\ v4.effect = "Intent" /\ v4' = [v4 EXCEPT !.effect = "Dispatching"] /\ UNCHANGED <<aState, verified, merged, cState>>)
    \/ (act = "RuleEffectCommitted" /\ v4.effect = "Dispatching" /\ v4' = [v4 EXCEPT !.effect = "Committed"] /\ UNCHANGED <<aState, verified, merged, cState>>)
    \/ (act = "ChildInterrupted" /\ cState = "Executing" /\ cState' = "Interrupted" /\ v4' = [v4 EXCEPT !.visible = TRUE] /\ UNCHANGED <<aState, verified, merged>>)
    \/ (act = "ResumeFromInterruptedChild" /\ aState = "WaitingChildren" /\ cState = "Interrupted" /\ aState' = "Executing" /\ UNCHANGED <<verified, merged, cState, v4>>)
    \/ (act = "ReserveBudget" /\ ~v4.reserved /\ v4' = [v4 EXCEPT !.reserved = TRUE] /\ UNCHANGED <<aState, verified, merged, cState>>)
    \* T5.2(c)：归属者处于 Executing，预算已预留
    \/ (act \in {"OwnerResumeChild", "NonOwnerResumeChild"} /\ cState = "Interrupted" /\ ResumeCaller(act) = ParentId
        /\ aState = "Executing" /\ v4.reserved /\ cState' = "Executing"
        /\ v4' = [v4 EXCEPT !.visible = FALSE, !.reserved = FALSE] /\ UNCHANGED <<aState, verified, merged>>)
    \* T1.5：没有未终结的效果，也没有仍在运行或中断的子尝试
    \/ (act = "PolicyCompleteNonCode" /\ aState = "Executing" /\ v4.effect \in {"None", "Committed"} /\ cState \in {"None", "Returned"}
        /\ aState' = "Integrated" /\ v4' = [v4 EXCEPT !.noncode = TRUE] /\ UNCHANGED <<verified, merged, cState>>)

Step ==
    /\ cursor < Len(Trace)
    /\ LET act == Trace[cursor + 1] IN
       \/ (act = "AcquireLease" /\ aState = "Queued" /\ aState' = "Executing" /\ UNCHANGED <<verified, merged, cState>>)
       \/ (act = "SubmitCandidate" /\ aState = "Executing" /\ aState' = "Verifying" /\ UNCHANGED <<verified, merged, cState>>)
       \/ (act = "VerifyPassed" /\ aState = "Verifying" /\ aState' = "ReadyToMerge" /\ verified' = TRUE /\ UNCHANGED <<merged, cState>>)
       \/ (act = "MergeCasCommitted" /\ aState = "ReadyToMerge" /\ verified /\ aState' = "Integrated" /\ merged' = TRUE /\ UNCHANGED <<verified, cState>>)
       \/ (act = "SpawnWorker" /\ aState = "Executing" /\ cState = "None" /\ aState' = "WaitingChildren" /\ cState' = "Queued" /\ UNCHANGED <<verified, merged>>)
       \/ (act = "ChildStart" /\ cState = "Queued" /\ cState' = "Executing" /\ UNCHANGED <<aState, verified, merged>>)
       \/ (act = "ChildReturned" /\ cState = "Executing" /\ cState' = "Returned" /\ UNCHANGED <<aState, verified, merged>>)
       \/ (act = "ResumeFromChildren" /\ aState = "WaitingChildren" /\ cState = "Returned" /\ aState' = "Executing" /\ UNCHANGED <<verified, merged, cState>>)
       \* T1.3：Worker 永不胜出。子尝试的合并动作没有任何使能条件
       \/ (act = "ChildMergeCasCommitted" /\ FALSE /\ UNCHANGED <<aState, verified, merged, cState>>)
       \/ V4Step(act)
    /\ (IF Trace[cursor + 1] \in V4Actions THEN TRUE ELSE UNCHANGED v4)
    /\ cursor' = cursor + 1

Done ==
    /\ cursor = Len(Trace)
    /\ UNCHANGED <<cursor, aState, verified, merged, cState, v4>>

Next == Step \/ Done
Spec == Init /\ [][Next]_<<cursor, aState, verified, merged, cState, v4>>

\* 合法终点：验证合并；非代码完结；中断暂挂并且收件箱可见
LegalEnd == merged \/ v4.noncode \/ (cState = "Interrupted" /\ v4.visible)

\* 用于反向测试：若运行迹合法，TLC 必须能违反此不变量（证明 cursor = Len(Trace) 可达！）；
\* 若运行迹非法，TLC 不得违反此不变量（证明非法轨迹在到达终点前被卡断拒绝！）
InvTraceNotComplete == ~(cursor = Len(Trace) /\ LegalEnd)

=============================================================================
