import Terminal

/-!
An explicit right inverse of the path-specific base-coordinate map is
sufficient. Count every preimage, with no assumption that the extra
coordinates form a preferred complement of the kernel.
-/
namespace Terminal
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open RoundCount (over)
open scoped Classical
variable {F : Type} [Field F]

def addV : (k : Nat) → Vec F k → Vec F k → Vec F k
  | 0, _, _ => PUnit.unit
  | k+1, (x,u), (y,v) => (x+y, addV k u v)

def subV : (k : Nat) → Vec F k → Vec F k → Vec F k
  | 0, _, _ => PUnit.unit
  | k+1, (x,u), (y,v) => (x-y, subV k u v)

theorem cancel (k : Nat) (v z : Vec F k) :
    subV k (addV k v z) z = v ∧ addV k (subV k v z) z = v := by
  induction k with
  | zero => cases v; exact ⟨rfl,rfl⟩
  | succ k ih =>
    obtain ⟨x,v⟩ := v
    obtain ⟨y,z⟩ := z
    obtain ⟨l,r⟩ := ih v z
    simp only [addV,subV,l,r]
    exact ⟨Prod.ext (by dsimp; grind) rfl, Prod.ext (by dsimp; grind) rfl⟩

theorem translate (k : Nat) (a u v : Vec F k) :
    addV k a (subV k u v) = u ↔ a = v := by
  induction k with
  | zero => cases a; cases u; cases v; exact ⟨fun _ => rfl, fun _ => rfl⟩
  | succ k ih =>
    obtain ⟨x,a⟩ := a
    obtain ⟨y,u⟩ := u
    obtain ⟨z,v⟩ := v
    change (x+(y-z),addV k a (subV k u v)) = (y,u) ↔ (x,a) = (z,v)
    rw [Prod.mk.injEq,Prod.mk.injEq,ih]
    grind

variable (d : Alphabet F)

theorem shift (k : Nat) (z : Vec F k) :
    ((grid d k).map (fun a => addV k a z)).Perm (grid d k) := by
  apply List.perm_iff_count.mpr
  intro v
  have eq (a : Vec F k) : (addV k a z == v) = (a == subV k v z) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    constructor
    · rintro rfl; exact (cancel k a z).1.symm
    · rintro rfl; exact (cancel k v z).2
  rw [List.count_eq_countP,List.countP_map]
  change (grid d k).countP (fun a => addV k a z == v) = _
  simp only [eq,← List.count_eq_countP]
  rw [(grid_once d k).count,(grid_once d k).count,
      if_pos (grid_all _ _ _),if_pos (grid_all _ _ _)]

theorem overAdd {A : Type} (s : List A) (f g : A → Nat) :
    over (fun x => f x + g x) s = over f s + over g s := by
  induction s with
  | nil => rfl
  | cons a s ih => rw [over,over,over,ih]; omega

theorem overEvent {A : Type} (s : List A) (p : A → Bool) :
    over (fun a => if p a then 1 else 0) s = s.countP p := by
  induction s with
  | nil => rfl
  | cons a s ih => rw [over,List.countP_cons,ih,Nat.add_comm]

theorem overConst {A : Type} (s : List A) (v : Nat) :
    over (fun _ => v) s = s.length * v := by
  induction s with
  | nil => simp [over]
  | cons a s ih => rw [over,ih,List.length_cons,Nat.succ_mul,Nat.add_comm]

theorem tally {A B : Type} (s : List A) (t : List B) (f : A → B)
    (nd : t.Nodup) (full : ∀ b, b ∈ t) :
    over (fun b => s.countP (fun a => f a == b)) t = s.length := by
  induction s with
  | nil => simp only [List.countP_nil,overConst,List.length_nil,Nat.mul_zero]
  | cons x s ih =>
    have h : over (fun b => if f x == b then 1 else 0) t = 1 := by
      rw [overEvent t (fun b => f x == b)]
      have e (b : B) : (f x == b) = (b == f x) := by
        apply Bool.eq_iff_iff.mpr
        simp only [beq_iff_eq]
        exact eq_comm
      simp only [e,← List.count_eq_countP]
      rw [nd.count,if_pos (full _)]
    simp only [List.countP_cons]
    rw [overAdd t (fun b => s.countP (fun a => f a == b))
      (fun b => if f x == b then 1 else 0),ih,h,List.length_cons]

variable {m k : Nat} (L : Vec F m → Vec F k)
def Additive : Prop := ∀ a b, L (addV m a b) = addV k (L a) (L b)
def RightInverse : Prop := ∃ R : Vec F k → Vec F m, ∀ b, L (R b) = b

noncomputable def fibers (b : Vec F k) :=
  (grid d m).countP (fun a => L a == b)

theorem same (lin : Additive L) (onto : RightInverse L) (u v : Vec F k) :
    fibers d L u = fibers d L v := by
  obtain ⟨R,hR⟩ := onto
  let z := R (subV k u v)
  have eq (a : Vec F m) : (L (addV m a z) == u) = (L a == v) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    rw [lin a z,show L z = subV k u v from hR _,translate]
  have h := (shift d m z).countP_eq (fun a => L a == u)
  rw [List.countP_map] at h
  simp only [Function.comp_def,eq] at h
  exact h.symm

theorem fixedMass (lin : Additive L) (onto : RightInverse L) (u : Vec F k) :
    q d^k * fibers d L u = q d^m := by
  have h := tally (grid d m) (grid d k) L (grid_once d k) (grid_all d k)
  change over (fun b => fibers d L b) (grid d k) = _ at h
  rw [show (fun b => fibers d L b) = (fun _ : Vec F k => fibers d L u)
    from funext (fun b => same d L lin onto b u),overConst,grid_size,grid_size] at h
  exact h

theorem flat (lin : Additive L) (onto : RightInverse L) (u : Vec F k) (hk : k ≤ m) :
    fibers d L u = q d^(m-k) := by
  apply Nat.eq_of_mul_eq_mul_left (positive d k)
  rw [fixedMass d L lin onto u,← Nat.pow_add,Nat.add_sub_of_le hk]

theorem shifted (lin : Additive L) (onto : RightInverse L)
    (v u : Vec F k) (hk : k ≤ m) :
    (grid d m).countP (fun z => decide (addV k (L z) v = u)) = q d^(m-k) := by
  have e (z : Vec F m) :
      decide (addV k (L z) v = u) = (L z == subV k u v) := by
    apply Bool.eq_iff_iff.mpr
    simp only [decide_eq_true_eq,beq_iff_eq]
    constructor
    · rintro h
      rw [← h,(cancel k _ _).1]
    · rintro h
      rw [h,(cancel k _ _).2]
  simp only [e]
  exact flat d L lin onto _ hk

#print axioms cancel
#print axioms translate
#print axioms shift
#print axioms overAdd
#print axioms overEvent
#print axioms overConst
#print axioms tally
#print axioms same
#print axioms fixedMass
#print axioms flat
#print axioms shifted
end Terminal
