--------------------- MODULE M2_Resources_Recovery ---------------------
EXTENDS Naturals, FiniteSets, TLC

\* M2 (加厚版): 单槽父子委派 + 全序资源获取 + 有限 429 冷却 + 工作区代际/心跳失联/隔离/备份快照/GC 竞态/崩溃恢复
CONSTANTS Mode
\* Mode \in {"Fixed", "MutParentHoldsSlot", "MutReverseLock", "MutInfinite429", "MutGcDropLiveWriter"}

VARIABLES
    pState, cState, heldSlots,
    treeState, treeGen, treeOwner, liveWriters, backupSnap,
    heavyOwner, coolUsed, crashed, inbox

MaxCooldown == 1
MaxGen == 3
AllDone ==
    /\ pState \in {"Done", "WaitingHuman"}
    /\ cState \in {"Done", "WaitingHuman"}
    /\ treeState \in {"Idle", "Retained", "Quarantined", "Absent"}
    /\ ~crashed

TypeOK ==
    /\ pState \in {"Queued", "Executing", "WaitingChild", "Cooldown", "WaitingHuman", "Done"}
    /\ cState \in {"Queued", "Executing", "HoldingHeavyWaitTree", "Done", "WaitingHuman"}
    /\ heldSlots \subseteq {"P", "C"}
    /\ treeState \in {"Idle", "Leased", "Retained", "Deleting", "Quarantined", "Absent"}
    /\ treeGen \in 0..MaxGen
    /\ treeOwner \in {"None", "P", "C"}
    /\ liveWriters \subseteq {"P", "C"}
    /\ backupSnap \in BOOLEAN
    /\ heavyOwner \in {"None", "P", "C"}
    /\ coolUsed \in 0..MaxCooldown
    /\ crashed \in BOOLEAN

Init ==
    /\ pState = "Queued"
    /\ cState = "Queued"
    /\ heldSlots = {}
    /\ treeState = "Idle"
    /\ treeGen = 0
    /\ treeOwner = "None"
    /\ liveWriters = {}
    /\ backupSnap = FALSE
    /\ heavyOwner = "None"
    /\ coolUsed = 0
    /\ crashed = FALSE
    /\ inbox = {}

ParentAcquire ==
    /\ ~crashed
    /\ pState = "Queued"
    /\ heldSlots = {}
    /\ treeState = "Idle"
    /\ treeOwner = "None"
    /\ liveWriters = {}
    /\ treeGen < MaxGen
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ treeState' = "Leased"
    /\ treeGen' = treeGen + 1
    /\ treeOwner' = "P"
    /\ liveWriters' = {"P"}
    /\ UNCHANGED <<cState, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

ParentSpawnChild ==
    /\ ~crashed
    /\ pState = "Executing"
    /\ cState = "Queued"
    /\ heavyOwner = "None"
    /\ pState' = "WaitingChild"
    /\ IF Mode = "MutParentHoldsSlot"
       THEN /\ heldSlots' = heldSlots
            /\ treeState' = treeState
            /\ treeOwner' = treeOwner
            /\ liveWriters' = liveWriters
       ELSE /\ heldSlots' = heldSlots \ {"P"}
            /\ treeState' = "Idle"
            /\ treeOwner' = "None"
            /\ liveWriters' = liveWriters \ {"P"}
    /\ UNCHANGED <<cState, treeGen, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

ChildAcquireTree ==
    /\ ~crashed
    /\ cState = "Queued"
    /\ pState = "WaitingChild"
    /\ heldSlots = {}
    /\ treeState = "Idle"
    /\ treeOwner = "None"
    /\ liveWriters = {}
    /\ treeGen < MaxGen
    /\ cState' = "Executing"
    /\ heldSlots' = {"C"}
    /\ treeState' = "Leased"
    /\ treeGen' = treeGen + 1
    /\ treeOwner' = "C"
    /\ liveWriters' = {"C"}
    /\ UNCHANGED <<pState, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

MutReverseParentHoldTree ==
    /\ Mode = "MutReverseLock"
    /\ ~crashed
    /\ pState = "Executing"
    /\ treeOwner = "P"
    /\ heavyOwner = "None"
    /\ cState = "Queued"
    /\ heavyOwner' = "C"
    /\ cState' = "HoldingHeavyWaitTree"
    /\ UNCHANGED <<pState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, coolUsed, crashed, inbox>>

ChildRunHeavy ==
    /\ ~crashed
    /\ cState = "Executing"
    /\ treeOwner = "C"
    /\ heavyOwner = "None"
    /\ heavyOwner' = "C"
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, coolUsed, crashed, inbox>>

ChildFinish ==
    /\ ~crashed
    /\ cState = "Executing"
    /\ (heavyOwner = "C" \/ heavyOwner = "None")
    /\ cState' = "Done"
    /\ heldSlots' = heldSlots \ {"C"}
    /\ treeState' = "Idle"
    /\ treeOwner' = "None"
    /\ liveWriters' = liveWriters \ {"C"}
    /\ heavyOwner' = "None"
    /\ UNCHANGED <<pState, treeGen, backupSnap, coolUsed, crashed, inbox>>

