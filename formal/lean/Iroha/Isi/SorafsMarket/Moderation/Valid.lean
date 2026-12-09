import Iroha.Isi.SorafsMarket.Moderation.Types

/-! # SoraFS moderation: the read guards of stored records -/

namespace Iroha.Isi.SorafsMarket.Moderation

def Anchor.valid (a : Anchor) (i : Intake) : Bool :=
  a.height != 0 && a.hash != 0 && decide (i.registerBy < a.at_)

def Selection.valid (s : Selection) (o : Opaque) (a : Appeal) : Bool :=
  s.randomness != 0 &&
  a.anchor.any (fun x => s.randomness == x.hash && decide (x.at_ ≤ s.at_)) && s.seed != 0 &&
  s.seed == o.seed a.digest a.snapDigest s.randomness && s.jurors.length == a.intake.panel &&
  decide (s.wait.length ≤ a.intake.wait) && decide s.jurors.Nodup && decide s.wait.Nodup &&
  s.jurors.all (fun j => !s.wait.contains j) &&
  (s.jurors ++ s.wait).all (fun j => a.eligible.contains j) &&
  decide (a.intake.registerBy < s.at_ ∧ s.at_ ≤ a.intake.acceptBy) &&
  s.digest == o.sortition a.snapDigest s.seed s.jurors s.wait a.intake.quorum &&
  a.accepted.all (fun j => s.jurors.contains j)

/-- Primaries that did not accept, paired with the waitlist in order. -/
def Selection.missing (s : Selection) (accepted : List AccountId) : List AccountId :=
  s.jurors.filter (fun j => !accepted.contains j)

def Appeal.replacementsOk (a : Appeal) : Bool :=
  match a.selection with
  | none => a.replaced.isEmpty
  | some s => a.replaced == (s.missing a.accepted).zip s.wait

def Appeal.exhausted (a : Appeal) : Bool :=
  match a.selection with
  | none => false
  | some s => decide (s.wait.length < (s.missing a.accepted).length)

def Appeal.lifecycle (a : Appeal) : Bool :=
  match a.status with
  | .registering => a.selection.isNone && a.accepted.isEmpty && a.replaced.isEmpty &&
    a.opened.isNone && a.closed.isNone
  | .awaiting => a.selection.isSome && a.replaced.isEmpty && a.opened.isNone && a.closed.isNone
  | .open_ => a.selection.isSome && !a.exhausted && a.replacementsOk &&
    a.opened.any (fun t => decide (a.intake.acceptBy < t ∧ t < a.intake.commitBy)) &&
    a.closed.isNone
  | .insufficient => a.selection.isNone && a.anchor.isSome && a.opened.isNone && a.closed.isNone
  | .exhausted => a.selection.isSome && a.exhausted && a.replacementsOk && a.opened.isNone &&
    a.closed.isNone
  | .finalized => a.selection.isSome && !a.exhausted && a.replacementsOk && a.opened.isSome &&
    a.closed.any (fun t => decide (a.intake.revealBy < t) && a.opened.any (fun u => decide (u < t)))

/-- `read_appeal`. -/
def Appeal.valid (o : Opaque) (a : Appeal) (k : Key) : Bool :=
  a.intake.valid o.idOk && a.policy.valid && a.intake.key == k && a.intake.appellant == a.by_ &&
  a.digest == o.intake a.intake && a.snapDigest == o.snap a.snap &&
  a.intake.policyDigest == o.policy a.policy && a.at_ != 0 && a.at_ == a.snap.at_ &&
  decide (a.at_ < a.intake.registerBy) && a.anchor.all (fun x => x.valid a.intake) &&
  decide (a.eligible.length ≤ a.policy.maxPool) && sorted a.eligible && sorted a.accepted &&
  a.eligible.all (fun j => !a.intake.exclusions.contains j) &&
  a.accepted.all (fun j => a.eligible.contains j) &&
  (match a.selection with
   | none => a.accepted.isEmpty && a.replaced.isEmpty
   | some s => s.valid o a) && a.lifecycle

