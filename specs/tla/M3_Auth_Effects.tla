------------------------ MODULE M3_Auth_Effects ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M3 (加厚版): 双 Attempt / 双请求 / 双令牌 / 双效果 + 跨请求重放拦截 + 实时父子权限格 + 两阶段崩溃对账
CONSTANTS Mode
\* Mode \in {"Fixed", "MutRetryUnknown", "MutCrossReqReplay", "MutRevokedIntentDispatch", "MutDepsIgnored"}
\* v2.2 增量（T4.8 d~f、T8）：
\*   secVer      令牌与授权共同依赖的策略节摘要（Cap 与 Protected 的抽象），只在 AmendSection 时改变
\*   ruleState   1 条 StandingRule 的生命周期。创建规则不改变 secVer，撤销规则使引用它的 Intent 失效
\*   effVer      效果的授权来源绑定的摘要；badDispatch、badDeduct 是幽灵标志

VARIABLES
    reqOwner, reqActive,
    tokState, tokReq, tokEpoch,
    effPhase, effAuth, extCount,
    crashed, parentCap, childCap, scopedLeft,
    secVer, tokVer, grantVer, effVer, ruleState, badDispatch, badDeduct

v22 == <<secVer, tokVer, grantVer, effVer, ruleState, badDispatch, badDeduct>>
MaxVer == 1

Attempts == {1, 2}
Reqs == {1, 2}
AllCaps == {1, 2, 3, 4}
EffChild == childCap \cap parentCap

TypeOK ==
    /\ reqOwner \in [Reqs -> Attempts]
    /\ reqActive \in [Reqs -> BOOLEAN]
    /\ tokState \in [Reqs -> {"None", "Issued", "Spent", "Revoked"}]
    /\ tokReq \in [Reqs -> Reqs]
    /\ tokEpoch \in [Reqs -> {1, 2}]
    /\ effPhase \in [Reqs -> {"None", "Intent", "Dispatching", "Committed", "Unknown", "CancelledBeforeDispatch"}]
    /\ effAuth \in [Reqs -> {"None", "OneShot", "ScopedGrant", "Rule", "BadReplay"}]
    /\ extCount \in [Reqs -> 0..2]
    /\ crashed \in BOOLEAN
    /\ parentCap \subseteq AllCaps
    /\ childCap \subseteq AllCaps
    /\ scopedLeft \in 0..1
    /\ secVer \in 0..MaxVer
    /\ tokVer \in [Reqs -> 0..MaxVer]
    /\ grantVer \in 0..MaxVer
    /\ effVer \in [Reqs -> 0..MaxVer]
    /\ ruleState \in {"None", "Active", "Revoked"}
    /\ badDispatch \in BOOLEAN
    /\ badDeduct \in BOOLEAN

Init ==
    /\ reqOwner = [r \in Reqs |-> r]
    /\ reqActive = [r \in Reqs |-> TRUE]
    /\ tokState = [r \in Reqs |-> "None"]
    /\ tokReq = [r \in Reqs |-> r]
    /\ tokEpoch = [r \in Reqs |-> 1]
    /\ effPhase = [r \in Reqs |-> "None"]
    /\ effAuth = [r \in Reqs |-> "None"]
    /\ extCount = [r \in Reqs |-> 0]
    /\ crashed = FALSE
    /\ parentCap = AllCaps
    /\ childCap = {1, 2, 3}
    /\ scopedLeft = 1
    /\ secVer = 0
    /\ tokVer = [r \in Reqs |-> 0]
    /\ grantVer = 0
    /\ effVer = [r \in Reqs |-> 0]
    /\ ruleState = "None"
    /\ badDispatch = FALSE
    /\ badDeduct = FALSE

\* T4.8(f)：授权来源在分发瞬间仍然有效
SourceStillValid(r) ==
    /\ effVer[r] = secVer
    /\ effAuth[r] = "Rule" => ruleState = "Active"

IssueToken(r) ==
    /\ ~crashed
    /\ reqActive[r]
    /\ tokState[r] = "None"
    /\ tokState' = [tokState EXCEPT ![r] = "Issued"]
    /\ tokVer' = [tokVer EXCEPT ![r] = secVer]
    /\ UNCHANGED <<reqOwner, reqActive, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft,
                   secVer, grantVer, effVer, ruleState, badDispatch, badDeduct>>

