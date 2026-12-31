import FastpqDeployDalekFlowOps
import FastpqDeployDalekSquare

/-! Equality through the arithmetic loop uses the register equation
for each round. It requires no limb bounds and allows arbitrary carry,
scratch registers, vectors and flags on entry. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

variable {a b : T} {s t u v : State} {x y z i : Nat}

open DeployDalekCalls (repeatBody body)
open DeployDalekLoop (Frame)
open DeployDalekSquare (limbs)

private theorem checkedBody (s : State) (b : Bool) :
    (s.check b).g.size = s.g.size ∧ (s.check b).x 9 = s.x 9 ∧ limbs (s.check b) = limbs s :=
  ⟨rfl,rfl,rfl⟩

theorem rounds (s t : State) (n : Nat) (l : s.g.size = 32) (r : t.g.size = 32)
    (factor : s.x 9 = t.x 9) (input : limbs s = limbs t) :
    limbs (repeatBody n s) = limbs (repeatBody n t) := by
  induction n generalizing s t with
  | zero => exact input
  | succ n ih =>
    have p := DeployDalekSquare.invariant s
    have q := DeployDalekSquare.invariant t
    have eq : limbs (body s) = limbs (body t) := by
      rw [DeployDalekSquare.executed s l,DeployDalekSquare.executed t r,factor,input]
    let u := body s
    let v := body t
    let x := u.z == (n == 0)
    let y := v.z == (n == 0)
    have c := checkedBody u x
    have d := checkedBody v y
    change limbs (repeatBody n (u.check x)) = limbs (repeatBody n (v.check y))
    exact ih _ _ (c.1.trans (p.1.trans l)) (d.1.trans (q.1.trans r))
      (c.2.1.trans (p.2.trans (factor.trans (q.2.symm.trans d.2.1.symm))))
      (c.2.2.trans (eq.trans d.2.2.symm))

theorem frozen (s : State) (n : Nat) (l : s.g.size = 32) (count : s.x 1%half = n) :
    Frame s (repeatBody n s) := by
  cases n with
  | zero => exact Frame.id s
  | succ n => exact (DeployDalekLoop.executed s _ l count (by omega)).2.frame

theorem pattern :
    low < unit^21 ∧ (List.range 21).all (fun i =>
      DeployDalekAbstract.slot low i == (if 9 ≤ i ∧ i ≤ 14 then 1 else 0)) = true := by
  decide +kernel

theorem lowerCode (a : T) (i : Nat) :
    (result a).raw i =
      if i = 8 ∨ 21 ≤ i then a.raw i else if 9 ≤ i ∧ i ≤ 14 then 1 else 0 := by
  have h : a.raw 8 < unit := Nat.mod_lt _ (by decide)
  unfold result
  rw [assigned _ _ _ _ h]
  by_cases k : 8 = i
  · subst i;rfl
  simp only [k,↓reduceIte,T.raw,DeployDalekAbstract.slot_patch _ _ _ _ _ pattern.1,
    Nat.not_lt_zero,false_or,Nat.zero_add,Nat.sub_zero]
  by_cases high : 21 ≤ i
  · simp only [high,or_true,↓reduceIte]
  have l := List.all_eq_true.mp pattern.2 i (List.mem_range.mpr (by omega))
  simp only [high,or_false,Ne.symm k,↓reduceIte]
  exact beq_iff_eq.mp l

theorem Rel.inputs (m : Rel a s t) (h : need.all (fun i => a.r i) = true) :
    s.x 9 = t.x 9 ∧ limbs s = limbs t := by
  have clean (i : Nat) (hi : i < 32) (mem : i ∈ need) :=
    m.clean i hi (List.all_eq_true.mp h i mem)
  refine ⟨clean 9 (by decide) (by decide),?_⟩
  simp only [limbs,DeployDalekSquare.input,DeployDalekSquare.view,
    clean 10 (by decide) (by decide),clean 11 (by decide) (by decide),
    clean 12 (by decide) (by decide),clean 13 (by decide) (by decide),clean 14 (by decide) (by decide)]

theorem outputs (eq : limbs u = limbs v) (nine : u.x 9 = v.x 9)
    (i : Nat) (range : 9 ≤ i ∧ i ≤ 14) : u.raw i = v.raw i := by
  simp only [limbs,DeployDalekSquare.input,DeployDalekSquare.view,StrictField.Limbs.mk.injEq] at eq
  have cases : i = 9 ∨ i = 10 ∨ i = 11 ∨ i = 12 ∨ i = 13 ∨ i = 14 := by omega
  rcases cases with rfl|rfl|rfl|rfl|rfl|rfl
  · exact nine
  · exact eq.2.2.1
  · exact eq.2.2.2.1
  · exact eq.2.1
  · exact eq.1
  · exact eq.2.2.2.2

theorem Rel.exit (m : Rel a s t) (l : Frame s u) (r : Frame t v)
    (nine : s.x 9 = t.x 9) (eq : limbs u = limbs v) : Rel (result a) u v := by
  have left := l.2.2.2.2
  have right := r.2.2.2.2
  have nine' : u.x 9 = v.x 9 :=
    (left 9 (by decide)).trans (nine.trans (right 9 (by decide)).symm)
  refine ⟨l.1.trans m.sg,r.1.trans m.tg,?_,?_,?_,?_,?_,?_,?_⟩
  · rw [l.2.2.2.1,m.sq]
  · rw [r.2.2.2.1,m.tq]
  · intro i hi
    rw [lowerCode]
    split
    · rename_i h
      rw [left _ (by omega),right _ (by omega)]
      exact m.regs _ hi
    split
    · rename_i h
      exact Agree.labelled true (fun _ => outputs eq nine' i h)
    · exact Agree.free _ _
  · intro i hi j
    rw [State.v,State.v,l.2.2.2.1,r.2.2.2.1]
    exact m.vecs _ hi j
  · intro h;cases h
  · rw [l.2.2.1,r.2.2.1];exact m.mem
  · rw [l.2.2.1,r.2.2.1];exact m.cells

theorem Rel.loop (m : Rel a s t) (n : Nat) (c : s.x 1%half = n) (d : t.x 1%half = n)
    (h : need.all (fun i => a.r i) = true) :
    Rel (result a) (repeatBody n s) (repeatBody n t) := by
  obtain ⟨nine,e⟩ := m.inputs h
  exact m.exit (frozen s n m.sg c) (frozen t n m.tg d) nine (rounds s t n m.sg m.tg nine e)

#print axioms rounds
#print axioms lowerCode
#print axioms Rel.loop
end Fastpq.Security.DeployDalekFlow
