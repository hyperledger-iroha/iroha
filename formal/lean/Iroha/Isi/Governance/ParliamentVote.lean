import Iroha.Isi.Governance.ParliamentRoster

/-!
Hidden binding ballots (`reducer_ballot.rs`) with the public part of the timed-OVN lifecycle
(`crates/iroha_core_timed_ovn/src/evidence.rs`): participants, dropouts and the number of sealed
ciphertexts. Registration records, ballot records and release signatures are verified by opaque
predicates of `Crypto`.
-/

namespace Iroha.Isi.Governance.Parliament

inductive Phase where | registered | closed | frozen | corpus | sealed | released
  deriving DecidableEq

structure Lifecycle where
  ballot : Nat
  tleKey : Nat
  phase : Phase
  participants : List Nat
  dropped : List Nat
  records : Nat
  tally : Option (Nat × Nat × Nat)
  deriving DecidableEq

structure Crypto where
  participant : (ballot : Nat) → AccountId → Nat
  /-- A registration record verifies for this participant. -/
  registration : (ballot participant record : Nat) → Bool
  /-- A chunk of ballot records verifies from this offset. -/
  chunk : (ballot offset : Nat) → List Nat → Bool
  /-- A release signature opens the sealed corpus to this tally. -/
  release : (ballot height signature : Nat) → Option (Nat × Nat × Nat)
  regRoot : List Nat → Nat
  survivorRoot : List Nat → List Nat → Nat
  corpusRoot : Nat → Nat

/-- `TIMED_OVN_MAX_PARTICIPANTS_V1` as an environment bound. -/
structure VEnv where
  env : Env
  crypto : Crypto
  maxParticipants : Nat
  /-- `parliament_timed_ovn_required_chunk_blocks_v1`. -/
  chunkBlocks : Nat → Nat
  maxBallotRetries : Nat
  maxCorpusCap : Nat
  /-- Resource reservation of a fresh registration (`put_timed_ovn_lifecycle`). -/
  reserve : Nat → Bool

abbrev VStep := List (Bool × Err) × Attempt × Option Lifecycle

def VStep.missing (a : Attempt) : VStep := ([(false, .notFound)], a, none)

def lift (s : Step) : VStep := (s.1, s.2, none)

/-- `timed_ballot_schedule` at registration height `h`. -/
def scheduleOk (v : VEnv) (p : Timed) (h : Nat) : Bool :=
  decide (h ≠ 0 ∧ p.registration ≠ 0 ∧ p.freeze ≠ 0 ∧ p.commitment ≠ 0 ∧ p.delay ≠ 0 ∧ p.opening ≠ 0 ∧
    p.retries ≤ v.maxBallotRetries ∧ floor ≤ p.maxCorpus ∧ p.maxCorpus ≤ v.maxCorpusCap ∧
    p.maxCorpus + 1 ≤ p.registration ∧ p.maxCorpus ≤ p.freeze ∧ v.chunkBlocks p.maxCorpus ≤ p.commitment ∧
    h + p.registration + p.freeze + p.commitment + p.delay + p.opening ≤ u64Max)

def newBallot (p : Timed) (h i body seq seats tle key beacon : Nat) : Ballot :=
  let c := h + p.registration; let f := c + p.freeze; let m := f + p.commitment; let r := m + p.delay
  ⟨i, body, seq, seats, .registration, p, tle, key, beacon, h, c, f, m, r, r + p.opening, none, none,
    none, none, none, none, none, none, none, none, none, none, none⟩

/-- `RegisterBallotAttempt`. -/
def registerBallot (v : VEnv) (a : Attempt) (id body i seq tle key beacon release : Nat) : VStep :=
  match a.bodies.get body with
  | none => VStep.missing a
  | some x =>
  let p := v.env.timed
  let h := v.env.height
  let prior := (a.activeBallot body).bind a.ballots.get
  let b := newBallot p h i body seq x.seats tle key beacon
  ([(beacon == v.env.beacon, .verification), (v.env.tleKey key, .verification), (v.reserve i, .policy),
    (a.isActive id, .policy),
    (i != 0 && (a.ballots.get i).isNone && tle != 0 && key != 0 && beacon != 0, .alreadyExists),
    (scheduleOk v p h && release == b.releaseAt, .policy), (decide (seq ≤ p.retries), .policy),
    (seq == 0 || decide (a.redraws < maxRedraws), .policy),
    (a.ballots.head?.all (fun e => e.2.policy == p), .policy), (!a.usedTle.contains tle, .alreadyExists),
    (i == v.env.ballotId body seq && tle == v.env.tleId i key beacon release, .malformed),
    (!a.usedSlots.contains (beacon, release), .alreadyExists),
    (a.current x.body && a.hidden x.body == some true, .policy),
    ((a.elections.get x.election).any (fun e => e.closes.any (fun c => decide (c < h))), .policy),
    (decide (x.seats ≤ p.maxCorpus), .policy),
    (match a.activeBallot body, prior with
      | none, _ => seq == 0 && x.status == .deliberating 6
      | some _, some q => q.status == .noResult && x.status == .noResult && seq == q.sequence + 1 &&
          q.failedAt.any (fun f => decide (f ≤ h))
      | some _, none => false, .policy)],
   { a with
     ballots := (match prior with
       | some q => a.ballots.set q.id { q with status := .superseded }
       | none => a.ballots).set i b
     activeBallot := put a.activeBallot body (some i)
     bodies := a.bodies.set body { x with status := .balloting }
     usedTle := tle :: a.usedTle },
   some ⟨i, key, .registered, [], [], 0, none⟩)

