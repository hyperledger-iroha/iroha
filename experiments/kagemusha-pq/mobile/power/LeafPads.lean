import PadMix
import Quartet
import FourFold

/-!
Transpose the two round masks onto the leaf words of the last group.
Each quartet has one known multiplier, repeated on all four positions.
The shift by the fixed quadratic basis element is essential on odd limbs.
-/
namespace LeafPads
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose

/-- Coordinates of the extension, with the base embedding and the
    quadratic basis element used in the two-word representation. -/
structure Extension (F K : Type) [Field F] [Field K] extends PadMix.Coordinates F K where
  inject : F → K
  basis : K
  zero : inject 0 = 0
  add : ∀ a b, inject (a+b) = inject a + inject b
  mul : ∀ a b, inject (a*b) = inject a * inject b
  one : inject 1 = 1
  form : ∀ a b, pack (a,b) = inject a + basis * inject b

variable {F K : Type} [Field F] [Field K]

/-- Convert the chronological tape in PadMix to the head-first vector
    used by FourFold. -/
def ordered (p : PadMix.Pads K) : Vec (K × K) 2 := (p.1.2, p.2, ())

/-- Multiplier on a mixed base coordinate. -/
def beta (e : Extension F K) (s : Vec K 2) (k : Nat) : K :=
  let a := if k%8 < 4 then s.1 else s.2.1
  let x := if k%4 < 2 then a else a*a
  let t := if k%2 = 0 then 1 else e.basis
  t * (x - 1/2)

def linear (e : Extension F K) (s : Vec K 2) (h : PadMix.Head F) : K :=
  partialSum (fun i => beta e s i * e.inject (h ⟨i%8,by omega⟩)) 8

variable (e : Extension F K) (s : Vec K 2)

theorem fromHead (h : PadMix.Head F) :
    FourFold.carry 2 s (ordered (PadMix.group e.toCoordinates h)) 0 =
    linear e s h := by
  obtain ⟨a,b,⟨⟩⟩ := s
  let w (j : Fin 8) := e.inject (h j)
  simp only [ordered,PadMix.group,FourFold.carry,PadRounds.next,e.form]
  change _ = 0 + 1 * (a-1/2) * w 0 + e.basis * (a-1/2) * w 1 +
    1 * (a*a-1/2) * w 2 + e.basis * (a*a-1/2) * w 3 +
    1 * (b-1/2) * w 4 + e.basis * (b-1/2) * w 5 +
    1 * (b*b-1/2) * w 6 + e.basis * (b*b-1/2) * w 7
  unfold w
  grind

theorem addHead (h k : PadMix.Head F) :
    linear e s (fun j => h j + k j) = linear e s h + linear e s k := by
  have add (n : Nat) (f g : Nat → K) :
      partialSum (fun i => f i + g i) n = partialSum f n + partialSum g n := by
    induction n with
    | zero => simp only [partialSum];grind
    | succ n ih => simp only [partialSum,ih];grind
  unfold linear
  rw [← add]
  congr 1
  funext i
  rw [e.add,Semiring.left_distrib]

private theorem singleton (x : F) (j : Fin 8) :
    linear e s (fun i => if j.val = i.val then x else 0) = beta e s j * e.inject x := by
  obtain ⟨j,hj⟩ := j
  match j with
  | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 =>
    simp [linear, partialSum, e.zero, Semiring.mul_zero, Semiring.add_zero]; grind
  | _+8 => omega

theorem beta_period (i : Nat) : beta e s (i%8) = beta e s i := by
  unfold beta
  rw [Nat.mod_mod,Nat.mod_mod_of_dvd _ (show 4 ∣ 8 by decide),
    Nat.mod_mod_of_dvd _ (show 2 ∣ 8 by decide)]

