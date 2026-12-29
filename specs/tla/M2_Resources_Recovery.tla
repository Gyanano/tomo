--------------------- MODULE M2_Resources_Recovery ---------------------
EXTENDS Naturals, FiniteSets, TLC

\* M2 (加厚版): 单槽父子委派 + 全序资源获取 + 有限 429 冷却 + 工作区代际/心跳失联/隔离/备份快照/GC 竞态/崩溃恢复
\* v2.2 增量（T6.3 d、e、g）：回合预算、冷却耗尽转 Interrupted、退避后续接、宿主崩溃与恢复。
\*   turns 是持久余额；turnsUsed 是幽灵累计量。恢复按持久值继续，不回到默认值
CONSTANTS Mode
\* Mode \in {"Fixed", "MutParentHoldsSlot", "MutReverseLock", "MutInfinite429", "MutGcDropLiveWriter",
\*          "MutResumeNoBackoff", "MutRecoveryResetsBudget"}

VARIABLES
    pState, cState, heldSlots,
    treeState, treeGen, treeOwner, liveWriters, backupSnap,
    heavyOwner, coolUsed, crashed, inbox,
    turns, turnsUsed, intr, elapsed, resumeCount, crashCount, badResume

v22 == <<turns, turnsUsed, intr, elapsed, resumeCount, crashCount, badResume>>
MaxCooldown == 1
MaxGen == 5
MaxTurns == 4
MaxResumes == 2
MaxCrashes == 1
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
    /\ turns \in 0..MaxTurns
    /\ turnsUsed \in 0..(2 * MaxTurns)
    /\ intr \in BOOLEAN
    /\ elapsed \in BOOLEAN
    /\ resumeCount \in 0..MaxResumes
    /\ crashCount \in 0..MaxCrashes
    /\ badResume \in BOOLEAN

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
    /\ turns = MaxTurns
    /\ turnsUsed = 0
    /\ intr = FALSE
    /\ elapsed = FALSE
    /\ resumeCount = 0
    /\ crashCount = 0
    /\ badResume = FALSE

\* T6.3(b)(c)：准入 1 个回合之前扣减 1 次；预留不足时不准入
AdmitTurn ==
    /\ turns > 0
    /\ turns' = turns - 1
    /\ turnsUsed' = turnsUsed + 1

ParentAcquire ==
    /\ ~crashed
    /\ AdmitTurn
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
    /\ UNCHANGED <<cState, backupSnap, heavyOwner, coolUsed, crashed, inbox, intr, elapsed, resumeCount, crashCount, badResume>>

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
    /\ UNCHANGED <<cState, treeGen, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

ChildAcquireTree ==
    /\ ~crashed
    /\ AdmitTurn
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
    /\ UNCHANGED <<pState, backupSnap, heavyOwner, coolUsed, crashed, inbox, intr, elapsed, resumeCount, crashCount, badResume>>

MutReverseParentHoldTree ==
    /\ Mode = "MutReverseLock"
    /\ ~crashed
    /\ pState = "Executing"
    /\ treeOwner = "P"
    /\ heavyOwner = "None"
    /\ cState = "Queued"
    /\ heavyOwner' = "C"
    /\ cState' = "HoldingHeavyWaitTree"
    /\ UNCHANGED <<pState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, coolUsed, crashed, inbox, v22>>

ChildRunHeavy ==
    /\ ~crashed
    /\ cState = "Executing"
    /\ treeOwner = "C"
    /\ heavyOwner = "None"
    /\ heavyOwner' = "C"
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, coolUsed, crashed, inbox, v22>>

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
    /\ UNCHANGED <<pState, treeGen, backupSnap, coolUsed, crashed, inbox, v22>>

ParentResumeAfterChild ==
    /\ ~crashed
    /\ AdmitTurn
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
    /\ UNCHANGED <<cState, backupSnap, heavyOwner, coolUsed, crashed, inbox, intr, elapsed, resumeCount, crashCount, badResume>>

Parent429 ==
    /\ ~crashed
    /\ pState = "Executing"
    /\ cState = "Done"
    /\ heavyOwner = "None"
    /\ heldSlots' = heldSlots \ {"P"}
    /\ IF Mode = "MutInfinite429"
       THEN /\ pState' = "Cooldown"
            /\ UNCHANGED <<coolUsed, inbox, treeState, treeOwner, liveWriters, backupSnap, v22>>
       ELSE IF coolUsed < MaxCooldown
            THEN /\ coolUsed' = coolUsed + 1
                 /\ pState' = "Cooldown"
                 /\ UNCHANGED <<inbox, treeState, treeOwner, liveWriters, backupSnap, v22>>
            ELSE /\ pState' = "WaitingHuman"
                 /\ treeState' = "Retained"
                 /\ treeOwner' = "None"
                 /\ liveWriters' = {}
                 \* B15：冷却耗尽转 Interrupted。现场保留并写快照
                 /\ inbox' = inbox \cup {"RateLimitExhausted", "Interrupted"}
                 /\ backupSnap' = TRUE
                 /\ intr' = TRUE
                 /\ elapsed' = FALSE
                 /\ UNCHANGED <<coolUsed, turns, turnsUsed, resumeCount, crashCount, badResume>>
    /\ UNCHANGED <<cState, treeGen, heavyOwner, crashed>>

