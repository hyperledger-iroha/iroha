import FastpqAffineArgs

/-! Local stack bytes of Graviola's arm64 verify at entry to its
double-scalar routine. Q4 holds zero from digest serialization. The
scratch slots at SP+96, SP+304 and SP+512 are each reused. -/
namespace Fastpq.Security.AffineFrame
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack put get sp dst src)
open SignatureInput (Point affine)
open DecoderRefinement (writeLE little)
open CompactFields (width)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

theorem apart (s : Stack) (p n q : Nat) (bs : Bytes)
    (sep : p+n ≤ q ∨ q+bs.length ≤ p) :
    get (put s q bs) p n = get s p n := by
  apply List.map_congr_left
  intro i hi
  have lt := List.mem_range.mp hi
  exact WideStack.outside _ _ _ _ (by omega)

theorem read (s : Stack) (p n : Nat) (bs : Bytes) (size : bs.length = n) :
    get (put s p bs) p n = bs := size ▸ WideStack.readBack _ _ _

def zero (n : Nat) : Bytes := List.replicate n 0

/-- The last three stores are STP Q2,Q4 at +544, STP Q4,Q4 at +528 and
STR Q4 at +512. The low half of the first store is overwritten. -/
def wipe (s : Stack) (p : Nat) (q2 : Bytes) :=
  put (put (put (put s (p+32) q2) (p+48) (zero 16)) (p+16) (zero 32)) p (zero 16)

theorem zeroed (s : Stack) (p : Nat) (q2 : Bytes) :
    get (wipe s p q2) p 64 = zero 64 := by
  have hit (m : Stack) (j n i : Nat) (lo : j ≤ i) (hi : i < j+n) :
      put m j (zero n) i = 0 := by
    simp only [put,lo,↓reduceIte,zero]
    rw [List.getElem?_eq_getElem (by rw [List.length_replicate];omega),List.getElem_replicate]
    rfl
  apply List.ext_getElem
  · simp [WideStack.get,zero]
  · intro i _ hi
    simp only [WideStack.get,List.getElem_map,List.getElem_range,zero,List.getElem_replicate]
    simp only [zero,List.length_replicate] at hi
    unfold wipe
    by_cases first : i < 16
    · exact hit _ _ _ _ (by omega) (by omega)
    rw [WideStack.outside _ _ _ _ (by simp only [zero,List.length_replicate]; omega)]
    by_cases second : i < 48
    · exact hit _ _ _ _ (by omega) (by omega)
    rw [WideStack.outside _ _ _ _ (by simp only [zero,List.length_replicate]; omega)]
    exact hit _ _ _ _ (by omega) (by omega)

theorem below (s : Stack) (p : Nat) (q2 : Bytes) (i : Nat) (lt : i+32 ≤ p) :
    get (wipe s p q2) i 32 = get s i 32 := by
  rw [wipe,apart _ _ _ _ _ (Or.inl lt),apart _ _ _ _ _ (Or.inl (by omega)),
    apart _ _ _ _ _ (Or.inl (by omega)),apart _ _ _ _ _ (Or.inl (by omega))]

def copyS (a : Caller) (s : Stack) (sig : Bytes) :=
  let f := ScalarMachine.save a sig
  let tmp := put s f.ptr f.scalar
  put tmp (sp a) (get tmp (sp a+96) 32)

theorem copied (a : Caller) (s : Stack) (sig : Bytes) (size : sig.length = 64) :
    get (copyS a s sig) (sp a) 32 = sig.drop 32 := by
  have n : (sig.drop 32).length = 32 := by simp [size]
  have h : (ScalarMachine.save a sig).scalar = sig.drop 32 := List.take_of_length_le (by omega)
  have ptr : (ScalarMachine.save a sig).ptr = sp a+96 := rfl
  rw [copyS,ptr,h,read _ _ _ _ n,read _ _ _ _ n]

