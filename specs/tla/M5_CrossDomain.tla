------------------------- MODULE M5_CrossDomain -------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M5 (加厚版): 2 并发 Attempt 竞争 1 工作区 + 1 重载许可 + 1 权威引用 + 1 回写效果 + 任意崩溃切点
VARIABLES
    aState, treeOwner, quarantined, liveWriters,
    heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed

Attempts == {1, 2}

TypeOK ==
    /\ aState \in [Attempts -> {"Queued", "Exec", "WaitHuman", "Verifying", "Ready", "Integrated", "Cancelled"}]
    /\ treeOwner \in {0, 1, 2}
    /\ quarantined \in BOOLEAN
    /\ liveWriters \subseteq Attempts
    /\ heavyOwner \in {0, 1, 2}
    /\ tok \in {"None", "Issued", "Spent"}
    /\ verified \in [Attempts -> BOOLEAN]
    /\ refHead \in {1, 2, 3}
    /\ walMerged \in [Attempts -> BOOLEAN]
    /\ wbPhase \in {"None", "Intent", "Dispatching", "Unknown", "Committed"}
    /\ wbExt \in 0..1
    /\ crashed \in BOOLEAN

Init ==
    /\ aState = [i \in Attempts |-> "Queued"]
    /\ treeOwner = 0 /\ quarantined = FALSE /\ liveWriters = {}
    /\ heavyOwner = 0 /\ tok = "None"
    /\ verified = [i \in Attempts |-> FALSE]
    /\ refHead = 1
    /\ walMerged = [i \in Attempts |-> FALSE]
    /\ wbPhase = "None" /\ wbExt = 0 /\ crashed = FALSE

Acquire(i) ==
    /\ ~crashed /\ ~quarantined /\ aState[i] = "Queued" /\ treeOwner = 0 /\ liveWriters = {}
    /\ treeOwner' = i /\ liveWriters' = {i} /\ aState' = [aState EXCEPT ![i] = "Exec"]
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

Approve(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ tok = "None"
    /\ aState' = [aState EXCEPT ![i] = "WaitHuman"] /\ tok' = "Issued"
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, heavyOwner, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

CancelAfterApprove(i) ==
    /\ ~crashed /\ aState[i] = "WaitHuman"
    /\ aState' = [aState EXCEPT ![i] = "Cancelled"]
    /\ tok' = "None"
    /\ treeOwner' = IF treeOwner = i THEN 0 ELSE treeOwner
    /\ liveWriters' = liveWriters \ {i}
    /\ heavyOwner' = IF heavyOwner = i THEN 0 ELSE heavyOwner
    /\ UNCHANGED <<quarantined, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

StartVerify(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ treeOwner = i /\ heavyOwner = 0
    /\ aState' = [aState EXCEPT ![i] = "Verifying"] /\ heavyOwner' = i
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

PassVerify(i) ==
    /\ ~crashed /\ aState[i] = "Verifying" /\ heavyOwner = i
    /\ aState' = [aState EXCEPT ![i] = "Ready"] /\ heavyOwner' = 0
    /\ verified' = [verified EXCEPT ![i] = TRUE]
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, refHead, walMerged, wbPhase, wbExt, crashed>>

GitCas(i) ==
    /\ ~crashed /\ aState[i] = "Ready" /\ verified[i] /\ refHead < 3
    /\ refHead' = refHead + 1
    /\ walMerged' = [walMerged EXCEPT ![i] = TRUE]
    /\ aState' = [aState EXCEPT ![i] = "Integrated"]
    /\ treeOwner' = 0 /\ liveWriters' = {}
    /\ wbPhase' = IF wbPhase = "None" THEN "Intent" ELSE wbPhase
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, wbExt, crashed>>

DispatchWb ==
    /\ ~crashed /\ wbPhase = "Intent"
    /\ wbPhase' = "Dispatching" /\ wbExt' = wbExt + 1
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, crashed>>

CommitWb ==
    /\ ~crashed /\ wbPhase = "Dispatching" /\ wbExt = 1
    /\ wbPhase' = "Committed"
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbExt, crashed>>

Crash ==
    /\ ~crashed /\ crashed' = TRUE
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt>>

Recover ==
    /\ crashed /\ crashed' = FALSE
    /\ quarantined' = IF liveWriters # {} THEN TRUE ELSE quarantined
    /\ treeOwner' = IF liveWriters # {} THEN 0 ELSE treeOwner
    /\ wbPhase' = IF wbPhase = "Dispatching" THEN "Unknown" ELSE wbPhase
    /\ UNCHANGED <<aState, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbExt>>

vars == <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

Next ==
    \/ \E i \in Attempts : Acquire(i) \/ Approve(i) \/ CancelAfterApprove(i) \/ StartVerify(i) \/ PassVerify(i) \/ GitCas(i)
    \/ DispatchWb \/ CommitWb \/ Crash \/ Recover

Spec == Init /\ [][Next]_vars

InvCrossDomain ==
    /\ Cardinality(liveWriters) <= 1
    /\ (\A i \in Attempts : walMerged[i] => verified[i])
    /\ (wbExt <= 1)
    /\ ((liveWriters # {} /\ quarantined) => treeOwner = 0)

=========================================================================