ParentResumeAfterChild ==
    /\ ~crashed
    /\ pState = "WaitingChild"
    /\ cState = "Done"
    /\ heldSlots = {}
    /\ treeState = "Idle"
    /\ treeGen < MaxGen
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ treeState' = "Leased"
    /\ treeGen' = treeGen + 1
    /\ treeOwner' = "P"
    /\ liveWriters' = {"P"}
    /\ UNCHANGED <<cState, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

Parent429 ==
    /\ ~crashed
    /\ pState = "Executing"
    /\ cState = "Done"
    /\ heavyOwner = "None"
    /\ heldSlots' = heldSlots \ {"P"}
    /\ IF Mode = "MutInfinite429"
       THEN /\ pState' = "Cooldown"
            /\ UNCHANGED <<coolUsed, inbox, treeState, treeOwner, liveWriters>>
       ELSE IF coolUsed < MaxCooldown
            THEN /\ coolUsed' = coolUsed + 1
                 /\ pState' = "Cooldown"
                 /\ UNCHANGED <<inbox, treeState, treeOwner, liveWriters>>
            ELSE /\ pState' = "WaitingHuman"
                 /\ treeState' = "Retained"
                 /\ treeOwner' = "None"
                 /\ liveWriters' = {}
                 /\ inbox' = inbox \cup {"RateLimitExhausted"}
                 /\ UNCHANGED coolUsed
    /\ UNCHANGED <<cState, treeGen, backupSnap, heavyOwner, crashed>>

ParentCooldownResume ==
    /\ ~crashed
    /\ pState = "Cooldown"
    /\ heldSlots = {}
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ UNCHANGED <<cState, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

ParentFinish ==
    /\ ~crashed
    /\ pState = "Executing"
    /\ cState = "Done"
    /\ heavyOwner = "None"
    /\ pState' = "Done"
    /\ heldSlots' = heldSlots \ {"P"}
    /\ treeState' = "Retained"
    /\ treeOwner' = "None"
    /\ liveWriters' = {}
    /\ UNCHANGED <<cState, treeGen, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

SnapshotForGC ==
    /\ ~crashed
    /\ treeState = "Retained"
    /\ ~backupSnap
    /\ backupSnap' = TRUE
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, heavyOwner, coolUsed, crashed, inbox>>

BeginGC ==
    /\ ~crashed
    /\ treeState = "Retained"
    /\ treeOwner = "None"
    /\ backupSnap
    /\ IF Mode = "MutGcDropLiveWriter"
       THEN treeState' = "Deleting"
       ELSE /\ liveWriters = {}
            /\ treeState' = "Deleting"
    /\ UNCHANGED <<pState, cState, heldSlots, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

\* 变异注入: 模拟在 Retained 阶段遗留未确认写者以验证 BeginGC 必须拦截
MutInjectOrphanOnRetained ==
    /\ Mode = "MutGcDropLiveWriter"
    /\ ~crashed
    /\ treeState = "Retained"
    /\ liveWriters = {}
    /\ liveWriters' = {"P"}
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

FinishGC ==
    /\ ~crashed
    /\ treeState = "Deleting"
    /\ treeState' = "Absent"
    /\ UNCHANGED <<pState, cState, heldSlots, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

\* 心跳丢失或宿主崩溃 -> 隔离工作区并冒泡人工，绝不重分给新写者
HeartbeatLostQuarantine ==
    /\ ~crashed
    /\ treeState = "Leased"
    /\ treeState' = "Quarantined"
    /\ treeOwner' = "None"
    /\ heldSlots' = {}
    /\ pState' = IF pState \in {"Executing", "Cooldown", "WaitingChild"} THEN "WaitingHuman" ELSE pState
    /\ cState' = IF cState \in {"Executing", "Queued"} THEN "WaitingHuman" ELSE cState
    /\ inbox' = inbox \cup {"RecoveryUnknown"}
    /\ UNCHANGED <<treeGen, liveWriters, backupSnap, heavyOwner, coolUsed, crashed>>

StutterDone ==
    /\ AllDone
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

vars == <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox>>

Next ==
    \/ ParentAcquire \/ ParentSpawnChild \/ ChildAcquireTree \/ MutReverseParentHoldTree
    \/ ChildRunHeavy \/ ChildFinish \/ ParentResumeAfterChild \/ Parent429 \/ ParentCooldownResume
    \/ ParentFinish \/ SnapshotForGC \/ BeginGC \/ MutInjectOrphanOnRetained \/ FinishGC
    \/ HeartbeatLostQuarantine \/ StutterDone

Fairness ==
    /\ WF_vars(ParentAcquire)
    /\ WF_vars(ParentSpawnChild)
    /\ WF_vars(ChildAcquireTree)
    /\ WF_vars(ChildFinish)
    /\ WF_vars(ParentResumeAfterChild)
    /\ WF_vars(ParentCooldownResume)
    /\ WF_vars(ParentFinish)
    /\ WF_vars(FinishGC)

Spec == Init /\ [][Next]_vars /\ Fairness

InvPhysicalExclusion == Cardinality(liveWriters) <= 1
InvSafeGC == (treeState = "Deleting" => (treeOwner = "None" /\ liveWriters = {} /\ backupSnap))
InvSlotBound == Cardinality(heldSlots) <= 1
InvWaitingReleasesSlot ==
    (pState \in {"WaitingChild", "Cooldown", "WaitingHuman", "Done"} => "P" \notin heldSlots)

ResourceResolution == <>AllDone

========================================================================
