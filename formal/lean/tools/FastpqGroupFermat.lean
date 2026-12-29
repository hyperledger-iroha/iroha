import FastpqGroupPrime

/-! Fermat's identity for a modulus satisfying the divisor criterion.
Multiplication by a nonzero residue permutes the list 1,…,p−1. The
product of that list is coprime to p, so it cancels from the equality. -/
namespace Fastpq.Security.GroupFermat
open GroupPrime (Prime)

theorem coprime {p x : Nat} (hp : Prime p) (hx : x%p ≠ 0) : Nat.Coprime p x := by
  rcases hp.2 _ (Nat.gcd_dvd_left p x) with eq | eq
  · exact eq
  · have bad := Nat.gcd_dvd_right p x
    rw [eq] at bad
    exact False.elim (hx (Nat.mod_eq_zero_of_dvd bad))

private theorem difference {p x y : Nat} (h : x%p = y%p) : p ∣ x-y := by
  calc
    _ ∣ y%p + p*(x/p) - (y%p + p*(y/p)) := by
      rw [Nat.add_sub_add_left,← Nat.mul_sub_left_distrib]
      exact Nat.dvd_mul_right _ _
    _ = x-y := by rw [Nat.mod_add_div y,← h,Nat.mod_add_div]

private theorem cancel_le {p x a b : Nat} (hx : Nat.Coprime p x)
    (h : x*a%p = x*b%p) (le : b ≤ a) : a%p = b%p := by
  have dvd := difference h
  rw [← Nat.mul_sub_left_distrib] at dvd
  obtain ⟨m,eq⟩ := hx.dvd_of_dvd_mul_left dvd
  rw [← Nat.add_sub_of_le le,eq,Nat.add_mul_mod_self_left]

theorem cancel {p x a b : Nat} (hx : Nat.Coprime p x) (eq : x*a%p = x*b%p) :
    a%p = b%p := by
  rcases Nat.le_total a b with ab | ba
  · exact (cancel_le hx eq.symm ab).symm
  · exact cancel_le hx eq ba

private theorem permutation (xs ys : List Nat) (unique : xs.Nodup)
    (sub : xs ⊆ ys) (len : xs.length = ys.length) : xs.Perm ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all
  | cons a xs ih =>
    have member : a ∈ ys := sub (by simp)
    apply (List.Perm.cons a _).trans (List.perm_cons_erase member).symm
    apply ih (ys.erase a) (List.nodup_cons.mp unique).2
    · intro x hx
      have distinct : x ≠ a := fun eq => (List.nodup_cons.mp unique).1 (eq ▸ hx)
      exact (List.mem_erase_of_ne distinct).mpr (sub (by simp [hx]))
    · rw [List.length_erase_of_mem member]
      simp only [List.length_cons] at len
      omega

private def product : List Nat → Nat
  | [] => 1
  | a::xs => a * product xs

private theorem prod_perm {xs ys : List Nat} (h : xs.Perm ys) : product xs = product ys := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [product,ih]
  | swap => simp only [product,Nat.mul_left_comm]
  | trans _ _ a b => exact a.trans b

private theorem prod_coprime (p : Nat) (xs : List Nat)
    (h : ∀ a ∈ xs, Nat.Coprime p a) : Nat.Coprime p (product xs) := by
  induction xs with
  | nil => exact Nat.coprime_one_right _
  | cons a xs ih =>
    exact (h a (.head _)).mul_right (ih (fun b hb => h b (.tail _ hb)))

private theorem prod_scale (p x : Nat) (xs : List Nat) :
    product (xs.map (fun y => x*y%p)) % p = product xs * x^xs.length % p := by
  induction xs with
  | nil => simp [product]
  | cons a xs ih =>
    rw [List.map_cons,product,product,List.length_cons,Nat.pow_succ,
      ← Nat.mul_mod_mod (x*a%p),ih,Nat.mul_mod_mod,Nat.mod_mul_mod]
    congr 1
    grind

theorem fermat (p : Nat) (hp : Prime p) (x : Nat) (hx : x%p ≠ 0) : x^(p-1)%p = 1 := by
  let xs := List.range' 1 (p-1)
  have pos := hp.1
  have mem (a : Nat) : a ∈ xs ↔ 1 ≤ a ∧ a < p := by
    rw [List.mem_range'_1, Nat.add_sub_of_le (by omega : 1 ≤ p)]
  have cp := coprime hp hx
  have nz (a : Nat) (h : a ∈ xs) : a%p ≠ 0 := by
    obtain ⟨lo,hi⟩ := (mem a).mp h
    rw [Nat.mod_eq_of_lt hi]
    omega
  have unique : (xs.map (fun a => x*a%p)).Nodup := by
    apply List.pairwise_map.mpr
    apply List.Pairwise.imp_of_mem _ (List.nodup_range' ..)
    intro a b ha hb ne eq
    have equal := cancel cp eq
    rw [Nat.mod_eq_of_lt ((mem a).mp ha).2,Nat.mod_eq_of_lt ((mem b).mp hb).2] at equal
    exact ne equal
  have sub : xs.map (fun a => x*a%p) ⊆ xs := by
    intro a ha
    obtain ⟨b,hb,rfl⟩ := List.mem_map.mp ha
    refine (mem _).mpr ⟨Nat.pos_of_ne_zero ?_,Nat.mod_lt _ (by omega)⟩
    exact fun bad => nz _ hb (Nat.mod_eq_zero_of_dvd (cp.dvd_of_dvd_mul_left
      (Nat.dvd_of_mod_eq_zero bad)))
  have eq := (prod_scale p x xs).symm.trans (congrArg (· % p)
    (prod_perm (permutation _ _ unique sub (by simp))))
  rw [show xs.length = p-1 from List.length_range'] at eq
  have cp' := prod_coprime p xs (fun a ha => coprime hp (nz a ha))
  exact (cancel (b := 1) cp' (by rw [Nat.mul_one]; exact eq)).trans (Nat.mod_eq_of_lt pos)

end Fastpq.Security.GroupFermat
