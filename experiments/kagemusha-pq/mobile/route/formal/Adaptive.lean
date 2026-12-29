import Reconstruct

/-!
An ideal finite counting experiment. The sender may adapt to every past
draw, but its next polynomial is fixed before the current draw. The final
check uses the true folded tensor entry. No hash or oracle is modeled.
-/
namespace Route
open Lean.Grind Gap
open scoped Classical
variable {E J : Type} [Field E]

def charge : List (Axis J E) → Nat
  | [] => 0
  | a :: rest => 2*(a.K-1) + charge rest

/-- The history is newest first. Each branch enumerates all possible
next coordinates from the full sample list, before any rejection. -/
noncomputable def accepted (js : List J) (s : List E) (send : List E → Polynomial E) :
    List (Axis J E) → List E → Data E → (J → E) → E → Nat
  | [], _, d, c, incoming => if incoming = d [] * sum js c then 1 else 0
  | a :: rest, history, d, c, incoming =>
    let p := send history
    if 0 < a.K ∧ below p (2*(a.K-1)+1) ∧ coeff p (a.K-1) = incoming then
      (s.map fun t => accepted js s send rest (t::history)
        (foldData a d t) (foldCoeff a c t) (ev p t)).sum
    else 0

omit [Field E] in
theorem all_bound (s : List E) (f : E → Nat) (n : Nat) (h : ∀ t, f t ≤ n) :
    (s.map f).sum ≤ s.length * n := by
  induction s with
  | nil => simp
  | cons t ts ih =>
    rw [List.map_cons,List.sum_cons,List.length_cons,Nat.succ_mul]
    have := h t
    omega

theorem total_trials (js : List J) (s : List E) (send : List E → Polynomial E)
    (axes : List (Axis J E)) (history : List E) (d : Data E) (c : J → E) (incoming : E) :
    accepted js s send axes history d c incoming ≤ s.length^axes.length := by
  induction axes generalizing history d c incoming with
  | nil =>
    simp only [accepted,List.length_nil,Nat.pow_zero]
    split <;> decide
  | cons a rest ih =>
    simp only [accepted,List.length_cons,Nat.pow_succ]
    split
    · rw [Nat.mul_comm]
      exact all_bound _ _ _ (fun _ => ih _ _ _ _)
    · exact Nat.zero_le _

omit [Field E] in
theorem sum_branches (s : List E) (bad : E → Bool) (f : E → Nat) (N M B : Nat)
    (ha : ∀ t, f t ≤ M) (hg : ∀ t, bad t = false → f t*N ≤ B) :
    (s.map f).sum * N ≤ (s.filter bad).length * (M*N) + s.length * B := by
  induction s with
  | nil => simp
  | cons t ts ih =>
    rw [List.map_cons,List.sum_cons,Nat.add_mul,List.length_cons,Nat.succ_mul]
    cases hb : bad t with
    | false =>
      have := hg t hb
      simp only [List.filter_cons,hb,Bool.false_eq_true,if_false]
      omega
    | true =>
      have := Nat.mul_le_mul_right N (ha t)
      simp only [List.filter_cons,hb,if_true,List.length_cons,Nat.succ_mul]
      omega

theorem empty_claim (js : List J) (d : Data E) (c : J → E) :
    claim js [] d c = d [] * sum js c := by
  simp only [claim,linearForm,rows,weight,sum]
  rw [←sum_mul]
  apply sum_congr
  intro _
  grind

theorem adaptive_count (js : List J) (s : List E) (hn : s.Nodup)
    (send : List E → Polynomial E) (axes : List (Axis J E)) (history : List E)
    (d : Data E) (c : J → E) (incoming : E) (bad : incoming ≠ claim js axes d c) :
    accepted js s send axes history d c incoming * s.length ≤
      charge axes * s.length^axes.length := by
  induction axes generalizing history d c incoming with
  | nil =>
    rw [empty_claim] at bad
    simp [accepted,bad]
  | cons a rest ih =>
    simp only [accepted,List.length_cons,Nat.pow_succ,charge]
    split
    · next h =>
        obtain ⟨hk,hp,he⟩ := h
        let p := send history
        let hit := fun t => decide (ev p t = claim js rest (foldData a d t) (foldCoeff a c t))
        let cost := fun t => accepted js s send rest (t::history)
          (foldData a d t) (foldCoeff a c t) (ev p t)
        have hb : (s.filter hit).length ≤ 2*(a.K-1) := by
          have hbad : coeff p (a.K-1) ≠ claim js (a::rest) d c :=
            fun eq => bad (Eq.trans he.symm eq)
          apply round_count js a rest d c hk p hp hbad _ (hn.sublist List.filter_sublist)
          intro t ht
          exact of_decide_eq_true (List.mem_filter.mp ht).2
        have hg : ∀ t, hit t = false →
            cost t*s.length ≤ charge rest*s.length^rest.length := by
          intro t ht
          exact ih _ _ _ _ (of_decide_eq_false ht)
        have ht := sum_branches s hit cost s.length (s.length^rest.length)
          (charge rest*s.length^rest.length) (fun _ => total_trials js s send rest _ _ _ _) hg
        apply Nat.le_trans ht
        rw [Nat.add_mul]
        apply Nat.add_le_add (Nat.mul_le_mul_right _ hb)
        exact Nat.le_of_eq (by ac_rfl)
    · simp

end Route
