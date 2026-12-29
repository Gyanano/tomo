------------------------- MODULE M5_CrossDomain -------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M5 (加厚版): 2 并发 Attempt 竞争 1 工作区 + 1 重载许可 + 1 权威引用 + 1 回写效果 + 任意崩溃切点
\* v2.1 增量：Git 引用 CAS 与 WAL 合并提交拆成 2 步（GitCas / WalCommit）。
\*   casOwner # 0 表示"真实引用已推进、WAL 尚未提交"的崩溃窗口；Recover 按真实引用对账补记。
\* v2.2 增量（B21）：CAS 之前先写入 DurableMergeIntent；崩溃恢复覆盖 4 种情形：
\*   1 能证明 CAS 未执行：旧 OID 仍匹配则保留意图重试，否则取消并转人工
\*   2 能证明 CAS 已执行：只补写 1 次回执
\*   3 引用已被外部继续推进：按操作归属的证据归入情形 1 或 2，不看当前引用值
\*   4 无法确认归属：转人工对账，不补造合并事实
VARIABLES
    aState, treeOwner, quarantined, liveWriters,
    heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner,
    intentOwner, intentBase, extAdv, realCas, manual

\* realCas 是幽灵集合：真实引用上确实执行过 CAS 的尝试
v22 == <<intentOwner, intentBase, extAdv, realCas, manual>>

Attempts == {1, 2}

TypeOK ==
    /\ aState \in [Attempts -> {"Queued", "Exec", "WaitHuman", "Verifying", "Ready", "Integrated", "Cancelled", "ManualMerge"}]
    /\ treeOwner \in {0, 1, 2}
    /\ quarantined \in BOOLEAN
    /\ liveWriters \subseteq Attempts
    /\ heavyOwner \in {0, 1, 2}
    /\ tok \in {"None", "Issued", "Spent"}
    /\ verified \in [Attempts -> BOOLEAN]
    /\ refHead \in 1..4
    /\ walMerged \in [Attempts -> BOOLEAN]
    /\ wbPhase \in {"None", "Intent", "Dispatching", "Unknown", "Committed"}
    /\ wbExt \in 0..1
    /\ crashed \in BOOLEAN
    /\ casOwner \in {0, 1, 2}
    /\ intentOwner \in {0, 1, 2}
    /\ intentBase \in 0..4
    /\ extAdv \in 0..1
    /\ realCas \subseteq Attempts
    /\ manual \subseteq Attempts

Init ==
    /\ aState = [i \in Attempts |-> "Queued"]
    /\ treeOwner = 0 /\ quarantined = FALSE /\ liveWriters = {}
    /\ heavyOwner = 0 /\ tok = "None"
    /\ verified = [i \in Attempts |-> FALSE]
    /\ refHead = 1
    /\ walMerged = [i \in Attempts |-> FALSE]
    /\ wbPhase = "None" /\ wbExt = 0 /\ crashed = FALSE
    /\ casOwner = 0
    /\ intentOwner = 0 /\ intentBase = 0 /\ extAdv = 0 /\ realCas = {} /\ manual = {}

Acquire(i) ==
    /\ ~crashed /\ ~quarantined /\ aState[i] = "Queued" /\ treeOwner = 0 /\ liveWriters = {}
    /\ treeOwner' = i /\ liveWriters' = {i} /\ aState' = [aState EXCEPT ![i] = "Exec"]
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