def State.appeal (s : State) (k : Key) : Option Appeal := do
  let a ← s.appeals.get k
  chk (a.valid s.op k)
  some a

def Spec.valid (o : Opaque) (s : Spec) : Bool :=
  o.idOk s.ctx.caseId && o.idOk s.round && o.idOk s.ctx.config && o.idOk s.ctx.policyRef &&
  s.ctx.uri.all o.idOk && !s.jurors.isEmpty && decide (s.jurors.length ≤ 128) &&
  decide s.jurors.Nodup && decide (1 ≤ s.quorum ∧ s.quorum ≤ s.jurors.length) &&
  s.ctx.roster == o.roster s.jurors s.quorum &&
  decide (s.commitBy < s.challengeBy ∧ s.challengeBy < s.resolveBy ∧ s.resolveBy < s.revealBy) &&
  s.resolveBy == s.challengeBy + graceMs && s.policyDigest != 0

def OutcomeRec.valid (r : OutcomeRec) (k : Key) : Bool :=
  r.key == k && r.at_ != 0 && r.quorum != 0 && r.counts.total == r.total &&
  (match r.kind with
   | .decided c => decide (r.quorum ≤ r.total) && r.counts.winner == some c
   | .contested => decide (r.quorum ≤ r.total) && r.counts.winner.isNone
   | .quorum => decide (r.total < r.quorum)
   | .challenged => r.total == 0 && r.noShows == 0)

def increasing : List Nat → Bool
  | a :: b :: t => decide (a < b) && increasing (b :: t)
  | _ => true

def insertId (a : Nat) : List Nat → List Nat
  | [] => [a]
  | b :: t => if a ≤ b then a :: b :: t else b :: insertId a t

/-- The status and the terminal outcome agree. -/
def Case.outcomeOk (c : Case) (o : Option OutcomeRec) : Bool :=
  match c.status, o with
  | .finalized, some r => r.quorum == c.spec.quorum && decide (c.spec.revealBy < r.at_) &&
    decide (r.total ≤ c.spec.jurors.length) && r.total == c.reveals && c.pending == 0 &&
    ((r.kind == .challenged) == decide (0 < c.accepted)) &&
    (if r.kind == .challenged then r.noShows == 0
     else r.total + r.noShows == c.spec.jurors.length)
  | .open_, none => true
  | .challenged, none => true
  | _, _ => false

/-- `read_case`, without the terminal outcome. -/
def Case.valid (o : Opaque) (c : Case) (k : Key) : Bool :=
  c.spec.valid o && c.policy.valid && (c.spec.ctx.caseId, c.spec.round) == k &&
  c.spec.policyDigest == o.policy c.policy && c.at_ != 0 && decide (c.at_ < c.spec.commitBy) &&
  decide (c.spec.revealBy - c.at_ ≤ c.policy.maxWindow) &&
  decide (c.spec.jurors.length ≤ c.policy.maxPanel) && decide (c.commits ≤ c.spec.jurors.length) &&
  decide (c.reveals ≤ c.commits) && decide (c.challenges ≤ c.policy.maxChallenges) &&
  c.challenges == c.ids.length && increasing c.ids && c.ids.all o.idOk &&
  decide (c.pending + c.accepted + c.expired ≤ c.challenges) &&
  (match c.status with
   | .open_ => c.accepted == 0
   | .challenged => decide (0 < c.accepted)
   | .finalized => true)

def State.case (s : State) (k : Key) : Option Case := do
  let c ← s.cases.get k
  chk (c.valid s.op k && (s.outcomes.get k).all (fun r => r.valid k) &&
    c.outcomeOk (s.outcomes.get k))
  some c

/-- `moderation_challenge_rejected_slash_amount` in an asset of scale `sc`. -/
def slashAmount (spec : NumericSpec) (amount bps : Nat) : Nat :=
  let unit := 10 ^ (maxScale - spec.scale.getD 0)
  amount * bps / 10000 / unit * unit

