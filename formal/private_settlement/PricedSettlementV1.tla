---- MODULE PricedSettlementV1 ----
EXTENDS Naturals, FiniteSets

(***************************************************************************
Abstract safety and liveness model of the priced settlement (swap relation)
of specs/private_swap.md, sections 3, 6 and 8.

A bundle has two legs: the paying leg "A" and the delivering leg "B". Each
leg spends from its own note pool, whose head is abstracted to a counter of
applied deltas. One swap pool has the head <<epoch, state>>; every bundle
names the pool's initial head as its predecessor. Two bundles compete for
that head, and the LP may replace the head by a signed pool update with
epoch + 1 while the head is not locked.

Proofs and cryptography are booleans or tags. A committee's Prepare
certificate is tagged with the swap statement digest it certifies: "Stmt"
is the digest in the bundle's certified manifest, "Other" is any other
statement (an adversarial sponsor or LP showing one committee a different
swap statement). Commit certificates are booleans per leg; recording one on
the global ledger is a separate step that any present party may take.

The completion rule of section 8 replaces sponsor-only finalization: when
the last required Commit certificate is recorded at a height not after the
expiry height, the same step applies both legs, the pool transition
<<epoch + 1, new state>> and one receipt, and releases the registered locks.
No abort is accepted against a registered bundle; after the expiry height
any present party releases exactly the registered locks. Before
registration the sponsor may withdraw freely.

Time is an abstract global height that advances nondeterministically up to
ExpiryHeight + 1. The sponsor may stop acting at any point: no sponsor
action is fair. A committee may become permanently unresponsive (budget
MaxCommitteeOutages). The non-sponsor relayer exists only when
RelayerPresent.

The completion step relies on the registration lock and does not re-check
the pool head; SkipPoolLock shows that the lock is what keeps the
predecessor equal to the head at application.

The five mutation constants are FALSE in every positive configuration:
  SponsorOnlyCompletion        only the sponsor may record Commit
                               certificates (the old sponsor-only rule);
  AllowPreExpiryAbort          the sponsor may abort a registered bundle
                               before expiry (the old abort rule);
  SkipPoolLock                 registration does not lock the swap pool head;
  PartialApply                 completion applies the legs and the receipt
                               without the pool transition;
  AllowMismatchedSwapStatement registration accepts Prepare certificates
                               over different swap statements.
***************************************************************************)

CONSTANTS
  InitialHeight,
  ExpiryHeight,
  MaxLpUpdates,
  MaxCommitteeOutages,
  RelayerPresent,
  DisjointNotePools,
  SponsorOnlyCompletion,
  AllowPreExpiryAbort,
  SkipPoolLock,
  PartialApply,
  AllowMismatchedSwapStatement

Legs == {"A", "B"}
Bundles == {"Bundle1", "Bundle2"}
Statuses ==
  {"Built", "Withdrawn", "Registered", "Completed", "Released", "Aborted"}
TerminalStatuses == {"Withdrawn", "Completed", "Released", "Aborted"}
StatementDigests == {"Stmt", "Other"}
PrepareValues == {"None"} \cup StatementDigests
PoolStates == {"S0", "LP"} \cup Bundles
MaxEpoch == MaxLpUpdates + Cardinality(Bundles)
Heads == (0..MaxEpoch) \X PoolStates
InitialHead == <<0, "S0">>
NoHead == <<0, "None">>

(* With DisjointNotePools each bundle spends from its own two note pools, so
   only the swap pool lock separates the two bundles. Otherwise both bundles
   share the paying and the delivering note pool. *)
NotePool(b, leg) ==
  IF DisjointNotePools THEN <<b, leg>> ELSE <<"Shared", leg>>
NotePools == {NotePool(b, leg) : b \in Bundles, leg \in Legs}
NotePoolsOf(b) == {NotePool(b, leg) : leg \in Legs}

