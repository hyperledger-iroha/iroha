import Iroha.Isi.Finance.OracleTypes

/-! The six governance stages, including failed records returned by `current_stage`. Stage
approvals and rejections represent BTreeSets; their membership and cardinality are observable.
Change-proposal and stage-update events are omitted. -/

namespace Iroha.Isi.Finance.Oracle

def deadline (g : Governance) (stage : Stage) (now : UInt64) : Option UInt64 :=
  if g.sla stage = 0 then none else some (UInt64.ofNat (min (2^64-1) (now.toNat + (g.sla stage).toNat)))

def seedStages (s : State) : List StageRecord :=
  {stage := .intake, started := some s.height, deadline := deadline s.governance .intake s.height} ::
  ([Stage.rules, .cop, .technical, .jury, .enact].map fun stage => {stage})

def StageRecord.pending (r : StageRecord) := r.completed.isNone && r.failure.isNone

def current (p : Proposal) : Option Stage :=
  (p.stages.find? fun r => r.pending || r.failure.isSome).map StageRecord.stage

/-- Update the first matching stage. Duplicate or missing records in the prestate preserve the
Rust vector's first-match semantics. -/
def changeFirst (stage : Stage) (f : StageRecord → StageRecord) : List StageRecord → List StageRecord
  | [] => []
  | r :: rs => if r.stage = stage then f r :: rs else r :: changeFirst stage f rs

def startStage (s : State) (stage : Stage) (p : Proposal) : Proposal :=
  {p with stages := changeFirst stage (fun r => if r.started.isNone then
    {r with started := some s.height, deadline := deadline s.governance stage s.height} else r) p.stages}

def evidence (p : Proposal) (stage : Stage) (hs : List Digest) : Proposal :=
  if hs.isEmpty || !(p.stages.any (fun r => r.stage == stage)) then p else
  { p with stages := changeFirst stage (fun r => {r with evidence := hs.foldl appendUnique r.evidence}) p.stages
           evidence := p.evidence ++ hs.map (fun h => (stage, h, none)) }

def needed (g : Governance) (stage : Stage) (risk : Risk) : Nat :=
  match stage with
  | .intake => g.intake.val.toNat | .rules => g.rules.val.toNat | .cop => (g.cop risk).val.toNat
  | .technical => g.technical.val.toNat | .jury => (g.jury risk).val.toNat | .enact => 1

structure Proposed where
  id : Digest
  feed : Feed
  class_ : Risk
  payload : Digest
  hashes : List Digest

def newProposal (s : State) (a : AccountId) (x : Proposed) : Proposal :=
  evidence {id := x.id, feed := x.feed, risk := x.class_, payloadHash := x.payload, proposer := a,
            created := s.height, stages := seedStages s} .intake x.hashes

def storeChange (s : State) (d : Digest) (p : Proposal) : State :=
  {s with changes := put s.changes d (some p)}

def Propose.exec (a : AccountId) (x : Proposed) : Prog State Unit := do
  let w ← view
  expectNone (w.fam.changes x.id) .alreadyExists
  requirePerm a ⟨"CanProposeOracleChange", []⟩
  require (validFeed w.fam x.feed) .policy
  setFam (storeChange w.fam x.id (newProposal w.fam a x))

