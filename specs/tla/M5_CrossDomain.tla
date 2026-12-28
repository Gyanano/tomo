------------------------- MODULE M5_CrossDomain -------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M5 (加厚版): 2 并发 Attempt 竞争 1 工作区 + 1 重载许可 + 1 权威引用 + 1 回写效果 + 任意崩溃切点
\* v2.1 增量：Git 引用 CAS 与 WAL 合并提交拆成 2 步（GitCas / WalCommit）。
\*   casOwner # 0 表示"真实引用已推进、WAL 尚未提交"的崩溃窗口；Recover 按真实引用对账补记。
VARIABLES
    aState, treeOwner, quarantined, liveWriters,
    heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner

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
    /\ casOwner \in {0, 1, 2}

Init ==
    /\ aState = [i \in Attempts |-> "Queued"]
    /\ treeOwner = 0 /\ quarantined = FALSE /\ liveWriters = {}
    /\ heavyOwner = 0 /\ tok = "None"
    /\ verified = [i \in Attempts |-> FALSE]
    /\ refHead = 1
    /\ walMerged = [i \in Attempts |-> FALSE]
    /\ wbPhase = "None" /\ wbExt = 0 /\ crashed = FALSE
    /\ casOwner = 0

Acquire(i) ==
    /\ ~crashed /\ ~quarantined /\ aState[i] = "Queued" /\ treeOwner = 0 /\ liveWriters = {}
    /\ treeOwner' = i /\ liveWriters' = {i} /\ aState' = [aState EXCEPT ![i] = "Exec"]
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

Approve(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ tok = "None"
    /\ aState' = [aState EXCEPT ![i] = "WaitHuman"] /\ tok' = "Issued"
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, heavyOwner, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

CancelAfterApprove(i) ==
    /\ ~crashed /\ aState[i] = "WaitHuman"
    /\ aState' = [aState EXCEPT ![i] = "Cancelled"]
    /\ tok' = "None"
    /\ treeOwner' = IF treeOwner = i THEN 0 ELSE treeOwner
    /\ liveWriters' = liveWriters \ {i}
    /\ heavyOwner' = IF heavyOwner = i THEN 0 ELSE heavyOwner
    /\ UNCHANGED <<quarantined, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

StartVerify(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ treeOwner = i /\ heavyOwner = 0
    /\ aState' = [aState EXCEPT ![i] = "Verifying"] /\ heavyOwner' = i
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

PassVerify(i) ==
    /\ ~crashed /\ aState[i] = "Verifying" /\ heavyOwner = i
    /\ aState' = [aState EXCEPT ![i] = "Ready"] /\ heavyOwner' = 0
    /\ verified' = [verified EXCEPT ![i] = TRUE]
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

\* 第 1 步：只推进真实 Git 引用（外部事实）；WAL 尚未提交
GitCas(i) ==
    /\ ~crashed /\ aState[i] = "Ready" /\ verified[i] /\ refHead < 3 /\ casOwner = 0
    /\ refHead' = refHead + 1
    /\ casOwner' = i
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, walMerged, wbPhase, wbExt, crashed>>

\* 第 2 步：WAL 提交合并事实、释放工作区并建立回写 Intent
WalCommit(i) ==
    /\ ~crashed /\ casOwner = i
    /\ walMerged' = [walMerged EXCEPT ![i] = TRUE]
    /\ aState' = [aState EXCEPT ![i] = "Integrated"]
    /\ treeOwner' = 0 /\ liveWriters' = {}
    /\ wbPhase' = IF wbPhase = "None" THEN "Intent" ELSE wbPhase
    /\ casOwner' = 0
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, wbExt, crashed>>

DispatchWb ==
    /\ ~crashed /\ wbPhase = "Intent"
    /\ wbPhase' = "Dispatching" /\ wbExt' = wbExt + 1
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, crashed, casOwner>>

CommitWb ==
    /\ ~crashed /\ wbPhase = "Dispatching" /\ wbExt = 1
    /\ wbPhase' = "Committed"
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbExt, crashed, casOwner>>

Crash ==
    /\ ~crashed /\ crashed' = TRUE
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, casOwner>>

\* 恢复：隔离残留写者；若真实引用已推进而 WAL 未提交，按真实引用对账补记合并事实
Recover ==
    /\ crashed /\ crashed' = FALSE
    /\ quarantined' = IF liveWriters # {} THEN TRUE ELSE quarantined
    /\ treeOwner' = IF liveWriters # {} THEN 0 ELSE treeOwner
    /\ walMerged' = IF casOwner # 0 THEN [walMerged EXCEPT ![casOwner] = TRUE] ELSE walMerged
    /\ aState' = IF casOwner # 0 THEN [aState EXCEPT ![casOwner] = "Integrated"] ELSE aState
    /\ wbPhase' = IF wbPhase = "Dispatching" THEN "Unknown"
                  ELSE IF casOwner # 0 /\ wbPhase = "None" THEN "Intent"
                  ELSE wbPhase
    /\ casOwner' = 0
    /\ UNCHANGED <<liveWriters, heavyOwner, tok, verified, refHead, wbExt>>

vars == <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner>>

Next ==
    \/ \E i \in Attempts : Acquire(i) \/ Approve(i) \/ CancelAfterApprove(i) \/ StartVerify(i) \/ PassVerify(i) \/ GitCas(i) \/ WalCommit(i)
    \/ DispatchWb \/ CommitWb \/ Crash \/ Recover

Spec == Init /\ [][Next]_vars

InvCrossDomain ==
    /\ Cardinality(liveWriters) <= 1
    /\ (\A i \in Attempts : walMerged[i] => verified[i])
    /\ (wbExt <= 1)
    /\ ((liveWriters # {} /\ quarantined) => treeOwner = 0)

\* T7 / T8（F11）：真实引用与 WAL 合并事实在任意崩溃切点保持可对账
InvCasWalWindow ==
    /\ (casOwner # 0 => (aState[casOwner] = "Ready" /\ verified[casOwner] /\ ~walMerged[casOwner]))
    /\ (\A i \in Attempts : walMerged[i] => aState[i] = "Integrated")
    /\ refHead = 1 + Cardinality({i \in Attempts : walMerged[i]}) + (IF casOwner # 0 THEN 1 ELSE 0)

=========================================================================