(* Both bundles were built against the pool's initial head. *)
Pred(b) == InitialHead
NewHead(b) == <<Pred(b)[1] + 1, b>>

PresentParties ==
  IF RelayerPresent THEN {"Sponsor", "Relayer"} ELSE {"Sponsor"}
Recorders == IF SponsorOnlyCompletion THEN {"Sponsor"} ELSE PresentParties
ReleaseParties == PresentParties

VARIABLES
  height,
  poolHead,
  poolLock,
  noteHead,
  noteLock,
  status,
  prepared,
  committed,
  recorded,
  legApplied,
  poolApplied,
  receipt,
  headAtRegistration,
  headAtApply,
  successors,
  committeeSilent,
  outagesRemaining,
  lpUpdatesRemaining

applyVars ==
  <<poolHead, noteHead, legApplied, poolApplied, receipt, headAtApply,
    successors>>
lockVars == <<poolLock, noteLock>>
certVars == <<prepared, committed, recorded>>
envVars == <<height, committeeSilent, outagesRemaining, lpUpdatesRemaining>>

vars ==
  <<height, poolHead, poolLock, noteHead, noteLock, status, prepared,
    committed, recorded, legApplied, poolApplied, receipt,
    headAtRegistration, headAtApply, successors, committeeSilent,
    outagesRemaining, lpUpdatesRemaining>>

Init ==
  /\ InitialHeight \in Nat
  /\ ExpiryHeight > InitialHeight
  /\ MaxLpUpdates \in Nat
  /\ MaxCommitteeOutages \in 0..2
  /\ RelayerPresent \in BOOLEAN
  /\ DisjointNotePools \in BOOLEAN
  /\ SponsorOnlyCompletion \in BOOLEAN
  /\ AllowPreExpiryAbort \in BOOLEAN
  /\ SkipPoolLock \in BOOLEAN
  /\ PartialApply \in BOOLEAN
  /\ AllowMismatchedSwapStatement \in BOOLEAN
  /\ height = InitialHeight
  /\ poolHead = InitialHead
  /\ poolLock = "None"
  /\ noteHead = [p \in NotePools |-> 0]
  /\ noteLock = [p \in NotePools |-> "None"]
  /\ status = [b \in Bundles |-> "Built"]
  /\ prepared = [b \in Bundles |-> [leg \in Legs |-> "None"]]
  /\ committed = [b \in Bundles |-> [leg \in Legs |-> FALSE]]
  /\ recorded = [b \in Bundles |-> {}]
  /\ legApplied = [b \in Bundles |-> {}]
  /\ poolApplied = [b \in Bundles |-> FALSE]
  /\ receipt = [b \in Bundles |-> FALSE]
  /\ headAtRegistration = [b \in Bundles |-> NoHead]
  /\ headAtApply = [b \in Bundles |-> NoHead]
  /\ successors = {}
  /\ committeeSilent = {}
  /\ outagesRemaining = MaxCommitteeOutages
  /\ lpUpdatesRemaining = MaxLpUpdates

(***************************************************************************
Guards shared by the actions and by NoSponsorVetoState. Each action below is
enabled exactly when its guard holds, because the rest of the action only
assigns next-state values.
***************************************************************************)

(* Registration accepts only Prepare certificates of both legs over the swap
   statement digest of the bundle's certified manifest. *)
PreparedForRegistration(b) ==
  IF AllowMismatchedSwapStatement
    THEN \A leg \in Legs: prepared[b][leg] # "None"
    ELSE \A leg \in Legs: prepared[b][leg] = "Stmt"

(* A committee gives a Commit certificate only for the registered barrier. *)
CommitCertifiable(b, leg) ==
  /\ status[b] = "Registered"
  /\ height <= ExpiryHeight
  /\ leg \notin committeeSilent
  /\ ~committed[b][leg]

(* Any present party (only the sponsor under SponsorOnlyCompletion) may
   record an existing Commit certificate up to the expiry height. *)
Recordable(b, leg, party) ==
  /\ party \in Recorders
  /\ status[b] = "Registered"
  /\ height <= ExpiryHeight
  /\ committed[b][leg]
  /\ leg \notin recorded[b]

ReleasedNoteLocks(b) ==
  [p \in NotePools |-> IF noteLock[p] = b THEN "None" ELSE noteLock[p]]

ReleasedPoolLock(b) == IF poolLock = b THEN "None" ELSE poolLock

(***************************************************************************
Actions.
***************************************************************************)

(* A committee certifies Prepare over its own valid leg and a swap
   statement. The digest is the adversary's choice. *)
CertifyPrepare(b, leg, digest) ==
  /\ status[b] = "Built"
  /\ height <= ExpiryHeight
  /\ leg \notin committeeSilent
  /\ prepared[b][leg] = "None"
  /\ prepared' = [prepared EXCEPT ![b][leg] = digest]
  /\ UNCHANGED <<applyVars, lockVars, envVars, status, headAtRegistration,
                  committed, recorded>>

(* The sponsor registers the bundle on the global ledger. The predecessor
   must be the pool's current head; the pool head and both note-pool heads
   are locked, so at most one bundle is registered per head. *)
Register(b) ==
  /\ status[b] = "Built"
  /\ height <= ExpiryHeight
  /\ PreparedForRegistration(b)
  /\ Pred(b) = poolHead
  /\ poolLock = "None"
  /\ \A p \in NotePoolsOf(b): noteLock[p] = "None"
  /\ status' = [status EXCEPT ![b] = "Registered"]
  /\ noteLock' =
       [p \in NotePools |-> IF p \in NotePoolsOf(b) THEN b ELSE noteLock[p]]
  /\ poolLock' = IF SkipPoolLock THEN poolLock ELSE b
  /\ headAtRegistration' = [headAtRegistration EXCEPT ![b] = poolHead]
  /\ UNCHANGED <<applyVars, certVars, envVars>>

(* Before registration the sponsor may withdraw freely. *)
Withdraw(b) ==
  /\ status[b] = "Built"
  /\ status' = [status EXCEPT ![b] = "Withdrawn"]
  /\ UNCHANGED <<applyVars, lockVars, certVars, envVars, headAtRegistration>>

(* The LP's signed pool update; it takes the same head lock as a swap. *)
LpUpdate ==
  LET lpHead == <<poolHead[1] + 1, "LP">>
  IN
  /\ lpUpdatesRemaining > 0
  /\ poolLock = "None"
  /\ poolHead' = lpHead
  /\ successors' = successors \cup {<<poolHead, lpHead>>}
  /\ lpUpdatesRemaining' = lpUpdatesRemaining - 1
  /\ UNCHANGED <<noteHead, legApplied, poolApplied, receipt, headAtApply,
                  lockVars, certVars, height, committeeSilent,
                  outagesRemaining, status, headAtRegistration>>

CertifyCommit(b, leg) ==
  /\ CommitCertifiable(b, leg)
  /\ committed' = [committed EXCEPT ![b][leg] = TRUE]
  /\ UNCHANGED <<applyVars, lockVars, envVars, status, headAtRegistration,
                  prepared, recorded>>

(* Application of a bundle: both legs' deltas, the pool transition and one
   receipt in one overlay, together with the release of its locks. It does
   not re-check the pool head: the registration lock guarantees it. *)
Complete(b) ==
  /\ status' = [status EXCEPT ![b] = "Completed"]
  /\ legApplied' = [legApplied EXCEPT ![b] = Legs]
  /\ noteHead' =
       [p \in NotePools |->
          IF p \in NotePoolsOf(b) THEN noteHead[p] + 1 ELSE noteHead[p]]
  /\ IF PartialApply
       THEN UNCHANGED <<poolApplied, poolHead, successors, headAtApply>>
       ELSE /\ poolApplied' = [poolApplied EXCEPT ![b] = TRUE]
            /\ poolHead' = NewHead(b)
            /\ successors' = successors \cup {<<Pred(b), NewHead(b)>>}
            /\ headAtApply' = [headAtApply EXCEPT ![b] = poolHead]
  /\ receipt' = [receipt EXCEPT ![b] = TRUE]
  /\ noteLock' = ReleasedNoteLocks(b)
  /\ poolLock' = ReleasedPoolLock(b)

(* Recording a Commit certificate changes nothing but the record, except
   that recording the last one at a height not after expiry completes the
   bundle in the same step. *)
RecordCommit(b, leg, party) ==
  /\ Recordable(b, leg, party)
  /\ recorded' = [recorded EXCEPT ![b] = @ \cup {leg}]
  /\ IF recorded[b] \cup {leg} = Legs
       THEN /\ Complete(b)
            /\ UNCHANGED <<envVars, headAtRegistration, prepared, committed>>
       ELSE UNCHANGED <<applyVars, lockVars, envVars, status,
                         headAtRegistration, prepared, committed>>

(* After expiry any present party releases exactly the registered locks. *)
ReleaseAfterExpiry(b, party) ==
  /\ party \in ReleaseParties
  /\ status[b] = "Registered"
  /\ height > ExpiryHeight
  /\ status' = [status EXCEPT ![b] = "Released"]
  /\ noteLock' = ReleasedNoteLocks(b)
  /\ poolLock' = ReleasedPoolLock(b)
  /\ UNCHANGED <<applyVars, certVars, envVars, headAtRegistration>>

(* Mutation only: the old rule let the sponsor abort a registered bundle at
   any height up to expiry. *)
SponsorAbort(b) ==
  /\ AllowPreExpiryAbort
  /\ status[b] = "Registered"
  /\ height <= ExpiryHeight
  /\ status' = [status EXCEPT ![b] = "Aborted"]
  /\ noteLock' = ReleasedNoteLocks(b)
  /\ poolLock' = ReleasedPoolLock(b)
  /\ UNCHANGED <<applyVars, certVars, envVars, headAtRegistration>>

Tick ==
  /\ height <= ExpiryHeight
  /\ height' = height + 1
  /\ UNCHANGED <<applyVars, lockVars, certVars, status, headAtRegistration,
                  committeeSilent, outagesRemaining, lpUpdatesRemaining>>

(* A committee becomes permanently unresponsive. *)
CommitteeOutage(leg) ==
  /\ outagesRemaining > 0
  /\ leg \notin committeeSilent
  /\ committeeSilent' = committeeSilent \cup {leg}
  /\ outagesRemaining' = outagesRemaining - 1
  /\ UNCHANGED <<applyVars, lockVars, certVars, status, headAtRegistration,
                  height, lpUpdatesRemaining>>

Idle ==
  /\ \A b \in Bundles: status[b] \in TerminalStatuses
  /\ UNCHANGED vars

CommitteeCommitStep ==
  \E b \in Bundles, leg \in Legs: CertifyCommit(b, leg)

RelayerRecordStep ==
  \E b \in Bundles, leg \in Legs: RecordCommit(b, leg, "Relayer")

RelayerReleaseStep ==
  \E b \in Bundles: ReleaseAfterExpiry(b, "Relayer")

SponsorStep ==
  \/ \E b \in Bundles: Register(b)
  \/ \E b \in Bundles: Withdraw(b)
  \/ \E b \in Bundles, leg \in Legs: RecordCommit(b, leg, "Sponsor")
  \/ \E b \in Bundles: ReleaseAfterExpiry(b, "Sponsor")
  \/ \E b \in Bundles: SponsorAbort(b)

EnvironmentStep ==
  \/ \E b \in Bundles, leg \in Legs, digest \in StatementDigests:
       CertifyPrepare(b, leg, digest)
  \/ LpUpdate
  \/ Tick
  \/ \E leg \in Legs: CommitteeOutage(leg)

Next ==
  \/ CommitteeCommitStep
  \/ RelayerRecordStep
  \/ RelayerReleaseStep
  \/ SponsorStep
  \/ EnvironmentStep
  \/ Idle

Spec == Init /\ [][Next]_vars

(* Weak fairness on committee Commit certification and on the relayer only.
   No sponsor, Prepare, LP, height or outage step is fair: the sponsor may
   stop acting at any point. *)
FairSpec ==
  Spec
  /\ WF_vars(CommitteeCommitStep)
  /\ WF_vars(RelayerRecordStep)
  /\ WF_vars(RelayerReleaseStep)

(***************************************************************************
Properties.
***************************************************************************)

TypeOK ==
  /\ height \in InitialHeight..(ExpiryHeight + 1)
  /\ poolHead \in Heads
  /\ poolLock \in Bundles \cup {"None"}
  /\ noteHead \in [NotePools -> 0..Cardinality(Bundles)]
  /\ noteLock \in [NotePools -> Bundles \cup {"None"}]
  /\ status \in [Bundles -> Statuses]
  /\ prepared \in [Bundles -> [Legs -> PrepareValues]]
  /\ committed \in [Bundles -> [Legs -> BOOLEAN]]
  /\ recorded \in [Bundles -> SUBSET Legs]
  /\ legApplied \in [Bundles -> SUBSET Legs]
  /\ poolApplied \in [Bundles -> BOOLEAN]
  /\ receipt \in [Bundles -> BOOLEAN]
  /\ headAtRegistration \in [Bundles -> Heads \cup {NoHead}]
  /\ headAtApply \in [Bundles -> Heads \cup {NoHead}]
  /\ successors \subseteq (Heads \X Heads)
  /\ committeeSilent \subseteq Legs
  /\ outagesRemaining \in 0..MaxCommitteeOutages
  /\ lpUpdatesRemaining \in 0..MaxLpUpdates

AllApplied(b) == legApplied[b] = Legs /\ poolApplied[b] /\ receipt[b]
NoneApplied(b) == legApplied[b] = {} /\ ~poolApplied[b] /\ ~receipt[b]

(* Every bundle has applied both legs' deltas, the pool transition and its
   receipt, or none of them. *)
AtomicApplication == \A b \in Bundles: AllApplied(b) \/ NoneApplied(b)

(* A pool head never has two different successors, and an applied bundle's
   predecessor was the pool head at its registration and at its application. *)
SingleSuccessor ==
  /\ \A t1, t2 \in successors: t1[1] = t2[1] => t1[2] = t2[2]
  /\ \A b \in Bundles:
       poolApplied[b] =>
         /\ headAtRegistration[b] = Pred(b)
         /\ headAtApply[b] = Pred(b)

(* At most one bundle is registered against one pool head. *)
OneRegistrationPerHead ==
  \A b1, b2 \in Bundles:
    (/\ status[b1] = "Registered"
     /\ status[b2] = "Registered"
     /\ Pred(b1) = Pred(b2)) => b1 = b2

(* Registration and application only follow Prepare certificates of both
   legs over the one swap statement of the bundle's manifest. *)
SameSwapStatement ==
  \A b \in Bundles:
    status[b] \in {"Registered", "Completed"} =>
      \A leg \in Legs: prepared[b][leg] = "Stmt"

SwapPoolKey == <<"Swap", "Pool">>
OwnedLocks(b) ==
  {p \in NotePools : noteLock[p] = b}
    \cup (IF poolLock = b THEN {SwapPoolKey} ELSE {})
RequiredLocks(b) == NotePoolsOf(b) \cup {SwapPoolKey}

(* A bundle holds locks exactly while it is registered and not terminal, and
   then holds exactly both note-pool heads and the swap pool head. *)
LocksExact ==
  \A b \in Bundles:
    IF status[b] = "Registered"
      THEN OwnedLocks(b) = RequiredLocks(b)
      ELSE OwnedLocks(b) = {}

(* A step that ends a registration frees all of that bundle's locks and no
   lock of another bundle. *)
LocksReleasedExactlyStep ==
  \A b \in Bundles:
    (status[b] = "Registered" /\ status'[b] # "Registered") =>
      /\ \A p \in NotePools: noteLock'[p] # b
      /\ poolLock' # b
      /\ \A p \in NotePools: noteLock[p] # b => noteLock'[p] = noteLock[p]
      /\ poolLock # b => poolLock' = poolLock

LocksReleasedExactly == [][LocksReleasedExactlyStep]_vars

(* A registered bundle never leaves Registered other than by completion at
   a height not after expiry: no abort before expiry. *)
NoPreExpiryAbortStep ==
  \A b \in Bundles:
    (status[b] = "Registered" /\ status'[b] \notin {"Registered", "Completed"})
      => height > ExpiryHeight

NoPreExpiryAbort == [][NoPreExpiryAbortStep]_vars

LpUpdatesDone == MaxLpUpdates - lpUpdatesRemaining

(* Commit certificates alone change no balance or head: only a completed
   bundle has applied anything, every note-pool head counts exactly the
   applied legs, and the pool epoch counts LP updates and pool transitions. *)
NoValueOnCommitAlone ==
  /\ \A b \in Bundles: status[b] # "Completed" => NoneApplied(b)
  /\ \A p \in NotePools:
       noteHead[p] =
         Cardinality({b \in Bundles :
                        \E leg \in legApplied[b]: NotePool(b, leg) = p})
  /\ poolHead[1] =
       LpUpdatesDone + Cardinality({b \in Bundles : poolApplied[b]})

(* A step that changes no bundle's status (certifying, recording a Commit
   certificate that is not the last, Prepare, height) changes no balance or
   application record. *)
NoValueOnCommitAloneStep ==
  (\A b \in Bundles: status'[b] = status[b]) =>
    /\ noteHead' = noteHead
    /\ legApplied' = legApplied
    /\ poolApplied' = poolApplied
    /\ receipt' = receipt
    /\ headAtApply' = headAtApply

NoValueOnCommitAloneTemporal == [][NoValueOnCommitAloneStep]_vars

(* Completed and released/aborted/withdrawn exclude each other: a receipt
   exists exactly for a completed bundle, and a failed or withdrawn bundle
   has applied nothing. *)
TerminalExclusive ==
  \A b \in Bundles:
    /\ receipt[b] <=> status[b] = "Completed"
    /\ status[b] \in {"Withdrawn", "Released", "Aborted"} => NoneApplied(b)

(* Once a bundle is terminal, its status, records and applied effects never
   change. *)
TerminalStableStep ==
  \A b \in Bundles:
    status[b] \in TerminalStatuses =>
      /\ status'[b] = status[b]
      /\ committed'[b] = committed[b]
      /\ recorded'[b] = recorded[b]
      /\ legApplied'[b] = legApplied[b]
      /\ poolApplied'[b] = poolApplied[b]
      /\ receipt'[b] = receipt[b]

TerminalStable == [][TerminalStableStep]_vars

(* The window in which the sponsor must not be able to veto: every committee
   is responsive and the expiry height has not passed. *)
VetoFreeWindow == committeeSilent = {} /\ height <= ExpiryHeight

(* Reachability form of NoSponsorVeto, checkable without liveness: whenever
   a relayer is present and a registered bundle is in the window, some
   committee or relayer step is enabled for it. Each such step strictly
   grows that bundle's finite certificate or record sets and the last record
   completes it, so committees and relayer alone complete the bundle without
   any height step. *)
NoSponsorVetoState ==
  RelayerPresent =>
    \A b \in Bundles:
      (status[b] = "Registered" /\ VetoFreeWindow) =>
        \/ \E leg \in Legs: CommitCertifiable(b, leg)
        \/ \E leg \in Legs: Recordable(b, leg, "Relayer")

(* The property the completion rule exists for: with a relayer present, a
   registered bundle completes unless the window closes first (height past
   expiry or a committee unresponsive), even if the sponsor never acts
   again. Under FairSpec only committee and relayer steps are fair. Because
   height and committeeSilent never decrease, this equals
   [](Registered => VetoFreeWindow) => (Registered ~> Completed). *)
NoSponsorVeto ==
  RelayerPresent =>
    \A b \in Bundles:
      (status[b] = "Registered") ~>
        (status[b] = "Completed" \/ ~VetoFreeWindow)

(* After expiry a registered bundle's locks are eventually released by the
   relayer, whatever the sponsor does. *)
ExpiredLocksEventuallyReleased ==
  RelayerPresent =>
    \A b \in Bundles:
      (status[b] = "Registered" /\ height > ExpiryHeight) ~>
        (status[b] = "Released")

Safety ==
  /\ TypeOK
  /\ AtomicApplication
  /\ SingleSuccessor
  /\ OneRegistrationPerHead
  /\ SameSwapStatement
  /\ LocksExact
  /\ NoValueOnCommitAlone
  /\ TerminalExclusive
  /\ NoSponsorVetoState

=============================================================================