ParentCooldownResume ==
    /\ ~crashed
    /\ pState = "Cooldown"
    /\ heldSlots = {}
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ UNCHANGED <<cState, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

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
    /\ UNCHANGED <<cState, treeGen, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

SnapshotForGC ==
    /\ ~crashed
    /\ treeState = "Retained"
    /\ ~intr
    /\ ~backupSnap
    /\ backupSnap' = TRUE
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, heavyOwner, coolUsed, crashed, inbox, v22>>

BeginGC ==
    /\ ~crashed
    /\ treeState = "Retained"
    /\ treeOwner = "None"
    /\ ~intr   \* B10：中断现场保留期间禁止 GC
    /\ backupSnap
    /\ IF Mode = "MutGcDropLiveWriter"
       THEN treeState' = "Deleting"
       ELSE /\ liveWriters = {}
            /\ treeState' = "Deleting"
    /\ UNCHANGED <<pState, cState, heldSlots, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

\* 变异注入: 模拟在 Retained 阶段遗留未确认写者以验证 BeginGC 必须拦截
MutInjectOrphanOnRetained ==
    /\ Mode = "MutGcDropLiveWriter"
    /\ ~crashed
    /\ treeState = "Retained"
    /\ liveWriters = {}
    /\ liveWriters' = {"P"}
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

FinishGC ==
    /\ ~crashed
    /\ treeState = "Deleting"
    /\ treeState' = "Absent"
    /\ UNCHANGED <<pState, cState, heldSlots, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

phys == <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed>>

BackoffElapse ==
    /\ intr
    /\ ~elapsed
    /\ elapsed' = TRUE
    /\ UNCHANGED <<phys, crashed, inbox, turns, turnsUsed, intr, resumeCount, crashCount, badResume>>

\* B39 / T6.3(g)：非人类续接。退避到期、次数未达上限、预算可预留、旧写者已停；租约代际递增
ResumeInterrupted ==
    /\ ~crashed
    /\ intr
    /\ (Mode = "MutResumeNoBackoff" \/ elapsed)
    /\ resumeCount < MaxResumes
    /\ AdmitTurn
    /\ heldSlots = {}
    /\ treeState = "Retained"
    /\ treeOwner = "None"
    /\ liveWriters = {}
    /\ treeGen < MaxGen
    /\ pState' = "Executing"
    /\ heldSlots' = {"P"}
    /\ treeState' = "Leased"
    /\ treeGen' = treeGen + 1
    /\ treeOwner' = "P"
    /\ liveWriters' = {"P"}
    /\ backupSnap' = FALSE
    /\ intr' = FALSE
    /\ inbox' = inbox \ {"Interrupted"}
    /\ resumeCount' = resumeCount + 1
    /\ badResume' = (badResume \/ ~elapsed)
    /\ UNCHANGED <<cState, heavyOwner, coolUsed, crashed, elapsed, crashCount>>

\* T6.3(d)：预算为 0 时，仍需要回合的任务停在收件箱
BudgetToInbox ==
    /\ ~crashed
    /\ turns = 0
    /\ "BudgetExhausted" \notin inbox
    /\ (intr \/ pState = "Queued" \/ (pState = "WaitingChild" /\ cState \in {"Queued", "Done"}))
    /\ inbox' = inbox \cup {"BudgetExhausted"}
    /\ pState' = "WaitingHuman"
    /\ cState' = IF cState = "Queued" THEN "WaitingHuman" ELSE cState
    /\ UNCHANGED <<heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, v22>>

\* 崩溃不改变持久状态
Crash ==
    /\ ~crashed
    /\ crashCount < MaxCrashes
    /\ crashed' = TRUE
    /\ crashCount' = crashCount + 1
    /\ UNCHANGED <<phys, inbox, turns, turnsUsed, intr, elapsed, resumeCount, badResume>>

\* T6.3(e)：恢复之后的余额等于持久余额；变异版本用默认值重新初始化
RecoverBudget ==
    /\ turns' = IF Mode = "MutRecoveryResetsBudget" THEN MaxTurns ELSE turns
    /\ UNCHANGED <<turnsUsed, resumeCount, crashCount, badResume>>