private theorem eachOffset (t : PadMix.Tail F) (xs : List (Fin 20)) :
    linear e s (fun j => xs.foldr
      (fun k acc => if (8+k.val)%8 = j.val then t k + acc else acc) 0) =
    xs.foldr (fun k acc => beta e s (8+k.val) * e.inject (t k) + acc) 0 := by
  induction xs with
  | nil =>
    simp [List.foldr, linear, partialSum, e.zero, Semiring.mul_zero, Semiring.add_zero]
  | cons k xs ih =>
    let j : Fin 8 := ⟨(8+k.val)%8,by omega⟩
    let part := fun a : Fin 8 => xs.foldr
      (fun k acc => if (8+k.val)%8 = a.val then t k + acc else acc) 0
    have eq : (fun a : Fin 8 => if (8+k.val)%8 = a.val then t k + part a else part a) =
        (fun a => (if j.val = a.val then t k else 0) + part a) := by
      funext a
      unfold j
      dsimp only
      split <;> grind
    simp only [List.foldr_cons]
    rw [eq,addHead,singleton]
    change beta e s ((8+k.val)%8) * _ + _ = _
    rw [beta_period]
    exact congrArg (_ + ·) ih

private theorem list_sum (f : Nat → K) (n : Nat) :
    (List.finRange n).foldr (fun k acc => f k.val + acc) 0 = partialSum f n := by
  induction n generalizing f with
  | zero => rfl
  | succ n ih =>
    rw [List.finRange_succ,List.foldr_cons,List.foldr_map,head]
    exact congrArg (f 0 + ·) (ih (fun i => f (i+1)))

theorem append (f : Nat → K) (a b : Nat) :
    partialSum f (a+b) = partialSum f a + partialSum (fun i => f (a+i)) b := by
  induction b with
  | zero => simp only [Nat.add_zero,partialSum];grind
  | succ b ih => rw [Nat.add_succ,partialSum,ih,partialSum];grind

theorem congr_sum (n : Nat) (f g : Nat → K) (eq : ∀ i, i<n → f i = g i) :
    partialSum f n = partialSum g n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [partialSum,partialSum,eq n (by omega),ih (fun i h => eq i (by omega))]

/-- Same packing as mixing the 28 base words into eight slots, followed
    by pairing consecutive coordinates in chronological order. -/
def pack (e : Extension F K) (w : Nat → F) : Vec (K × K) 2 :=
  ordered (PadMix.mix e.toCoordinates (fun j => w j.val)).1

theorem mixed (w : Nat → F) :
    FourFold.carry 2 s (pack e w) 0 =
      partialSum (fun i => beta e s i * e.inject (w i)) 28 := by
  let f := fun i => beta e s i * e.inject (w i)
  change _ = partialSum f (8+20)
  simp only [pack,PadMix.mix]
  rw [fromHead,addHead,append]
  congr 1
  · exact (eachOffset e s (PadMix.tail (fun i => w i.val)) (List.finRange 20)).trans
      (list_sum (fun j => f (8+j)) 20)

def mean (inv : F) (y : Nat → F) (i : Nat) : F :=
  inv * (y (4*i) + y (4*i+1) + y (4*i+2) + y (4*i+3))

/-- Raw coefficient before restricting the support to 28 quartets. -/
def repeatFour (e : Extension F K) (s : Vec K 2) (inv : F) (j : Nat) :=
  beta e s (j/4) * e.inject inv

theorem transposeMean (inv : F) (y : Nat → F) (n : Nat) :
    partialSum (fun i => beta e s i * e.inject (mean inv y i)) n =
    partialSum (fun j => repeatFour e s inv j * e.inject (y j)) (4*n) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [Nat.mul_succ,append _ (4*n) 4,partialSum,ih]
    congr 1
    have d (i : Nat) (hi : i<4) : (4*n+i)/4 = n := by omega
    simp only [partialSum,repeatFour,Nat.add_zero,d 3 (by decide),d 2 (by decide),
       d 1 (by decide),show 4*n/4 = n by omega,mean,e.add,e.mul]
    grind