def Challenge.settledOk (c : Challenge) (cs : Case) (slash : Nat) : Bool :=
  match c.decision with
  | none => c.bond.refunded == 0 && c.bond.slashed == 0 && c.bond.settled.isNone
  | some (d, _, t) =>
    c.bond.settled == some t &&
    (match d with
     | .accepted => decide (c.at_ ≤ t ∧ t ≤ cs.spec.resolveBy) &&
       c.bond.refunded == c.bond.amount && c.bond.slashed == 0
     | .rejected => decide (c.at_ ≤ t ∧ t ≤ cs.spec.resolveBy) &&
       c.bond.refunded + slash == c.bond.amount && c.bond.slashed == slash
     | .expired => decide (cs.spec.resolveBy < t) && c.bond.refunded == c.bond.amount &&
       c.bond.slashed == 0)

def Challenge.valid (o : Opaque) (c : Challenge) (k : Key) (id : Nat) (cs : Case) (slash : Nat) :
    Bool :=
  c.key == k && c.id == id && o.idOk id && c.evidence != 0 && c.at_ != 0 && o.reasonOk c.reason &&
  (!c.kind.targeted || c.target.isSome) &&
  decide (cs.spec.commitBy < c.at_ ∧ c.at_ ≤ cs.spec.challengeBy) &&
  c.bond.asset == cs.policy.asset && c.bond.amount == cs.policy.bond &&
  c.bond.escrow == cs.policy.escrow && c.bond.slashTo == cs.policy.slashTo &&
  cs.ids.contains id && c.target.all (fun j => cs.spec.jurors.contains j) && c.settledOk cs slash

/-- `read_challenge`. -/
def State.challenge (s : State) (l : Ledger) (k : Key) (id : Nat) : Option Challenge := do
  let c ← s.challenges.get (k, id)
  let cs ← s.case k
  let spec ← l.spec c.bond.asset
  chk (c.valid s.op k id cs (slashAmount spec c.bond.amount cs.policy.slashBps))
  some c

/-- `read_commit`. -/
def State.commit (s : State) (k : Key) (j : AccountId) : Option Commit := do
  let c ← s.commits.get (k, j)
  let cs ← s.case k
  chk ((c.ctx.caseId, c.round) == k && c.juror == j && c.at_ != 0 && c.ctx == cs.spec.ctx &&
    cs.spec.jurors.contains j && decide (cs.at_ ≤ c.at_ ∧ c.at_ ≤ cs.spec.commitBy))
  some c

/-- `SoraFsModerationBallotCommitV1::verify_reveal`. -/
def Commit.opens (o : Opaque) (c : Commit) (r : Reveal) : Bool :=
  c.ctx == r.ctx && c.round == r.round && c.juror == r.juror &&
  c.digest == o.commitment r.ctx r.round r.juror r.choice r.nonce

/-- `read_reveal`. -/
def State.reveal (s : State) (k : Key) (j : AccountId) : Option Reveal := do
  let r ← s.reveals.get (k, j)
  let cs ← s.case k
  let c ← s.commit k j
  chk ((r.ctx.caseId, r.round) == k && r.juror == j && r.at_ != 0 && r.ctx == cs.spec.ctx &&
    cs.spec.jurors.contains j && decide (cs.spec.resolveBy < r.at_ ∧ r.at_ ≤ cs.spec.revealBy) &&
    c.opens s.op r)
  some r

/-- `ceil_unix_ms_to_epoch`. -/
def ceilEpoch (ms : Nat) : Option Nat := (addMax u64Max ms 999).map (· / 1000)

/-- `read_eligibility`. -/
def State.eligibility (s : State) (k : Key) (j : AccountId) : Option Elig := do
  let e ← s.elig.get (k, j)
  let a ← s.appeal k
  let d ← ceilEpoch a.intake.revealBy
  chk (e.key == k && e.juror == j && e.cls != .observer && e.proofDigest != 0 && e.nullifier != 0 &&
    e.snap != 0 && e.at_ != 0 && e.snap == a.snapDigest && a.eligible.contains j &&
    decide (a.at_ ≤ e.at_ ∧ e.at_ ≤ a.intake.registerBy) && decide (d < e.expires))
  some e

end Iroha.Isi.SorafsMarket.Moderation
