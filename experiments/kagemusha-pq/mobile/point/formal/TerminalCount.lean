import Terminal

/-!
Counting with fixed private and public tables and exact terminal MLE
comparison. Each ordinary packet may depend on all earlier draws. Every
challenge comes independently from the same duplicate-free alphabet.
-/
namespace Terminal
open Setup Lean.Grind
open RoundCount (over)
open scoped Classical
variable {E : Type} [Field E]

/-- The last message is fixed before the final linear draw. -/
inductive Plan (E : Type) : Nat → Type
  | last (u : E) : Plan E 0
  | send {n : Nat} (p : E × E) (more : E → Plan E n) : Plan E (n+1)

def path : (n : Nat) → Plan E n → Vec E n → Tape E n
  | 0, .last u, _ => u
  | n+1, .send p next, (x,r) => (p,path n (next x) r)

def agrees (n : Nat) (f g : Table E (1+n)) (y : E) (s : Plan E n)
    (r : Vec E n) (t : E) : Prop :=
  admissible n g r ∧
    reader n g y (path n s r) r t = mle (1+n) f (plus 1 n r (t,PUnit.unit))

theorem recur (n : Nat) (f g : Table E (1+(n+1))) (y : E)
    (p : E × E) (more : E → Plan E n) (x : E) (r : Vec E n) (t : E) :
    agrees (n+1) f g y (.send p more) (x,r) t ↔
    agrees n (fold (1+n) x f) (fold (1+n) x g) (quad y p x) (more x) r t := by
  unfold agrees
  rw [admissible,path,reader,plus,fold_mle]
  rfl

theorem atMostOne {A : Type} (s : List A) (nd : s.Nodup) (p : A → Bool)
    (one : ∀ x y, p x → p y → x = y) : s.countP p ≤ 1 := by
  induction s with
  | nil => simp
  | cons a s ih =>
    obtain ⟨ha,hs⟩ := List.nodup_cons.mp nd
    rw [List.countP_cons]
    by_cases e : p a
    · have rest : s.countP p = 0 := by
        apply List.countP_eq_zero.mpr
        intro b hb pb
        have h := one b a pb e
        exact ha (h ▸ hb)
      simp [rest,e]
    · simpa [e] using ih hs

theorem leafRoot (f g : Table E 1) (y u x t : E) (bad : y ≠ dot 1 f g)
    (hx : agrees 0 f g y (.last u) PUnit.unit x)
    (ht : agrees 0 f g y (.last u) PUnit.unit t) : x = t := by
  simp only [agrees,admissible,reader,path,plus,Nat.add_zero,leaf] at hx ht
  by_cases eq : x = t
  · exact eq
  have inv := Field.mul_inv_cancel (show x-t ≠ 0 by grind)
  unfold line at hx ht
  have a : u = f low := by grind
  have b : recover g y u = f high := by grind
  have e := (unique g y u _ hx.1).mp b
  rw [lastDot] at bad
  grind

theorem collision (s : List E) (nd : s.Nodup) (k : Nat) (f g : Table E (k+1))
    (y : E) (p : E × E) (bad : y ≠ dot (k+1) f g) :
    s.countP (fun x => decide (quad y p x = dot k (fold k x f) (fold k x g))) ≤ 2 := by
  let h := packet k f g
  have ne : y - dot (k+1) f g ≠ 0 := by grind
  have eq (x : E) : (quad y p x = dot k (fold k x f) (fold k x g)) ↔
      PadRounds.foldAt (y - dot (k+1) f g) (p.1-h.1,p.2-h.2) x = 0 := by
    rw [← next k f g x,(polynomial _ _ _).2,(polynomial _ _ _).2,
      ← RoundCount.difference]
    unfold h
    grind
  simp only [eq]
  exact RoundCount.two s nd _ _ ne

variable (d : List E)

noncomputable def count : (n : Nat) → (Vec E n → E → Prop) → Nat
  | 0, e => d.countP (fun x => decide (e PUnit.unit x))
  | n+1, e => over (fun x => count n (fun r => e (x,r))) d

noncomputable def wins (n : Nat) (f g : Table E (1+n)) (y : E) (s : Plan E n) :=
  count d n (agrees n f g y s)

