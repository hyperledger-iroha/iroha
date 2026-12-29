import FastpqAffineFrame
import FastpqChallengeLink

/-! SP-relative frame in VerifyingKey::verify. The context occupies
[96,304). Its copy occupies [304,512). No store in this part of the
caller touches the saved scalar at [0,32). -/
namespace Fastpq.Security.ContextFrame
open WideStack (Stack get put)
open AffineFrame (read apart)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open SignatureInput (Sha.State)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

def move (s : Stack) (src dst n : Nat) : Stack := fun i =>
  if dst ≤ i ∧ i < dst+n then s (src+(i-dst)) else s i

theorem move_at (s : Stack) (src dst n i : Nat) :
    move s src dst n i = if dst ≤ i ∧ i < dst+n then s (src+(i-dst)) else s i := by rfl

theorem vector_store (s : Stack) (src dst n : Nat) :
    put s dst (get s src n) = move s src dst n := by
  funext i
  rw [move_at]
  split
  · next h =>
    have lt : i-dst < (get s src n).length := by simp only [WideStack.get,List.length_map,List.length_range]; omega
    simp only [put,h.1,↓reduceIte,List.getElem?_eq_getElem lt,Option.getD_some]
    simp [WideStack.get]
  · exact WideStack.outside _ _ _ i (by simp only [WideStack.get,List.length_map,List.length_range];omega)

/-- LDR Q2 at +288 precedes the last-half loads. The store at +480
combines Q1 from +272 with Q2. Neither source is modified in between. -/
def copy (s : Stack) : Stack :=
  let t := move s 224 432 32
  let t := move t 256 464 16
  let t := move t 272 480 32
  let t := move t 160 368 32
  let t := move t 192 400 32
  let t := move t 96 304 32
  move t 128 336 32

def Covered (s t : Stack) (f : Nat → Bool) : Prop :=
  (∀ i, i < 304 → t i = s i) ∧ ∀ i, t i = if f i then s (i-208) else s i

def mark (f : Nat → Bool) (p n i : Nat) := decide (p ≤ i ∧ i < p+n) || f i

private theorem step {s t : Stack} {f : Nat → Bool} (prev : Covered s t f)
    (src dst n : Nat) (bounds : 304 ≤ dst ∧ dst = src+208 ∧ dst+n ≤ 512) :
    Covered s (move t src dst n) (mark f dst n) := by
  constructor
  · intro i l
    rw [move_at,prev.1 _ l]
    simp only [show ¬ (dst ≤ i ∧ i < dst+n) from by omega,↓reduceIte]
  · intro i
    rw [move_at]
    by_cases h : dst ≤ i ∧ i < dst+n
    · rw [prev.1 (src+(i-dst)) (by omega)]
      simp [mark,h]
      congr 1; omega
    · simp only [mark,h,decide_false,Bool.false_or,↓reduceIte,prev.2 i]

theorem transfer (s : Stack) (i : Nat) :
    copy s i = if 304 ≤ i ∧ i < 512 then s (i-208) else s i := by
  have start : Covered s s (fun _ => false) := ⟨fun _ _ => rfl,fun _ => rfl⟩
  have a := step start 224 432 32 (by decide)
  have b := step a 256 464 16 (by decide)
  have c := step b 272 480 32 (by decide)
  have d := step c 160 368 32 (by decide)
  have e := step d 192 400 32 (by decide)
  have f := step e 96 304 32 (by decide)
  have g := step f 128 336 32 (by decide)
  rw [copy,g.2 i]
  simp only [mark,Bool.or_eq_true,decide_eq_true_eq,Bool.false_eq_true,or_false]
  split <;> split <;> first | rfl | omega

theorem region (s : Stack) (p n : Nat) (lo : 96 ≤ p) (hi : p+n ≤ 304) :
    get (copy s) (p+208) n = get s p n := by
  apply List.map_congr_left
  intro i mem
  have idx := List.mem_range.mp mem
  rw [transfer]
  split
  · congr 1; omega
  · omega

def init (s : Stack) (iv : Bytes) : Stack :=
  let z := List.replicate 32 (0 : UInt8)
  let t := put (put (put (put s 256 z) 224 z) 192 z) 160 z
  let t := put (put t 96 (iv.take 32)) 128 (iv.drop 32)
  put t 288 (List.replicate 16 0)

def initial (s : Stack) := init s (ChallengeLink.ivBytes.map Nat.toUInt8)

theorem empty (s : Stack) :
    get (initial s) 96 64 = ChallengeLink.ivBytes.map Nat.toUInt8 ∧
    get (initial s) 160 128 = List.replicate 128 0 ∧
    get (initial s) 288 16 = List.replicate 16 0 := by
  exact ⟨rfl,rfl,rfl⟩

def update (s : Stack) (buf : Bytes) (used : Nat) : Stack :=
  put (put s 160 buf) 288 (writeLE 8 used)

def words (s : Stack) :=
  ScalarWords.load 8 (get s 304 64)

def counters (s : Stack) := (little (get s 496 8),little (get s 504 8))

theorem fields (s : Stack) (buf : Bytes) (n : buf.length = 128) :
    let t := copy (update (initial s) buf 96)
    words t = (let u := SignatureInput.Sha.iv
      [u.a,u.b,u.c,u.d,u.e,u.f,u.g,u.h]) ∧
    get t 368 128 = buf ∧ counters t = (96,0) := by
  have a := region (update (initial s) buf 96) 96 64 (by decide) (by decide)
  have b := region (update (initial s) buf 96) 160 128 (by decide) (by decide)
  have c := region (update (initial s) buf 96) 288 8 (by decide) (by decide)
  have d := region (update (initial s) buf 96) 296 8 (by decide) (by decide)
  dsimp only [words,counters]
  rw [a,b,c,d,update,apart _ 96 64 _ _ (Or.inl (by decide)),
    apart _ 96 64 _ _ (Or.inl (by decide)),(empty s).1,ChallengeLink.iv_eq,
    apart _ 160 128 _ _ (Or.inl (by decide)),read _ _ _ _ n,
    read _ _ _ _ (CompactFields.width 8 96),apart _ 296 8 _ _ (Or.inr (by decide)),
    apart _ 296 8 _ _ (Or.inr (by omega))]
  exact ⟨rfl,rfl,rfl⟩

/-- LSR, LSL, ADDS, ADC, then two REV instructions. X8 initially
contains the full-block count and X10 the residual byte count. -/
def suffix (used blocks : Nat) : Bytes :=
  let x11 := blocks / 2^54
  let x12 := used / 2^61
  let x10 := used * 8 % 2^64
  let total := x10 + (blocks*1024 % 2^64)
  let x8 := total % 2^64
  let x10 := (x12+x11+total/2^64)%2^64
  (writeLE 8 x10).reverse ++ (writeLE 8 x8).reverse

theorem length_field : suffix 96 0 = (writeLE 16 768).reverse := by rfl

end Fastpq.Security.ContextFrame