def withBallot (a : Attempt) (i : Nat) (f : Ballot → BodyState → VStep) : VStep :=
  match a.ballots.get i with
  | none => VStep.missing a
  | some b => match a.bodies.get b.body with
    | none => VStep.missing a
    | some x => f b x

/-- Active attempt, the ballot in this status and still the active one of its body. -/
def ballotChecks (a : Attempt) (id : Nat) (b : Ballot) (st : VStatus) : List (Bool × Err) :=
  [(a.isActive id, .policy), (b.status == st, .policy), (a.activeBallot b.body == some b.id, .policy)]

def putBallot (a : Attempt) (b : Ballot) : Attempt := { a with ballots := a.ballots.set b.id b }

/-- A seated, not excluded member. -/
def seated (x : BodyState) (who : AccountId) : Bool :=
  (x.members.find? (·.member == who)).any fun s => !x.excluded.contains s.assignment

/-- `RegisterBallotParticipant`: the signer's own seat, once, before the close. -/
def joinBallot (v : VEnv) (a : Attempt) (l : Lifecycle) (id i : Nat) (who : AccountId) (record : Nat) :
    VStep :=
  withBallot a i fun b x =>
  let h := v.env.height
  let p := v.crypto.participant i who
  (ballotChecks a id b .registration ++
   [(decide (b.registeredAt ≤ h ∧ h < b.closeAt), .policy), (seated x who, .unauthorized),
    (v.env.tleKey l.tleKey, .verification), (l.phase == .registered, .policy),
    (decide (l.participants.length < v.maxParticipants), .policy),
    (v.crypto.registration i p record, .verification), (!l.participants.contains p, .alreadyExists)],
   a, some { l with participants := p :: l.participants })

/-- `CloseBallotRegistration`, exactly at the frozen close height. -/
def closeBallot (v : VEnv) (a : Attempt) (l : Lifecycle) (id i : Nat) : VStep :=
  withBallot a i fun b x =>
  let n := l.participants.length
  (ballotChecks a id b .registration ++
   [(v.env.height == b.closeAt, .policy), (l.phase == .registered, .policy),
    (decide (0 < n ∧ n ≤ v.maxParticipants), .policy),
    (v.env.tleKey l.tleKey, .verification), (v.crypto.regRoot l.participants != 0, .malformed),
    (decide (n ≤ x.seats - x.excluded.length ∧ n ≤ b.policy.maxCorpus), .policy)],
   putBallot a { b with status := .survivorFreeze, registered := some n, closedAt := some v.env.height,
                        regRoot := some (v.crypto.regRoot l.participants) },
   some { l with phase := .closed })

/-- `RecordBallotDropout`: the signer drops its own registration, once, before the freeze. -/
def dropBallot (v : VEnv) (a : Attempt) (l : Lifecycle) (id i : Nat) (who : AccountId) : VStep :=
  withBallot a i fun b x =>
  let h := v.env.height
  let p := v.crypto.participant i who
  (ballotChecks a id b .survivorFreeze ++
   [(decide (b.closeAt ≤ h ∧ h < b.freezeAt), .policy), (seated x who, .unauthorized),
    (v.env.tleKey l.tleKey, .verification), (l.phase == .closed, .policy),
    (l.participants.contains p, .notFound), (!l.dropped.contains p, .alreadyExists)],
   a, some { l with dropped := p :: l.dropped })

def Lifecycle.survivors (l : Lifecycle) : List Nat := l.participants.filter (fun p => !l.dropped.contains p)

/-- `FreezeBallotSurvivors`, exactly at the frozen height. -/
def freezeBallot (v : VEnv) (a : Attempt) (l : Lifecycle) (id i : Nat) : VStep :=
  withBallot a i fun b _ =>
  let n := l.survivors.length
  (ballotChecks a id b .survivorFreeze ++
   [(v.env.height == b.freezeAt && b.closedAt == some b.closeAt, .policy), (l.phase == .closed, .policy),
    (v.env.tleKey l.tleKey, .verification),
    (v.crypto.survivorRoot l.participants l.dropped != 0, .malformed),
    (b.registered.any (fun r => decide (n ≤ r)) && decide (floor ≤ n ∧ n ≤ b.policy.maxCorpus), .policy)],
   putBallot a { b with status := .commitment, survivors := some n, frozenAt := some v.env.height,
                        survivorRoot := some (v.crypto.survivorRoot l.participants l.dropped) },
   some { l with phase := .frozen })

/-- `FreezeTimedOvnCorpus`: the next verified chunk; complete only with one record per survivor. -/
def sealChunk (v : VEnv) (a : Attempt) (l : Lifecycle) (id i : Nat) (records : List Nat) : VStep :=
  withBallot a i fun b _ =>
  let h := v.env.height
  let n := l.records + records.length
  let full := n == l.survivors.length
  let root := v.crypto.corpusRoot n
  let c := { b with
    status := .awaitingRelease, accepted := some n, committedAt := some h, corpusRoot := some root }
  (ballotChecks a id b .commitment ++
   [(decide (b.freezeAt < h ∧ h ≤ b.commitAt) && b.frozenAt == some b.freezeAt, .policy),
    (l.phase == .frozen || l.phase == .corpus, .policy), (v.env.tleKey l.tleKey, .verification),
    (v.crypto.chunk i l.records records, .verification), (decide (n ≤ l.survivors.length), .malformed),
    (!full || (root != 0 && b.survivors == some n && decide (floor ≤ n ∧ n ≤ b.policy.maxCorpus) &&
      b.survivorRoot == some (v.crypto.survivorRoot l.participants l.dropped)), .policy)],
   if full then putBallot a c else a,
   some { l with phase := (if full then Phase.sealed else Phase.corpus), records := n })

end Iroha.Isi.Governance.Parliament
