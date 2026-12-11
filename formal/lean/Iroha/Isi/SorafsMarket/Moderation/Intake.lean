import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: policy activation and appeal intake -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- Counters after a policy activation, or a refusal. -/
def State.activates (b : Block) (s : State) (p : Policy) : Option Counters :=
  match s.policy with
  | none => do
    chk (p.revision == 1 && p.predecessor.isNone)
    chk s.counters.isNone
    some { updated := b.nowMs }
  | some cur => do
    let c ← s.counters
    chk (c.valid && decide (c.updated ≤ b.nowMs))
    chk (cur.policy.revision + 1 ≤ u64Max && p.revision == cur.policy.revision + 1)
    chk (p.predecessor == some cur.digest)
    some { c with updated := b.nowMs }

def SetPolicy.state (b : Block) (a : AccountId) (p : Policy) (s : State) (c : Counters) : State :=
  { s with policy := some ⟨p, s.op.policy p, b.nowMs, a⟩, counters := some c }

def SetPolicy.exec (b : Block) (a : AccountId) (p : Policy) : Prog State Unit := do
  let w ← view
  require (mayManage b w.authz a) .unauthorized
  require p.valid .malformed
  require (p.asset == w.fam.govAsset && p.escrow == w.fam.govEscrow &&
    p.slashTo == w.fam.govSlash) .policy
  require (!w.fam.op.routeEscrow p.escrow && !w.fam.op.routeEscrow p.slashTo) .policy
  require (b.nowMs != 0) .policy
  require w.fam.policyReadable .malformed
  let c ← expect (w.fam.activates b p) .policy
  let s ← expect ((SetPolicy.state b a p w.fam c).emit b .policy none a) .policy
  setFam s

theorem SetPolicy.ok_iff (b a p w w') : (SetPolicy.exec b a p).run w = .ok ((), w') ↔
    mayManage b w.authz a = true ∧ p.valid = true ∧ p.asset = w.fam.govAsset ∧
    p.escrow = w.fam.govEscrow ∧ p.slashTo = w.fam.govSlash ∧
    w.fam.op.routeEscrow p.escrow = false ∧ w.fam.op.routeEscrow p.slashTo = false ∧
    (b.nowMs != 0) = true ∧ w.fam.policyReadable = true ∧
    ∃ c, w.fam.activates b p = some c ∧
    ∃ s, (SetPolicy.state b a p w.fam c).emit b .policy none a = some s ∧
    w' = { w with fam := s } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.within (b a p) : (SetPolicy.exec b a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  have := ((SetPolicy.ok_iff ..).1 h).1
  simpa [mayManage] using this

