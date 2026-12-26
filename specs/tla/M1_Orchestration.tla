------------------------ MODULE M1_Orchestration ------------------------
EXTENDS Naturals, FiniteSets, TLC

\* M1: WorkItem + Attempt 两层 DAG、失败传播、Best-of-N 唯一赢家与派生预算
CONSTANTS Works, Attempts
VARIABLES wState, winner, inbox, aState, aWork, spawnUsed

Deps(w) == IF w = 1 THEN {} ELSE IF w = 2 THEN {1} ELSE {2}
MaxSpawns == 3
TerminalWork(w) == wState[w] \in {"Succeeded", "Failed", "Cancelled", "WaitingHuman"}
AllTerminal == \A w \in Works : TerminalWork(w)

TypeOK ==
    /\ wState \in [Works -> {"Blocked", "Runnable", "Running", "WaitingHuman", "Succeeded", "Failed", "Cancelled"}]
    /\ winner \in [Works -> Attempts \cup {0}]
    /\ aState \in [Attempts -> {"Queued", "Executing", "Integrated", "Failed", "Cancelled"}]
    /\ aWork \in [Attempts -> Works]
    /\ spawnUsed \in 0..MaxSpawns
    /\ inbox \subseteq (Works \X {"AttemptFailed", "DependencyUnsatisfiable"})

Init ==
    /\ wState = [w \in Works |-> IF w = 1 THEN "Runnable" ELSE "Blocked"]
    /\ winner = [w \in Works |-> 0]
    /\ inbox = {}
    /\ aState = [a \in Attempts |-> "Queued"]
    /\ aWork = [a \in Attempts |-> IF a = 1 THEN 1 ELSE IF a \in {2, 3} THEN 2 ELSE 3]
    /\ spawnUsed = 1

Unlock(w) ==
    /\ wState[w] = "Blocked"
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Runnable"]
    /\ UNCHANGED <<winner, inbox, aState, aWork, spawnUsed>>

PropagateFail(w) ==
    /\ wState[w] = "Blocked"
    /\ \E d \in Deps(w) : wState[d] \in {"Failed", "Cancelled", "WaitingHuman"}
    /\ wState' = [wState EXCEPT ![w] = "WaitingHuman"]
    /\ inbox' = inbox \cup {<<w, "DependencyUnsatisfiable">>}
    /\ UNCHANGED <<winner, aState, aWork, spawnUsed>>

StartAttempt(a) ==
    LET w == aWork[a] IN
    /\ aState[a] = "Queued"
    /\ wState[w] \in {"Runnable", "Running"}
    /\ \A d \in Deps(w) : wState[d] = "Succeeded"
    /\ wState' = [wState EXCEPT ![w] = "Running"]
    /\ aState' = [aState EXCEPT ![a] = "Executing"]
    /\ UNCHANGED <<winner, inbox, aWork, spawnUsed>>

IntegrateWinner(a) ==
    LET w == aWork[a] IN
    /\ aState[a] = "Executing"
    /\ winner[w] = 0
    /\ winner' = [winner EXCEPT ![w] = a]
    /\ wState' = [wState EXCEPT ![w] = "Succeeded"]
    /\ aState' = [i \in Attempts |->
                    IF i = a THEN "Integrated"
                    ELSE IF aWork[i] = w /\ aState[i] \in {"Queued", "Executing"}
                         THEN "Cancelled"
                    ELSE aState[i]]
    /\ UNCHANGED <<inbox, aWork, spawnUsed>>

FailWork(w) ==
    /\ wState[w] \in {"Runnable", "Running"}
    /\ wState' = [wState EXCEPT ![w] = "Failed"]
    /\ aState' = [i \in Attempts |->
                    IF aWork[i] = w /\ aState[i] \in {"Queued", "Executing"}
                    THEN "Failed" ELSE aState[i]]
    /\ inbox' = inbox \cup {<<w, "AttemptFailed">>}
    /\ UNCHANGED <<winner, aWork, spawnUsed>>

StutterDone ==
    /\ AllTerminal
    /\ UNCHANGED <<wState, winner, inbox, aState, aWork, spawnUsed>>

vars == <<wState, winner, inbox, aState, aWork, spawnUsed>>

Next ==
    \/ \E w \in Works : Unlock(w) \/ PropagateFail(w) \/ FailWork(w)
    \/ \E a \in Attempts : StartAttempt(a) \/ IntegrateWinner(a)
    \/ StutterDone

Fairness ==
    /\ \A w \in Works : WF_vars(Unlock(w)) /\ WF_vars(PropagateFail(w))
    /\ \A a \in Attempts : WF_vars(StartAttempt(a)) /\ WF_vars(IntegrateWinner(a))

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

\* T5: 每个工单在弱公平下最终到达终态或根收件箱可见
WorkResponse ==
    \A w \in Works :
        [](wState[w] \in {"Blocked", "Runnable", "Running"} ~> TerminalWork(w))

=========================================================================