RevokeToken(r) ==
    /\ ~crashed
    /\ tokState[r] = "Issued"
    /\ tokState' = [tokState EXCEPT ![r] = "Revoked"]
    /\ reqActive' = [reqActive EXCEPT ![r] = FALSE]
    /\ UNCHANGED <<reqOwner, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft, v22>>

\* Tx1: 严格匹配 token.req == target.req 且 epoch 一致才消费
ConsumeFor(tokId, targetReq) ==
    /\ ~crashed
    /\ tokState[tokId] = "Issued"
    /\ effPhase[targetReq] = "None"
    /\ IF Mode = "MutCrossReqReplay"
       THEN tokId # targetReq \* 故意跨请求重放
       ELSE tokReq[tokId] = targetReq /\ reqActive[targetReq] /\ tokEpoch[tokId] = 1 /\ tokVer[tokId] = secVer
    /\ tokState' = [tokState EXCEPT ![tokId] = "Spent"]
    /\ reqActive' = [reqActive EXCEPT ![targetReq] = FALSE]
    /\ effPhase' = [effPhase EXCEPT ![targetReq] = "Intent"]
    /\ effAuth' = [effAuth EXCEPT ![targetReq] = IF tokReq[tokId] = targetReq THEN "OneShot" ELSE "BadReplay"]
    /\ effVer' = [effVer EXCEPT ![targetReq] = tokVer[tokId]]
    /\ UNCHANGED <<reqOwner, tokReq, tokEpoch, extCount, crashed, parentCap, childCap, scopedLeft,
                   secVer, tokVer, grantVer, ruleState, badDispatch, badDeduct>>

UseScopedAndIntent(r) ==
    /\ ~crashed
    /\ effPhase[r] = "None"
    /\ scopedLeft > 0
    \* T4.8(e)：扣减时重新检查 Valid(g, P)
    /\ (Mode = "MutDepsIgnored" \/ grantVer = secVer)
    /\ scopedLeft' = scopedLeft - 1
    /\ effPhase' = [effPhase EXCEPT ![r] = "Intent"]
    /\ effAuth' = [effAuth EXCEPT ![r] = "ScopedGrant"]
    /\ effVer' = [effVer EXCEPT ![r] = grantVer]
    /\ badDeduct' = (badDeduct \/ grantVer # secVer)
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, extCount, crashed, parentCap, childCap,
                   secVer, tokVer, grantVer, ruleState, badDispatch>>

ParentRatchet ==
    /\ ~crashed
    /\ parentCap # {1}
    /\ parentCap' = {1}
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, childCap, scopedLeft, v22>>

