---- MODULE AnonymousParliamentV1 ----
EXTENDS FiniteSets, Naturals, Sequences

(***************************************************************************
Finite safety projections of the anonymous family. See the design sections
3.2 to 3.8, 8.1, 10 and 11. Each projection starts from a valid cut. Only
the chosen projection advances. Signatures, credentials, proofs and the
scope-specific uniqueness of a member's nullifier are assumptions.
***************************************************************************)
VARIABLE s
Quorum(n) == (2*n + 2) \div 3
Later(a,b) == IF a > b THEN a ELSE b

\* Jury cut after a successful draw. Ranks 1..3 are primaries, 4 is an
\* alternate. An abstract registration pairs an assignment and a commitment.
\* Three public seats gave a quorum for the same finding before Policy opens.
Choices == {"Aye","Nay","Abstain"}
Seats(reg) == {p.seat : p \in reg}
Keys(reg) == {p.key : p \in reg}
Pair(i) == [seat |-> i, key |-> 100+i]
Registered(ids) == {Pair(i) : i \in ids}
Select(reg) == IF Cardinality(reg) = 4 THEN reg \ {Pair(4)} ELSE reg

\* The large cut has 21 primaries and a verified prefix with ten votes
\* each way. One more Aye gives a genuine narrow approval (100 < 105).
Large == s.profile = "Edge" /\ s.role = "Policy"
Scope == <<s.role, Keys(s.seal)>>
Entry(scope,n,c,t) == [scope |-> scope, nf |-> n, choice |-> c, at |-> t]
Prefix(t) == [i \in 1..20 |-> Entry(Scope,i,IF i <= 10 THEN "Aye" ELSE "Nay",t)]
Tags(corpus) == {corpus[i].nf : i \in DOMAIN corpus}
Votes(corpus,c) == Cardinality({i \in DOMAIN corpus : corpus[i].choice = c})
Tally(corpus,size,emergency) ==
    LET a == Votes(corpus,"Aye")
        n == Votes(corpus,"Nay")
        q == Quorum(size)
        status == IF Len(corpus) < Later(3,q) THEN "NoQuorum"
                  ELSE IF a > n /\ (~emergency \/ a >= q) THEN "Approved"
                  ELSE "Rejected"
    IN [outcome |-> status, aye |-> a, nay |-> n, abstain |-> Votes(corpus,"Abstain"),
        narrow |-> IF status = "Approved" THEN 100*(a-n) < 5*(a+n) ELSE FALSE]
Result == Tally(s.corpus,Cardinality(s.seal),s.profile = "Emergency" /\ s.role = "Policy")

JuryInit ==
    \E profile \in {"Testing","Emergency","Edge"} :
      LET big == profile = "Edge"
      IN s = [kind |-> "Jury", profile |-> profile, role |-> "Policy",
              phase |-> "Invitations", invited |-> IF big THEN 1..21 ELSE 1..4,
              reg |-> IF big THEN Registered(1..21) ELSE {}, seal |-> {},
              now |-> 0, opened |-> 0, successor |-> 0, deadline |-> 0,
              corpus |-> <<>>, used |-> {}, decision |-> "Pending",
              policy |-> {}, finding |-> {1,2}, capacity |-> {}, effect |-> FALSE]

Register(actor,i,key,verified) ==
    /\ s.phase = "Invitations"
    /\ actor = i /\ i \in s.invited /\ verified
    /\ i \notin Seats(s.reg) /\ key \notin Keys(s.reg)
    /\ s' = [s EXCEPT !.reg = @ \cup {[seat |-> i, key |-> key]}]

\* G2a at invitation close. A failed election leaves no seal. The lineage
\* projection below explores every possible successor of NoRoster.
Seal ==
    /\ s.phase = "Invitations"
    /\ LET chosen == Select(s.reg) IN
       IF Cardinality(chosen) < 3
       THEN s' = [s EXCEPT !.phase = "NoRoster", !.now = @+1]
       ELSE s' = [s EXCEPT !.phase = "Sealed", !.seal = chosen, !.now = @+1]

