import FastpqKeyText
import FastpqInvCode
import FastpqReturnSave

/-! Graviola arm64 Ed25519VerifyingKey::from_bytes, words 507 through 550.
The decoder returns 64 point bytes at the base of its caller's frame.
The success tail spills six vectors to overlapping temporaries, reloads
them at unaligned offsets and copies the encoded key before X and Y.
The frame, slice and return buffer denote distinct byte regions. -/
namespace Fastpq.Security.KeyStoreOps
open NoritoProof (Bytes)
open WideStack (Stack get put)
open AffineFrame (apart read)
set_option maxRecDepth 32768
set_option maxHeartbeats 2400000

inductive Op where
  | ldp (a b off : Nat)
  | key (a b : Nat)
  | x9 (d off : Nat)
  | stur (d off : Nat)
  | stp (a b below : Nat)
  | ldur (d off : Nat)
  | out (d off : Nat)

def pair (op a b base index : Nat) := InvCode.rn op a base + 1024*b + 32768*index
def vec (op d base off : Nat) := InvCode.rn op d base + 4096*off

def encode : Op → Nat
  | .ldp a b off => pair 0xad400000 a b 31 (off/16)
  | .key a b => pair 0xad400000 a b 22 0
  | .x9 d off => vec 0x3c800000 d 9 off
  | .stur d off => vec 0x3c800000 d 31 off
  | .stp a b below => pair 0xad000000 a b 29 (128-below/16)
  | .ldur d off => vec 0x3cc00000 d 31 off
  | .out d off => vec 0x3c800000 d 19 off

def copies : List Op := [
  .ldp 0 1 0,.x9 1 21,.ldp 2 3 32,.x9 2 37,.x9 3 53,.stur 0 112,
  .stp 0 1 144,.stp 2 3 112,.key 4 5,.stp 4 5 80,
  .stur 3 53,.stur 2 37,.stur 1 21,.stur 0 5,.stur 5 85,.stur 4 69]

def writes : List Op := [
  .ldur 0 69,.out 0 72,.ldur 0 85,.out 0 88,
  .ldur 0 5,.out 0 8,.ldur 0 21,.out 0 24,
  .ldur 0 37,.out 0 40,.ldur 0 53,.out 0 56]

def mov8 (n : Nat) := 0x52800008 + 32*n
def str8 (off : Nat) := InvCode.imm 0x39000000 8 19 off
def fp := 320
def x9 := 107
def frameSize := 336

def body : List Nat :=
  [0xb4000000 + 32*(520-507),mov8 2,0x14000000+(511-509),mov8 0,str8 1,mov8 1,str8 0,
   InvCode.ldp 29 30 31 fp,InvCode.ldp 20 19 31 304,
   InvCode.ldp 22 21 31 288,InvCode.ldp 28 27 31 272,
   InvCode.imm 0x91000000 31 31 frameSize,0xd65f03c0,
   mov8 0,InvCode.imm 0x91000000 9 31 x9] ++ (copies ++ writes).map encode ++
   [0x14000000 + (2^26+513-550)]

def Linked : Prop :=
  (KeyText.text.drop 507).take 44 = body ∧ body.length = 44 ∧
  (KeyText.text.drop 1).take 4 = [InvCode.stp 28 27 31 272,InvCode.stp 22 21 31 288,
    InvCode.stp 20 19 31 304,InvCode.stp 29 30 31 fp] ∧
  KeyText.text[5]? = some (InvCode.imm 0x91000000 29 31 fp) ∧
  KeyText.text[8]? = some (0x54000001 + 32*(510-8))

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl⟩

structure CPU where
  sp : Stack
  encoded : Stack
  dst : Stack
  base : Nat
  q : Nat → Bytes

def load (s : CPU) (d : Nat) (v : Bytes) := { s with q := fun i => if i=d then v else s.q i }
def stepWith (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack) (s : CPU) : Op → CPU
  | .ldp a b off => load (load s a (rd s.sp off 16)) b (rd s.sp (off+16) 16)
  | .key a b => load (load s a (rd s.encoded 0 16)) b (rd s.encoded 16 16)
  | .x9 d off => { s with sp := wr s.sp (x9+off) (s.q d) }
  | .stur d off => { s with sp := wr s.sp off (s.q d) }
  | .stp a b below =>
    { s with sp := wr (wr s.sp (fp-below) (s.q a)) (fp-below+16) (s.q b) }
  | .ldur d off => load s d (rd s.sp off 16)
  | .out d off => { s with dst := wr s.dst (s.base+off) (s.q d) }

def step := stepWith WideStack.get put

def execute (s : CPU) := (copies ++ writes).foldl step s

theorem width (s : Stack) (p n : Nat) : (get s p n).length = n := by simp [WideStack.get]

/-- A 32-byte pair of Q registers can be stored high-half first. -/
theorem adjacent (m : Stack) (d : Nat) (a b : Bytes) :
    put (put m d a) (d+a.length) b = put m d (a ++ b) ∧
    put (put m (d+a.length) b) d a = put m d (a ++ b) := by
  have h (i : Nat) :
      put (put m d a) (d+a.length) b i = put m d (a++b) i ∧
      put (put m (d+a.length) b) d a i = put m d (a++b) i := by
    by_cases low : i < d
    · simp (disch := omega) only [WideStack.outside]
      constructor <;> first | rfl | trivial
    by_cases hi : d+a.length ≤ i
    · rw [WideStack.outside (put m (d+a.length) b) d a i (.inr hi)]
      have e : put m d a i = m i := WideStack.outside _ _ _ _ (.inr hi)
      simp only [put,hi,show d ≤ i by omega,↓reduceIte,
        List.getElem?_append_right (show a.length ≤ i-d by omega),← Nat.sub_add_eq]
      simp only [put,show d ≤ i by omega,↓reduceIte] at e
      rw [e]
      constructor <;> first | rfl | trivial
    · simp only [put,hi,show d ≤ i by omega,↓reduceIte,
        List.getElem?_append_left (show i-d < a.length by omega)]
      constructor <;> first | rfl | trivial
  exact ⟨funext fun i => (h i).1,funext fun i => (h i).2⟩

