------------------------ MODULE M1_Orchestration ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M1: WorkItem + Attempt 两层 DAG、失败传播、Best-of-N 唯一赢家与派生预算
\* v2.1 增量：
\*   E1/F01~F03  延迟启动（记录、逻辑认领、取消）与崩溃恢复；条件活性 DeferredLaunchResponse
\*   E2/F04/F06  子尝试（Worker）：SpawnWorker / ChildReturn / ResumeFromChildren；Worker 永不胜出
\*   F03         已分配尝试集合：未分配的尝试处于 "Free"，不参与任何业务跃迁
\* v2.2 增量（T5 重证与 T5.2 e）：
\*   B04/B02  Continue、Yield（子尝试或队友）、回合预算；预算耗尽停在收件箱
\*   B39      中断、退避、3 条续接路径（归属者、自身、人类）
\*   aState 的 "Interrupted" 与 "AskHuman" 都是规约里 WaitingHuman 的取值，分别对应等待原因
\*   Interrupted(i) 与 BudgetExhausted
CONSTANTS Works, Attempts, Mode
\* Mode \in {"Fixed", "MutResumeNotOwner", "MutYieldNoObject"}
VARIABLES wState, winner, inbox, aState, aWork, spawnUsed,
          aParent, dPhase, dClaims, aDispatch, crashed, crashCount,
          turns, waitOn, attn, resumes, elapsed, intrCount, badResume

\* v2.2 状态：剩余回合、等待对象、未关闭的中断与预算注意力项、非人类续接次数、退避是否到期、
\* 中断总次数（有界化）、幽灵标志"曾有未授权的归属者续接"
v22 == <<turns, waitOn, attn, resumes, elapsed, intrCount, badResume>>
MaxTurns == 6
MaxResumes == 1
MaxIntr == 2

Deps(w) == IF w = 1 THEN {} ELSE IF w = 2 THEN {1} ELSE {2}
MaxSpawns == 3
MaxCrashes == 1
\* 工单 3 的尝试由延迟启动创建；尝试 5 是 Worker 池
DeferredWork == 3
DeferredAttempt == 4
WorkerPool == {5}

TerminalWork(w) == wState[w] \in {"Succeeded", "Failed", "Cancelled", "WaitingHuman"}
AllTerminal == \A w \in Works : TerminalWork(w)
LiveAttemptStates == {"Queued", "Executing", "WaitingChildren", "Interrupted", "AskHuman"}
HumanWait == {"Interrupted", "AskHuman"}
ChildDone(c) == aState[c] \in {"Returned", "Failed", "Cancelled"}

TypeOK ==
    /\ wState \in [Works -> {"Blocked", "Runnable", "Running", "WaitingHuman", "Succeeded", "Failed", "Cancelled"}]
    /\ winner \in [Works -> Attempts \cup {0}]
    /\ aState \in [Attempts -> {"Free", "Queued", "Executing", "WaitingChildren", "Interrupted", "AskHuman", "Returned", "Integrated", "Failed", "Cancelled"}]
    /\ aWork \in [Attempts -> Works]
    /\ spawnUsed \in 0..MaxSpawns
    /\ inbox \subseteq (Works \X {"AttemptFailed", "DependencyUnsatisfiable"})
    /\ aParent \in [Attempts -> Attempts \cup {0}]
    /\ dPhase \in [Works -> {"None", "Pending", "Launched", "Cancelled"}]
    /\ dClaims \in [Works -> 0..2]
    /\ aDispatch \in [Attempts -> 0..2]
    /\ crashed \in BOOLEAN
    /\ crashCount \in 0..MaxCrashes
    /\ turns \in 0..MaxTurns
    /\ waitOn \in [Attempts -> {"None", "Children", "Teammate"}]
    /\ attn \subseteq Attempts
    /\ resumes \in [Attempts -> 0..MaxResumes]
    /\ elapsed \in [Attempts -> BOOLEAN]
    /\ intrCount \in 0..MaxIntr
    /\ badResume \in BOOLEAN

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
    /\ turns = MaxTurns
    /\ waitOn = [a \in Attempts |-> "None"]
    /\ attn = {}
    /\ resumes = [a \in Attempts |-> 0]
    /\ elapsed = [a \in Attempts |-> FALSE]
    /\ intrCount = 0
    /\ badResume = FALSE

