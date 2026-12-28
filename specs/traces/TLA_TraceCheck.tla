--------------------------- MODULE TLA_TraceCheck ---------------------------
EXTENDS Naturals, Sequences, TLC

\* G9: TLC 端 Trace Refinement 校验包装器
\* 断言合法运行迹可达 cursor = Len(Trace)，篡改的运行迹不可达 cursor = Len(Trace)
\* v2.1 增量：v3 运行迹（SpawnWorker / ChildReturned / ResumeFromChildren 与 Returned 状态），
\*           以及"Worker 胜出"的非法运行迹
CONSTANTS Mode
\* Mode \in {"Valid", "InvalidZeroVerify", "ValidV3Worker", "InvalidV3WorkerWins"}

VARIABLES cursor, aState, verified, merged, cState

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

Trace ==
    CASE Mode = "Valid" -> ValidTrace
      [] Mode = "InvalidZeroVerify" -> InvalidTrace
      [] Mode = "ValidV3Worker" -> ValidV3Trace
      [] OTHER -> InvalidV3Trace

Init ==
    /\ cursor = 0
    /\ aState = "Queued"
    /\ verified = FALSE
    /\ merged = FALSE
    /\ cState = "None"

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
    /\ cursor' = cursor + 1

Done ==
    /\ cursor = Len(Trace)
    /\ UNCHANGED <<cursor, aState, verified, merged, cState>>

Next == Step \/ Done
Spec == Init /\ [][Next]_<<cursor, aState, verified, merged, cState>>

\* 用于反向测试：若运行迹合法，TLC 必须能违反此不变量（证明 cursor = Len(Trace) 可达！）；
\* 若运行迹非法，TLC 不得违反此不变量（证明非法轨迹在到达终点前被卡断拒绝！）
InvTraceNotComplete == ~(cursor = Len(Trace) /\ merged)

=============================================================================
