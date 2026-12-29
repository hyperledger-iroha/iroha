import QuadraticPair
import Separable

/-!
An E-linear read with values in the quadratic algebra. The input data are
unchanged field coefficients in contiguous F, C, A', B' blocks. The result
keeps both field coordinates.
-/
namespace Twin
open Lean.Grind Gap
variable {E : Type} [Field E]

def block : Nat → (Nat → E) → List E
  | 0, _ => []
  | n+1, data => data 0 :: block n (fun i => data (i+1))

omit [Field E] in
theorem block_length (n : Nat) (data : Nat → E) : (block n data).length = n := by
  induction n generalizing data with
  | zero => rfl
  | succ n ih => rw [block,List.length_cons,ih]

theorem eval_block (t : E) (n : Nat) (data : Nat → E) :
    evaluate t (block n data) = total (fun i => data i * t^i) n := by
  induction n generalizing data with
  | zero => rfl
  | succ n ih =>
    change data 0 + t * evaluate t (block n (fun i => data (i+1))) = _
    rw [ih,Nat.add_comm n 1,total_split _ 1 n,←total_scaled]
    have he : total (fun i => t * (data (i+1) * t^i)) n =
        total (fun i => data (1+i) * t^(1+i:Nat)) n := by
      apply total_congr
      intro i _
      rw [Nat.add_comm 1 i,Semiring.pow_succ]
      grind
    rw [he]
    change _ = (data 0*t^(0:Nat)+0)+_
    rw [Semiring.pow_zero]
    grind

def low (u v : E) (k : Nat) (data : Nat → E) := horner u v (block (2^k) data)

theorem at_low (u v t : E) (ht : t=u ∨ t=v) (k : Nat) (data : Nat → E) :
    atRoot t (low u v k data) = Tensor.lowBits t k data := by
  rw [low,at_horner _ _ _ ht,eval_block,Tensor.low_total]

def read (u v : E) (k : Nat) (h : Rem E) (data : Nat → E) : Rem E :=
  let W := (2:Nat)^k
  let s := power u v (W+1)
  let left := add (low u v k data) (mul u v s (low u v k (fun i => data (W+i))))
  let right := add (low u v k (fun i => data (2*W+i)))
    (mul u v s (low u v k (fun i => data (3*W+i))))
  sub (mul u v h left) right

theorem project (u v t : E) (ht : t=u ∨ t=v) (k : Nat) (h : Rem E) (data : Nat → E) :
    atRoot t (read u v k h data) = Tensor.read k t (atRoot t h) data := by
  simp only [read,at_sub,at_add,at_mul u v t ht,at_low u v t ht,at_power u v t ht,
    Tensor.read,Tensor.pair]
  grind

theorem both_reads (u v : E) (hd : u ≠ v) (k : Nat) (h target : Rem E) (data : Nat → E) :
    read u v k h data = target ↔
    Tensor.read k u (atRoot u h) data = atRoot u target ∧
    Tensor.read k v (atRoot v h) data = atRoot v target := by
  rw [equal_iff u v hd,project u v u (.inl rfl),project u v v (.inr rfl)]

theorem low_linear (t : E) (k : Nat) (f g : Nat → E) (c : E) :
    Tensor.lowBits t k (fun i => f i + c*g i) =
      Tensor.lowBits t k f + c*Tensor.lowBits t k g := by
  rw [Tensor.low_total,Tensor.low_total,Tensor.low_total,←total_scaled,←Tensor.total_add]
  apply total_congr
  intro i _
  grind

theorem read_linear (t : E) (k : Nat) (h : E) (f g : Nat → E) (c : E) :
    Tensor.read k t h (fun i => f i + c*g i) =
      Tensor.read k t h f + c*Tensor.read k t h g := by
  let W := (2:Nat)^k
  have h1 := low_linear t k (fun i => f (W+i)) (fun i => g (W+i)) c
  have h2 := low_linear t k (fun i => f (2*W+i)) (fun i => g (2*W+i)) c
  have h3 := low_linear t k (fun i => f (3*W+i)) (fun i => g (3*W+i)) c
  unfold W at h1 h2 h3
  simp only [Tensor.read,Tensor.pair,low_linear t k f g c,h1,h2,h3]
  grind

theorem linear (u v : E) (hd : u ≠ v) (k : Nat) (h : Rem E) (f g : Nat → E) (c : E) :
    read u v k h (fun i => f i + c*g i) =
      add (read u v k h f) (scale c (read u v k h g)) := by
  apply (equal_iff u v hd _ _).mpr
  constructor
  · simp only [project u v u (.inl rfl),at_add,at_scale,read_linear]
  · simp only [project u v v (.inr rfl),at_add,at_scale,read_linear]

/-- Evaluate the public reversed multilinear weights in the same algebra. -/
def publicProduct (u v : E) (r : Nat → E) : Nat → Rem E
  | 0 => scalar 1
  | k+1 =>
    let factor := add (scalar (r k)) (scale (1-r k) (power u v (2^k)))
    mul u v factor (publicProduct u v r k)

theorem at_publicProduct (u v t : E) (ht : t=u ∨ t=v) (r : Nat → E) (k : Nat) :
    atRoot t (publicProduct u v r k) = sparse r t k := by
  induction k with
  | zero => rw [publicProduct,at_scalar,sparse]
  | succ k ih =>
    simp only [publicProduct,at_mul u v t ht,at_add,at_scalar,at_scale,at_power u v t ht,ih,sparse]

def multiplier (u v : E) (r : Nat → E) :=
  mul u v (power u v 1048573) (publicProduct u v r 20)

theorem at_multiplier (u v t : E) (ht : t=u ∨ t=v) (r : Nat → E) :
    atRoot t (multiplier u v r) = t^(1048573:Nat) * sparse r t 20 := by
  rw [multiplier,at_mul u v t ht,at_power u v t ht,at_publicProduct u v t ht]

def target (u v y : E) := scale y (power u v (2^21))

theorem at_target (u v t : E) (ht : t=u ∨ t=v) (y : E) :
    atRoot t (target u v y) = t^(2^21:Nat)*y := by
  rw [target,at_scale,at_power u v t ht]
  grind

theorem four_blocks (u v : E) (hd : u ≠ v) (p x q r : Nat → E)
    (c a b : Polynomial E) (y : E)
    (hc : below c (2^21)) (ha : below a (2^21)) (hb : below b (2^21)) :
    read u v 21 (multiplier u v r)
      (Tensor.pack (2^21) (padded p x q (2^20)) c a b) = target u v y ↔
    Tensor.check p x q (chi r 20) (2^20) c a b y u ∧
      Tensor.check p x q (chi r 20) (2^20) c a b y v := by
  rw [both_reads u v hd,at_multiplier u v u (.inl rfl),at_multiplier u v v (.inr rfl),
    at_target u v u (.inl rfl),at_target u v v (.inr rfl),
    Tensor.one_tensor p x q r c a b y u hc ha hb,Tensor.one_tensor p x q r c a b y v hc ha hb]

end Twin