Unlock(w) ==
    /\ ~crashed
    /\ wState[w] = "Blocked"
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Runnable"]
    /\ UNCHANGED <<winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount, v22>>

PropagateFail(w) ==
    /\ ~crashed
    /\ wState[w] = "Blocked"
    /\ \E d \in Deps(w) : wState[d] \in {"Failed", "Cancelled", "WaitingHuman"}
    /\ wState' = [wState EXCEPT ![w] = "WaitingHuman"]
    /\ inbox' = inbox \cup {<<w, "DependencyUnsatisfiable">>}
    /\ dPhase' = [dPhase EXCEPT ![w] = IF dPhase[w] = "Pending" THEN "Cancelled" ELSE dPhase[w]]
    /\ UNCHANGED <<winner, aState, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount, v22>>

\* 物理派发：每个尝试只经过 1 次 Queued -> Executing
StartAttempt(a) ==
    LET w == aWork[a] IN
    /\ ~crashed
    /\ aState[a] = "Queued"
    /\ turns > 0
    /\ turns' = turns - 1
    /\ wState[w] \in {"Runnable", "Running"}
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Running"]
    /\ aState' = [aState EXCEPT ![a] = "Executing"]
    /\ aDispatch' = [aDispatch EXCEPT ![a] = aDispatch[a] + 1]
    /\ UNCHANGED <<winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, crashed, crashCount, waitOn, attn, resumes, elapsed, intrCount, badResume>>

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
    /\ attn' = {i \in attn : aWork[i] # w}
    /\ UNCHANGED <<inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount, turns, waitOn, resumes, elapsed, intrCount, badResume>>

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
    /\ attn' = {i \in attn : aWork[i] # w}
    /\ UNCHANGED <<winner, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount, turns, waitOn, resumes, elapsed, intrCount, badResume>>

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
    /\ UNCHANGED <<wState, winner, inbox, aParent, aDispatch, crashed, crashCount, v22>>

\* 人类取消尚未认领的延迟启动：工单一并取消
CancelDeferred(w) ==
    /\ ~crashed
    /\ dPhase[w] = "Pending"
    /\ wState[w] \in {"Blocked", "Runnable"}
    /\ dPhase' = [dPhase EXCEPT ![w] = "Cancelled"]
    /\ wState' = [wState EXCEPT ![w] = "Cancelled"]
    /\ UNCHANGED <<winner, inbox, aState, aWork, spawnUsed, aParent, dClaims, aDispatch, crashed, crashCount, v22>>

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
    /\ waitOn' = [waitOn EXCEPT ![p] = "Children"]
    /\ UNCHANGED <<wState, winner, inbox, dPhase, dClaims, aDispatch, crashed, crashCount, turns, attn, resumes, elapsed, intrCount, badResume>>

ChildReturn(c) ==
    /\ ~crashed
    /\ aParent[c] # 0
    /\ aState[c] = "Executing"
    /\ aState' = [aState EXCEPT ![c] = "Returned"]
    /\ UNCHANGED <<wState, winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount, v22>>

\* F04 与 v2.2 B03：每个子尝试是终态或者处于 Interrupted、有剩余回合、工单仍在运行并且尚无赢家时，父尝试回到 Executing
ResumeFromChildren(p) ==
    /\ ~crashed
    /\ aState[p] = "WaitingChildren"
    /\ waitOn[p] = "Children"
    /\ \E c \in Attempts : aParent[c] = p
    /\ \A c \in Attempts : aParent[c] = p => (ChildDone(c) \/ aState[c] = "Interrupted")
    /\ turns > 0
    /\ turns' = turns - 1
    /\ waitOn' = [waitOn EXCEPT ![p] = "None"]
    /\ wState[aWork[p]] = "Running"
    /\ winner[aWork[p]] = 0
    /\ aState' = [aState EXCEPT ![p] = "Executing"]
    /\ UNCHANGED <<wState, winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount, attn, resumes, elapsed, intrCount, badResume>>

base == <<wState, winner, inbox, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount>>

\* B04：Continue 消耗 1 个回合，所以续行次数有界
Continue(a) ==
    /\ ~crashed
    /\ aState[a] = "Executing"
    /\ turns > 0
    /\ turns' = turns - 1
    /\ UNCHANGED <<base, aState, waitOn, attn, resumes, elapsed, intrCount, badResume>>

