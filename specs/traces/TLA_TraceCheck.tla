--------------------------- MODULE TLA_TraceCheck ---------------------------
EXTENDS Naturals, Sequences, TLC

\* G9: TLC 端 Trace Refinement 校验包装器
\* 断言合法运行迹可达 cursor = Len(Trace)，篡改的零验证合入运行迹不可达 cursor = Len(Trace)
CONSTANTS Mode
\* Mode \in {"Valid", "InvalidZeroVerify"}

VARIABLES cursor, aState, verified, merged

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

Trace == IF Mode = "Valid" THEN ValidTrace ELSE InvalidTrace

Init ==
    /\ cursor = 0
    /\ aState = "Queued"
    /\ verified = FALSE
    /\ merged = FALSE

Step ==
    /\ cursor < Len(Trace)
    /\ LET act == Trace[cursor + 1] IN
       \/ (act = "AcquireLease" /\ aState = "Queued" /\ aState' = "Executing" /\ UNCHANGED <<verified, merged>>)
       \/ (act = "SubmitCandidate" /\ aState = "Executing" /\ aState' = "Verifying" /\ UNCHANGED <<verified, merged>>)
       \/ (act = "VerifyPassed" /\ aState = "Verifying" /\ aState' = "ReadyToMerge" /\ verified' = TRUE /\ UNCHANGED merged)
       \/ (act = "MergeCasCommitted" /\ aState = "ReadyToMerge" /\ verified /\ aState' = "Integrated" /\ merged' = TRUE)
    /\ cursor' = cursor + 1

Done ==
    /\ cursor = Len(Trace)
    /\ UNCHANGED <<cursor, aState, verified, merged>>

Next == Step \/ Done
Spec == Init /\ [][Next]_<<cursor, aState, verified, merged>>

\* 用于反向测试：若 Valid，TLC 必须能违反此不变量（证明 cursor = Len(Trace) 可达！）；
\* 若 InvalidZeroVerify，TLC 不得违反此不变量（证明非法轨迹在到达终点前被卡断拒绝！）
InvTraceNotComplete == ~(cursor = Len(Trace) /\ merged)

=============================================================================
