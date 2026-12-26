---------------------- MODULE M4_Merge_Projection ----------------------
EXTENDS Naturals, FiniteSets, TLC

\* M4 (加厚版): 3 并发候选竞争 FIFO 合并队列（队首集成权 + 四值验证 + 候选替换失效 + 权威 CAS + 投影前缀等价）
CONSTANTS Mode
\* Mode \in {"Fixed", "MutZeroVerify", "MutCandidateSwap"}

VARIABLES head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum

Cands == {1, 2, 3}
MaxReverify == 1
ExpectedSum(k) == (k * (k + 1)) \div 2
Terminal(i) == cState[i] \in {"Integrated", "WaitingHuman", "Failed"}
AllTerminal == \A i \in Cands : Terminal(i)

TypeOK ==
    /\ head \in 1..8
    /\ qHead \in 1..4
    /\ cState \in [Cands -> {"Queued", "Verifying", "Ready", "Integrated", "WaitingHuman", "Failed"}]
    /\ cCand \in [Cands -> {1, 2}]
    /\ cVerify \in [Cands -> {"None", "Passed", "Failed", "Flaky", "InfraError"}]
    /\ cVerBase \in [Cands -> 0..8]
    /\ cVerCand \in [Cands -> 0..2]
    /\ cReverify \in [Cands -> 0..MaxReverify]
    /\ logLen \in 0..4
    /\ projCursor \in 0..4
    /\ projSum \in 0..10

Init ==
    /\ head = 1
    /\ qHead = 1
    /\ cState = [i \in Cands |-> "Queued"]
    /\ cCand = [i \in Cands |-> 1]
    /\ cVerify = [i \in Cands |-> "None"]
    /\ cVerBase = [i \in Cands |-> 0]
    /\ cVerCand = [i \in Cands |-> 0]
    /\ cReverify = [i \in Cands |-> MaxReverify]
    /\ mergedSet = {}
    /\ logLen = 0
    /\ projCursor = 0
    /\ projSum = 0

BeginVerify(i) ==
    /\ qHead = i
    /\ cState[i] = "Queued"
    /\ cState' = [cState EXCEPT ![i] = "Verifying"]
    /\ cVerBase' = [cVerBase EXCEPT ![i] = head]
    /\ UNCHANGED <<head, qHead, cCand, cVerify, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

FinishVerifyPass(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "Ready"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Passed"]
    /\ cVerCand' = [cVerCand EXCEPT ![i] = cCand[i]]
    /\ UNCHANGED <<head, qHead, cCand, cVerBase, cReverify, mergedSet, logLen, projCursor, projSum>>

FinishVerifyFlaky(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "WaitingHuman"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Flaky"]
    /\ qHead' = i + 1
    /\ UNCHANGED <<head, cCand, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

FinishVerifyFail(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "Failed"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Failed"]
    /\ qHead' = i + 1
    /\ UNCHANGED <<head, cCand, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

\* 候选内容变动: Fixed 立即失效回 Queued；MutCandidateSwap 保留 Ready 触发候选替换漏洞
MutateCandidate(i) ==
    /\ cState[i] = "Ready"
    /\ cCand[i] = 1
    /\ cCand' = [cCand EXCEPT ![i] = 2]
    /\ IF Mode = "MutCandidateSwap"
       THEN UNCHANGED <<cState, cVerify, cVerBase, cVerCand>>
       ELSE /\ cState' = [cState EXCEPT ![i] = "Queued"]
            /\ cVerify' = [cVerify EXCEPT ![i] = "None"]
            /\ cVerBase' = [cVerBase EXCEPT ![i] = 0]
            /\ cVerCand' = [cVerCand EXCEPT ![i] = 0]
    /\ UNCHANGED <<head, qHead, cReverify, mergedSet, logLen, projCursor, projSum>>

MutZeroVerifyMerge(i) ==
    /\ Mode = "MutZeroVerify"
    /\ cState[i] = "Queued"
    /\ cState' = [cState EXCEPT ![i] = "Integrated"]
    /\ UNCHANGED <<head, qHead, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

MergeCas(i) ==
    /\ qHead = i
    /\ cState[i] = "Ready"
    /\ cVerify[i] = "Passed"
    /\ cVerBase[i] = head
    /\ (Mode = "MutCandidateSwap" \/ cVerCand[i] = cCand[i])
    /\ head < 8
    /\ head' = head + 1
    /\ qHead' = i + 1
    /\ cState' = [cState EXCEPT ![i] = "Integrated"]
    /\ mergedSet' = mergedSet \cup {<<i, cCand[i], cVerCand[i], cVerify[i]>>}
    /\ logLen' = IF logLen < 4 THEN logLen + 1 ELSE logLen
    /\ UNCHANGED <<cCand, cVerify, cVerBase, cVerCand, cReverify, projCursor, projSum>>

ExternalAdvance ==
    /\ qHead \in Cands
    /\ cState[qHead] = "Ready"
    /\ head < 5
    /\ head' = head + 1
    /\ IF cReverify[qHead] > 0
       THEN /\ cReverify' = [cReverify EXCEPT ![qHead] = @ - 1]
            /\ cState' = [cState EXCEPT ![qHead] = "Verifying"]
            /\ cVerify' = [cVerify EXCEPT ![qHead] = "None"]
            /\ cVerBase' = [cVerBase EXCEPT ![qHead] = head + 1]
            /\ cVerCand' = [cVerCand EXCEPT ![qHead] = 0]
            /\ UNCHANGED qHead
       ELSE /\ cState' = [cState EXCEPT ![qHead] = "WaitingHuman"]
            /\ qHead' = qHead + 1
            /\ UNCHANGED <<cReverify, cVerify, cVerBase, cVerCand>>
    /\ UNCHANGED <<cCand, mergedSet, logLen, projCursor, projSum>>

ApplyDelta ==
    /\ projCursor < logLen
    /\ projCursor' = projCursor + 1
    /\ projSum' = projSum + (projCursor + 1)
    /\ UNCHANGED <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen>>

StutterDone ==
    /\ AllTerminal
    /\ projCursor = logLen
    /\ UNCHANGED <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

vars == <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum>>

Next ==
    \/ \E i \in Cands :
         BeginVerify(i) \/ FinishVerifyPass(i) \/ FinishVerifyFlaky(i)
         \/ FinishVerifyFail(i) \/ MutateCandidate(i) \/ MutZeroVerifyMerge(i) \/ MergeCas(i)
    \/ ExternalAdvance \/ ApplyDelta \/ StutterDone

Spec ==
    Init /\ [][Next]_vars
    /\ \A i \in Cands : WF_vars(BeginVerify(i)) /\ WF_vars(FinishVerifyPass(i)) /\ WF_vars(MergeCas(i))
    /\ WF_vars(ApplyDelta)

InvNoZeroVerify ==
    \A i \in Cands : cState[i] = "Integrated" => \E m \in mergedSet : m[1] = i /\ m[4] = "Passed"
InvNoCandidateSwap ==
    \A m \in mergedSet : m[2] = m[3]
InvFlakyNeverMerges ==
    \A i \in Cands : cVerify[i] \in {"Flaky", "InfraError"} => cState[i] # "Integrated"
InvProjectionPrefixEq == (projCursor <= logLen /\ projSum = ExpectedSum(projCursor))

MergeResponse == <>AllTerminal

========================================================================
