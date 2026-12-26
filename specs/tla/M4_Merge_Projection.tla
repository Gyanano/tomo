---------------------- MODULE M4_Merge_Projection ----------------------
EXTENDS Naturals, FiniteSets, TLC

\* M4: 队首集成权合并队列 + 四值验证 + 权威 CAS + 游标前缀投影
CONSTANTS Mode
\* Mode \in {"Fixed", "MutZeroVerify"}

VARIABLES head, cState, verify, reverifyLeft, merged, logLen, projCursor, projSum

MaxReverify == 1
ExpectedSum(k) == (k * (k + 1)) \div 2
Terminal == cState \in {"Integrated", "WaitingHuman", "Failed"}

TypeOK ==
    /\ head \in 1..3
    /\ cState \in {"Queued", "Verifying", "ReadyToMerge", "Integrated", "WaitingHuman", "Failed"}
    /\ verify \in {"None", "Passed", "Failed", "Flaky", "InfraError"}
    /\ reverifyLeft \in 0..MaxReverify
    /\ logLen \in 0..3
    /\ projCursor \in 0..3
    /\ projSum \in 0..6

Init ==
    /\ head = 1
    /\ cState = "Queued"
    /\ verify = IF Mode = "MutZeroVerify" THEN "Passed" ELSE "None"
    /\ reverifyLeft = MaxReverify
    /\ merged = FALSE
    /\ logLen = 0
    /\ projCursor = 0
    /\ projSum = 0

BeginVerify ==
    /\ cState = "Queued"
    /\ cState' = "Verifying"
    /\ UNCHANGED <<head, verify, reverifyLeft, merged, logLen, projCursor, projSum>>

FinishVerifyPass ==
    /\ cState = "Verifying"
    /\ cState' = "ReadyToMerge"
    /\ verify' = "Passed"
    /\ UNCHANGED <<head, reverifyLeft, merged, logLen, projCursor, projSum>>

FinishVerifyFlaky ==
    /\ cState = "Verifying"
    /\ cState' = "WaitingHuman"
    /\ verify' = "Flaky"
    /\ UNCHANGED <<head, reverifyLeft, merged, logLen, projCursor, projSum>>

FinishVerifyFail ==
    /\ cState = "Verifying"
    /\ cState' = "Failed"
    /\ verify' = "Failed"
    /\ UNCHANGED <<head, reverifyLeft, merged, logLen, projCursor, projSum>>

\* 变异: 复现 v1.0 零验证合入（从 Queued 直接跳到 Integrated）
MutZeroVerifyMerge ==
    /\ Mode = "MutZeroVerify"
    /\ cState = "Queued"
    /\ cState' = "Integrated"
    /\ merged' = FALSE
    /\ UNCHANGED <<head, verify, reverifyLeft, logLen, projCursor, projSum>>

MergeCas ==
    /\ cState = "ReadyToMerge"
    /\ verify = "Passed"
    /\ cState' = "Integrated"
    /\ merged' = TRUE
    /\ head' = IF head < 3 THEN head + 1 ELSE head
    /\ logLen' = IF logLen < 3 THEN logLen + 1 ELSE logLen
    /\ UNCHANGED <<verify, reverifyLeft, projCursor, projSum>>

ExternalAdvance ==
    /\ cState = "ReadyToMerge"
    /\ head < 3
    /\ head' = head + 1
    /\ logLen' = IF logLen < 3 THEN logLen + 1 ELSE logLen
    /\ IF reverifyLeft > 0
       THEN /\ reverifyLeft' = reverifyLeft - 1
            /\ cState' = "Verifying"
            /\ verify' = "None"
       ELSE /\ cState' = "WaitingHuman"
            /\ UNCHANGED <<reverifyLeft, verify>>
    /\ UNCHANGED <<merged, projCursor, projSum>>

ApplyDelta ==
    /\ projCursor < logLen
    /\ projCursor' = projCursor + 1
    /\ projSum' = projSum + (projCursor + 1)
    /\ UNCHANGED <<head, cState, verify, reverifyLeft, merged, logLen>>

StutterDone ==
    /\ Terminal
    /\ projCursor = logLen
    /\ UNCHANGED <<head, cState, verify, reverifyLeft, merged, logLen, projCursor, projSum>>

vars == <<head, cState, verify, reverifyLeft, merged, logLen, projCursor, projSum>>

Next ==
    \/ BeginVerify \/ FinishVerifyPass \/ FinishVerifyFlaky \/ FinishVerifyFail
    \/ MutZeroVerifyMerge \/ MergeCas \/ ExternalAdvance \/ ApplyDelta \/ StutterDone

Spec ==
    Init /\ [][Next]_vars
    /\ WF_vars(BeginVerify)
    /\ WF_vars(FinishVerifyPass)
    /\ WF_vars(MergeCas)
    /\ WF_vars(ApplyDelta)

InvNoZeroVerify == (cState = "Integrated" => (merged /\ verify = "Passed"))
InvFlakyNeverMerges == (verify \in {"Flaky", "InfraError"} => cState # "Integrated")
InvProjectionPrefixEq == (projCursor <= logLen /\ projSum = ExpectedSum(projCursor))

\* T5/T7: 合并队列最终一定响应（合入、失败、或显式升级人工）
MergeResponse == <>Terminal

========================================================================