theorem truncate (f : Nat → K) (k n : Nat) (le : k ≤ n) :
    partialSum (fun j => if j < k then f j else 0) n = partialSum f k := by
  induction n with
  | zero => rw [show k=0 by omega];rfl
  | succ n ih =>
    by_cases h : k ≤ n
    · rw [partialSum,if_neg (by omega),ih h,Semiring.add_zero]
    · have eq : k = n+1 := by omega
      rw [eq]
      exact congr_sum _ _ _ (fun j hj => if_pos hj)

/-- Sparse addend to the last group's leaf weights. -/
def sparse (e : Extension F K) (s : Vec K 2) (inv : F) (j : Nat) : K :=
  if j < 112 then repeatFour e s inv j else 0

theorem mask (inv : F) (y : Nat → F) (n : Nat) (le : 112 ≤ n) :
    FourFold.carry 2 s (pack e (mean inv y)) 0 =
      partialSum (fun j => sparse e s inv j * e.inject (y j)) n := by
  rw [mixed,transposeMean]
  have eq : (fun j => sparse e s inv j * e.inject (y j)) =
     (fun j => if j < 112 then repeatFour e s inv j * e.inject (y j) else 0) := by
    funext j
    unfold sparse
    split <;> grind
  rw [eq,truncate _ _ _ le]

/-- Little endian address bits of an ordinary leaf index. -/
def digits : (n : Nat) → Nat → Bits n
  | 0, _ => ()
  | n+1, k => (decide (k%2=1), digits n (k/2))

theorem digits_number (n : Nat) (x : Bits n) : digits n (number n x) = x := by
  induction n with
  | zero => cases x;rfl
  | succ n ih =>
    obtain ⟨b,x⟩ := x
    rw [number,digits]
    have div : ((if b then 1 else 0)+2*number n x)/2 = number n x := by split <;> omega
    have bit : decide (((if b then 1 else 0)+2*number n x)%2 = 1) = b := by
      cases b <;> simp <;> omega
    rw [bit,div,ih]

theorem number_digits (n k : Nat) (lt : k < 2^n) : number n (digits n k) = k := by
  induction n generalizing k with
  | zero => rw [number];omega
  | succ n ih =>
    rw [Nat.pow_succ] at lt
    rw [digits,number,ih _ (by omega)]
    simp only [decide_eq_true_eq]
    split <;> omega

def asCube (n : Nat) (y : Nat → F) : Table F n := fun j => y (number n j)

/-- Each of the 28 quartets reads four consecutive leaves. The mean
    equals the blind-lane evaluation of the unique interpolant. -/
theorem meanOracle (c : Coset F 23) (half : c.step^(2^22) = -1)
    (inv : F) (norm : inv * 4 = 1) (y : Nat → F) (i : Fin 28) :
    mean inv y i.val =
      Quartet.lane 21 (recover c (asCube 23 y)) (false,false,())
        ((roots 23 c.start c.step (false,false,digits 21 i.val))^4) := by
  rw [← Quartet.oracle c half inv norm]
  let z := digits 21 i.val
  have num : number 21 z = i.val := number_digits _ _ (by omega)
  have order (b d : Bool) :
      number 23 (b,d,z) = 4*i.val + ((if b then 1 else 0) + 2 * (if d then 1 else 0)) := by
    change number ((21+1)+1) (b,d,z) = _
    rw [number,number,num]
    omega
  change _ = inv * Quartet.sum 21 (asCube 23 y) z
  unfold mean Quartet.sum
  simp only [asCube,order,Bool.false_eq_true,if_false,if_true]
  change _ = inv * (y (4*i.val) + y (4*i.val+2) + y (4*i.val+1) + y (4*i.val+3))
  grind

#print axioms fromHead
#print axioms mixed
#print axioms mask
#print axioms meanOracle
end LeafPads