/-- A successor policy exactly extends the active revision and digest. -/
theorem SetPolicy.revision {b a p w w' cur} (hc : w.fam.policy = some cur)
    (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    p.revision = cur.policy.revision + 1 ∧ p.predecessor = some cur.digest := by
  obtain ⟨_, _, _, _, _, _, _, _, _, c, ha, _⟩ := (SetPolicy.ok_iff ..).1 h
  simp only [State.activates, hc, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Bool.and_eq_true, beq_iff_eq] at ha
  obtain ⟨_, _, _, _, _, ⟨_, h1⟩, _, h2, _⟩ := ha
  exact ⟨h1, h2⟩

/-! ## Appeal intake -/

def Snap.valid (s : Snap) : Bool :=
  s.issuer != 0 && s.root != 0 && s.revocation != 0 && s.auditHead != 0 && s.tree != 0 &&
  s.list != 0 && s.audit != 0 && s.at_ != 0

/-- Bounds, deadlines and uniqueness against the active policy and stored records. -/
def State.admits (b : Block) (s : State) (i : Intake) (p : PolicyRec) : Bool :=
  i.policyDigest == p.digest && decide (i.panel ≤ p.policy.maxPanel) &&
  decide (i.wait ≤ p.policy.maxWait) && decide (i.exclusions.length ≤ p.policy.maxExcl) &&
  decide (b.nowMs < i.registerBy) && decide (b.nowMs ≤ i.revealBy) &&
  decide (i.revealBy - b.nowMs ≤ p.policy.maxWindow) && (s.appeals.get i.key).isNone &&
  (s.cases.get i.key).isNone && (s.outcomes.get i.key).isNone &&
  (s.deposits.get i.deposit).isNone && (s.tokens.get i.token).isNone

def State.snapshot (b : Block) (s : State) : Option Snap := do
  let p ← s.pop
  let n : Snap := { p with at_ := b.nowMs }
  chk n.valid
  some n

def fresh (b : Block) (a : AccountId) (i : Intake) (o : Opaque) (p : Policy) (n : Snap) : Appeal :=
  ⟨i, o.intake i, p, n, o.snap n, .registering, a, b.nowMs, [], none, none, [], [], none, none⟩

def Submit.state (b : Block) (a : AccountId) (i : Intake) (s : State) (p : PolicyRec) (n : Snap)
    (q : List Pending) : State :=
  { s with
    appeals := s.appeals.put i.key (fresh b a i s.op p.policy n)
    deposits := s.deposits.put i.deposit ⟨i.deposit, i.key, s.op.intake i⟩
    tokens := s.tokens.put i.token ⟨i.token, i.key, s.op.intake i⟩
    anchors := q }

def Submit.exec (b : Block) (a : AccountId) (i : Intake) : Prog State Unit := do
  let w ← view
  require (i.valid w.fam.op.idOk) .malformed
  require (i.appellant == a) .unauthorized
  require (w.ledger.account a) .notFound
  require (b.nowMs != 0) .policy
  require w.fam.policyReadable .malformed
  let p ← expect w.fam.policy .policy
  require (w.fam.admits b i p) .policy
  let n ← expect (w.fam.snapshot b) .policy
  let q ← expect (w.fam.schedule ⟨i.registerBy, i.key, w.fam.op.intake i⟩) .policy
  let s ← expect ((Submit.state b a i w.fam p n q).finish b
    (fun c => (inc c.intakes).map (fun n => { c with intakes := n })) .appeal i.key a) .policy
  setFam s

theorem Submit.ok_iff (b a i w w') : (Submit.exec b a i).run w = .ok ((), w') ↔
    i.valid w.fam.op.idOk = true ∧ i.appellant = a ∧ w.ledger.account a = true ∧
    (b.nowMs != 0) = true ∧ w.fam.policyReadable = true ∧
    ∃ p, w.fam.policy = some p ∧ w.fam.admits b i p = true ∧
    ∃ n, w.fam.snapshot b = some n ∧
    ∃ q, w.fam.schedule ⟨i.registerBy, i.key, w.fam.op.intake i⟩ = some q ∧
    ∃ s, (Submit.state b a i w.fam p n q).finish b
      (fun c => (inc c.intakes).map (fun n => { c with intakes := n })) .appeal i.key a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [Submit.exec]

theorem Submit.within (b a i) : (Submit.exec b a i).Within Effects.tables := by
  unfold Submit.exec; effects

theorem Submit.authority {b a i w w'} (h : (Submit.exec b a i).run w = .ok ((), w')) :
    i.appellant = a ∧ w.ledger.account a = true := by
  obtain ⟨_, h1, h2, _⟩ := (Submit.ok_iff ..).1 h
  exact ⟨h1, h2⟩

/-- A case round, a deposit lock and a proof token are each consumed once. -/
theorem Submit.once {b a i w w'} (h : (Submit.exec b a i).run w = .ok ((), w')) :
    w.fam.appeals.get i.key = none ∧ w.fam.deposits.get i.deposit = none ∧
    w.fam.tokens.get i.token = none ∧ (w'.fam.appeals.get i.key).isSome = true ∧
    (w'.fam.deposits.get i.deposit).isSome = true ∧
    (w'.fam.tokens.get i.token).isSome = true := by
  obtain ⟨_, _, _, _, _, p, _, ha, n, _, q, _, s, hs, rfl⟩ := (Submit.ok_iff ..).1 h
  simp only [State.admits, Bool.and_eq_true, Option.isNone_iff_eq_none] at ha
  obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
  refine ⟨ha.1.1.1.1.2, ha.1.2, ha.2, ?_, ?_, ?_⟩ <;> simp [Submit.state]

isi "iroha.instruction.v1::sorafs::SetSorafsModerationPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for SetSorafsModerationPolicy",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn require_manage_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn status_for_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn emit_moderation_ledger_event(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_policy_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_status_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_event_journal_head_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn ensure_no_event_after_head(",
    "crates/iroha_data_model/src/sorafs/moderation_ledger.rs::impl ModerationLedgerPolicyV1 {"]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision]

isi "iroha.instruction.v1::sorafs::SubmitSorafsModerationAppeal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for SubmitSorafsModerationAppeal",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn active_pop_snapshot(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn insert_sortition_anchor_schedule_entry(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn validate_sortition_anchor_schedule(",
    "crates/iroha_data_model/src/sorafs/moderation_ledger.rs::impl ModerationAppealIntakeV1 {"]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.authority]
  invariant := [Submit.once]

end Iroha.Isi.SorafsMarket.Moderation