\* B04 / B19：Yield { Teammate }。应答回合消耗 1 个回合；期限由 TeammateWake 的弱公平表示
YieldTeammate(a) ==
    /\ ~crashed
    /\ aState[a] = "Executing"
    /\ turns > 0
    /\ turns' = turns - 1
    /\ aState' = [aState EXCEPT ![a] = "WaitingChildren"]
    /\ waitOn' = [waitOn EXCEPT ![a] = "Teammate"]
    /\ UNCHANGED <<base, attn, resumes, elapsed, intrCount, badResume>>

TeammateWake(a) ==
    /\ ~crashed
    /\ aState[a] = "WaitingChildren"
    /\ waitOn[a] = "Teammate"
    /\ turns > 0
    /\ turns' = turns - 1
    /\ aState' = [aState EXCEPT ![a] = "Executing"]
    /\ waitOn' = [waitOn EXCEPT ![a] = "None"]
    /\ UNCHANGED <<base, attn, resumes, elapsed, intrCount, badResume>>

\* 变异注入：没有真实等待对象的 Yield 被接受
MutYieldNoObject(a) ==
    /\ Mode = "MutYieldNoObject"
    /\ ~crashed
    /\ aState[a] = "Executing"
    /\ aState' = [aState EXCEPT ![a] = "WaitingChildren"]
    /\ UNCHANGED <<base, v22>>

\* T6.3(d)：需要新回合而预算为 0 的尝试停在收件箱
BudgetToInbox(a) ==
    /\ ~crashed
    /\ turns = 0
    /\ aState[a] \in {"Queued", "WaitingChildren"}
    /\ wState[aWork[a]] \in {"Runnable", "Running"}
    /\ aState' = [aState EXCEPT ![a] = "AskHuman"]
    /\ waitOn' = [waitOn EXCEPT ![a] = "None"]
    /\ attn' = attn \cup {a}
    /\ UNCHANGED <<base, turns, resumes, elapsed, intrCount, badResume>>

\* B39：中断。只改变 1 个尝试的状态，同一步发出注意力项
Interrupt(a) ==
    /\ ~crashed
    /\ aState[a] = "Executing"
    /\ intrCount < MaxIntr
    /\ intrCount' = intrCount + 1
    /\ aState' = [aState EXCEPT ![a] = "Interrupted"]
    /\ elapsed' = [elapsed EXCEPT ![a] = FALSE]
    /\ attn' = attn \cup {a}
    /\ UNCHANGED <<base, turns, waitOn, resumes, badResume>>

BackoffElapse(a) ==
    /\ aState[a] = "Interrupted"
    /\ ~elapsed[a]
    /\ elapsed' = [elapsed EXCEPT ![a] = TRUE]
    /\ UNCHANGED <<base, aState, turns, waitOn, attn, resumes, intrCount, badResume>>

\* 续接的公共守卫与效果
ResumeCore(t) ==
    /\ ~crashed
    /\ aState[t] = "Interrupted"
    /\ wState[aWork[t]] = "Running"
    /\ winner[aWork[t]] = 0
    /\ turns > 0
    /\ turns' = turns - 1
    /\ aState' = [aState EXCEPT ![t] = "Executing"]
    /\ attn' = attn \ {t}
    /\ UNCHANGED <<base, waitOn, elapsed, intrCount>>

NonHumanBounds(t) ==
    /\ elapsed[t]
    /\ resumes[t] < MaxResumes
    /\ resumes' = [resumes EXCEPT ![t] = resumes[t] + 1]

\* Owns 的父子分支：调用者是处于 Executing 的父尝试（派发来源分支由 Quint M1 建模）
ResumeByOwner(o, t) ==
    /\ o # t
    /\ aState[o] = "Executing"
    /\ (Mode = "MutResumeNotOwner" \/ aParent[t] = o)
    /\ ResumeCore(t)
    /\ NonHumanBounds(t)
    /\ badResume' = (badResume \/ aParent[t] # o)

\* 尝试自身的 Bot（auto_continue = true）
ResumeSelf(t) ==
    /\ ResumeCore(t)
    /\ NonHumanBounds(t)
    /\ UNCHANGED badResume

\* 人类续接不受退避与次数约束。没有公平性假设（A14）
ResumeHuman(t) ==
    /\ ResumeCore(t)
    /\ UNCHANGED <<resumes, badResume>>

