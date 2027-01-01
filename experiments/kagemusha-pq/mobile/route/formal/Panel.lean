import LowRank

/-!
An aligned 64-entry panel in the penultimate block of a physical 20-bit table.
All inputs are already lifted into the same field. Indices are little endian.
These identities are conditional on the stated physical layout and zero block.
No commitment or opening property is assumed or obtained.
-/
namespace Gap.Panel
open Lean.Grind
variable {K : Type} [Field K]

def base : Nat := 2^20 - 128
def row : Nat := 2^14 - 2

theorem layout : base = row * 2^6 ∧ base + 64 = 2^20 - 64 ∧
    base + 64 + 64 = 2^20 ∧ row < 2^14 := by decide

/-- Replace the panel only. Every other physical coordinate is preserved. -/
def put (x a : Nat → K) (i : Nat) :=
  if base ≤ i ∧ i < base + 64 then a (i - base) else x i

def data (A L R : Nat → K) (j : Nat) :=
  if j < 29 then A j else
  if 32 ≤ j ∧ j < 36 then L (j - 32) else
  if 36 ≤ j ∧ j < 40 then R (j - 36) else 0

def padded (c : Nat → K) (j : Nat) := if j < 29 then c j else 0

def Y (x A L R : Nat → K) := put x (data A L R)
def W (w c : Nat → K) := put w (padded c)

def vacant (x : Nat → K) := ∀ j, j < 64 → x (base + j) = 0

omit [Field K] in
theorem inside (x a : Nat → K) (j : Nat) (hj : j < 64) :
    put x a (base + j) = a j := by
  rw [put, if_pos (by omega), Nat.add_sub_cancel_left]

omit [Field K] in
theorem outside (x a : Nat → K) (i : Nat) (hi : i < base ∨ base + 64 ≤ i) :
    put x a i = x i := by
  rw [put,if_neg (by omega)]

private theorem zeros (f : Nat → K) (n : Nat) (h : ∀ j, j < n → f j = 0) :
    total f n = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [total,h n (by omega),ih (fun j hj => h j (by omega))]; grind

private theorem change_sum (f g : Nat → K) (p m n : Nat)
    (h : ∀ i, i < p ∨ p + m ≤ i → g i = f i) :
    total g (p+m+n) = total f (p+m+n) +
      (total (fun j => g (p+j)) m - total (fun j => f (p+j)) m) := by
  have left : total g p = total f p := total_congr p (fun i hi => h i (.inl hi))
  have right : total (fun i => g (p+m+i)) n = total (fun i => f (p+m+i)) n :=
    total_congr n (fun i _ => h _ (.inr (by omega)))
  rw [total_split g (p+m),total_split f (p+m),total_split g p,total_split f p,left,right]
  grind

private theorem data_sum (A L R c : Nat → K) :
    total (fun j => data A L R j * padded c j) 64 = dot A c 29 := by
  rw [show (64 : Nat) = 29 + 35 by decide, total_split, dot_total]
  have head : total (fun j => data A L R j * padded c j) 29 =
      total (fun j => A j * c j) 29 := by
    apply total_congr
    intro j hj
    rw [data,padded,if_pos hj,if_pos hj]
  have tail : total (fun j => data A L R (29+j) * padded c (29+j)) 35 = 0 := by
    apply zeros
    intro j _
    rw [padded,if_neg (by omega)]
    grind
  rw [head,tail]
  grind

/-- Pads L and R travel in the panel, with zero coefficient in this functional. -/
theorem packing (x A L R w c : Nat → K) (hx : vacant x) :
    dot (Y x A L R) (W w c) (2^20) = dot x w (2^20) + dot A c 29 := by
  let f := fun i => x i * w i
  let g := fun i => Y x A L R i * W w c i
  have h : ∀ i, i < base ∨ base + 64 ≤ i → g i = f i := by
    intro i hi
    dsimp only [g,f,Y,W]
    rw [outside _ _ i hi, outside _ _ i hi]
  have block : total (fun j => g (base+j)) 64 = dot A c 29 := by
    rw [← data_sum A L R c]
    apply total_congr
    intro j hj
    dsimp only [g,Y,W]
    rw [inside _ _ j hj,inside _ _ j hj]
  have blank : total (fun j => f (base+j)) 64 = 0 := by
    apply zeros
    intro j hj
    dsimp only [f]
    rw [hx j hj]
    grind
  rw [dot_total,dot_total x w,← layout.2.2.1]
  change total g _ = total f _ + _
  rw [change_sum f g base 64 64 h,block,blank]
  grind

/-- Keep bits 0..5 of b. Set bit 6 to zero and all higher bits to one. -/
def pin (b : Nat → K) (i : Nat) : K :=
  if i < 6 then b i else if i = 6 then 0 else 1

