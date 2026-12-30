import Iroha.Isi.Registry.ControllerAuthority
import Iroha.Isi.Registry.MetadataCommon

/-! The candidate policy constructed by the three controller ISIs before graph validation,
identity rekeying, state persistence and role changes. Signatories are the ordered entries
of the decoded Rust BTreeMap, and subject identity is the canonical AccountId. The proof
tracks the reachability check at this stage without equating it with a successful rekey. -/

namespace Iroha.Isi.Registry.ControllerPolicy
open Metadata (checks checks_ok checks_within)

abbrev Members := List (AccountId × UInt8)

structure Spec where
  members : Members
  quorum : Nat
  ttl : UInt64
  deriving DecidableEq

inductive Edit where
  | add (key : AccountId)
  | remove (key : AccountId)
  | threshold (requested : UInt16) (nonzero : requested.toNat ≠ 0)

def weight (m : Members) : Nat := (m.map (fun e => e.2.toNat)).sum

/-- Normalize iteration order to the abstract AccountId order after insertion. -/
def insert (m : Members) (a : AccountId) : Members :=
  ((a,1) :: m).mergeSort (fun x y => x.1.id ≤ y.1.id)

def without (m : Members) (a : AccountId) := m.filter (fun row => row.1 != a)

def next (e : Edit) (s : Spec) : Spec :=
  match e with
  | .add a => {s with members := insert s.members a}
  | .remove a =>
    let m := without s.members a
    let n := weight m
    {s with members := m, quorum := if 0 < n && n < s.quorum then n else s.quorum}
  | .threshold q _ => {s with quorum := q.toNat}

def guards (e : Edit) (s : Spec) : Metadata.Guards :=
  (match e with
   | .add a => [(!s.members.any (fun row => row.1 == a), Err.alreadyExists)]
   | .remove a => [(s.members.any (fun row => row.1 == a), .notFound)]
   | .threshold .. => []) ++
   [(decide ((next e s).quorum ≤ weight (next e s).members), .policy)]

def candidate (e : Edit) : Prog Spec Unit := Metadata.update (guards e ·.fam) (next e ·.fam)

theorem candidate_ok (e : Edit) (w w' : World Spec) :
    (candidate e).run w = .ok ((),w') ↔
      (∀ g ∈ guards e w.fam, g.1 = true) ∧ w' = {w with fam := next e w.fam} :=
  Metadata.update_ok .. 

theorem within (e : Edit) : (candidate e).Within Effects.tables := Metadata.update_within _ _

/-- The positive quorum represented by a decoded NonZeroU16 fits the resulting weights.
The TTL is left intact by every edit. -/
theorem reachable_quorum {e w w'} (h : (candidate e).run w = .ok ((),w'))
    (old : 0 < w.fam.quorum) :
    0 < w'.fam.quorum ∧ w'.fam.quorum ≤ weight w'.fam.members ∧ w'.fam.ttl = w.fam.ttl := by
  obtain ⟨gs,rfl⟩ := (candidate_ok ..).1 h
  have hs := gs (decide ((next e w.fam).quorum ≤ weight (next e w.fam).members), .policy)
      (by simp [guards])
  refine ⟨?_, of_decide_eq_true hs, ?_⟩
  · cases e with
    | add _ => exact old
    | threshold _ nz => simp [next]; omega
    | remove a =>
      simp only [next, Bool.and_eq_true, decide_eq_true_eq]
      split <;> omega
  · cases e <;> rfl

theorem last_signer_cannot_be_removed {a w w'} (positive : 0 < w.fam.quorum)
    (last : without w.fam.members a = []) :
    (candidate (.remove a)).run w ≠ .ok ((),w') := by
  intro h
  have hz := (reachable_quorum h positive).2.1
  obtain ⟨_,rfl⟩ := (candidate_ok ..).1 h
  simp [next, last, weight] at hz
  omega

theorem removing_lowers_only_to_available {a w w'} (h : (candidate (.remove a)).run w = .ok ((),w'))
    (positive : 0 < w.fam.quorum) :
    w'.fam.quorum = min w.fam.quorum (weight w'.fam.members) := by
  have bound := (reachable_quorum h positive).2.1
  obtain ⟨_,rfl⟩ := (candidate_ok ..).1 h
  simp only [next, Bool.and_eq_true, decide_eq_true_eq] at *
  by_cases small : 0 < weight (without w.fam.members a) ∧ weight (without w.fam.members a) < w.fam.quorum
  · simp [small, Nat.min_eq_right (Nat.le_of_lt small.2)]
  · simp [small] at bound ⊢
    exact (Nat.min_eq_left bound).symm

inductive Step : World Spec → World Spec → Prop where
  | edit {e w w'} : (candidate e).run w = .ok ((),w') → Step w w'

theorem reachable {w w'} (h : Metadata.Reach Step w w') (positive : 0 < w.fam.quorum)
    (base : w.fam.quorum ≤ weight w.fam.members) :
    0 < w'.fam.quorum ∧ w'.fam.quorum ≤ weight w'.fam.members ∧ w'.fam.ttl = w.fam.ttl := by
  induction h with
  | refl => exact ⟨positive,base,rfl⟩
  | next _ step ih =>
    cases step with
    | edit h =>
      obtain ⟨hp,hq,ht⟩ := reachable_quorum h ih.1
      exact ⟨hp,hq,ht.trans ih.2.2⟩

end Iroha.Isi.Registry.ControllerPolicy
