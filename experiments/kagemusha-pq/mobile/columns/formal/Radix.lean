import ColumnFold

/-!
Split the two words representing a challenge product into sixteen
little-endian byte coefficients. The link between an extension element
and the two canonical words is explicit in the theorem statement.
-/
namespace ColumnFold.Radix
open Lean.Grind
variable {I J F E : Type} [Field F] [Field E]

structure ReprNat (F : Type) [Field F] where
  enc : Nat → F
  zero : enc 0 = 0
  add : ∀ a b, enc (a+b) = enc a + enc b
  mul : ∀ a b, enc (a*b) = enc a * enc b

theorem mapped (s : List I) (g : I → J) (f : J → E) :
    total (s.map g) f = total s (fun i => f (g i)) := by
  induction s with
  | nil => rfl
  | cons i is ih => simp only [List.map_cons,total,ih]

theorem joined (s t : List I) (f : I → E) :
    total (s ++ t) f = total s f + total t f := by
  induction s with
  | nil => simp only [List.nil_append,total]; grind
  | cons i is ih => simp only [List.cons_append,total,ih]; grind

def byte (n k : Nat) := (n / 256^k) % 256

theorem inRange (n k : Nat) : byte n k < 256 := Nat.mod_lt _ (by decide)

def pwr (b : E) : Nat → E
  | 0 => 1
  | k+1 => b * pwr b k

def positions : Nat → List Nat
  | 0 => []
  | k+1 => 0 :: (positions k).map Nat.succ

variable (e : Lift F E) (r : ReprNat F)
def term (n k : Nat) := pwr (e.up (r.enc 256)) k * e.up (r.enc (byte n k))

theorem step (n k : Nat) :
    term e r n (k+1) = e.up (r.enc 256) * term e r (n/256) k := by
  have h : byte n (k+1) = byte (n/256) k := by
    unfold byte
    rw [Nat.div_div_eq_div_mul,Nat.pow_succ,Nat.mul_comm 256]
  unfold term
  rw [h,pwr]
  grind

theorem word (m n : Nat) (h : n < 256^m) :
    total (positions m) (term e r n) = e.up (r.enc n) := by
  induction m generalizing n with
  | zero =>
    have eq : n = 0 := by rw [Nat.pow_zero] at h; omega
    rw [eq,positions,total,r.zero,e.zero]
  | succ m ih =>
    have small : n/256 < 256^m := by
      apply (Nat.div_lt_iff_lt_mul (by decide : 0 < 256)).mpr
      rw [←Nat.pow_succ]
      exact h
    have first : term e r n 0 = e.up (r.enc (n%256)) := by
      simp only [term,byte,pwr,Nat.pow_zero,Nat.div_one]
      grind
    have rest : (fun k => term e r n (k+1)) =
        (fun k => e.up (r.enc 256) * term e r (n/256) k) := funext (step e r n)
    rw [positions,total,mapped,first,rest,times,ih _ small]
    rw [←e.mul,←r.mul,←e.add,←r.add,Nat.mod_add_div]

abbrev Row := Bool × Nat
def rows := (positions 8).map (fun j => (false,j)) ++
            (positions 8).map (fun j => (true,j))

theorem order : rows = (List.range 16).map (fun k => (decide (8 ≤ k),k%8)) := by decide

def weight (w : E) (j : Row) :=
  (if j.1 then w else 1) * pwr (e.up (r.enc 256)) j.2

def coeff (lo hi : I → Nat) (j : Row) (i : I) :=
  r.enc (byte (if j.1 then hi i else lo i) j.2)

theorem half (w : E) (lo hi : I → Nat) (i : I) (b : Bool)
    (h : (if b then hi i else lo i) < 256^8) :
    total ((positions 8).map (fun k => (b,k))) (fun j => weight e r w j * e.up (coeff r lo hi j i)) =
      (if b then w else 1) * e.up (r.enc (if b then hi i else lo i)) := by
  rw [mapped,←word e r 8 _ h,←times]
  congr 1
  funext k
  simp only [weight,coeff,term]
  grind

theorem expansion (w u : E) (lo hi : I → Nat) (α : I → E)
    (low : ∀ i, lo i < 256^8) (high : ∀ i, hi i < 256^8)
    (pair : ∀ i, e.up (r.enc (lo i)) + w * e.up (r.enc (hi i)) = u * α i) :
    Digits e rows (weight e r w) α (coeff r lo hi) u := by
  intro i
  unfold dot rows
  rw [joined,half e r w lo hi i false (low i),half e r w lo hi i true (high i),←pair i]
  simp only [Bool.false_eq_true,if_false,if_true]
  grind

#print axioms mapped
#print axioms joined
#print axioms inRange
#print axioms step
#print axioms word
#print axioms order
#print axioms half
#print axioms expansion
end ColumnFold.Radix