private theorem keep_low (b : Nat → K) (n : Nat) (hn : n ≤ 6) (w : Nat → K) :
    mle (pin b) n w = mle b n w := by
  induction n generalizing w with
  | zero => rfl
  | succ i ih =>
    have hi : i < 6 := by omega
    rw [mle,mle,pin,if_pos hi,ih (by omega),ih (by omega)]

private theorem pin_upper (b : Nat → K) (k : Nat) (w : Nat → K) :
    mle (pin b) (7+k) w = mle b 6 (fun j => w ((2^(7+k) - 128) + j)) := by
  induction k generalizing w with
  | zero =>
    have hx : pin b 6 = 0 := by simp [pin]
    rw [Nat.add_zero,mle,hx,keep_low b 6 (by decide),show 2^7 - 128 = (0 : Nat) by decide]
    simp only [Nat.zero_add]
    grind
  | succ i ih =>
    have hx : pin b (7+i) = 1 := by rw [pin,if_neg (by omega),if_neg (by omega)]
    have lower : 128 ≤ 2^(7+i) := by
      rw [Nat.pow_add]
      have hp : 0 < 2^i := Nat.pow_pos (by decide)
      omega
    have step : ∀ j, 2^(7+i) + (2^(7+i) - 128 + j) = 2^(7+i+1) - 128 + j := by
      intro j
      rw [Nat.pow_succ,Nat.mul_two]
      omega
    rw [Nat.add_succ,mle,hx,ih (fun j => w (2^(7+i)+j))]
    simp only [step]
    grind

theorem pinned (b w : Nat → K) :
    mle (pin b) 20 w = mle b 6 (fun j => w (base+j)) := pin_upper b 13 w

/-- The nonzero portion of c occupies the lower half of the panel. -/
theorem padded_mle (b c : Nat → K) :
    mle b 6 (padded c) = (1-b 5)*mle b 5 (padded c) := by
  have zero : mle b 5 (fun j => padded c (2^5+j)) = 0 := by
    rw [←mle_eq,dot_total]
    apply zeros
    intro j _
    rw [padded,if_neg (by omega)]
    grind
  rw [mle,zero]
  grind

/-- The low six bits vary within this panel and carry the original query.
    The remaining fourteen bits select high index 16382. -/
def selector (b : Nat → K) := chi (fun i => b (6+i)) 14 row

theorem weight (b : Nat → K) (j : Nat) (hj : j < 64) :
    chi b 20 (base+j) = selector b * chi b 6 j := by
  rw [layout.1]
  exact LowRank.radix b 6 14 row j layout.2.2.2 hj

private theorem block_total (b z : Nat → K) :
    total (fun j => z j * chi b 20 (base+j)) 64 = selector b * mle b 6 z := by
  rw [←mle_eq b z,dot_total,←total_scaled]
  apply total_congr
  intro j hj
  rw [weight b j hj]
  grind

/-- The extension of any table after replacing the panel by a local function a. -/
theorem replace_mle (b w a : Nat → K) :
    mle b 20 (put w a) =
      mle b 20 w + selector b * (mle b 6 a - mle (pin b) 20 w) := by
  let f := fun i => w i * chi b 20 i
  let g := fun i => put w a i * chi b 20 i
  have h : ∀ i, i < base ∨ base + 64 ≤ i → g i = f i := by
    intro i hi
    dsimp only [g,f]
    rw [outside _ _ i hi]
  have block : total (fun j => g (base+j)) 64 = selector b * mle b 6 a := by
    rw [←block_total]
    apply total_congr
    intro j hj
    dsimp only [g]
    rw [inside _ _ j hj]
  have old : total (fun j => f (base+j)) 64 = selector b * mle (pin b) 20 w := by
    rw [pinned]
    exact block_total b (fun j => w (base+j))
  have t := change_sum f g base 64 64 h
  rw [layout.2.2.1,block,old] at t
  dsimp only [f,g] at t
  rw [←dot_total,←dot_total,mle_eq,mle_eq] at t
  rw [t]
  grind

/-- Evaluate the public weights using the original extension twice
    and the padded 29-word extension once, including at Boolean coordinates. -/
theorem extension (b w c : Nat → K) :
    mle b 20 (W w c) = mle b 20 w +
      chi (fun i => b (6+i)) 14 (2^14 - 2) *
        ((1-b 5)*mle b 5 (padded c) - mle (pin b) 20 w) := by
  rw [W,replace_mle,padded_mle]
  rfl

end Gap.Panel
#print axioms Gap.Panel.layout
#print axioms Gap.Panel.inside
#print axioms Gap.Panel.outside
#print axioms Gap.Panel.packing
#print axioms Gap.Panel.pinned
#print axioms Gap.Panel.padded_mle
#print axioms Gap.Panel.weight
#print axioms Gap.Panel.replace_mle
#print axioms Gap.Panel.extension