/-- The digest is read from +512 and the remainder written at +304.
The two paired loads at +304 and +96 supply the new scalar and X.
The Y coordinate comes from the second half of the borrowed point. -/
def frame (a : Caller) (s : Stack) (sig : Bytes)
    (t : SignatureInput.Sha.State) (k x y : Nat) : Stack :=
  let buf := WideStack.write a (copyS a s sig) t
  let result := put buf (dst a) (writeLE 32 k)
  let saved := put result (sp a+32) (get result (dst a) 32)
  let negated := put (put saved (sp a+96) (zero 32)) (sp a+96) (writeLE 32 x)
  let lo := get negated (sp a+96) 32
  let scratch := put negated (src a) lo
  let pair := put (put scratch (dst a) lo) (dst a+32) (writeLE 32 y)
  wipe pair (src a) ((writeLE 32 y).take 16)

structure Pointers where
  out : Nat
  challenge : Nat
  point : Nat
  scalar : Nat

def ptr (a : Caller) : Pointers := ⟨src a,sp a+32,dst a,sp a⟩

theorem layout (a : Caller) :
    let p := ptr a
    p.scalar = sp a ∧ p.scalar+32 ≤ p.challenge ∧ p.challenge+32 ≤ p.point ∧
    p.point+64 ≤ p.out ∧ p.out+64 ≤ a.sp-80 ∧
    p.scalar%16 = 0 ∧ p.challenge%16 = 0 ∧ p.point%16 = 0 ∧ p.out%16 = 0 := by
  have lo := a.low
  have al := a.aligned
  dsimp only [ptr,src,dst,sp]
  omega

theorem fields (a : Caller) (s : Stack) (sig : Bytes) (size : sig.length = 64)
    (t : SignatureInput.Sha.State) (k x y : Nat) :
    let m := frame a s sig t k x y
    let p := ptr a
    get m p.out 64 = zero 64 ∧ get m p.challenge 32 = writeLE 32 k ∧
    get m p.point 32 = writeLE 32 x ∧ get m (p.point+32) 32 = writeLE 32 y ∧
    get m p.scalar 32 = sig.drop 32 := by
  dsimp only [ptr,frame]
  rw [read _ _ _ _ (width 32 k),read _ _ _ _ (width 32 x)]
  have sep := (WideStack.regions a).2.2.2.1
  have d : dst a = sp a+304 := rfl
  refine ⟨zeroed ..,?_,?_,?_,?_⟩
  · rw [below _ _ _ _ (by omega)]
    repeat rw [apart _ _ _ _ _ (Or.inl (by omega))]
    exact read _ _ _ _ (width ..)
  · rw [below _ _ _ _ (by omega),apart _ _ _ _ _ (Or.inl (by omega))]
    exact read _ _ _ _ (width ..)
  · rw [below _ _ _ _ (by omega)]
    exact read _ _ _ _ (width ..)
  · rw [below _ _ _ _ (by omega)]
    unfold WideStack.write
    repeat rw [apart _ _ _ _ _ (Or.inl (by omega))]
    exact copied a s sig size

def args (a : Caller) (m : Stack) : Nat × Point × Nat :=
  let p := ptr a
  (little (get m p.challenge 32),
    affine (little (get m p.point 32)) (little (get m (p.point+32) 32)),
    little (get m p.scalar 32))

theorem exact_args (a : Caller) (s : Stack) (sig : Bytes) (size : sig.length = 64)
    (t : SignatureInput.Sha.State) (k x y : Nat)
    (hk : k < SignatureInput.order) (hx : x < SignatureInput.prime) (hy : y < SignatureInput.prime) :
    args a (frame a s sig t k x y) = (k,affine x y,little (sig.drop 32)) := by
  obtain ⟨_,challenge,lo,hi,scalar⟩ := fields a s sig size t k x y
  simp only [args,challenge,lo,hi,scalar,AffineArgs.read x hx,AffineArgs.read y hy,
    CompactFields.little_write 32 k (Nat.lt_trans hk (by decide))]

end Fastpq.Security.AffineFrame