theorem halves (s m : Stack) (p d : Nat) :
    put (put m d (get s p 16)) (d+16) (get s (p+16) 16) = put m d (get s p 32) ∧
    put (put m (d+16) (get s (p+16) 16)) d (get s p 16) = put m d (get s p 32) := by
  have e := adjacent m d (get s p 16) (get s (p+16) 16)
  have both : get s p 16 ++ get s (p+16) 16 = get s p 32 := by
    unfold WideStack.get
    rw [show 32 = 16+16 by decide,List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  rw [width,both] at e
  exact e

/-- X9 and FP address separate temporary ranges. X9 = SP + 107 and
FP = SP + 320. The overlapping second copy starts at SP + 5. -/
def high (s key : Stack) :=
  let t := put s 128 (get s 16 16)
  let t := put t 144 (get s 32 16)
  let t := put t 160 (get s 48 16)
  let t := put t 112 (get s 0 16)
  let t := put t 176 (get s 0 32)
  let t := put t 208 (get s 32 32)
  put t 240 (get key 0 32)

def shuffled (s key : Stack) :=
  let t := put (high s key) 37 (get s 32 32)
  let t := put t 5 (get s 0 32)
  put t 69 (get key 0 32)

def copied (s m : Stack) (d : Nat) :=
  let t := put m (d+72) (get s 69 32)
  let t := put t (d+8) (get s 5 32)
  put t (d+40) (get s 37 32)

private def raw (wr : Stack → Nat → Bytes → Stack) (m : Stack) (q0 q1 q2 q3 q4 q5 : Bytes) :=
  let t := wr m 128 q1
  let t := wr (wr (wr t 144 q2) 160 q3) 112 q0
  let t := wr (wr t 176 q0) 192 q1
  let t := wr (wr t 208 q2) 224 q3
  let t := wr (wr t 240 q4) 256 q5
  let t := wr (wr t 53 q3) 37 q2
  let t := wr (wr t 21 q1) 5 q0
  wr (wr t 85 q5) 69 q4

private theorem copyFlow (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (s : CPU) :
    let prior := wr s.sp 128 (rd s.sp 16 16)
    (copies.foldl (stepWith rd wr) s).sp =
      raw wr s.sp (rd s.sp 0 16) (rd s.sp 16 16) (rd prior 32 16) (rd prior 48 16)
        (rd s.encoded 0 16) (rd s.encoded 16 16) := by
  simp [copies,stepWith,load,raw,x9,fp]

theorem localCopy (s : CPU) :
    (copies.foldl step s).sp = shuffled s.sp s.encoded := by
  let prior := put s.sp 128 (get s.sp 16 16)
  have a : get prior 32 16 = get s.sp 32 16 := apart _ _ _ _ _ (.inl (by decide))
  have b : get prior 48 16 = get s.sp 48 16 := apart _ _ _ _ _ (.inl (by decide))
  rw [step,copyFlow,a,b,raw]
  rw [(halves s.sp _ 0 176).1,(halves s.sp _ 32 208).1,(halves s.encoded _ 0 240).1,
    (halves s.sp _ 32 37).2,(halves s.sp _ 0 5).2,(halves s.encoded _ 0 69).2]
  rfl

private def transport (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (src : Stack) (d : Nat) (m : Stack) (p q : Nat) :=
  wr (wr m (d+q) (rd src p 16)) (d+(q+16)) (rd src (p+16) 16)

private theorem writeFlow (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (s : CPU) :
    let t := transport rd wr s.sp s.base
    (writes.foldl (stepWith rd wr) s).dst = t (t (t s.dst 69 72) 5 8) 37 40 := by
  simp [writes,stepWith,load,transport]

theorem outputCopy (s : CPU) :
    (writes.foldl step s).dst = copied s.sp s.dst s.base := by
  have copy (m : Stack) (p q : Nat) :
      transport WideStack.get put s.sp s.base m p q = put m (s.base+q) (get s.sp p 32) := by
    rw [transport,← Nat.add_assoc]
    exact (halves s.sp m p (s.base+q)).1
  rw [step,writeFlow]
  rw [copy,copy,copy]
  rfl

theorem executed (s : CPU) :
    (execute s).sp = shuffled s.sp s.encoded ∧
    (execute s).dst = copied (shuffled s.sp s.encoded) s.dst s.base := by
  rw [execute,List.foldl_append,outputCopy,localCopy]
  exact ⟨localCopy s,rfl⟩

theorem fields (s key : Stack) :
    get (shuffled s key) 5 32 = get s 0 32 ∧
    get (shuffled s key) 37 32 = get s 32 32 ∧
    get (shuffled s key) 69 32 = get key 0 32 := by
  have hit (src m : Stack) (p d : Nat) :
      get (put m d (get src p 32)) d 32 = get src p 32 :=
    AffineFrame.read _ _ _ _ (width ..)
  simp (disch := simp only [width]; omega) only [shuffled,apart,hit,true_and]

theorem untouched (s key : Stack) (i : Nat) (hi : 272 ≤ i) :
    shuffled s key i = s i := by
  simp (disch := simp only [width]; omega) only [shuffled,high,WideStack.outside]

end Fastpq.Security.KeyStoreOps
