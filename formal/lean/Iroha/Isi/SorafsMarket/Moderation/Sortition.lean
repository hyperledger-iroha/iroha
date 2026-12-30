import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: deterministic panel sortition -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- Committed chain prefix: block hash by one-based height. -/
structure Chain extends Block where
  hash : Nat → Option Nat

structure Sortition where
  key : Key
  jurors : List AccountId
  wait : List AccountId
  snapshot : Nat
  randomness : Nat

/-- Structural candidate conditions of `sorafs_moderation_select_panel_v1`. -/
def candidateOk (o : Opaque) (k : Key) (snap : Nat) (e : Elig) : Bool :=
  e.proofDigest != 0 && e.nullifier != 0 && e.snap == snap && o.idOk e.key.1 && o.idOk e.key.2 &&
  e.key == k && e.at_ != 0 && e.expires != 0 && e.cls != .observer

/-- Candidates in score order, ties broken by account. -/
def ranked (o : Opaque) (seed : Nat) (cs : List Elig) : List AccountId :=
  (cs.mergeSort (fun x y => decide (o.score seed x < o.score seed y) ||
    o.score seed x == o.score seed y && decide (x.juror.id ≤ y.juror.id))).map (·.juror)

structure Pick where
  jurors : List AccountId
  wait : List AccountId
  seed : Nat
  digest : Nat

/-- `sorafs_moderation_select_panel_v1`: `none` is corrupt input, `some none` a too small pool. -/
def select (o : Opaque) (a : Appeal) (rnd : Nat) (cs : List Elig) : Option (Option Pick) :=
  let seed := o.seed a.digest a.snapDigest rnd
  if decide (1 ≤ a.intake.panel ∧ a.intake.panel ≤ 128) && a.intake.quorum != 0 &&
      decide (a.intake.quorum ≤ a.intake.panel) && decide (a.intake.wait ≤ 128) &&
      decide (cs.length ≤ 1024) && cs.all (candidateOk o a.intake.key a.snapDigest) &&
      decide (cs.map (·.juror)).Nodup && decide (cs.map (·.nullifier)).Nodup then
    if cs.length < a.intake.panel then some none
    else
      let js := (ranked o seed cs).take a.intake.panel
      let ws := ((ranked o seed cs).drop a.intake.panel).take a.intake.wait
      some (some ⟨js, ws, seed, o.sortition a.snapDigest seed js ws a.intake.quorum⟩)
  else none

/-- Every indexed candidate must still have its eligibility record. -/
def State.candidates (s : State) (k : Key) : List AccountId → Option (List Elig)
  | [] => some []
  | j :: t => do
    let e ← s.eligibility k j
    let r ← s.candidates k t
    some (e :: r)

/-- Phase, deadline and anchor conditions. -/
def Sortition.ready (c : Sortition) (x : Chain) (a : AccountId) (p : Appeal) : Bool :=
  p.status == .registering && a != p.intake.appellant && decide (p.intake.registerBy < x.nowMs) &&
  decide (x.nowMs ≤ p.intake.acceptBy) && c.snapshot == p.snapDigest

def Sortition.anchored (c : Sortition) (x : Chain) (p : Appeal) : Bool :=
  p.anchor.any (fun n => decide (n.height < x.height) && x.hash n.height == some n.hash &&
    c.randomness == n.hash)

/-- The proposed roster is exactly the derived one; a short pool admits no roster. -/
def Sortition.matches (c : Sortition) : Option Pick → Bool
  | none => c.jurors.isEmpty && c.wait.isEmpty
  | some k => c.jurors == k.jurors && c.wait == k.wait && decide c.jurors.Nodup &&
    decide c.wait.Nodup && c.jurors.all (fun j => !c.wait.contains j)

/-- The appeal after sortition. -/
def Sortition.appeal (x : Chain) (a : AccountId) (c : Sortition) (p : Appeal) : Option Pick → Appeal
  | none => { p with status := .insufficient }
  | some k => { p with
      status := .awaiting
      selection := some ⟨c.randomness, k.seed, k.jurors, k.wait, k.digest, x.nowMs, a⟩ }

def Sortition.count : Option Pick → Counters → Option Counters
  | none => fun c => (inc c.failed).map (fun n => { c with failed := n })
  | some _ => fun c => (inc c.panels).map (fun n => { c with panels := n })

def Sortition.kind : Option Pick → EKind
  | none => .sortitionFailed
  | some _ => .sortition