Approve(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ tok = "None"
    /\ aState' = [aState EXCEPT ![i] = "WaitHuman"] /\ tok' = "Issued"
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, heavyOwner, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

CancelAfterApprove(i) ==
    /\ ~crashed /\ aState[i] = "WaitHuman"
    /\ aState' = [aState EXCEPT ![i] = "Cancelled"]
    /\ tok' = "None"
    /\ treeOwner' = IF treeOwner = i THEN 0 ELSE treeOwner
    /\ liveWriters' = liveWriters \ {i}
    /\ heavyOwner' = IF heavyOwner = i THEN 0 ELSE heavyOwner
    /\ UNCHANGED <<quarantined, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

StartVerify(i) ==
    /\ ~crashed /\ aState[i] = "Exec" /\ treeOwner = i /\ heavyOwner = 0
    /\ aState' = [aState EXCEPT ![i] = "Verifying"] /\ heavyOwner' = i
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

PassVerify(i) ==
    /\ ~crashed /\ aState[i] = "Verifying" /\ heavyOwner = i
    /\ aState' = [aState EXCEPT ![i] = "Ready"] /\ heavyOwner' = 0
    /\ verified' = [verified EXCEPT ![i] = TRUE]
    /\ UNCHANGED <<treeOwner, quarantined, liveWriters, tok, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

cross == <<quarantined, heavyOwner, tok, verified, wbExt>>

\* 第 0 步：持久合并意图，绑定旧 OID
RecordIntent(i) ==
    /\ ~crashed /\ aState[i] = "Ready" /\ verified[i] /\ intentOwner = 0
    /\ intentOwner' = i /\ intentBase' = refHead
    /\ UNCHANGED <<cross, aState, treeOwner, liveWriters, refHead, walMerged, wbPhase, crashed, casOwner, extAdv, realCas, manual>>

\* 外部推送可以发生在任意时刻，包括内核崩溃期间
ExternalPush ==
    /\ extAdv < 1
    /\ refHead' = refHead + 1 /\ extAdv' = extAdv + 1
    /\ UNCHANGED <<cross, aState, treeOwner, liveWriters, walMerged, wbPhase, crashed, casOwner, intentOwner, intentBase, realCas, manual>>

\* 旧 OID 不再匹配：取消意图，转人工决策
CancelIntent(i) ==
    /\ ~crashed /\ intentOwner = i /\ casOwner = 0 /\ refHead # intentBase
    /\ aState' = [aState EXCEPT ![i] = "ManualMerge"]
    /\ intentOwner' = 0 /\ intentBase' = 0
    /\ treeOwner' = IF treeOwner = i THEN 0 ELSE treeOwner
    /\ liveWriters' = liveWriters \ {i}
    /\ UNCHANGED <<cross, refHead, walMerged, wbPhase, crashed, casOwner, extAdv, realCas, manual>>

\* 第 1 步：只推进真实 Git 引用（外部事实）；WAL 尚未提交
GitCas(i) ==
    /\ ~crashed /\ aState[i] = "Ready" /\ verified[i] /\ casOwner = 0
    /\ intentOwner = i /\ refHead = intentBase
    /\ refHead' = refHead + 1
    /\ casOwner' = i
    /\ realCas' = realCas \cup {i}
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, walMerged, wbPhase, wbExt, crashed, intentOwner, intentBase, extAdv, manual>>

\* 第 2 步：WAL 提交合并事实、释放工作区并建立回写 Intent
WalCommit(i) ==
    /\ ~crashed /\ casOwner = i
    /\ walMerged' = [walMerged EXCEPT ![i] = TRUE]
    /\ aState' = [aState EXCEPT ![i] = "Integrated"]
    /\ treeOwner' = 0 /\ liveWriters' = {}
    /\ wbPhase' = IF wbPhase = "None" THEN "Intent" ELSE wbPhase
    /\ casOwner' = 0 /\ intentOwner' = 0 /\ intentBase' = 0
    /\ UNCHANGED <<quarantined, heavyOwner, tok, verified, refHead, wbExt, crashed, extAdv, realCas, manual>>

DispatchWb ==
    /\ ~crashed /\ wbPhase = "Intent"
    /\ wbPhase' = "Dispatching" /\ wbExt' = wbExt + 1
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, crashed, casOwner, v22>>

CommitWb ==
    /\ ~crashed /\ wbPhase = "Dispatching" /\ wbExt = 1
    /\ wbPhase' = "Committed"
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbExt, crashed, casOwner, v22>>

Crash ==
    /\ ~crashed /\ crashed' = TRUE
    /\ UNCHANGED <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, casOwner, v22>>

\* 恢复：隔离残留写者，并按合并意图与归属证据对账。
\* evidence = TRUE 表示引用日志与对象可达性能确认 CAS 是否由该意图执行
Recover(evidence) ==
    LET i == intentOwner
        recorded == i # 0 /\ evidence /\ casOwner = i          \* 情形 2、3
        stale == i # 0 /\ evidence /\ casOwner = 0 /\ refHead # intentBase   \* 情形 1（取消）
        unsure == i # 0 /\ ~evidence                           \* 情形 4
        closing == recorded \/ stale \/ unsure
    IN
    /\ crashed /\ crashed' = FALSE
    /\ quarantined' = IF liveWriters # {} THEN TRUE ELSE quarantined
    /\ treeOwner' = IF liveWriters # {} THEN 0 ELSE treeOwner
    /\ walMerged' = IF recorded THEN [walMerged EXCEPT ![i] = TRUE] ELSE walMerged
    /\ aState' = IF recorded THEN [aState EXCEPT ![i] = "Integrated"]
                 ELSE IF stale \/ unsure THEN [aState EXCEPT ![i] = "ManualMerge"]
                 ELSE aState
    /\ manual' = IF unsure THEN manual \cup {i} ELSE manual
    /\ wbPhase' = IF wbPhase = "Dispatching" THEN "Unknown"
                  ELSE IF recorded /\ wbPhase = "None" THEN "Intent"
                  ELSE wbPhase
    /\ casOwner' = IF closing THEN 0 ELSE casOwner
    /\ intentOwner' = IF closing THEN 0 ELSE intentOwner
    /\ intentBase' = IF closing THEN 0 ELSE intentBase
    /\ UNCHANGED <<liveWriters, heavyOwner, tok, verified, refHead, wbExt, extAdv, realCas>>

vars == <<aState, treeOwner, quarantined, liveWriters, heavyOwner, tok, verified, refHead, walMerged, wbPhase, wbExt, crashed, casOwner, v22>>

Next ==
    \/ \E i \in Attempts : Acquire(i) \/ Approve(i) \/ CancelAfterApprove(i) \/ StartVerify(i) \/ PassVerify(i) \/ GitCas(i) \/ WalCommit(i)
    \/ \E i \in Attempts : RecordIntent(i) \/ CancelIntent(i)
    \/ ExternalPush
    \/ DispatchWb \/ CommitWb \/ Crash \/ (\E ev \in BOOLEAN : Recover(ev))

Spec == Init /\ [][Next]_vars
        /\ WF_vars(\E ev \in BOOLEAN : Recover(ev))
        /\ \A i \in Attempts : WF_vars(GitCas(i)) /\ WF_vars(WalCommit(i)) /\ WF_vars(CancelIntent(i))

InvCrossDomain ==
    /\ Cardinality(liveWriters) <= 1
    /\ (\A i \in Attempts : walMerged[i] => verified[i])
    /\ (wbExt <= 1)
    /\ ((liveWriters # {} /\ quarantined) => treeOwner = 0)

\* T7 / T8（F11）：真实引用与 WAL 合并事实在任意崩溃切点保持可对账
InvCasWalWindow ==
    /\ (casOwner # 0 => (aState[casOwner] = "Ready" /\ verified[casOwner] /\ ~walMerged[casOwner] /\ intentOwner = casOwner))
    /\ (\A i \in Attempts : walMerged[i] => aState[i] = "Integrated")
    /\ refHead = 1 + extAdv + Cardinality(realCas)
    \* 已执行的 CAS 要么已写回执，要么仍在窗口内，要么已转人工对账
    /\ (\A i \in realCas : walMerged[i] \/ casOwner = i \/ i \in manual)

\* B21：回执只为真实执行过的 CAS 补写；归属无法确认的尝试不得出现合并事实，并且停在人工对账
InvNoForgedMerge ==
    /\ \A i \in Attempts : walMerged[i] => i \in realCas
    /\ \A i \in manual : ~walMerged[i] /\ aState[i] = "ManualMerge"

\* T8：稳定恢复窗口下，每个持久合并意图最终关闭
IntentResponse ==
    <>[](~crashed) => [](intentOwner # 0 => <>(intentOwner = 0))

=========================================================================
