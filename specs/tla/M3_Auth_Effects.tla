------------------------ MODULE M3_Auth_Effects ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M3 (加厚版): 双 Attempt / 双请求 / 双令牌 / 双效果 + 跨请求重放拦截 + 实时父子权限格 + 两阶段崩溃对账
CONSTANTS Mode
\* Mode \in {"Fixed", "MutRetryUnknown", "MutCrossReqReplay"}

VARIABLES
    reqOwner, reqActive,
    tokState, tokReq, tokEpoch,
    effPhase, effAuth, extCount,
    crashed, parentCap, childCap, scopedLeft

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
    /\ effPhase \in [Reqs -> {"None", "Intent", "Dispatching", "Committed", "Unknown"}]
    /\ effAuth \in [Reqs -> {"None", "OneShot", "ScopedGrant", "BadReplay"}]
    /\ extCount \in [Reqs -> 0..2]
    /\ crashed \in BOOLEAN
    /\ parentCap \subseteq AllCaps
    /\ childCap \subseteq AllCaps
    /\ scopedLeft \in 0..1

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

IssueToken(r) ==
    /\ ~crashed
    /\ reqActive[r]
    /\ tokState[r] = "None"
    /\ tokState' = [tokState EXCEPT ![r] = "Issued"]
    /\ UNCHANGED <<reqOwner, reqActive, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft>>

RevokeToken(r) ==
    /\ ~crashed
    /\ tokState[r] = "Issued"
    /\ tokState' = [tokState EXCEPT ![r] = "Revoked"]
    /\ reqActive' = [reqActive EXCEPT ![r] = FALSE]
    /\ UNCHANGED <<reqOwner, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft>>

\* Tx1: 严格匹配 token.req == target.req 且 epoch 一致才消费
ConsumeFor(tokId, targetReq) ==
    /\ ~crashed
    /\ tokState[tokId] = "Issued"
    /\ effPhase[targetReq] = "None"
    /\ IF Mode = "MutCrossReqReplay"
       THEN tokId # targetReq \* 故意跨请求重放
       ELSE tokReq[tokId] = targetReq /\ reqActive[targetReq] /\ tokEpoch[tokId] = 1
    /\ tokState' = [tokState EXCEPT ![tokId] = "Spent"]
    /\ reqActive' = [reqActive EXCEPT ![targetReq] = FALSE]
    /\ effPhase' = [effPhase EXCEPT ![targetReq] = "Intent"]
    /\ effAuth' = [effAuth EXCEPT ![targetReq] = IF tokReq[tokId] = targetReq THEN "OneShot" ELSE "BadReplay"]
    /\ UNCHANGED <<reqOwner, tokReq, tokEpoch, extCount, crashed, parentCap, childCap, scopedLeft>>

UseScopedAndIntent(r) ==
    /\ ~crashed
    /\ effPhase[r] = "None"
    /\ scopedLeft > 0
    /\ scopedLeft' = scopedLeft - 1
    /\ effPhase' = [effPhase EXCEPT ![r] = "Intent"]
    /\ effAuth' = [effAuth EXCEPT ![r] = "ScopedGrant"]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, extCount, crashed, parentCap, childCap>>

ParentRatchet ==
    /\ ~crashed
    /\ parentCap # {1}
    /\ parentCap' = {1}
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, childCap, scopedLeft>>

BeginDispatch(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Intent"
    /\ effPhase' = [effPhase EXCEPT ![r] = "Dispatching"]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, crashed, parentCap, childCap, scopedLeft>>

ExternalApply(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Dispatching"
    /\ extCount[r] = 0
    /\ extCount' = [extCount EXCEPT ![r] = 1]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, crashed, parentCap, childCap, scopedLeft>>

CommitEffect(r) ==
    /\ ~crashed
    /\ effPhase[r] = "Dispatching"
    /\ extCount[r] = 1
    /\ effPhase' = [effPhase EXCEPT ![r] = "Committed"]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, crashed, parentCap, childCap, scopedLeft>>

Crash ==
    /\ ~crashed
    /\ crashed' = TRUE
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, parentCap, childCap, scopedLeft>>

Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ effPhase' = [r \in Reqs |->
         IF effPhase[r] = "Dispatching" THEN "Unknown" ELSE effPhase[r]]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, extCount, parentCap, childCap, scopedLeft>>

MutRetryUnknown(r) ==
    /\ Mode = "MutRetryUnknown"
    /\ ~crashed
    /\ effPhase[r] = "Unknown"
    /\ effPhase' = [effPhase EXCEPT ![r] = "Dispatching"]
    /\ extCount' = [extCount EXCEPT ![r] = IF extCount[r] < 2 THEN extCount[r] + 1 ELSE 2]
    /\ UNCHANGED <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effAuth, crashed, parentCap, childCap, scopedLeft>>

vars == <<reqOwner, reqActive, tokState, tokReq, tokEpoch, effPhase, effAuth, extCount, crashed, parentCap, childCap, scopedLeft>>

Next ==
    \/ \E r \in Reqs : IssueToken(r) \/ RevokeToken(r) \/ UseScopedAndIntent(r)
       \/ BeginDispatch(r) \/ ExternalApply(r) \/ CommitEffect(r) \/ MutRetryUnknown(r)
    \/ \E t \in Reqs, r \in Reqs : ConsumeFor(t, r)
    \/ ParentRatchet \/ Crash \/ Recover

Spec == Init /\ [][Next]_vars

InvParentChildLattice == EffChild \subseteq parentCap
InvExternalAtMostOnce == \A r \in Reqs : extCount[r] <= 1
InvNoCrossReqReplay == \A r \in Reqs : effAuth[r] # "BadReplay"
InvIntentRequiresAuth ==
    \A r \in Reqs : effPhase[r] # "None" => effAuth[r] \in {"OneShot", "ScopedGrant", "BadReplay"}

========================================================================
