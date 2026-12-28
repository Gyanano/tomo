------------------------ MODULE M1_Orchestration ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M1: WorkItem + Attempt 两层 DAG、失败传播、Best-of-N 唯一赢家与派生预算
\* v2.1 增量：
\*   E1/F01~F03  延迟启动（记录、逻辑认领、取消）与崩溃恢复；条件活性 DeferredLaunchResponse
\*   E2/F04/F06  子尝试（Worker）：SpawnWorker / ChildReturn / ResumeFromChildren；Worker 永不胜出
\*   F03         已分配尝试集合：未分配的尝试处于 "Free"，不参与任何业务跃迁
CONSTANTS Works, Attempts
VARIABLES wState, winner, inbox, aState, aWork, spawnUsed,
          aParent, dPhase, dClaims, aDispatch, crashed, crashCount

Deps(w) == IF w = 1 THEN {} ELSE IF w = 2 THEN {1} ELSE {2}
MaxSpawns == 3
MaxCrashes == 1
\* 工单 3 的尝试由延迟启动创建；尝试 5 是 Worker 池
DeferredWork == 3
DeferredAttempt == 4
WorkerPool == {5}

TerminalWork(w) == wState[w] \in {"Succeeded", "Failed", "Cancelled", "WaitingHuman"}
AllTerminal == \A w \in Works : TerminalWork(w)
LiveAttemptStates == {"Queued", "Executing", "WaitingChildren"}
ChildDone(c) == aState[c] \in {"Returned", "Failed", "Cancelled"}

TypeOK ==
    /\ wState \in [Works -> {"Blocked", "Runnable", "Running", "WaitingHuman", "Succeeded", "Failed", "Cancelled"}]
    /\ winner \in [Works -> Attempts \cup {0}]
    /\ aState \in [Attempts -> {"Free", "Queued", "Executing", "WaitingChildren", "Returned", "Integrated", "Failed", "Cancelled"}]
    /\ aWork \in [Attempts -> Works]
    /\ spawnUsed \in 0..MaxSpawns
    /\ inbox \subseteq (Works \X {"AttemptFailed", "DependencyUnsatisfiable"})
    /\ aParent \in [Attempts -> Attempts \cup {0}]
    /\ dPhase \in [Works -> {"None", "Pending", "Launched", "Cancelled"}]
    /\ dClaims \in [Works -> 0..2]
    /\ aDispatch \in [Attempts -> 0..2]
    /\ crashed \in BOOLEAN
    /\ crashCount \in 0..MaxCrashes

Init ==
    /\ wState = [w \in Works |-> IF w = 1 THEN "Runnable" ELSE "Blocked"]
    /\ winner = [w \in Works |-> 0]
    /\ inbox = {}
    /\ aState = [a \in Attempts |-> IF a = DeferredAttempt \/ a \in WorkerPool THEN "Free" ELSE "Queued"]
    /\ aWork = [a \in Attempts |-> IF a = 1 THEN 1 ELSE IF a \in {2, 3} THEN 2 ELSE 3]
    /\ spawnUsed = 1
    /\ aParent = [a \in Attempts |-> 0]
    /\ dPhase = [w \in Works |-> IF w = DeferredWork THEN "Pending" ELSE "None"]
    /\ dClaims = [w \in Works |-> 0]
    /\ aDispatch = [a \in Attempts |-> 0]
    /\ crashed = FALSE
    /\ crashCount = 0

Unlock(w) ==
    /\ ~crashed
    /\ wState[w] = "Blocked"
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Runnable"]
    /\ UNCHANGED <<winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

PropagateFail(w) ==
    /\ ~crashed
    /\ wState[w] = "Blocked"
    /\ \E d \in Deps(w) : wState[d] \in {"Failed", "Cancelled", "WaitingHuman"}
    /\ wState' = [wState EXCEPT ![w] = "WaitingHuman"]
    /\ inbox' = inbox \cup {<<w, "DependencyUnsatisfiable">>}
    /\ dPhase' = [dPhase EXCEPT ![w] = IF dPhase[w] = "Pending" THEN "Cancelled" ELSE dPhase[w]]
    /\ UNCHANGED <<winner, aState, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount>>

\* 物理派发：每个尝试只经过 1 次 Queued -> Executing
StartAttempt(a) ==
    LET w == aWork[a] IN
    /\ ~crashed
    /\ aState[a] = "Queued"
    /\ wState[w] \in {"Runnable", "Running"}
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Running"]
    /\ aState' = [aState EXCEPT ![a] = "Executing"]
    /\ aDispatch' = [aDispatch EXCEPT ![a] = aDispatch[a] + 1]
    /\ UNCHANGED <<winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, crashed, crashCount>>