\* 父任务持有租约并且对账确认旧进程已停：转 Interrupted，保留现场
RecoverInterrupt ==
    /\ crashed
    /\ treeState = "Leased"
    /\ treeOwner = "P"
    /\ pState \in {"Executing", "Cooldown"}
    /\ cState = "Done"
    /\ crashed' = FALSE
    /\ pState' = "WaitingHuman"
    /\ heldSlots' = {}
    /\ treeState' = "Retained"
    /\ treeOwner' = "None"
    /\ liveWriters' = {}
    /\ backupSnap' = TRUE
    /\ inbox' = inbox \cup {"Interrupted"}
    /\ intr' = TRUE
    /\ elapsed' = FALSE
    /\ RecoverBudget
    /\ UNCHANGED <<cState, treeGen, heavyOwner, coolUsed>>

\* 有租约而无法确认旧进程已停：隔离工作区；没有租约：只恢复命令处理
RecoverQuarantine ==
    /\ crashed
    /\ crashed' = FALSE
    /\ IF treeState = "Leased"
       THEN /\ treeState' = "Quarantined"
            /\ treeOwner' = "None"
            /\ heldSlots' = {}
            /\ pState' = IF pState \in {"Executing", "Cooldown", "WaitingChild"} THEN "WaitingHuman" ELSE pState
            /\ cState' = IF cState \in {"Executing", "Queued"} THEN "WaitingHuman" ELSE cState
            /\ inbox' = inbox \cup {"RecoveryUnknown"}
       ELSE UNCHANGED <<treeState, treeOwner, heldSlots, pState, cState, inbox>>
    /\ RecoverBudget
    /\ UNCHANGED <<treeGen, liveWriters, backupSnap, heavyOwner, coolUsed, intr, elapsed>>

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
    /\ UNCHANGED <<treeGen, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, v22>>

StutterDone ==
    /\ AllDone
    /\ UNCHANGED <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

vars == <<pState, cState, heldSlots, treeState, treeGen, treeOwner, liveWriters, backupSnap, heavyOwner, coolUsed, crashed, inbox, v22>>

Next ==
    \/ ParentAcquire \/ ParentSpawnChild \/ ChildAcquireTree \/ MutReverseParentHoldTree
    \/ ChildRunHeavy \/ ChildFinish \/ ParentResumeAfterChild \/ Parent429 \/ ParentCooldownResume
    \/ ParentFinish \/ SnapshotForGC \/ BeginGC \/ MutInjectOrphanOnRetained \/ FinishGC
    \/ HeartbeatLostQuarantine \/ StutterDone
    \/ BackoffElapse \/ ResumeInterrupted \/ BudgetToInbox \/ Crash \/ RecoverInterrupt \/ RecoverQuarantine

Fairness ==
    /\ WF_vars(ParentAcquire)
    /\ WF_vars(ParentSpawnChild)
    /\ WF_vars(ChildAcquireTree)
    /\ WF_vars(ChildFinish)
    /\ WF_vars(ParentResumeAfterChild)
    /\ WF_vars(ParentCooldownResume)
    /\ WF_vars(ParentFinish)
    /\ WF_vars(FinishGC)
    /\ WF_vars(BackoffElapse) /\ WF_vars(ResumeInterrupted) /\ WF_vars(BudgetToInbox)
    /\ WF_vars(RecoverInterrupt \/ RecoverQuarantine)

Spec == Init /\ [][Next]_vars /\ Fairness

InvPhysicalExclusion == Cardinality(liveWriters) <= 1
InvSafeGC == (treeState = "Deleting" => (treeOwner = "None" /\ liveWriters = {} /\ backupSnap))
InvSlotBound == Cardinality(heldSlots) <= 1
InvWaitingReleasesSlot ==
    (pState \in {"WaitingChild", "Cooldown", "WaitingHuman", "Done"} => "P" \notin heldSlots)

\* T5.2(a) / B10：中断期间现场保留、快照已写、收件箱可见
InvInterruptedRetained ==
    intr => /\ pState = "WaitingHuman" /\ treeState = "Retained" /\ backupSnap
            /\ liveWriters = {} /\ "P" \notin heldSlots /\ "Interrupted" \in inbox

\* T6.3(g)：非人类续接都不早于退避到期
InvResumeBackoff == ~badResume

\* T6.3(a)(e)：余额加累计扣减不超过初值，恢复不增加预算
InvRecoveryBudgetBound == turns + turnsUsed <= MaxTurns

ResourceResolution == <>AllDone

\* T6.3(d)：预算耗尽之后，任务结束或者停在收件箱
BudgetExhaustResponse ==
    [](turns = 0 ~> (pState = "Done" \/ (pState = "WaitingHuman" /\ inbox # {})))

========================================================================
