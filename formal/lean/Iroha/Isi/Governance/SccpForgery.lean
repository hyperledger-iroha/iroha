import Iroha.Isi.Governance.Common

/-! `SubmitSccpForgeryEvidenceV1`: one direct signed report of a forged finality certificate
(`forgery.rs`, `forgery/execution.rs`). Signature and anchor-witness verification are opaque; the
generation window, liability, the mismatch rules, offence selection and duplicates are explicit. -/

namespace Iroha.Isi.Governance.Sccp.Forgery

/-- A retained committee generation; a member is `(lane, validator)` or unslashable. -/
structure Generation where
  start : Nat
  stop : Option Nat
  root : Nat
  members : List (Option (Nat × Nat))
  /-- `is_well_formed`, and `is_liable` at the current clock. -/
  wellFormed : Bool
  liable : Bool

structure Evidence where
  tag : Nat
  /-- A parsed, active header of this network. -/
  header : Bool
  generation : Nat
  root : Nat
  height : Nat
  block : Nat
  result : Nat
  /-- Signer indices of the certificate. -/
  signers : List Nat

inductive Rule where | e1 | e2 | e3 | e4
  deriving DecidableEq

structure State where
  height : Nat
  params : Bool
  /-- Exact direct signed evidence still bound to the input. -/
  direct : Option Nat
  /-- The executing block extends the original parent and its liability clock. -/
  parent : Bool
  current : Nat
  generations : Nat → Option Generation
  /-- `(generation, lane, validator) ↦ evidence`. -/
  offences : Nat × Nat × Nat → Option Nat
  maximum : Option Nat
  evidence : Nat → Option Nat
  /-- The original anchor `(block, result)` of a height, through a witness when required. -/
  anchor : Nat → Option (Nat × Nat)

structure Crypto where
  signed : Generation → Evidence → Bool
  evidenceId : Evidence → List Nat → Nat

/-- `first_mismatch`: the exact rule, or no evidence. -/
def mismatch (s : State) (g : Generation) (e : Evidence) : Option Rule :=
  if e.height < g.start ∨ g.stop.any (fun x => decide (x < e.height)) then some .e1
  else if s.height ≤ e.height then some .e2
  else match s.anchor e.height with
    | none => none
    | some (b, r) => if e.block ≠ b then some .e3 else if e.result ≠ r then some .e4 else none

/-- The slashable member behind a signer index. -/
def member (g : Generation) (i : Nat) : Option (Nat × Nat) := (g.members[i]?).getD none

/-- `new_signers`: signers with a member not yet recorded for this generation, each member once. -/
def newMembers (s : State) (e : Evidence) (g : Generation) : List (Nat × Nat) :=
  ((e.signers.filterMap (member g)).eraseDups).filter fun m => (s.offences (e.generation, m.1, m.2)).isNone

/-- `is_duplicate`. -/
def duplicate (s : State) (e : Evidence) (new : List (Nat × Nat)) : Bool :=
  new.isEmpty && s.maximum.any (fun m => decide (e.generation ≤ m))

def checks (c : Crypto) (e : Evidence) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let g := s.generations e.generation
  let d := g.getD ⟨0, none, 0, [], false, false⟩
  [(s.direct == some e.tag, .unauthorized), (s.params, .notFound), (e.header, .malformed), (s.parent, .policy),
   (g.isSome, .notFound), (e.root == d.root, .verification), (d.wellFormed, .malformed), (d.liable, .policy),
   (e.signers.all (fun i => decide (i < d.members.length)), .malformed), (c.signed d e, .verification),
   ((mismatch s d e).isSome, .policy), (!duplicate s e (newMembers s e d), .alreadyExists),
   ((s.evidence (c.evidenceId e e.signers)).isNone, .alreadyExists)]

def record (g : Nat) (id : Nat) : List (Nat × Nat) → (Nat × Nat × Nat → Option Nat) → Nat × Nat × Nat → Option Nat
  | [], f => f
  | m :: ms, f => record g id ms (put f (g, m.1, m.2) (some id))

def after (c : Crypto) (e : Evidence) (s : State) : State :=
  let d := (s.generations e.generation).getD ⟨0, none, 0, [], false, false⟩
  let id := c.evidenceId e e.signers
  { s with
    direct := none
    offences := record e.generation id (newMembers s e d) s.offences
    maximum := some (max (s.maximum.getD 0) e.generation)
    evidence := put s.evidence id (some s.height) }

def exec (c : Crypto) (_who : AccountId) (e : Evidence) : Prog State Unit :=
  writes (checks c e) (fun w => after c e w.fam)

theorem ok_iff (c : Crypto) (who : AccountId) (e : Evidence) (w w' : World State) :
    (exec c who e).run w = .ok ((), w') ↔
      (∀ g ∈ checks c e w, g.1 = true) ∧ w' = { w with fam := after c e w.fam } := writes_ok ..

theorem within (c : Crypto) (who : AccountId) (e : Evidence) : (exec c who e).Within Effects.tables :=
  writes_within _ _

/-- The report is the one direct signed instruction of its input, and it proves a mismatch of a
certificate really signed by a liable generation. -/
theorem authority {c who e w w'} (h : (exec c who e).run w = .ok ((), w')) : w.fam.direct = some e.tag ∧
    w'.fam.direct = none ∧ ∃ g r, w.fam.generations e.generation = some g ∧ g.liable = true ∧ c.signed g e = true ∧
      mismatch w.fam g e = some r := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.direct == some e.tag, .unauthorized) (by simp [checks])
  have h₂ := hc ((w.fam.generations e.generation).isSome, .notFound) (by simp [checks])
  obtain ⟨g, hg⟩ := Option.isSome_iff_exists.1 h₂
  have h₃ := hc (g.liable, .policy) (by simp [checks, hg])
  have h₄ := hc (c.signed g e, .verification) (by simp [checks, hg])
  have h₅ := hc ((mismatch w.fam g e).isSome, .policy) (by simp [checks, hg])
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 h₅
  exact ⟨by simpa using h₁, rfl, g, r, hg, h₃, h₄, hr⟩

