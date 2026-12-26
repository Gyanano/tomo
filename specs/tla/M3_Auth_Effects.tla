------------------------ MODULE M3_Auth_Effects ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M3: L0 三分授权 + 实时父子权限格 + 两阶段外部效果账本与崩溃切点
CONSTANTS Mode
\* Mode \in {"Fixed", "MutRetryUnknown"}

VARIABLES tokState, effPhase, extCount, crashed, parentCap, childCap, scopedLeft

AllCaps == {1, 2, 3, 4}
EffChild == childCap \cap parentCap

TypeOK ==
    /\ tokState \in {"None", "Issued", "Spent", "Revoked"}
    /\ effPhase \in {"None", "Intent", "Dispatching", "Committed", "FailedProven", "Unknown"}
    /\ extCount \in 0..2
    /\ crashed \in BOOLEAN
    /\ parentCap \subseteq AllCaps
    /\ childCap \subseteq AllCaps
    /\ scopedLeft \in 0..1

Init ==
    /\ tokState = "None"
    /\ effPhase = "None"
    /\ extCount = 0
    /\ crashed = FALSE
    /\ parentCap = AllCaps
    /\ childCap = {1, 2, 3}
    /\ scopedLeft = 1

IssueToken ==
    /\ ~crashed
    /\ tokState = "None"
    /\ effPhase = "None"
    /\ tokState' = "Issued"
    /\ UNCHANGED <<effPhase, extCount, crashed, parentCap, childCap, scopedLeft>>

RevokeToken ==
    /\ ~crashed
    /\ tokState = "Issued"
    /\ tokState' = "Revoked"
    /\ UNCHANGED <<effPhase, extCount, crashed, parentCap, childCap, scopedLeft>>

\* Tx1: 消费令牌并原子写入 Intent
ConsumeAndIntent ==
    /\ ~crashed
    /\ tokState = "Issued"
    /\ effPhase = "None"
    /\ tokState' = "Spent"
    /\ effPhase' = "Intent"
    /\ UNCHANGED <<extCount, crashed, parentCap, childCap, scopedLeft>>

\* ScopedGrant 替代路径（仅允许非禁止类别，此处代表已通过 Forbidden 检查）
UseScopedAndIntent ==
    /\ ~crashed
    /\ effPhase = "None"
    /\ scopedLeft > 0
    /\ scopedLeft' = scopedLeft - 1
    /\ effPhase' = "Intent"
    /\ UNCHANGED <<tokState, extCount, crashed, parentCap, childCap>>

ParentRatchet ==
    /\ ~crashed
    /\ parentCap # {1}
    /\ parentCap' = {1}
    /\ UNCHANGED <<tokState, effPhase, extCount, crashed, childCap, scopedLeft>>

\* Tx2: Intent -> Dispatching
BeginDispatch ==
    /\ ~crashed
    /\ effPhase = "Intent"
    /\ effPhase' = "Dispatching"
    /\ UNCHANGED <<tokState, extCount, crashed, parentCap, childCap, scopedLeft>>

\* 外部世界执行（尚未写 Tx3 Committed）
ExternalApply ==
    /\ ~crashed
    /\ effPhase = "Dispatching"
    /\ extCount = 0
    /\ extCount' = extCount + 1
    /\ UNCHANGED <<tokState, effPhase, crashed, parentCap, childCap, scopedLeft>>

\* Tx3: 提交回执
CommitEffect ==
    /\ ~crashed
    /\ effPhase = "Dispatching"
    /\ extCount = 1
    /\ effPhase' = "Committed"
    /\ UNCHANGED <<tokState, extCount, crashed, parentCap, childCap, scopedLeft>>

Crash ==
    /\ ~crashed
    /\ crashed' = TRUE
    /\ UNCHANGED <<tokState, effPhase, extCount, parentCap, childCap, scopedLeft>>

\* 崩溃恢复: Dispatching 探测可证实已应用 -> Committed；不可证实（哪怕外部已执行）-> Unknown（禁止盲重试）
Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ IF effPhase = "Dispatching"
       THEN \/ (extCount = 1 /\ effPhase' = "Committed")
            \/ effPhase' = "Unknown"
       ELSE UNCHANGED effPhase
    /\ UNCHANGED <<tokState, extCount, parentCap, childCap, scopedLeft>>

\* 变异: 允许 Unknown 盲重试并再次执行外部动作（击穿 T8！）
MutRetryUnknown ==
    /\ Mode = "MutRetryUnknown"
    /\ ~crashed
    /\ effPhase = "Unknown"
    /\ effPhase' = "Dispatching"
    /\ extCount' = extCount + 1
    /\ UNCHANGED <<tokState, crashed, parentCap, childCap, scopedLeft>>

StutterDone ==
    /\ ~crashed
    /\ effPhase \in {"Committed", "Unknown"}
    /\ Mode = "Fixed"
    /\ UNCHANGED <<tokState, effPhase, extCount, crashed, parentCap, childCap, scopedLeft>>

vars == <<tokState, effPhase, extCount, crashed, parentCap, childCap, scopedLeft>>

Next ==
    \/ IssueToken \/ RevokeToken \/ ConsumeAndIntent \/ UseScopedAndIntent
    \/ ParentRatchet \/ BeginDispatch \/ ExternalApply \/ CommitEffect
    \/ Crash \/ Recover \/ MutRetryUnknown \/ StutterDone

Spec == Init /\ [][Next]_vars

InvParentChildLattice == EffChild \subseteq parentCap
InvExternalAtMostOnce == extCount <= 1
InvIntentRequiresAuth == (effPhase # "None" => (tokState = "Spent" \/ scopedLeft = 0))

========================================================================
