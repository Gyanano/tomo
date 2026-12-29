---------------------- MODULE M4_Merge_Projection ----------------------
EXTENDS Naturals, FiniteSets, TLC

\* M4 (加厚版): 3 并发候选竞争 FIFO 合并队列（队首集成权 + 四值验证 + 候选替换失效 + 权威 CAS + 投影前缀等价）
CONSTANTS Mode
\* Mode \in {"Fixed", "MutZeroVerify", "MutCandidateSwap", "MutEnqueueOnlyCheck", "MutReverifyBudgetReset"}
\* v2.2 增量（T7.2 强化、T7.5、T5 重证）：
\*   pol      Protected 与 Recipe 节摘要的抽象，可以无限次来回变化
\*   verPol   验证证明绑定的摘要
\*   prot     目标分支是否已列为受保护
\*   "Integrating" 表示已写入 AutoMerge 的持久合并意图，等待 CAS 时的最终守卫

VARIABLES head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum,
    pol, verPol, prot, badCas

v22 == <<pol, verPol, prot, badCas>>
Cands == {1, 2, 3}
MaxReverify == 1
ExpectedSum(k) == (k * (k + 1)) \div 2
Terminal(i) == cState[i] \in {"Integrated", "WaitingHuman", "Failed"}
AllTerminal == \A i \in Cands : Terminal(i)

TypeOK ==
    /\ head \in 1..8
    /\ qHead \in 1..4
    /\ cState \in [Cands -> {"Queued", "Verifying", "Ready", "Integrating", "Integrated", "WaitingHuman", "Failed"}]
    /\ cCand \in [Cands -> {1, 2}]
    /\ cVerify \in [Cands -> {"None", "Passed", "Failed", "Flaky", "InfraError"}]
    /\ cVerBase \in [Cands -> 0..8]
    /\ cVerCand \in [Cands -> 0..2]
    /\ cReverify \in [Cands -> 0..MaxReverify]
    /\ logLen \in 0..4
    /\ projCursor \in 0..4
    /\ projSum \in 0..10
    /\ pol \in {0, 1}
    /\ verPol \in [Cands -> {0, 1}]
    /\ prot \in BOOLEAN
    /\ badCas \in BOOLEAN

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
    /\ pol = 0
    /\ verPol = [i \in Cands |-> 0]
    /\ prot = FALSE
    /\ badCas = FALSE

BeginVerify(i) ==
    /\ qHead = i
    /\ cState[i] = "Queued"
    /\ cState' = [cState EXCEPT ![i] = "Verifying"]
    /\ cVerBase' = [cVerBase EXCEPT ![i] = head]
    /\ UNCHANGED <<head, qHead, cCand, cVerify, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