\* F06 / T1.3：只有根尝试可以胜出
IntegrateWinner(a) ==
    LET w == aWork[a] IN
    /\ ~crashed
    /\ aState[a] = "Executing"
    /\ aParent[a] = 0
    /\ winner[w] = 0
    /\ winner' = [winner EXCEPT ![w] = a]
    /\ wState' = [wState EXCEPT ![w] = "Succeeded"]
    /\ aState' = [i \in Attempts |->
                    IF i = a THEN "Integrated"
                    ELSE IF aWork[i] = w /\ aState[i] \in LiveAttemptStates
                         THEN "Cancelled"
                    ELSE aState[i]]
    /\ UNCHANGED <<inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

\* 工单失败时，尚未认领的延迟启动一并取消
FailWork(w) ==
    /\ ~crashed
    /\ wState[w] \in {"Runnable", "Running"}
    /\ wState' = [wState EXCEPT ![w] = "Failed"]
    /\ aState' = [i \in Attempts |->
                    IF aWork[i] = w /\ aState[i] \in LiveAttemptStates
                    THEN "Failed" ELSE aState[i]]
    /\ inbox' = inbox \cup {<<w, "AttemptFailed">>}
    /\ dPhase' = [dPhase EXCEPT ![w] = IF dPhase[w] = "Pending" THEN "Cancelled" ELSE dPhase[w]]
    /\ UNCHANGED <<winner, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount>>

\* F02：逻辑认领。前置条件是 Pending 且 Runnable 且有剩余派生预算；认领时扣减预算并分配 1 个新的根尝试
ClaimDeferred(w) ==
    /\ ~crashed
    /\ w = DeferredWork
    /\ dPhase[w] = "Pending"
    /\ wState[w] = "Runnable"
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ aState[DeferredAttempt] = "Free"
    /\ spawnUsed < MaxSpawns
    /\ dPhase' = [dPhase EXCEPT ![w] = "Launched"]
    /\ dClaims' = [dClaims EXCEPT ![w] = dClaims[w] + 1]
    /\ aState' = [aState EXCEPT ![DeferredAttempt] = "Queued"]
    /\ aWork' = [aWork EXCEPT ![DeferredAttempt] = w]
    /\ spawnUsed' = spawnUsed + 1
    /\ UNCHANGED <<wState, winner, inbox, aParent, aDispatch, crashed, crashCount>>

\* 人类取消尚未认领的延迟启动：工单一并取消
CancelDeferred(w) ==
    /\ ~crashed
    /\ dPhase[w] = "Pending"
    /\ wState[w] \in {"Blocked", "Runnable"}
    /\ dPhase' = [dPhase EXCEPT ![w] = "Cancelled"]
    /\ wState' = [wState EXCEPT ![w] = "Cancelled"]
    /\ UNCHANGED <<winner, inbox, aState, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount>>

\* E2 / F05 / F06：根尝试原子派生子尝试并让出执行权；子尝试与父尝试属于同一工单
SpawnWorker(p, c) ==
    /\ ~crashed
    /\ c \in WorkerPool
    /\ aState[p] = "Executing"
    /\ aParent[p] = 0
    /\ aState[c] = "Free"
    /\ spawnUsed < MaxSpawns
    /\ aState' = [aState EXCEPT ![p] = "WaitingChildren", ![c] = "Queued"]
    /\ aWork' = [aWork EXCEPT ![c] = aWork[p]]
    /\ aParent' = [aParent EXCEPT ![c] = p]
    /\ spawnUsed' = spawnUsed + 1
    /\ UNCHANGED <<wState, winner, inbox, dPhase, dClaims, aDispatch, crashed, crashCount>>

ChildReturn(c) ==
    /\ ~crashed
    /\ aParent[c] # 0
    /\ aState[c] = "Executing"
    /\ aState' = [aState EXCEPT ![c] = "Returned"]
    /\ UNCHANGED <<wState, winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

\* F04：全部子尝试结束、工单仍在运行并且尚无赢家时，父尝试回到 Executing
ResumeFromChildren(p) ==
    /\ ~crashed
    /\ aState[p] = "WaitingChildren"
    /\ \E c \in Attempts : aParent[c] = p
    /\ \A c \in Attempts : aParent[c] = p => ChildDone(c)
    /\ wState[aWork[p]] = "Running"
    /\ winner[aWork[p]] = 0
    /\ aState' = [aState EXCEPT ![p] = "Executing"]
    /\ UNCHANGED <<wState, winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