theorem advance (n : Nat) (f g : Table E (1+(n+1))) (y : E)
    (p : E × E) (more : E → Plan E n) :
    wins d (n+1) f g y (.send p more) =
      over (fun x => wins d n (fold (1+n) x f) (fold (1+n) x g)
        (quad y p x) (more x)) d := by
  unfold wins
  rw [count]
  congr 1
  funext x
  congr 1
  funext r t
  exact propext (recur _ _ _ _ _ _ _ _ _)

theorem ceiling {A : Type} (s : List A) (v : A → Nat) (m : Nat)
    (ok : ∀ x, v x ≤ m) : over v s ≤ s.length * m := by
  induction s with
  | nil => simp [over]
  | cons a s ih =>
    rw [over,List.length_cons,Nat.succ_mul,Nat.add_comm (s.length*m)]
    exact Nat.add_le_add (ok a) ih

theorem branch {A : Type} (s : List A) (v : A → Nat) (p : A → Bool) (u b : Nat)
    (ok : ∀ x, v x ≤ u + (if p x then 1 else 0)*b) :
    over v s ≤ s.length*u + s.countP p*b := by
  induction s with
  | nil => simp [over]
  | cons a s ih =>
    rw [over,List.length_cons,Nat.succ_mul,List.countP_cons,Nat.add_mul]
    have h := ok a
    omega

omit [Field E] in
theorem size (n : Nat) (e : Vec E n → E → Prop) :
    count d n e ≤ d.length^(n+1) := by
  induction n with
  | zero => rw [count,Nat.pow_one]; exact List.countP_le_length
  | succ n ih =>
    rw [count,Nat.pow_succ']
    exact ceiling d _ _ (fun x => ih (fun r => e (x,r)))

theorem sound (nd : d.Nodup) (n : Nat) (f g : Table E (1+n)) (y : E) (s : Plan E n)
    (bad : y ≠ dot (1+n) f g) :
    wins d n f g y s ≤ (2*n+1)*d.length^n := by
  induction n generalizing y with
  | zero =>
    cases s with
    | last u =>
      rw [wins,count,Nat.pow_zero,Nat.mul_one]
      apply atMostOne d nd
      intro x t hx ht
      exact leafRoot f g y u x t bad (of_decide_eq_true hx) (of_decide_eq_true ht)
  | succ n ih =>
    cases s with
    | send p more =>
      let F := fun x => fold (1+n) x f
      let G := fun x => fold (1+n) x g
      let v := fun x => wins d n (F x) (G x) (quad y p x) (more x)
      let hit := fun x => decide (quad y p x = dot (1+n) (F x) (G x))
      have col (x : E) : v x ≤ (2*n+1)*d.length^n +
          (if hit x then 1 else 0)*d.length^(n+1) := by
        by_cases ok : quad y p x = dot (1+n) (F x) (G x)
        · simp only [hit,ok,decide_true,if_true,Nat.one_mul]
          exact Nat.le_trans (size d n _) (Nat.le_add_left _ _)
        · simp only [hit,decide_eq_true_eq,ok,if_false,Nat.zero_mul,Nat.add_zero]
          exact ih _ _ _ _ ok
      have few : d.countP hit ≤ 2 := collision d nd (1+n) f g y p bad
      rw [advance]
      apply Nat.le_trans (branch d v hit _ _ col)
      apply Nat.le_trans (Nat.add_le_add_left (Nat.mul_le_mul_right _ few) _)
      rw [Nat.mul_left_comm,← Nat.pow_succ',← Nat.add_mul,Nat.mul_succ,
          Nat.add_right_comm (2*n) 2]
      exact Nat.le_refl _

theorem sound20 (nd : d.Nodup) (f g : Table E 20) (y : E) (s : Plan E 19)
    (bad : y ≠ dot 20 f g) : wins d 19 f g y s ≤ 39*d.length^19 :=
  sound d nd 19 f g y s bad

#print axioms recur
#print axioms atMostOne
#print axioms leafRoot
#print axioms collision
#print axioms advance
#print axioms ceiling
#print axioms branch
#print axioms size
#print axioms sound
#print axioms sound20
end Terminal
