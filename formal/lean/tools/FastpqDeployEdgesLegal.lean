import FastpqDeployEdgesTable

/-! A closed classification for explicit transfers, including both
outcomes of conditional branches and the return address written by BL.
The final BL of update has its link exactly at the slice boundary.
Its destination is named by address only. No behavior there is assumed. -/
namespace Fastpq.Security.DeployEdges
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000

inductive Service where | update | pad | compress | copy | target107c01068
  deriving DecidableEq, Repr

def Service.entry : Service → Nat
  | .update => DeployReloc.updateEntry
  | .pad => DeployHash.padEntry
  | .compress => DeployHash.compressEntry
  | .copy => DeployHash.copy
  | .target107c01068 => 0x107c01068

def external : Region → Nat → Option Service
  | .verifier, 73 | .verifier, 77 | .verifier, 81 => some .update
  | .verifier, 111 => some .pad
  | .verifier, 119 => some .compress
  | .update, 27 | .update, 64 => some .copy
  | .update, 45 | .update, 56 | .update, 72 => some .compress
  | .update, 92 => some .target107c01068
  | _, _ => none

def Text (s d : Nat) : Prop :=
  d%4 = 0 ∧ s + 0x100000000 ≤ d ∧ d+4 ≤ s + 0x117980000 ∧ d+4 ≤ 2^64
  deriving Decidable

def Local (s : Nat) (r : Region) (d : Nat) : Prop :=
  Text s d ∧ r.pc s 0 ≤ d ∧ d+4 ≤ r.pc s r.count
  deriving Decidable

def Target (s : Nat) (r : Region) (d : Nat) : Option Service → Prop
  | none => Local s r d
  | some k => Text s d ∧ d = s + k.entry ∧ (d+4 ≤ r.pc s 0 ∨ r.pc s r.count ≤ d)

instance (s : Nat) (r : Region) (d : Nat) (k : Option Service) : Decidable (Target s r d k) := by
  cases k <;> unfold Target <;> infer_instance

def Legal (s : Nat) (r : Region) (i : Nat) : Action → Prop
  | .next => i+1 < r.count
  | .ret => True
  | .jump d => Local s r d
  | .compare _ _ _ d | .cond _ d => Local s r d ∧ i+1 < r.count
  | .call d =>
    Target s r d (external r i) ∧ Text s (r.pc s (i+1)) ∧
      (i+1 < r.count ∨ (r = .update ∧ i = 92 ∧ i+1 = r.count))

instance (s : Nat) (r : Region) (i : Nat) (a : Action) : Decidable (Legal s r i a) := by
  cases a <;> unfold Legal <;> infer_instance

private theorem zero (r : Region) :
    ∀ e ∈ table r, e.site < r.count ∧ Legal 0 r e.site e.act ∧ e.act ≠ .next := by
  cases r <;> decide +kernel

variable {s : Nat} (page : s%16384 = 0) (fit : s+DeployMach.endVM ≤ 2^64)
include page fit

private theorem text_shift {d : Nat} (h : Text 0 d) : Text s (s+d) := by
  change s+0x118d08000 ≤ 2^64 at fit
  unfold Text at *
  omega

private theorem local_shift {r : Region} {d : Nat} (h : Local 0 r d) : Local s r (s+d) := by
  obtain ⟨t,l,u⟩ := h
  refine ⟨text_shift page fit t,?_⟩
  unfold Region.pc at *
  omega

private theorem target_shift {r : Region} {d : Nat} {k : Option Service}
    (h : Target 0 r d k) : Target s r (s+d) k := by
  cases k with
  | none => exact local_shift page fit h
  | some a =>
    obtain ⟨t,l,u⟩ := h
    refine ⟨text_shift page fit t,?_⟩
    unfold Region.pc at *
    omega

private theorem legal_shift {r : Region} {i : Nat} {a : Action}
    (h : Legal 0 r i a) : Legal s r i (a.shift s) := by
  cases a with
  | next | ret => exact h
  | jump _ => exact local_shift page fit h
  | cond _ _ | compare _ _ _ _ => exact ⟨local_shift page fit h.1,h.2⟩
  | call d =>
    refine ⟨target_shift page fit h.1,?_,h.2.2⟩
    simpa only [Region.pc,Nat.zero_add] using text_shift page fit h.2.1

theorem code_pc (r : Region) {i : Nat} (hi : i < r.count) :
    Local s r (r.pc s i) := by
  have f : s+0x118d08000 ≤ 2^64 := fit
  cases r <;> simp only [Region.count,Local,Text,Region.pc,Region.start,
    DeployReloc.entry,DeployReloc.updateEntry] at * <;> omega

theorem table_legal (r : Region) {e : Edge} (h : e ∈ (table r).map (Edge.shift s)) :
    e.site < r.count ∧ Legal s r e.site e.act ∧ e.act ≠ .next := by
  obtain ⟨a,ha,rfl⟩ := List.mem_map.mp h
  obtain ⟨b,l,n⟩ := zero r a ha
  refine ⟨b,legal_shift page fit l,?_⟩
  change a.act.shift s ≠ .next
  cases he : a.act <;> simp [Action.shift]
  exact n he

#print axioms code_pc
#print axioms table_legal
end Fastpq.Security.DeployEdges