\* 崩溃不改变任何持久状态；崩溃期间内核不处理命令
Crash ==
    /\ ~crashed
    /\ crashCount < MaxCrashes
    /\ crashed' = TRUE
    /\ crashCount' = crashCount + 1
    /\ UNCHANGED <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch>>

\* 恢复只恢复命令处理；已认领的延迟启动不会被重新认领（ClaimDeferred 的守卫是 Pending）
Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ UNCHANGED <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashCount>>

vars == <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

StutterDone ==
    /\ AllTerminal
    /\ UNCHANGED vars

Next ==
    \/ \E w \in Works : Unlock(w) \/ PropagateFail(w) \/ FailWork(w) \/ ClaimDeferred(w) \/ CancelDeferred(w)
    \/ \E a \in Attempts : StartAttempt(a) \/ IntegrateWinner(a) \/ ChildReturn(a) \/ ResumeFromChildren(a)
    \/ \E p \in Attempts : \E c \in Attempts : SpawnWorker(p, c)
    \/ Crash
    \/ Recover
    \/ StutterDone

Fairness ==
    /\ \A w \in Works : WF_vars(Unlock(w)) /\ WF_vars(PropagateFail(w)) /\ WF_vars(ClaimDeferred(w))
    /\ \A a \in Attempts : WF_vars(StartAttempt(a)) /\ WF_vars(IntegrateWinner(a))
    /\ \A a \in Attempts : WF_vars(ChildReturn(a)) /\ WF_vars(ResumeFromChildren(a))
    /\ WF_vars(Recover)

Spec == Init /\ [][Next]_vars /\ Fairness

InvDagGuard ==
    \A a \in Attempts :
        aState[a] = "Executing" => \A d \in Deps(aWork[a]) : wState[d] = "Succeeded"

InvUniqueWinner ==
    \A w \in Works :
        Cardinality({a \in Attempts : aWork[a] = w /\ aState[a] = "Integrated"}) <= 1

InvInboxVisible ==
    \A w \in Works :
        wState[w] = "WaitingHuman" => \E r \in {"AttemptFailed", "DependencyUnsatisfiable"} : <<w, r>> \in inbox

\* T1.3：Worker 与父尝试同工单、永不进入 Integrated、永不成为赢家；Returned 只属于子尝试
InvWorkerNeverWinner ==
    \A a \in Attempts :
        /\ aParent[a] # 0 =>
              /\ aWork[a] = aWork[aParent[a]]
              /\ aState[a] # "Integrated"
              /\ winner[aWork[a]] # a
        /\ aState[a] = "Returned" => aParent[a] # 0

\* F03：未分配的尝试不持有任何业务事实
InvAllocated ==
    \A a \in Attempts :
        aState[a] = "Free" =>
            /\ aParent[a] = 0
            /\ aDispatch[a] = 0
            /\ \A w \in Works : winner[w] # a

\* T8.3：任意崩溃与恢复序列下，延迟启动至多认领 1 次，每个尝试至多物理派发 1 次
InvDeferredOnce ==
    /\ \A w \in Works :
          /\ dClaims[w] <= 1
          /\ (dPhase[w] = "Launched") <=> (dClaims[w] = 1)
    /\ \A a \in Attempts : aDispatch[a] <= 1
    /\ (aState[DeferredAttempt] # "Free") <=> (dPhase[DeferredWork] = "Launched")

\* T5: 每个工单在弱公平下最终到达终态或根收件箱可见
WorkResponse ==
    \A w \in Works :
        [](wState[w] \in {"Blocked", "Runnable", "Running"} ~> TerminalWork(w))

\* T5.1（F03，条件活性）：在崩溃次数有限与弱公平调度下，
\* 每个 Pending 的延迟启动最终被认领、被取消，或者以"上游不可满足"的形式在收件箱可见
VisibleUpstreamWait(w) ==
    /\ wState[w] = "WaitingHuman"
    /\ <<w, "DependencyUnsatisfiable">> \in inbox

DeferredLaunchResponse ==
    \A w \in Works :
        [](dPhase[w] = "Pending" ~> (dPhase[w] \in {"Launched", "Cancelled"} \/ VisibleUpstreamWait(w)))

=========================================================================