\* Intermediate phases stutter. Reflection begins three ticks after seal,
\* notice is two ticks, and the pass opens in G2c after G2a.
Open ==
    /\ s.phase = "Sealed" /\ Cardinality(s.finding) >= Quorum(3)
    /\ LET at == Later(s.now+3,s.now+2)
       IN s' = [s EXCEPT !.phase = "Open", !.opened = at, !.now = at,
                         !.corpus = IF Large THEN Prefix(at) ELSE <<>>,
                         !.used = IF Large THEN 1..20 ELSE {}]

\* The mandatory successor prelude has no budget guard. Explore a stale
\* opening. No ballot can enter at the deadline, even if G2b was deferred.
Prelude ==
    /\ s.phase = "Open"
    /\ LET at == s.opened + 5 IN
       s' = [s EXCEPT !.phase = "Casting", !.successor = at,
                      !.now = at, !.deadline = at+2]
Expire ==
    /\ s.phase = "Casting"
    /\ s' = [s EXCEPT !.phase = "Due", !.now = s.deadline]

Cast(scope,n,c,verified) ==
    /\ s.phase \in {"Open","Casting","Due"}
    /\ s.phase = "Open" \/ s.now < s.deadline
    /\ scope = Scope /\ verified /\ n \in 1..Cardinality(s.seal)
    /\ n \notin s.used
    /\ s' = [s EXCEPT !.used = @ \cup {n}, !.corpus = Append(@,Entry(scope,n,c,s.now))]

\* Closure and admission of Confirmation are one operation. Only verified
\* capacity failures are verdicts. An unavailable snapshot stutters instead.
\* A successful request jumps over the exact-pulse wait to its drawn cut.
Handoff ==
    \E available \in {2,3}, fits \in BOOLEAN, redrawLeft \in BOOLEAN :
      LET eligible == 1..(21+available)
          fresh == eligible \ Seats(s.seal)
          cut == {[count |-> available, fits |-> fits, redraw |-> redrawLeft]}
      IN IF Cardinality(fresh) < 3 \/ ~fits \/ ~redrawLeft
         THEN s' = [s EXCEPT !.phase = "Capacity", !.decision = Result.outcome, !.capacity = cut]
         ELSE s' = [s EXCEPT !.role = "Confirmation", !.phase = "Invitations",
                         !.capacity = cut,
                         !.policy = {[members |-> Seats(s.seal), opened |-> s.opened,
                                      decision |-> Result, corpus |-> s.corpus]},
                         !.reg = {}, !.invited = fresh, !.seal = {}, !.corpus = <<>>,
                         !.opened = 0, !.successor = 0, !.deadline = 0,
                         !.used = {}, !.now = @+2]
Close ==
    /\ s.phase = "Due"
    /\ IF Result.narrow /\ s.role = "Policy"
       THEN Handoff
       ELSE s' = [s EXCEPT !.decision = Result.outcome,
                        !.phase = IF Result.outcome = "Approved" THEN "Certified" ELSE "Rejected"]

\* G3 is a hypothetical production branch only. Certification ends testing.
\* Project to the due pass. A stale head supersedes and a failed effect
\* discards the tentative write before recording the failure.
Enact ==
    /\ s.phase = "Certified" /\ s.profile # "Testing"
    /\ \E sameHead \in BOOLEAN, applied \in BOOLEAN :
         s' = [s EXCEPT !.now = @+1, !.effect = sameHead /\ applied,
                       !.phase = IF ~sameHead THEN "Superseded" ELSE
                                  IF applied THEN "Enacted" ELSE "ExecutionFailed"]

JuryStep ==
    \/ \E i \in s.invited : Register(i,i,100+i,TRUE)
    \/ Seal \/ Open \/ Prelude \/ Expire \/ Close \/ Enact
    \/ \E n \in 1..Cardinality(s.seal), c \in Choices : Cast(Scope,n,c,TRUE)

