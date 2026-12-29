import TraceGame

/-! Count over the restricted uniform alphabet, without treating aborts as retries. -/
namespace Guarded
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open RoundCount (over)
open GateRows (Rows)
open WireGame (Plan)
open scoped Classical

theorem sumSub {A : Type} {s l : List A} (sub : s.Sublist l)
    (f g : A → Nat) (h : ∀ x, f x ≤ g x) : over f s ≤ over g l := by
  induction sub with
  | slnil => exact Nat.le_refl _
  | cons a _ ih => rw [over]; exact Nat.le_trans ih (Nat.le_add_left _ _)
  | cons_cons a _ ih => rw [over, over]; exact Nat.add_le_add (h a) ih

theorem flat {A B : Type} {s l : List A} (sub : s.Sublist l)
    (f g : A → List B) (h : ∀ x, (f x).Sublist (g x)) :
    (s.flatMap f).Sublist (l.flatMap g) := by
  induction sub with
  | slnil => exact List.Sublist.refl _
  | cons a _ ih =>
    rw [List.flatMap_cons]
    exact List.Sublist.trans ih (List.sublist_append_right _ _)
  | cons_cons a _ ih =>
    rw [List.flatMap_cons, List.flatMap_cons]
    exact List.Sublist.append (h a) ih

variable {K : Type} [Field K] (d : Alphabet K) {w n : Nat}
noncomputable def coins := (d.elems.erase 0).erase 1
theorem coinsSub : (coins d).Sublist d.elems :=
  List.Sublist.trans List.erase_sublist List.erase_sublist

theorem coinsSize : (coins d).length = q d - 2 := by
  have h : (1 : K) ∈ d.elems.erase 0 :=
    (List.mem_erase_of_ne (Ne.symm Field.zero_ne_one)).mpr (d.all 1)
  rw [coins,List.length_erase_of_mem h,List.length_erase_of_mem (d.all 0),q]
  omega

noncomputable def cube : (m : Nat) → List (Vec K m)
| 0 => [PUnit.unit]
| m+1 => (cube m).flatMap (fun t => (coins d).map (fun x => (x,t)))

theorem sub (m : Nat) : (cube d m).Sublist (grid d m) := by
  induction m with
  | zero => exact List.Sublist.refl _
  | succ m ih =>
    rw [cube, grid]
    exact flat ih _ _ (fun _ => List.Sublist.map _ (coinsSub d))

theorem size (m : Nat) : (cube d m).length = (q d-2)^m := by
  induction m with
  | zero => rfl
  | succ m ih =>
    have sz (l : List (Vec K m)) :
        (l.flatMap (fun t => (coins d).map (fun x => (x,t)))).length =
        l.length * (q d-2) := by
      induction l with
      | nil => simp
      | cons a s rec =>
        rw [List.flatMap_cons,List.length_append,List.length_map,rec,List.length_cons,
          Nat.succ_mul,Nat.add_comm,coinsSize]
    rw [Nat.pow_succ,← ih,cube]
    exact sz _

noncomputable def wins : (m : Nat) → Plan K w m → K → Nat
| 0, .finish l, z =>
  (cube d w).countP (fun r => decide
    (JointQuery.equation w (WireGame.shifted l z) l.actual l.claimed r))
| m+1, .ask p rest, _ =>
    over (fun x => wins m (rest x) (RankTwo.Rows.horner x p)) (coins d)

theorem winsSub (m : Nat) (plan : Plan K w m) (z : K) :
    wins d m plan z ≤ WireGame.wins d m plan z := by
  induction plan generalizing z with
  | finish l =>
    rw [wins, WireGame.wins, JointQuery.matchesAt]
    exact List.Sublist.countP_le (sub d w)
  | ask p rest ih =>
    rw [wins, WireGame.wins]
    exact sumSub (coinsSub d) _ _ (fun x => ih x _)

noncomputable def total (rows : Rows K n) (plan : TraceGame.Session K n w) :=
  over (fun t => over (fun b => wins d n (plan t b) (TraceGame.residual rows t b))
     (cube d n)) (coins d)

theorem full (rows : Rows K 15) (plan : TraceGame.Session K 15 53) (i : Bits 15)
    (cap : (rows i).length ≤ 41) (bad : ∃ a ∈ rows i, a ≠ 0)
    (consistent : TraceGame.Consistent rows plan 8) (card : q d = TraceGame.order) :
    total d rows plan * q d ≤ 177 * (q d-2)^84 := by
  have h : total d rows plan ≤ TraceGame.total d rows plan :=
    sumSub (coinsSub d) _ _ (fun _ => sumSub (sub d 15) _ _ (fun _ => winsSub d _ _ _))
  apply Nat.le_trans (Nat.mul_le_mul_right _ h)
  apply Nat.le_trans (TraceGame.full d rows plan i cap bad consistent)
  rw [card]
  exact TraceGame.guards.2.1

#print axioms coinsSize
#print axioms size
#print axioms winsSub
#print axioms full
end Guarded
