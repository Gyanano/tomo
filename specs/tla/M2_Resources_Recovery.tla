--------------------- MODULE M2_Resources_Recovery ---------------------
EXTENDS Naturals, FiniteSets, TLC

\* M2: 单槽父子委派、全序资源获取 (WorkspaceLease < HeavyPermit)、有限 429 冷却与安全 GC
CONSTANTS Mode
\* Mode \in {"Fixed", "MutParentHoldsSlot", "MutReverseLock", "MutInfinite429"}

VARIABLES pState, cState, heldSlots, treeOwner, heavyOwner, coolUsed, inbox

MaxCooldown == 1
AllDone == pState \in {"Done", "WaitingHuman"} /\ cState \in {"Done", "WaitingHuman"}

TypeOK ==
    /\ pState \in {"Queued", "Executing", "WaitingChild", "Cooldown", "WaitingHuman", "Done"}
    /\ cState \in {"Queued", "WaitingTree", "Executing", "HoldingHeavyWaitTree", "Done", "WaitingHuman"}
    /\ heldSlots \subseteq {"P", "C"}
    /\ treeOwner \in {"None", "P", "C"}
    /\ heavyOwner \in {"None", "P", "C"}
    /\ coolUsed \in 0..MaxCooldown

Init ==
    /\ pState = "Queued"
    /\ cState = "Queued"
    /\ heldSlots = {}
    /\ treeOwner = "None"
    /\ heavyOwner = "None"
    /\ coolUsed = 0
    /\ inbox = {}

\* 父任务获取槽位和树
ParentAcquire ==
    /\ pState = "Queued"
    /\ heldSlots = {}
    /\ treeOwner = "None"
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ treeOwner' = "P"
    /\ UNCHANGED <<cState, heavyOwner, coolUsed, inbox>>

\* 父任务派生子任务：仅限尚未派生的子任务（受总派生预算约束）；Fixed 释放槽位与树；MutParentHoldsSlot 保留槽位触发死锁
ParentSpawnChild ==
    /\ pState = "Executing"
    /\ cState = "Queued"
    /\ heavyOwner = "None"
    /\ pState' = "WaitingChild"
    /\ IF Mode = "MutParentHoldsSlot"
       THEN /\ heldSlots' = heldSlots
            /\ treeOwner' = treeOwner
       ELSE /\ heldSlots' = heldSlots \ {"P"}
            /\ treeOwner' = "None"
    /\ UNCHANGED <<cState, heavyOwner, coolUsed, inbox>>

\* 正常路径: 子任务先取槽位与树，再取重载许可
ChildAcquireTree ==
    /\ cState = "Queued"
    /\ pState = "WaitingChild"
    /\ heldSlots = {}
    /\ treeOwner = "None"
    /\ cState' = "Executing"
    /\ heldSlots' = {"C"}
    /\ treeOwner' = "C"
    /\ UNCHANGED <<pState, heavyOwner, coolUsed, inbox>>

\* 逆序变异: 子任务先占 Heavy 再等 Tree，同时父任务占 Tree 等 Heavy
MutReverseParentHoldTree ==
    /\ Mode = "MutReverseLock"
    /\ pState = "Executing"
    /\ treeOwner = "P"
    /\ heavyOwner = "None"
    /\ cState = "Queued"
    /\ heavyOwner' = "C"
    /\ cState' = "HoldingHeavyWaitTree"
    /\ UNCHANGED <<pState, heldSlots, treeOwner, coolUsed, inbox>>

ChildRunHeavy ==
    /\ cState = "Executing"
    /\ treeOwner = "C"
    /\ heavyOwner = "None"
    /\ heavyOwner' = "C"
    /\ UNCHANGED <<pState, cState, heldSlots, treeOwner, coolUsed, inbox>>

ChildFinish ==
    /\ cState = "Executing"
    /\ (heavyOwner = "C" \/ heavyOwner = "None")
    /\ cState' = "Done"
    /\ heldSlots' = heldSlots \ {"C"}
    /\ treeOwner' = "None"
    /\ heavyOwner' = "None"
    /\ UNCHANGED <<pState, coolUsed, inbox>>

ParentResumeAfterChild ==
    /\ pState = "WaitingChild"
    /\ cState = "Done"
    /\ heldSlots = {}
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ UNCHANGED <<cState, treeOwner, heavyOwner, coolUsed, inbox>>

\* 429 冷却（Fixed 有界；MutInfinite429 无上限震荡）
Parent429 ==
    /\ pState = "Executing"
    /\ cState = "Done"
    /\ heavyOwner = "None"
    /\ heldSlots' = heldSlots \ {"P"}
    /\ IF Mode = "MutInfinite429"
       THEN /\ pState' = "Cooldown"
            /\ UNCHANGED <<coolUsed, inbox>>
       ELSE IF coolUsed < MaxCooldown
            THEN /\ coolUsed' = coolUsed + 1
                 /\ pState' = "Cooldown"
                 /\ UNCHANGED inbox
            ELSE /\ pState' = "WaitingHuman"
                 /\ inbox' = inbox \cup {"RateLimitExhausted"}
                 /\ UNCHANGED coolUsed
    /\ UNCHANGED <<cState, treeOwner, heavyOwner>>

ParentCooldownResume ==
    /\ pState = "Cooldown"
    /\ heldSlots = {}
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ UNCHANGED <<cState, treeOwner, heavyOwner, coolUsed, inbox>>

ParentFinish ==
    /\ pState = "Executing"
    /\ cState = "Done"
    /\ heavyOwner = "None"
    /\ pState' = "Done"
    /\ heldSlots' = heldSlots \ {"P"}
    /\ treeOwner' = "None"
    /\ UNCHANGED <<cState, heavyOwner, coolUsed, inbox>>

StutterDone ==
    /\ AllDone
    /\ UNCHANGED <<pState, cState, heldSlots, treeOwner, heavyOwner, coolUsed, inbox>>

vars == <<pState, cState, heldSlots, treeOwner, heavyOwner, coolUsed, inbox>>

Next ==
    \/ ParentAcquire
    \/ ParentSpawnChild
    \/ ChildAcquireTree
    \/ MutReverseParentHoldTree
    \/ ChildRunHeavy
    \/ ChildFinish
    \/ ParentResumeAfterChild
    \/ Parent429
    \/ ParentCooldownResume
    \/ ParentFinish
    \/ StutterDone

Fairness ==
    /\ WF_vars(ParentAcquire)
    /\ WF_vars(ParentSpawnChild)
    /\ WF_vars(ChildAcquireTree)
    /\ WF_vars(ChildFinish)
    /\ WF_vars(ParentResumeAfterChild)
    /\ WF_vars(ParentCooldownResume)
    /\ WF_vars(ParentFinish)

Spec == Init /\ [][Next]_vars /\ Fairness

InvSlotBound == Cardinality(heldSlots) <= 1
InvWaitingReleasesSlot ==
    (pState \in {"WaitingChild", "Cooldown", "WaitingHuman", "Done"} => "P" \notin heldSlots)

\* T5/T6: 资源解决活性（无父子死锁、无逆序死锁、无无限 429 震荡）
ResourceResolution == <>AllDone

========================================================================