theorem record_keeps (g id : Nat) (ms : List (Nat × Nat)) (f : Nat × Nat × Nat → Option Nat) (k : Nat × Nat × Nat)
    (x : Nat) (hm : ∀ m ∈ ms, f (g, m.1, m.2) = none) (hk : f k = some x) : record g id ms f k = some x := by
  induction ms generalizing f with
  | nil => exact hk
  | cons m ms ih =>
    have hne : k ≠ (g, m.1, m.2) := fun he => by rw [he, hm m List.mem_cons_self] at hk; cases hk
    by_cases hd : m ∈ ms
    · -- a later duplicate would rewrite the same fresh key
      have : ∀ (ns : List (Nat × Nat)) (f : Nat × Nat × Nat → Option Nat), f k = some x →
          (∀ n ∈ ns, k ≠ (g, n.1, n.2)) → record g id ns f k = some x := by
        intro ns
        induction ns with
        | nil => intro f hf _; exact hf
        | cons n ns ih' =>
          intro f hf hn
          exact ih' _ (by rw [put_ne _ _ (hn n List.mem_cons_self)]; exact hf)
            (fun n' hn' => hn n' (List.mem_cons_of_mem _ hn'))
      refine this ms _ (by rw [put_ne _ _ hne]; exact hk) (fun n hn he => ?_)
      rw [he, hm n (List.mem_cons_of_mem _ hn)] at hk; cases hk
    · refine ih _ (fun n hn => ?_) (by rw [put_ne _ _ hne]; exact hk)
      have : (g, n.1, n.2) ≠ (g, m.1, m.2) := fun he => hd (by
        have : n = m := by
          simp only [Prod.mk.injEq, true_and] at he
          exact Prod.ext he.1 he.2
        rw [← this]; exact hn)
      rw [put_ne _ _ this]; exact hm n (List.mem_cons_of_mem _ hn)

/-- Offences are permanent, the recorded maximum only rises, and evidence is never overwritten: one
member is attributed at most once per generation. -/
theorem permanent {c who e w w'} (h : (exec c who e).run w = .ok ((), w')) :
    (∀ k x, w.fam.offences k = some x → w'.fam.offences k = some x) ∧
    (∃ m, w'.fam.maximum = some m ∧ e.generation ≤ m ∧ ∀ o, w.fam.maximum = some o → o ≤ m) ∧
    (∀ i x, w.fam.evidence i = some x → w'.fam.evidence i = some x) := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hn := hc ((w.fam.evidence (c.evidenceId e e.signers)).isNone, .alreadyExists) (by simp [checks])
  refine ⟨fun k x hk => ?_, ⟨_, rfl, Nat.le_max_right _ _, fun o ho => by rw [ho]; exact Nat.le_max_left _ _⟩,
    fun i x hi => ?_⟩
  · refine record_keeps _ _ _ _ _ _ (fun m hm => ?_) hk
    simp only [newMembers, List.mem_filter, Option.isNone_iff_eq_none] at hm
    exact hm.2
  · have hne : i ≠ c.evidenceId e e.signers := fun he => by
      rw [he] at hi; simp [hi] at hn
    simp only [after, put_ne _ _ hne]; exact hi

inductive Reachable (c : Crypto) (start : World State) : World State → Prop
  | start : Reachable c start start
  | step {who e} : Reachable c start w → (exec c who e).run w = .ok ((), w') → Reachable c start w'
  /-- New blocks and inputs; the offence ledger and the evidence are kept. -/
  | other : Reachable c start w → w'.fam.offences = w.fam.offences → w'.fam.evidence = w.fam.evidence →
      w'.fam.maximum = w.fam.maximum → Reachable c start w'

theorem reachable_permanent {c start w} (h : Reachable c start w) (k : Nat × Nat × Nat) (x : Nat)
    (hx : start.fam.offences k = some x) : w.fam.offences k = some x := by
  induction h with
  | start => exact hx
  | step _ hs ih => exact (permanent hs).1 k x ih
  | other _ ho _ _ ih => rw [ho]; exact ih

isi "iroha.instruction.v1::sccp::SubmitSccpForgeryEvidenceV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::impl Execute for SubmitSccpForgeryEvidenceV1", "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution.rs::pub fn execute_forgery(", "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution.rs::fn prepare_execution(", "crates/iroha_core/src/smartcontracts/isi/sccp/forgery.rs::fn first_mismatch(", "crates/iroha_core/src/smartcontracts/isi/sccp/forgery.rs::fn new_signers(", "crates/iroha_core/src/smartcontracts/isi/sccp/forgery.rs::fn generation_for_claim<'a>(", "crates/iroha_core/src/state/sccp_forgery_entrypoint.rs::pub(crate) fn consume_direct_sccp_forgery("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [permanent]

end Iroha.Isi.Governance.Sccp.Forgery