theorem Propose.ok_iff (a x w w') :
    (Propose.exec a x).run w = .ok ((), w') ↔ w.fam.changes x.id = none ∧
    w.authz.holds a ⟨"CanProposeOracleChange", []⟩ ∧ validFeed w.fam x.feed ∧
    w' = {w with fam := storeChange w.fam x.id (newProposal w.fam a x)} := by isi_ok [Propose.exec]
theorem Propose.authority {a x w w'} (h : (Propose.exec a x).run w = .ok ((), w')) :
    w.authz.holds a ⟨"CanProposeOracleChange", []⟩ := ((ok_iff ..).1 h).2.1
theorem Propose.within (a x) : (Propose.exec a x).Within Effects.tables := by unfold Propose.exec; effects
theorem Propose.once {a x w w'} (h : (Propose.exec a x).run w = .ok ((), w')) (a' w'') :
    (Propose.exec a' x).run w' ≠ .ok ((), w'') := by
  obtain ⟨_, _, _, rfl⟩ := (ok_iff ..).1 h
  intro h'
  have hf := ((ok_iff ..).1 h').1
  simp [storeChange] at hf

structure Vote where
  id : Digest
  stage : Stage
  approve : Bool
  hashes : List Digest

def Vote.perm (x : Vote) : Perm := ⟨"CanVoteOracleChangeStage", [x.stage.number]⟩

def seeded (s : State) (p : Proposal) : Proposal :=
  if p.stages.isEmpty then {p with stages := seedStages s} else p

def beforeVote (s : State) (x : Vote) (p : Proposal) : Proposal :=
  evidence (startStage s x.stage (seeded s p)) x.stage x.hashes

def votedStage (s : State) (a : AccountId) (x : Vote) (p : Proposal) (r : StageRecord) : StageRecord :=
  if x.approve then
    let approvals := appendUnique r.approvals a
    {r with approvals, completed := if needed s.governance r.stage p.risk ≤ approvals.length then some s.height else r.completed}
  else
    {r with rejections := appendUnique r.rejections a, failure := some .rejected,
            completed := some (r.completed.getD s.height)}

def enacting (x : Vote) (r' : StageRecord) : Bool :=
  x.approve && r'.completed.isSome && r'.stage.next.isNone

def finishVote (s : State) (x : Vote) (p : Proposal) (r' : StageRecord) : State :=
  let changed := {p with stages := changeFirst x.stage (fun _ => r') p.stages}
  if !x.approve then
    storeChange s x.id {changed with status := .failed r'.stage .rejected s.height}
  else if r'.completed.isNone then storeChange s x.id changed
  else match r'.stage.next with
    | some next => storeChange s x.id (startStage s next changed)
    | none =>
      let stages := changeFirst .enact (fun r => {r with
        started := some (r.started.getD s.height)
        deadline := r.deadline.orElse (fun _ => deadline s.governance .enact s.height)
        completed := some (r.completed.getD s.height)}) changed.stages
      storeChange (storeFeed s changed.feed) x.id {changed with stages, status := .enacted s.height}

def Vote.exec (a : AccountId) (x : Vote) : Prog State Unit := do
  requirePerm a x.perm
  let w ← view
  let s := w.fam
  let p ← expect (s.changes x.id) .notFound
  require (p.status == .pending) .policy
  let active ← expect (current (seeded s p)) .policy
  require (x.stage == active) .policy
  let before := beforeVote s x p
  let r ← expect (before.stages.find? (fun t => t.stage == x.stage)) .notFound
  require r.pending .policy
  let r' := votedStage s a x before r
  require (!enacting x r' || validFeed s before.feed) .policy
  setFam (finishVote s x before r')

theorem Vote.ok_iff (a x w w') :
    (Vote.exec a x).run w = .ok ((), w') ↔ w.authz.holds a x.perm ∧
    ∃ p, w.fam.changes x.id = some p ∧ p.status = .pending ∧
      ∃ active, current (seeded w.fam p) = some active ∧ x.stage = active ∧
        let before := beforeVote w.fam x p
        ∃ r, before.stages.find? (fun t => t.stage == x.stage) = some r ∧ r.pending ∧
          (enacting x (votedStage w.fam a x before r) = false ∨ validFeed w.fam before.feed) ∧
          w' = {w with fam := finishVote w.fam x before (votedStage w.fam a x before r)} := by
  isi_ok [Vote.exec]
theorem Vote.authority {a x w w'} (h : (Vote.exec a x).run w = .ok ((), w')) :
    w.authz.holds a x.perm := ((ok_iff ..).1 h).1
theorem Vote.within (a x) : (Vote.exec a x).Within Effects.tables := by unfold Vote.exec; effects

/-- An already present approving account contributes zero additional approvals. -/
theorem Vote.no_double_count {a x w w'} (h : (Vote.exec a x).run w = .ok ((), w'))
    (yes : x.approve = true) :
    ∃ p r, w.fam.changes x.id = some p ∧
    (beforeVote w.fam x p).stages.find? (fun t => t.stage == x.stage) = some r ∧
    (a ∈ r.approvals →
      (votedStage w.fam a x (beforeVote w.fam x p) r).approvals = r.approvals) := by
  obtain ⟨_, p, hp, _, _, _, _, r, hr, _⟩ := (ok_iff ..).1 h
  exact ⟨p, r, hp, hr, fun m => by simp [votedStage, yes, appendUnique, m]⟩

def rollbackTarget (p : Proposal) (requested : Option Stage) := (requested.orElse (fun _ => current p)).getD .enact

def rolledBack (s : State) (d : Digest) (p : Proposal) (stage : Stage) (why : String) : State :=
  storeChange s d {p with
    status := .failed stage (.rollback why) s.height
    stages := changeFirst stage (fun r => {r with
      failure := some (.rollback why)
      completed := some (r.completed.getD s.height)}) p.stages}

def Rollback.exec (a : AccountId) (d : Digest) (requested : Option Stage) (why : String) : Prog State Unit := do
  requirePerm a ⟨"CanRollbackOracleChange", []⟩
  let w ← view
  let p ← expect (w.fam.changes d) .notFound
  require (p.status == .pending) .policy
  let target := rollbackTarget p requested
  require ((current p).all (fun active => target == active)) .policy
  setFam (rolledBack w.fam d p target why)

theorem Rollback.ok_iff (a d stage why w w') :
    (Rollback.exec a d stage why).run w = .ok ((), w') ↔ w.authz.holds a ⟨"CanRollbackOracleChange", []⟩ ∧
    ∃ p, w.fam.changes d = some p ∧ p.status = .pending ∧
      (current p).all (fun active => rollbackTarget p stage == active) ∧
      w' = {w with fam := rolledBack w.fam d p (rollbackTarget p stage) why} := by isi_ok [Rollback.exec]
theorem Rollback.authority {a d stage why w w'} (h : (Rollback.exec a d stage why).run w = .ok ((), w')) :
    w.authz.holds a ⟨"CanRollbackOracleChange", []⟩ := ((ok_iff ..).1 h).1
theorem Rollback.within (a d stage why) : (Rollback.exec a d stage why).Within Effects.tables := by
  unfold Rollback.exec; effects
theorem Rollback.terminal {a d stage why w w'} (h : (Rollback.exec a d stage why).run w = .ok ((), w')) :
    ∃ p, w'.fam.changes d = some p ∧ p.status ≠ .pending := by
  obtain ⟨_, p, _, _, _, rfl⟩ := (ok_iff ..).1 h
  simp [rolledBack, storeChange]

isi "iroha.instruction.v1::oracle::ProposeOracleChange" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for ProposeOracleChange",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_feed_registration(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn append_stage_evidence(",
           "crates/iroha_core/src/state.rs::pub(crate) fn seed_oracle_change_stages(",
           "crates/iroha_core/src/state.rs::pub(crate) fn oracle_stage_deadline("]
  model := Propose.exec
  characterization := [Propose.ok_iff]
  effects := [Propose.within]
  authority := [Propose.authority]
  invariant := [Propose.once]

isi "iroha.instruction.v1::oracle::VoteOracleChangeStage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for VoteOracleChangeStage",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_feed_registration(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn append_stage_evidence(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn start_stage_if_needed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn required_votes(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn enact_change(",
           "crates/iroha_core/src/state.rs::pub(crate) fn seed_oracle_change_stages(",
           "crates/iroha_core/src/state.rs::pub(crate) fn oracle_stage_deadline(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn current_stage(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_pending(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_terminal(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub const fn next(self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn required_votes("]
  model := Vote.exec
  characterization := [Vote.ok_iff]
  effects := [Vote.within]
  authority := [Vote.authority]
  invariant := [Vote.no_double_count]

isi "iroha.instruction.v1::oracle::RollbackOracleChange" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for RollbackOracleChange",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_terminal(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn current_stage(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_pending(&self)"]
  model := Rollback.exec
  characterization := [Rollback.ok_iff]
  effects := [Rollback.within]
  authority := [Rollback.authority]
  invariant := [Rollback.terminal]

end Iroha.Isi.Finance.Oracle