def Sortition.exec (x : Chain) (a : AccountId) (c : Sortition) : Prog State Unit := do
  let w ← view
  require (mayManage x.toBlock w.authz a) .unauthorized
  require (w.fam.op.idOk c.key.1 && w.fam.op.idOk c.key.2) .malformed
  require (c.jurors.length ≤ 128 && c.wait.length ≤ 128) .malformed
  require (c.snapshot != 0 && c.randomness != 0) .malformed
  require (x.nowMs != 0) .policy
  let p ← expect (w.fam.appeal c.key) .notFound
  require (c.ready x a p) .policy
  require (w.fam.pinned p.snap) .policy
  let cs ← expect (w.fam.candidates c.key p.eligible) .malformed
  require (c.anchored x p) .policy
  let k ← expect (select w.fam.op p c.randomness cs) .malformed
  require (c.matches k) .policy
  let s ← expect (State.finish x.toBlock
    { w.fam with appeals := w.fam.appeals.put c.key (Sortition.appeal x a c p k) }
    (Sortition.count k) (Sortition.kind k) c.key a) .policy
  setFam s

theorem Sortition.ok_iff (x a c w w') : (Sortition.exec x a c).run w = .ok ((), w') ↔
    mayManage x.toBlock w.authz a = true ∧ w.fam.op.idOk c.key.1 = true ∧
    w.fam.op.idOk c.key.2 = true ∧ c.jurors.length ≤ 128 ∧ c.wait.length ≤ 128 ∧
    (c.snapshot != 0) = true ∧ (c.randomness != 0) = true ∧ (x.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal c.key = some p ∧ c.ready x a p = true ∧ w.fam.pinned p.snap = true ∧
    ∃ cs, w.fam.candidates c.key p.eligible = some cs ∧ c.anchored x p = true ∧
    ∃ k, select w.fam.op p c.randomness cs = some k ∧ c.matches k = true ∧
    ∃ s, State.finish x.toBlock
      { w.fam with appeals := w.fam.appeals.put c.key (Sortition.appeal x a c p k) }
      (Sortition.count k) (Sortition.kind k) c.key a = some s ∧ w' = { w with fam := s } := by
  isi_ok [Sortition.exec]

theorem Sortition.within (x a c) : (Sortition.exec x a c).Within Effects.tables := by
  unfold Sortition.exec; effects

/-- A manager other than the appellant finalizes sortition. -/
theorem Sortition.authority {x a c w w'} (h : (Sortition.exec x a c).run w = .ok ((), w')) :
    (x.height = 1 ∨ w.authz.holds a manages = true) ∧
    ∃ p, w.fam.appeal c.key = some p ∧ a ≠ p.intake.appellant := by
  obtain ⟨hm, _, _, _, _, _, _, _, p, hp, hr, _⟩ := (Sortition.ok_iff ..).1 h
  simp only [Sortition.ready, Bool.and_eq_true, bne_iff_ne, ne_eq] at hr
  exact ⟨by simpa [mayManage] using hm, p, hp, hr.1.1.1.2⟩

/-- The roster is the deterministic one: it is drawn from eligible candidates and anchored in a
committed block that is older than the executing one. -/
theorem Sortition.deterministic {x a c w w'} (h : (Sortition.exec x a c).run w = .ok ((), w'))
    {p} (hp : w.fam.appeal c.key = some p) :
    (∃ n, p.anchor = some n ∧ n.height < x.height ∧ x.hash n.height = some n.hash) ∧
    p.intake.registerBy < x.nowMs ∧ x.nowMs ≤ p.intake.acceptBy := by
  obtain ⟨_, _, _, _, _, _, _, _, q, hq, hr, _, cs, _, ha, _⟩ := (Sortition.ok_iff ..).1 h
  rw [hp] at hq; cases hq
  simp only [Sortition.ready, Bool.and_eq_true, decide_eq_true_eq] at hr
  refine ⟨?_, hr.1.1.2, hr.1.2⟩
  simp only [Sortition.anchored] at ha
  cases hn : p.anchor with
  | none => rw [hn] at ha; simp at ha
  | some n =>
    rw [hn] at ha
    simp only [Option.any_some, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at ha
    exact ⟨n, rfl, ha.1.1, ha.1.2⟩

/-- **Finding.** After the acceptance deadline no sortition succeeds, so an appeal that is still
registering can never leave that status (every other handler requires a later status). -/
theorem Sortition.late_counterexample {x a c w} {p} (hp : w.fam.appeal c.key = some p)
    (hl : p.intake.acceptBy < x.nowMs) (w' : World State) :
    (Sortition.exec x a c).run w ≠ .ok ((), w') := by
  intro h
  have := (Sortition.deterministic h hp).2.2
  omega

isi "iroha.instruction.v1::sorafs::FinalizeSorafsModerationSortition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for FinalizeSorafsModerationSortition",
    "crates/iroha_data_model/src/sorafs/moderation_ledger.rs::pub fn sorafs_moderation_select_panel_v1("]
  model := Sortition.exec
  characterization := [Sortition.ok_iff]
  effects := [Sortition.within]
  authority := [Sortition.authority]
  invariant := [Sortition.deterministic]
  property := [Sortition.late_counterexample]

end Iroha.Isi.SorafsMarket.Moderation