RegistrationBound == s.kind = "Jury" =>
    /\ Seats(s.reg) \subseteq s.invited
    /\ Cardinality(Seats(s.reg)) = Cardinality(s.reg)
    /\ Cardinality(Keys(s.reg)) = Cardinality(s.reg)
    /\ ~ENABLED Register(2,1,200,TRUE)
    /\ ~ENABLED Register(1,1,200,FALSE)
    /\ ~ENABLED Register(25,25,200,TRUE)
    /\ (1 \in Seats(s.reg) =>
        /\ ~ENABLED Register(1,1,200,TRUE)
        /\ ~ENABLED Register(2,2,101,TRUE))
    /\ IF s.phase \in {"Invitations","NoRoster"} THEN s.seal = {}
       ELSE /\ Cardinality(s.seal) >= 3
            /\ s.seal = (IF s.reg = Registered(1..4) THEN Registered(1..3) ELSE s.reg)
            /\ ~ENABLED Register(4,4,104,TRUE)

PublicCorpus == s.kind = "Jury" =>
    /\ s.used = Tags(s.corpus)
    /\ Cardinality(s.used) = Len(s.corpus)
    /\ Len(s.corpus) <= Cardinality(s.seal)
    /\ \A i \in DOMAIN s.corpus :
        LET e == s.corpus[i] IN
        /\ DOMAIN e = {"scope","nf","choice","at"}
        /\ e.scope = Scope /\ e.choice \in Choices
        /\ e.at >= s.opened /\ (s.deadline # 0 => e.at < s.deadline)
        /\ (i > 1 => s.corpus[i-1].at <= e.at)
    /\ ~ENABLED Cast(Scope,1,"Nay",FALSE)
    /\ ~ENABLED Cast(<<"wrong">>,1,"Aye",TRUE)

SuccessorClock == s.kind = "Jury" =>
    /\ (s.successor # 0 => s.successor > s.opened /\ s.deadline = s.successor+2)
    /\ (s.phase = "Due" => \A n \in 1..Cardinality(s.seal) : ~ENABLED Cast(Scope,n,"Aye",TRUE))
    /\ (s.phase \in {"Open","Casting"} => ~ENABLED Close)
    /\ (s.decision # "Pending" => s.now >= s.deadline /\ s.decision = Result.outcome)

AtomicConfirmation == s.kind = "Jury" =>
    /\ (s.role = "Confirmation" <=> Cardinality(s.policy) = 1)
    /\ (s.capacity # {} <=> s.role = "Confirmation" \/ s.phase = "Capacity")
    /\ \A cut \in s.capacity :
        s.role = "Confirmation" <=> (cut.count >= 3 /\ cut.fits /\ cut.redraw)
    /\ \A p \in s.policy :
        /\ p.members \cap s.invited = {} /\ p.opened < s.now
        /\ p.decision = Tally(p.corpus,Cardinality(p.members),FALSE)
        /\ p.decision.narrow /\ p.decision.outcome = "Approved"
    /\ (s.phase = "Capacity" => s.policy = {} /\ s.role = "Policy" /\ Result.narrow)

DecisionSafety == s.kind = "Jury" =>
    /\ (s.phase \in {"Certified","Enacted","Superseded","ExecutionFailed"} =>
         /\ s.decision = "Approved" /\ Cardinality(s.finding) >= 2
         /\ Len(s.corpus) >= 3 /\ 3*Len(s.corpus) >= 2*Cardinality(s.seal)
         /\ Result.aye > Result.nay
         /\ (s.profile = "Emergency" => 3*Result.aye >= 2*Cardinality(s.seal))
         /\ (s.role = "Policy" => 100*(Result.aye-Result.nay) >= 5*(Result.aye+Result.nay)))
    /\ (s.decision = "NoQuorum" => s.phase = "Rejected")
    /\ (s.profile = "Testing" => ~ENABLED Enact)
    /\ (s.effect <=> s.phase = "Enacted")

\* Refusals alone must never satisfy the jury checks. Every stage in this
\* projection has its next deterministic item once that item is due.
JuryProgress == s.kind = "Jury" =>
    CASE s.phase = "Invitations" -> ENABLED Seal
      [] s.phase = "Sealed" -> ENABLED Open
      [] s.phase = "Open" -> ENABLED Prelude
      [] s.phase = "Casting" -> ENABLED Expire
      [] s.phase = "Due" -> ENABLED Close
      [] s.phase = "Certified" -> (ENABLED Enact <=> s.profile # "Testing")
      [] OTHER -> ~ENABLED JuryStep

\* Preserve the board across every step through closure. The handoff
\* retains the Policy corpus inside its binding and starts a fresh board.
FrozenBoard == [][
    (s.kind = "Jury" /\ s.seal # {} =>
       IF s'.role = s.role
       THEN /\ s'.seal = s.seal
            /\ (s.opened # 0 => s'.opened = s.opened)
            /\ (s.deadline # 0 => s'.deadline = s.deadline)
            /\ (s.policy # {} => s'.policy = s.policy)
            /\ SubSeq(s'.corpus,1,Len(s.corpus)) = s.corpus
       ELSE /\ s'.policy = {[members |-> Seats(s.seal), opened |-> s.opened,
                              decision |-> Result, corpus |-> s.corpus]}
            /\ s'.seal = {} /\ s'.used = {} /\ s'.corpus = <<>>)
]_s

\* Generation cut. One failed jury represents the whole failed batch.
\* One sortition retry per body and one successor governance attempt. Native
\* heights are 2 mod 3, with a one-block delay from each registration.
Slot(h,prev) == 3*((Later(h+1,prev+1)) \div 3)+2
GenerationInit ==
    s = [kind |-> "Generation", phase |-> "Register", attempt |-> 0, retries |-> 0,
         previous |-> 0, spent |-> 0, ceiling |-> 2, h |-> 1, slots |-> <<>>,
         pulse |-> 0, consumed |-> 0, seats |-> 0]
Current == IF s.slots = <<>> THEN 0 ELSE s.slots[Len(s.slots)]
Exhausted == s.spent = s.ceiling \/ s.retries = 1
Request ==
    /\ s.phase = "Register"
    /\ \E count \in {1,2,3} :
        s' = [s EXCEPT !.slots = Append(@,Slot(s.h,Current)), !.seats = count,
                       !.phase = IF count >= 3 THEN "Awaiting" ELSE
                                  IF Exhausted THEN "RejectDue" ELSE "NoRoster"]
AtSlot ==
    /\ s.phase = "Awaiting" /\ s.h < Current
    /\ \E present \in BOOLEAN :
        s' = [s EXCEPT !.h = Current, !.pulse = IF present THEN Current ELSE 0]
LatePass ==
    /\ s.phase = "Awaiting" /\ s.h = Current
    /\ s' = [s EXCEPT !.h = @+1]
Draw ==
    /\ s.phase = "Awaiting" /\ s.pulse = Current
    /\ s' = [s EXCEPT !.consumed = s.pulse, !.phase = "Drawn"]
FinishElection ==
    /\ s.phase = "Drawn"
    /\ \E accepted \in 0..3 :
        s' = [s EXCEPT !.h = @+1, !.seats = accepted,
                       !.phase = IF accepted >= 3 THEN "Sealed" ELSE
                                  IF Exhausted THEN "Rejected" ELSE "NoRoster"]
Retry ==
    /\ s.phase = "NoRoster" /\ ~Exhausted
    /\ s' = [s EXCEPT !.h = @+1, !.phase = "Register", !.retries = @+1,
                    !.spent = @+1, !.pulse = 0, !.consumed = 0]
Successor ==
    /\ s.phase = "Rejected" /\ s.attempt = 0
    /\ \E live \in {1,2,3} :
        LET limit == IF live < s.ceiling THEN live ELSE s.ceiling
        IN /\ s.spent < limit
           /\ s' = [s EXCEPT !.phase = "Register", !.attempt = @+1, !.h = @+1,
                          !.previous = s.spent, !.spent = @+1, !.ceiling = limit,
                          !.retries = 0, !.slots = <<>>, !.pulse = 0, !.consumed = 0]
GenerationStep ==
    \/ Request \/ AtSlot \/ LatePass \/ Draw \/ FinishElection \/ Retry \/ Successor
    \/ /\ s.phase \in {"RejectDue","Sealed"} \* exhaustion or a NoQuorum closure
       /\ s' = [s EXCEPT !.phase = "Rejected", !.h = @+1]

Lineage == s.kind = "Generation" =>
    /\ s.spent = s.previous + s.attempt + s.retries
    /\ s.spent <= s.ceiling /\ s.ceiling <= 2 /\ s.attempt <= 1 /\ s.retries <= 1
    /\ (s.phase = "NoRoster" => ~Exhausted)
    /\ (s.phase = "RejectDue" => Exhausted /\ s.seats < 3)
    /\ (s.phase = "Sealed" => s.seats >= 3)
    /\ \A i \in DOMAIN s.slots :
        /\ (s.slots[i]+1) % 3 = 0
        /\ (i > 1 => s.slots[i-1] < s.slots[i])
ExactPulse == s.kind = "Generation" =>
    /\ (s.phase = "Awaiting" => s.seats >= 3 /\ (s.pulse = 0 => ~ENABLED Draw))
    /\ (s.phase = "Drawn" => s.consumed = Current /\ s.h >= Current)
    /\ (s.phase = "Awaiting" /\ s.pulse # 0 => ENABLED Draw)
    /\ (s.phase = "RejectDue" => s.pulse = 0 /\ s.consumed = 0)
    /\ (s.phase # "NoRoster" => ~ENABLED Retry)

\* Public findings have a separate signed path. The first decisive fact
\* freezes all endorsements, even if conclusion runs after the deadline.
PublicInit ==
    s = [kind |-> "Public", absent |-> {}, votes |-> {}, expired |-> FALSE,
         phase |-> "Reflection"]
Support(root) == Cardinality({v \in s.votes : v.root = root})
Remaining == (1..3) \ (s.absent \cup Seats(s.votes))
Decisive == (\E r \in {1,2} : Support(r) >= Quorum(3))
         \/ (\A r \in {1,2} : Support(r)+Cardinality(Remaining) < Quorum(3))
Fact(i,r) ==
    /\ s.phase = "Reflection" /\ ~s.expired /\ ~Decisive /\ i \in Remaining
    /\ IF r = 0 THEN /\ s.votes = {}
                      /\ s' = [s EXCEPT !.absent = @ \cup {i}]
       ELSE s' = [s EXCEPT !.votes = @ \cup {[seat |-> i, root |-> r]}]
PublicStep ==
    \/ \E i \in 1..3, r \in 0..2 : Fact(i,r)
    \/ /\ s.phase = "Reflection" /\ ~s.expired
       /\ s' = [s EXCEPT !.expired = TRUE]
    \/ /\ s.phase = "Reflection" /\ (s.expired \/ Decisive)
       /\ s' = [s EXCEPT !.phase = IF \E r \in {1,2} : Support(r) >= Quorum(3)
                                   THEN "Found" ELSE "Rejected"]
FindingSafety == s.kind = "Public" =>
    /\ Seats(s.votes) \cap s.absent = {}
    /\ Cardinality(Seats(s.votes)) = Cardinality(s.votes)
    /\ (s.phase # "Reflection" => (s.phase = "Found" <=> \E r \in {1,2} : Support(r) = 2))
    /\ (s.expired \/ Decisive => \A i \in 1..3 : ~ENABLED Fact(i,1))
    /\ (s.votes # {} => \A i \in 1..3 : ~ENABLED Fact(i,0))

\* One cut through the ordered block-start pass. A ticket, a draw, a seal,
\* a panel conclusion, one closure, a waiting opening, and two enactments.
\* The busy prefix costs 42. A fresh pass retries at the first unpaid item.
Costs == <<1,32,8,1,16,2,4,4>>
PassInit ==
    \E budget \in {43,58,60,68} :
        s = [kind |-> "Pass", budget |-> budget, left |-> budget, pos |-> 0,
             block |-> 1, done |-> <<>>, occupied |-> 1, opened |-> 0]
PassStep ==
    LET i == Len(s.done)+1 IN
    /\ i \in DOMAIN Costs
    /\ IF s.left < Costs[i]
       THEN s' = [s EXCEPT !.left = s.budget, !.pos = 0, !.block = @+1]
       ELSE s' = [s EXCEPT !.left = @-Costs[i], !.pos = @+1,
                          !.done = Append(@,<<s.block,s.pos>>),
                          !.occupied = IF i = 5 THEN 0 ELSE IF i = 6 THEN 1 ELSE @,
                          !.opened = IF i = 6 THEN s.block ELSE @]
PassBudget == s.kind = "Pass" =>
    /\ s.left \in 0..s.budget /\ s.block <= 2
    /\ (s.occupied = 0 <=> Len(s.done) = 5)
    /\ (s.opened # 0 => s.opened = (IF s.budget >= 60 THEN 1 ELSE 2))
    /\ (Len(s.done) >= 6 /\ s.budget >= 60 => s.done[5] = <<1,4>> /\ s.done[6] = <<1,5>>)
    /\ (Len(s.done) >= 5 /\ s.budget < 58 => s.done[5] = <<2,0>>)
    /\ (Len(s.done) < Len(Costs) => ENABLED PassStep)
    /\ (Len(s.done) = Len(Costs) =>
        CASE s.budget = 43 -> s.left = 17
          [] s.budget = 58 -> s.left = 48
          [] s.budget = 60 -> s.left = 52
          [] s.budget = 68 -> s.left = 0)

\* Independent G0 panel draw and G3 lift rule. One old panel and one
\* possible replacement. Compare the current hold to Policy's actual
\* opening, never to Confirmation's later opening.
PauseInit ==
    \E pulse \in BOOLEAN, current \in BOOLEAN, hold \in {<<1,5>>,<<2,1>>,<<2,2>>,<<2,3>>,<<3,0>>} :
      s = [kind |-> "Pause", pulse |-> pulse, panel |-> 1, current |-> current,
           hold |-> hold, policy |-> <<2,2>>, confirmation |-> <<4,1>>,
           lifted |-> FALSE, phase |-> "G0"]
Before(a,b) == a[1] < b[1] \/ (a[1] = b[1] /\ a[2] < b[2])
PauseStep ==
    \/ /\ s.phase = "G0"
       /\ s' = [s EXCEPT !.phase = "G3", !.panel = IF s.pulse THEN 2 ELSE @]
    \/ /\ s.phase = "G3"
       /\ s' = [s EXCEPT !.phase = "Done", !.lifted = s.current /\ Before(s.hold,s.policy)]
PauseSafety == s.kind = "Pause" =>
    /\ (s.phase # "G0" => s.panel = (IF s.pulse THEN 2 ELSE 1))
    /\ (s.phase = "Done" => (s.lifted <=> s.current /\ s.hold \in {<<1,5>>,<<2,1>>}))

Init == JuryInit \/ GenerationInit \/ PublicInit \/ PassInit \/ PauseInit
Next == CASE s.kind = "Jury" -> JuryStep
          [] s.kind = "Generation" -> GenerationStep
          [] s.kind = "Public" -> PublicStep
          [] s.kind = "Pass" -> PassStep
          [] s.kind = "Pause" -> PauseStep
=============================================================================
