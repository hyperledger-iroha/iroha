import Hide

/-!
The uniform-column family used for the 5,120 fresh blinder bits.
A matrix consists of one vector in Y per bit. The offset absorbs any
application word, including one chosen adaptively after the matrix.
-/
namespace DirectCounts
open Lean.Grind
open scoped Classical

variable {A B Y : Type}

def vectors (alphabet : List A) : Nat → List (List A)
| 0 => [[]]
| n+1 => (vectors alphabet n).flatMap (fun t => alphabet.map fun x => x::t)

theorem append (l r : List A) (f : A → Int) :
    S f (l ++ r) = S f l + S f r := by
  induction l with
  | nil => simp [S]
  | cons x xs ih => rw [List.cons_append,S,ih,S,Int.add_assoc]

theorem concat (l : List A) (f : A → List B) (k : B → Int) :
    S k (l.flatMap f) = S (fun x => S k (f x)) l := by
  induction l with
  | nil => simp [S]
  | cons x xs ih => rw [List.flatMap_cons,append,ih,S]

theorem mapped (l : List A) (f : A → B) (k : B → Int) :
    S k (l.map f) = S (fun x => k (f x)) l := by
  induction l with
  | nil => simp [S]
  | cons x xs ih => rw [List.map_cons,S,ih,S]

theorem generate (l : List A) (n : Nat) (u : List A → Int) :
    S u (vectors l (n+1)) =
    S (fun t => S (fun x => u (x::t)) l) (vectors l n) := by
  rw [vectors,concat]; simp only [mapped]

theorem lengthNext (l : List A) (n : Nat) :
    ((vectors l (n+1)).length : Int) = ((vectors l n).length : Int)*l.length := by
  have c := generate l n (fun _ => 1)
  simp only [const,Int.mul_one] at c
  exact c

variable [CommRing Y]
def dot : List Y → List Bool → Y
| a::as, b::bs => (if b then a else 0) + dot as bs
| _, _ => 0

theorem cancel (x y z : Y) : eq (x+y) (x+z) = eq y z := by
  have iff : x+y = x+z ↔ y = z := by grind
  unfold eq
  simp only [iff]

theorem left (ys : List Y) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) (x y : Y) :
    S (fun a => eq (a+x) y) ys = 1 := by
  have e : (fun a => eq (a+x) y) = eq (y-x) := by
    funext a
    have iff : a+x = y ↔ y-x = a := by grind
    unfold eq; simp only [iff]
  rw [e,mass ys dy _ (complete _)]

theorem right (ys : List Y) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) (x y : Y) :
    S (fun a => eq x (a+y)) ys = 1 := by
  have e : (fun a => eq x (a+y)) = eq (x-y) := by
    funext a
    have iff : x = a+y ↔ x-y = a := by grind
    unfold eq; simp only [iff]
  rw [e,mass ys dy _ (complete _)]

theorem uniform (ys : List Y) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys)
    (n : Nat) (r s : List Bool) (hr : r.length = n) (hs : s.length = n) (ne : r ≠ s) :
    (ys.length : Int) * S (fun h => eq (dot h r) (dot h s)) (vectors ys n) =
      (vectors ys n).length := by
  induction n generalizing r s with
  | zero =>
    simp only [List.length_eq_zero_iff] at hr hs
    exact (ne (hr.trans hs.symm)).elim
  | succ n ih =>
    cases r with
    | nil => simp at hr
    | cons a r =>
      cases s with
      | nil => simp at hs
      | cons b s =>
        simp only [List.length_cons,Nat.succ.injEq] at hr hs
        rw [lengthNext,generate ys n (fun h => eq (dot h (a::r)) (dot h (b::s)))]
        by_cases h : a = b
        · subst b
          have z := ih r s hr hs (fun e => ne (by rw [e]))
          simp only [dot,cancel,const,scale]
          rw [z,Int.mul_comm]
        · cases a <;> cases b <;> try contradiction
          · simp only [dot,Bool.false_eq_true,if_true,if_false]
            have e (x : Y) : (0:Y)+x = x := by grind
            simp only [e,right ys dy complete,const,Int.mul_one]
            rw [Int.mul_comm]
          · simp only [dot,Bool.false_eq_true,if_true,if_false]
            have e (x : Y) : (0:Y)+x = x := by grind
            simp only [e,left ys dy complete,const,Int.mul_one]
            rw [Int.mul_comm]

def withOffset (d : List Y → Y) (h : List Y) (r : List Bool) : Y := d h + dot h r

theorem full (ys : List Y) (rs : List (List Bool)) (d : List Y → Y)
    (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) (dr : rs.Nodup)
    (width : (ys.length : Int) = 18446744069414584321^64)
    (size : ∀ r ∈ rs, r.length = 5120) (bits : (rs.length : Int) = 2^5120) :
    2^512 * dist (vectors ys 5120) rs ys (withOffset d) ≤
      ((vectors ys 5120).length : Int)*ys.length*rs.length := by
  apply direct _ _ _ _ dr dy complete _ width bits
  intro r hr s hs ne
  simp only [collisions,withOffset,cancel]
  exact Int.le_of_eq (uniform ys dy complete _ r s (size r hr) (size s hs) ne)

#print axioms generate
#print axioms lengthNext
#print axioms cancel
#print axioms left
#print axioms right
#print axioms uniform
#print axioms full
end DirectCounts
