------------------------- MODULE M5_CrossDomain -------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M5: 跨域组合回归 (Lease + Heavy + Token + Git CAS + Writeback Effect + Crash)
VARIABLES aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed

TypeOK ==
    /\ aState \in {"Queued", "Exec", "WaitHuman", "Verifying", "Ready", "Integrated", "Cancelled"}
    /\ treeOwner \in {0, 1}
    /\ quarantined \in BOOLEAN
    /\ liveWriter \in {0, 1}
    /\ heavyOwner \in {0, 1}
    /\ tok \in {"None", "Issued", "Spent"}
    /\ verified \in BOOLEAN
    /\ refHead \in {1, 2}
    /\ walMerged \in BOOLEAN
    /\ wbPhase \in {"None", "Intent", "Dispatching", "Unknown", "Committed"}
    /\ wbExt \in 0..1
    /\ crashed \in BOOLEAN

Init ==
    /\ aState = "Queued" /\ treeOwner = 0 /\ quarantined = FALSE /\ liveWriter = 0
    /\ heavyOwner = 0 /\ tok = "None" /\ verified = FALSE /\ refHead = 1
    /\ walMerged = FALSE /\ wbPhase = "None" /\ wbExt = 0 /\ crashed = FALSE

Acquire ==
    /\ ~crashed /\ ~quarantined /\ aState = "Queued" /\ treeOwner = 0 /\ liveWriter = 0
    /\ treeOwner' = 1 /\ liveWriter' = 1 /\ aState' = "Exec"
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

Approve ==
    /\ ~crashed /\ aState = "Exec" /\ tok = "None"
    /\ aState' = "WaitHuman" /\ tok' = "Issued"
    /\ UNCHANGED <<treeOwner, quarantined, liveWriter, heavyOwner, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

CancelAfterApprove ==
    /\ ~crashed /\ aState = "WaitHuman"
    /\ aState' = "Cancelled" /\ tok' = "None" /\ treeOwner' = 0 /\ liveWriter' = 0 /\ heavyOwner' = 0
    /\ UNCHANGED <<quarantined, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

StartVerify ==
    /\ ~crashed /\ aState = "Exec" /\ treeOwner = 1 /\ heavyOwner = 0
    /\ aState' = "Verifying" /\ heavyOwner' = 1
    /\ UNCHANGED <<treeOwner, quarantined, liveWriter, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

PassVerify ==
    /\ ~crashed /\ aState = "Verifying" /\ heavyOwner = 1
    /\ aState' = "Ready" /\ heavyOwner' = 0 /\ verified' = TRUE
    /\ UNCHANGED <<treeOwner, quarantined, liveWriter, tok, refHead, walMerged, wbPhase, wbExt, crashed>>

GitCas ==
    /\ ~crashed /\ aState = "Ready" /\ verified /\ refHead = 1
    /\ refHead' = 2
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, walMerged, wbPhase, wbExt, crashed>>

WalMergeCommit ==
    /\ ~crashed /\ refHead = 2 /\ verified /\ ~walMerged
    /\ walMerged' = TRUE /\ wbPhase' = "Intent" /\ aState' = "Integrated"
    /\ treeOwner' = 0 /\ liveWriter' = 0
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, wbExt, crashed>>

DispatchWb ==
    /\ ~crashed /\ wbPhase = "Intent"
    /\ wbPhase' = "Dispatching" /\ wbExt' = wbExt + 1
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, crashed>>

CommitWb ==
    /\ ~crashed /\ wbPhase = "Dispatching" /\ wbExt = 1
    /\ wbPhase' = "Committed"
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, wbExt, crashed>>

Crash ==
    /\ ~crashed /\ crashed' = TRUE
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt>>

Recover ==
    /\ crashed /\ crashed' = FALSE
    /\ quarantined' = IF liveWriter # 0 THEN TRUE ELSE quarantined
    /\ treeOwner' = IF liveWriter # 0 THEN 0 ELSE treeOwner
    /\ walMerged' = IF refHead = 2 /\ verified THEN TRUE ELSE walMerged
    /\ wbPhase' = IF wbPhase = "Dispatching" THEN "Unknown" ELSE wbPhase
    /\ UNCHANGED <<aState, liveWriter, heavyOwner, tok, verified, refHead, wbExt>>

StutterDone ==
    /\ ~crashed
    /\ (aState = "Cancelled" \/ wbPhase \in {"Committed", "Unknown"} \/ quarantined)
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

vars == <<aState, treeOwner, quarantined, liveWriter, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed>>

Next ==
    \/ Acquire \/ Approve \/ CancelAfterApprove \/ StartVerify \/ PassVerify
    \/ GitCas \/ WalMergeCommit \/ DispatchWb \/ CommitWb \/ Crash \/ Recover \/ StutterDone

Spec == Init /\ [][Next]_vars

InvCrossDomain ==
    /\ (walMerged => (refHead = 2 /\ verified))
    /\ (wbExt <= 1)
    /\ ((liveWriter # 0 /\ quarantined) => treeOwner = 0)

=========================================================================
