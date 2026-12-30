import FastpqGuardPowerLeaves
import FastpqGuardPowerDecode
import FastpqGuardPowerFrame

/-! Relate the field program to the concrete stack. No cell is assumed
initialized except the input. The nested spills, the gap above the last
scratch cell, the saved pairs and the caller buffers are disjoint. -/
namespace Fastpq.Security.GuardPowerBytes
open StrictField (Fp)
open GuardSave (Bank)
open WideStack (Stack get)
open GuardPower (Frame input output)
open GuardPre (read write bytes)
set_option maxHeartbeats 500000

structure Area where
  base : Nat
  src : Nat
  dst : Nat
  room : 16 ≤ base
  srcAbove : base+496 ≤ src
  dstAbove : base+496 ≤ dst
  apart : src+40 ≤ dst ∨ dst+40 ≤ src
  srcEnd : src+40 ≤ 2^64
  dstEnd : dst+40 ≤ 2^64

def Local (i : Nat) := i%40 = 0 ∧ i+40 ≤ 448
def Writable (i : Nat) := Local i ∨ i = output
def Cell (i : Nat) := Local i ∨ i = input ∨ i = output

theorem Writable.cell {i} (w : Writable i) : Cell i :=
  w.elim Or.inl (fun h => .inr (.inr h))

def addr (a : Area) := GuardPowerDecode.denote a.base a.src a.dst

theorem here (a : Area) {i} (h : Local i) : addr a i = a.base+i :=
  GuardPowerDecode.stack_denote h.2 ..

@[simp] theorem src (a : Area) : addr a input = a.src := rfl
@[simp] theorem dst (a : Area) : addr a output = a.dst := rfl

theorem range (a : Area) {i} (h : Cell i) :
    a.base ≤ addr a i ∧ addr a i + 40 ≤ 2^64 := by
  have := a.srcAbove
  have := a.dstAbove
  have := a.srcEnd
  have := a.dstEnd
  rcases h with l|rfl|rfl
  · rw [here a l]
    have := l.2
    omega
  · rw [src]; omega
  · rw [dst]; omega

theorem separate (a : Area) {i j} (li : Cell i) (lj : Cell j) (ne : i ≠ j) :
    addr a i+40 ≤ addr a j ∨ addr a j+40 ≤ addr a i := by
  have := a.srcAbove
  have := a.dstAbove
  have := a.apart
  rcases li with l|rfl|rfl <;> rcases lj with k|rfl|rfl <;>
    first | contradiction | skip
  all_goals
    try rw [here a l]; unfold Local at l
    try rw [here a k]; unfold Local at k
    try simp only [src,dst]
    all_goals omega

theorem repr {n : Nat} (h : n < 2^64) : n.toUInt64.toNat = n := by
  rw [Nat.toUInt64, UInt64.toNat_ofNat', Nat.mod_eq_of_lt h]

theorem bounded (a : Area) {i} (h : Cell i) : (addr a i).toUInt64.toNat = addr a i :=
  repr (by have := (range a h).2; omega)

def Matches (a : Area) (f : Frame Fp) (s : Stack) : Prop :=
  ∀ i, Cell i → ∀ x, f.slot i = some x → get s (addr a i) 40 = bytes x

variable {a : Area} {f : Frame Fp} {s t u : Stack}

theorem Matches.readAt (m : Matches a f s) {i x} (c : Cell i) (v : f.slot i = some x) :
    read s (addr a i) = some x := by rw [GuardPre.read,m i c x v,GuardPre.roundtrip]

theorem Matches.put (m : Matches a f s) {i} (c : Cell i) (x : Fp) :
    Matches a (GuardPower.put f i x) (write s (addr a i) x) := by
  intro j cj y hy
  by_cases e : j = i
  · subst j
    simp [GuardPower.put] at hy
    subst y
    exact GuardRootFrame.raw ..
  simp [GuardPower.put,e] at hy
  rw [GuardRootFrame.across_write _ _ _ _ (separate a cj c e)]
  exact m j cj y hy

theorem Matches.spill (m : Matches a f s) (r : Bank) :
    Matches a f (GuardLeafFrame.save s a.base r) := by
  intro j cj y hy
  rw [GuardLeafFrame.outside _ _ _ _ _ a.room (.inr (range a cj).1)]
  exact m j cj y hy

def Fixed (a : Area) (s t : Stack) :=
  ∀ i, i < a.base-16 ∨ (a.base+440 ≤ i ∧ (i < a.dst ∨ a.dst+40 ≤ i)) → t i = s i

theorem Fixed.trans (h : Fixed a s t) (k : Fixed a t u) : Fixed a s u :=
  fun i hi => (k i hi).trans (h i hi)

theorem spill (a : Area) (s : Stack) (r : Bank) : Fixed a s (GuardLeafFrame.save s a.base r) :=
  fun i hi => GuardLeafFrame.outside_byte _ _ _ _ a.room (by omega)

theorem store (a : Area) (s : Stack) {j} (w : Writable j) (x : Fp) :
    Fixed a s (write s (addr a j) x) := by
  intro i hi
  apply GuardPowerLeaves.outside
  rcases w with l|rfl
  · rw [here a l]; unfold Local at l; omega
  · rw [dst]; have := a.dstAbove; omega

def start (x : Fp) := GuardPower.put ⟨fun _ => none⟩ input x

theorem initial {x : Fp} (r : Bank) (h : get s a.src 40 = bytes x) :
    Matches a (start x) (GuardPowerFrame.save s a.base r) := by
  intro i _ y hy
  by_cases e : i = input
  · subst i
    simp [start,GuardPower.put] at hy
    subst y
    rw [src,← h]
    have eq : ∀ k, GuardPowerFrame.save s a.base r (a.src+k) = s (a.src+k) :=
      fun k => GuardPowerFrame.outside _ _ _ _ (.inr (by have := a.srcAbove;omega))
    apply List.map_congr_left; exact fun k _ => eq k
  · simp [start,GuardPower.put,e] at hy

#print axioms separate
#print axioms Matches.put
#print axioms initial
end Fastpq.Security.GuardPowerBytes