FinishVerifyPass(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "Ready"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Passed"]
    /\ cVerCand' = [cVerCand EXCEPT ![i] = cCand[i]]
    /\ verPol' = [verPol EXCEPT ![i] = pol]
    /\ UNCHANGED <<head, qHead, cCand, cVerBase, cReverify, mergedSet, logLen, projCursor, projSum, pol, prot, badCas>>

FinishVerifyFlaky(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "WaitingHuman"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Flaky"]
    /\ qHead' = i + 1
    /\ UNCHANGED <<head, cCand, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

FinishVerifyFail(i) ==
    /\ cState[i] = "Verifying"
    /\ cState' = [cState EXCEPT ![i] = "Failed"]
    /\ cVerify' = [cVerify EXCEPT ![i] = "Failed"]
    /\ qHead' = i + 1
    /\ UNCHANGED <<head, cCand, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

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
    /\ UNCHANGED <<head, qHead, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

MutZeroVerifyMerge(i) ==
    /\ Mode = "MutZeroVerify"
    /\ cState[i] = "Queued"
    /\ cState' = [cState EXCEPT ![i] = "Integrated"]
    /\ UNCHANGED <<head, qHead, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

MergeCas(i) ==
    /\ qHead = i
    /\ cState[i] = "Ready"
    /\ cVerify[i] = "Passed"
    /\ cVerBase[i] = head
    /\ (Mode = "MutCandidateSwap" \/ cVerCand[i] = cCand[i])
    /\ verPol[i] = pol
    /\ head < 8
    /\ head' = head + 1
    /\ qHead' = i + 1
    /\ cState' = [cState EXCEPT ![i] = "Integrated"]
    /\ mergedSet' = mergedSet \cup {<<i, cCand[i], cVerCand[i], cVerify[i]>>}
    /\ logLen' = IF logLen < 4 THEN logLen + 1 ELSE logLen
    /\ UNCHANGED <<cCand, cVerify, cVerBase, cVerCand, cReverify, projCursor, projSum, v22>>

\* AutoMerge 入队：EligibleAtEnqueue。入队之后候选进入 Integrating
AutoEnqueue(i) ==
    /\ qHead = i
    /\ cState[i] = "Ready"
    /\ cVerBase[i] = head
    /\ cVerCand[i] = cCand[i]
    /\ verPol[i] = pol
    /\ ~prot
    /\ cState' = [cState EXCEPT ![i] = "Integrating"]
    /\ UNCHANGED <<head, qHead, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

\* T7.5(b)：CAS 时的最终守卫。守卫不成立时转人工决策。2 个分支合成 1 个动作，所以策略反复变化不会使它失去使能
AutoCasGuard(i) ==
    /\ cVerify[i] = "Passed"
    /\ cVerBase[i] = head
    /\ cVerCand[i] = cCand[i]
    /\ (Mode = "MutEnqueueOnlyCheck" \/ (verPol[i] = pol /\ ~prot))

ResolveAutoMerge(i) ==
    /\ qHead = i
    /\ cState[i] = "Integrating"
    /\ head < 8
    /\ qHead' = i + 1
    /\ IF AutoCasGuard(i)
       THEN /\ head' = head + 1
            /\ cState' = [cState EXCEPT ![i] = "Integrated"]
            /\ mergedSet' = mergedSet \cup {<<i, cCand[i], cVerCand[i], cVerify[i]>>}
            /\ logLen' = IF logLen < 4 THEN logLen + 1 ELSE logLen
            /\ badCas' = (badCas \/ prot \/ verPol[i] # pol)
       ELSE /\ cState' = [cState EXCEPT ![i] = "WaitingHuman"]
            /\ UNCHANGED <<head, mergedSet, logLen, badCas>>
    /\ UNCHANGED <<cCand, cVerify, cVerBase, cVerCand, cReverify, projCursor, projSum, pol, verPol, prot>>

\* 策略节变更使队首的验证证明失效，消耗 1 次重验额度；额度耗尽停在收件箱。
\* 变异版本在失效时把额度恢复为初值
InvalidateHead ==
    IF qHead \in Cands /\ cState[qHead] \in {"Verifying", "Ready"}
    THEN IF cReverify[qHead] > 0 \/ Mode = "MutReverifyBudgetReset"
         THEN /\ cReverify' = [cReverify EXCEPT ![qHead] = IF Mode = "MutReverifyBudgetReset" THEN MaxReverify ELSE @ - 1]
              /\ cState' = [cState EXCEPT ![qHead] = "Verifying"]
              /\ cVerify' = [cVerify EXCEPT ![qHead] = "None"]
              /\ cVerBase' = [cVerBase EXCEPT ![qHead] = head]
              /\ cVerCand' = [cVerCand EXCEPT ![qHead] = 0]
              /\ UNCHANGED qHead
         ELSE /\ cState' = [cState EXCEPT ![qHead] = "WaitingHuman"]
              /\ qHead' = qHead + 1
              /\ UNCHANGED <<cReverify, cVerify, cVerBase, cVerCand>>
    ELSE UNCHANGED <<cState, cReverify, cVerify, cVerBase, cVerCand, qHead>>

PolicyFlip ==
    /\ pol' = 1 - pol
    /\ InvalidateHead
    /\ UNCHANGED <<head, cCand, mergedSet, logLen, projCursor, projSum, verPol, prot, badCas>>

\* 目标被列为受保护：Protected 节变更，同样使队首失效
ProtectTarget ==
    /\ ~prot
    /\ prot' = TRUE
    /\ pol' = 1 - pol
    /\ InvalidateHead
    /\ UNCHANGED <<head, cCand, mergedSet, logLen, projCursor, projSum, verPol, badCas>>

\* 合并意图写入之后引用继续前进
ExternalAdvanceDuringIntent ==
    /\ qHead \in Cands
    /\ cState[qHead] = "Integrating"
    /\ head < 5
    /\ head' = head + 1
    /\ UNCHANGED <<qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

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
    /\ UNCHANGED <<cCand, mergedSet, logLen, projCursor, projSum, v22>>

ApplyDelta ==
    /\ projCursor < logLen
    /\ projCursor' = projCursor + 1
    /\ projSum' = projSum + (projCursor + 1)
    /\ UNCHANGED <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, v22>>

StutterDone ==
    /\ AllTerminal
    /\ projCursor = logLen
    /\ UNCHANGED <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

vars == <<head, qHead, cState, cCand, cVerify, cVerBase, cVerCand, cReverify, mergedSet, logLen, projCursor, projSum, v22>>

Next ==
    \/ \E i \in Cands :
         BeginVerify(i) \/ FinishVerifyPass(i) \/ FinishVerifyFlaky(i)
         \/ FinishVerifyFail(i) \/ MutateCandidate(i) \/ MutZeroVerifyMerge(i) \/ MergeCas(i)
    \/ \E i \in Cands : AutoEnqueue(i) \/ ResolveAutoMerge(i)
    \/ PolicyFlip \/ ProtectTarget \/ ExternalAdvanceDuringIntent
    \/ ExternalAdvance \/ ApplyDelta \/ StutterDone

Spec ==
    /\ Init
    /\ [][Next]_vars
    /\ \A i \in Cands : WF_vars(BeginVerify(i)) /\ WF_vars(FinishVerifyPass(i)) /\ WF_vars(MergeCas(i))
    /\ \A i \in Cands : WF_vars(ResolveAutoMerge(i))
    /\ WF_vars(ApplyDelta)

InvNoZeroVerify ==
    \A i \in Cands : cState[i] = "Integrated" => \E m \in mergedSet : m[1] = i /\ m[4] = "Passed"
InvNoCandidateSwap ==
    \A m \in mergedSet : m[2] = m[3]
InvFlakyNeverMerges ==
    \A i \in Cands : cVerify[i] \in {"Flaky", "InfraError"} => cState[i] # "Integrated"
InvProjectionPrefixEq == (projCursor <= logLen /\ projSum = ExpectedSum(projCursor))

\* T7.2（v2.2）：ReadyToMerge 的证明绑定当前策略节
InvReadyProofValid ==
    \A i \in Cands : cState[i] = "Ready" => verPol[i] = pol

\* T7.5(b)：每次 AutoMerge CAS 的瞬间，目标不受保护并且证明在当前策略下有效
InvAutoMergeCasGuard == ~badCas

\* T5：策略可以无限次变化，每个候选仍然最终合并、失败或停在收件箱
MergeResponse == <>AllTerminal

========================================================================