BeginDispatch(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Intent"
    \* Tx2 重检
    /\ (Mode = "MutRevokedIntentDispatch" \/ SourceStillValid(r))
    /\ badDispatch' = (badDispatch \/ ~SourceStillValid(r))
    /\ effPhase' = [effPhase EXCEPT ![r] = "Dispatching"]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, crashed, parentCap, childCap, scopedLeft,
                   secVer, tokVer, grantVer, effVer, ruleState, badDeduct>>

core == <<reqOwner, reqActive, tokState, tokReq, tokEpoch, extCount, crashed, parentCap, childCap>>

\* 来源失效的未分发 Intent 转为 CancelledBeforeDispatch
CancelBeforeDispatch(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Intent"
    /\ ~SourceStillValid(r)
    /\ effPhase' = [effPhase EXCEPT ![r] = "CancelledBeforeDispatch"]
    /\ UNCHANGED <<core, effAuth, scopedLeft, v22>>

CreateRule ==
    /\ ~crashed
    /\ ruleState = "None"
    /\ ruleState' = "Active"
    /\ UNCHANGED <<core, effPhase, effAuth, scopedLeft, secVer, tokVer, grantVer, effVer, badDispatch, badDeduct>>

RevokeRule ==
    /\ ~crashed
    /\ ruleState = "Active"
    /\ ruleState' = "Revoked"
    /\ UNCHANGED <<core, effPhase, effAuth, scopedLeft, secVer, tokVer, grantVer, effVer, badDispatch, badDeduct>>

\* T4.8(d)：以规则放行
AllowByRule(r) ==
    /\ ~crashed
    /\ effPhase[r] = "None"
    /\ ruleState = "Active"
    /\ effPhase' = [effPhase EXCEPT ![r] = "Intent"]
    /\ effAuth' = [effAuth EXCEPT ![r] = "Rule"]
    /\ effVer' = [effVer EXCEPT ![r] = secVer]
    /\ UNCHANGED <<core, scopedLeft, secVer, tokVer, grantVer, ruleState, badDispatch, badDeduct>>

AmendSection ==
    /\ ~crashed
    /\ secVer < MaxVer
    /\ secVer' = secVer + 1
    /\ UNCHANGED <<core, effPhase, effAuth, scopedLeft, tokVer, grantVer, effVer, ruleState, badDispatch, badDeduct>>

\* W18：依赖节变更之后，人类重新签发授权
ReissueGrant ==
    /\ ~crashed
    /\ grantVer # secVer
    /\ grantVer' = secVer
    /\ scopedLeft' = 1
    /\ UNCHANGED <<core, effPhase, effAuth, secVer, tokVer, effVer, ruleState, badDispatch, badDeduct>>

ExternalApply(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Dispatching"
    /\ extCount[r] = 0
    /\ extCount' = [extCount EXCEPT ![r] = 1]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, crashed, parentCap, childCap, scopedLeft, v22>>

CommitEffect(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Dispatching"
    /\ extCount[r] = 1
    /\ effPhase' = [effPhase EXCEPT ![r] = "Committed"]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, crashed, parentCap, childCap, scopedLeft, v22>>

Crash ==
    /\ ~crashed
    /\ crashed' = TRUE
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, parentCap, childCap, scopedLeft, v22>>

Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ effPhase' = [r \in Reqs |->
         IF effPhase[r] = "Dispatching" THEN "Unknown" ELSE effPhase[r]]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, parentCap, childCap, scopedLeft, v22>>

MutRetryUnknown(r) ==
    /\ Mode = "MutRetryUnknown"
    /\ ~crashed
    /\ effPhase[r] = "Unknown"
    /\ effPhase' = [effPhase EXCEPT ![r] = "Dispatching"]
    /\ extCount' = [extCount EXCEPT ![r] = IF extCount[r] < 2 THEN extCount[r] + 1 ELSE 2]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, crashed, parentCap, childCap, scopedLeft, v22>>

vars == <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft, v22>>

Next ==
    \/ \E r \in Reqs : IssueToken(r) \/ RevokeToken(r) \/ UseScopedAndIntent(r)
       \/ BeginDispatch(r) \/ ExternalApply(r) \/ CommitEffect(r) \/ MutRetryUnknown(r)
    \/ \E t \in Reqs, r \in Reqs : ConsumeFor(t, r)
    \/ \E r \in Reqs : CancelBeforeDispatch(r) \/ AllowByRule(r)
    \/ CreateRule \/ RevokeRule \/ AmendSection \/ ReissueGrant
    \/ ParentRatchet \/ Crash \/ Recover

Fairness ==
    /\ WF_vars(Recover)
    /\ \A r \in Reqs : WF_vars(BeginDispatch(r)) /\ WF_vars(CancelBeforeDispatch(r))
    /\ \A r \in Reqs : WF_vars(ExternalApply(r)) /\ WF_vars(CommitEffect(r))

Spec == Init /\ [][Next]_vars /\ Fairness

InvParentChildLattice == EffChild \subseteq parentCap
InvExternalAtMostOnce == \A r \in Reqs : extCount[r] <= 1
InvNoCrossReqReplay == \A r \in Reqs : effAuth[r] # "BadReplay"
InvIntentRequiresAuth ==
    \A r \in Reqs : effPhase[r] # "None" => effAuth[r] \in {"OneShot", "ScopedGrant", "Rule", "BadReplay"}

\* T4.8(f)：分发瞬间来源仍然有效
InvSourceValidAtDispatch == ~badDispatch

\* T4.8(e)：扣减瞬间授权绑定的摘要等于当前策略节
InvGrantDepsValid == ~badDeduct

\* 被取消的效果从未在外部执行
InvCancelledNeverRan ==
    \A r \in Reqs : effPhase[r] = "CancelledBeforeDispatch" => extCount[r] = 0

\* T8：恢复总会完成
RecoveryResponse == [](crashed ~> ~crashed)

\* T8：在稳定恢复窗口下（崩溃最终不再发生），每条 Intent 都会分发或取消，每条 Dispatching 都会收敛
StableEffectResponse ==
    <>[](~crashed) =>
        \A r \in Reqs :
            /\ [](effPhase[r] = "Intent" => <>(effPhase[r] # "Intent"))
            /\ [](effPhase[r] = "Dispatching" => <>(effPhase[r] \in {"Committed", "Unknown"}))

========================================================================