\* 崩溃不改变任何持久状态；崩溃期间内核不处理命令
Crash ==
    /\ ~crashed
    /\ crashCount < MaxCrashes
    /\ crashed' = TRUE
    /\ crashCount' = crashCount + 1
    /\ UNCHANGED <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, v22>>

\* 恢复只恢复命令处理；已认领的延迟启动不会被重新认领（ClaimDeferred 的守卫是 Pending）
Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ UNCHANGED <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashCount, v22>>

vars == <<wState, winner, inbox, aState, aWork, spawnUsed, aParent, dPhase, dClaims, aDispatch, crashed, crashCount, v22>>

StutterDone ==
    /\ AllTerminal
    /\ UNCHANGED vars

Next ==
    \/ \E w \in Works : Unlock(w) \/ PropagateFail(w) \/ FailWork(w) \/ ClaimDeferred(w) \/ CancelDeferred(w)
    \/ \E a \in Attempts : StartAttempt(a) \/ IntegrateWinner(a) \/ ChildReturn(a) \/ ResumeFromChildren(a)
    \/ \E p \in Attempts : \E c \in Attempts : SpawnWorker(p, c) \/ ResumeByOwner(p, c)
    \/ \E a \in Attempts : Continue(a) \/ YieldTeammate(a) \/ TeammateWake(a) \/ MutYieldNoObject(a) \/ BudgetToInbox(a)
    \/ \E a \in Attempts : Interrupt(a) \/ BackoffElapse(a) \/ ResumeSelf(a) \/ ResumeHuman(a)
    \/ Crash
    \/ Recover
    \/ StutterDone

Fairness ==
    /\ \A w \in Works : WF_vars(Unlock(w)) /\ WF_vars(PropagateFail(w)) /\ WF_vars(ClaimDeferred(w))
    /\ \A a \in Attempts : WF_vars(StartAttempt(a)) /\ WF_vars(IntegrateWinner(a))
    /\ \A a \in Attempts : WF_vars(ChildReturn(a)) /\ WF_vars(ResumeFromChildren(a))
    /\ \A a \in Attempts : WF_vars(TeammateWake(a)) /\ WF_vars(BudgetToInbox(a))
    /\ \A a \in Attempts : WF_vars(BackoffElapse(a)) /\ WF_vars(ResumeSelf(a))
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

\* T5.2(a)：停在 WaitingHuman 的尝试必在根收件箱可见
InvHumanWaitVisible ==
    /\ \A a \in Attempts : aState[a] \in HumanWait => a \in attn
    /\ \A a \in attn : aState[a] \in HumanWait

\* T5.2(c)：归属者路径的每次续接都由归属者发起
InvResumeAuthorized == ~badResume

\* T5：Yield 绑定真实的等待对象
InvYieldHasObject ==
    \A a \in Attempts :
        aState[a] = "WaitingChildren" =>
            \/ waitOn[a] = "Teammate"
            \/ (waitOn[a] = "Children" /\ \E c \in Attempts : aParent[c] = a)

\* T5 的第 2 个合法响应：工单自身或它的某个上游停在收件箱（A14 不假设人类必然响应）
RECURSIVE Upstream(_)
Upstream(w) == {w} \cup UNION {Upstream(d) : d \in Deps(w)}
VisibleAtRootInbox(w) ==
    \E a \in attn : aState[a] \in HumanWait /\ aWork[a] \in Upstream(w)

\* T5: 每个工单在弱公平下最终到达终态或根收件箱可见
WorkResponse ==
    \A w \in Works :
        [](wState[w] \in {"Blocked", "Runnable", "Running"} ~> (TerminalWork(w) \/ VisibleAtRootInbox(w)))

\* T5.2(e)
InterruptResponse ==
    \A a \in Attempts :
        [](aState[a] = "Interrupted" => <>(aState[a] # "Interrupted" \/ [](a \in attn)))

\* T5.1（F03，条件活性）：在崩溃次数有限与弱公平调度下，
\* 每个 Pending 的延迟启动最终被认领、被取消，或者它等待的上游在收件箱可见
VisibleUpstreamWait(w) ==
    \/ (wState[w] = "WaitingHuman" /\ <<w, "DependencyUnsatisfiable">> \in inbox)
    \/ VisibleAtRootInbox(w)

DeferredLaunchResponse ==
    \A w \in Works :
        [](dPhase[w] = "Pending" ~> (dPhase[w] \in {"Launched", "Cancelled"} \/ VisibleUpstreamWait(w)))

=========================================================================
