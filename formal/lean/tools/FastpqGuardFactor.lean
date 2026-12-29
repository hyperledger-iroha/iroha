import FastpqGuardHandoff

/-! Words 166–179 of the strict key test build the left operand in
the caller's stack. The two Q loads supply four limbs. A MOVZ and
three MOVKs construct the last limb in X8 before STUR. -/
namespace Fastpq.Security.GuardFactor
open StrictField (Fp)
open GuardText (strict strictEntry productEntry negativeEntry)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

structure Layout where
  pair : Nat
  last : Nat
  left : Nat
  right : Nat
  result : Nat
  word : Nat
  deriving BEq, DecidableEq

def decode (ws : List Nat) : Option Layout := do
  let [a,b,c,d,st,m0,m1,m2,m3,tail,x8,x0,x1,bl] := (ws.drop 166).take 14 | none
  guard (a%32 == 8 && c%32 == 8 && a/2^31 == 1 && c/2^31 == 1 &&
    a/2^24%32 == 16 && c/2^24%32 == 16)
  let fixed := fun w => w/2^22*2^22 + w%1024
  guard (fixed b == 0x3dc00100 && fixed d == 0x3dc00101)
  guard (GuardControl.address 0 strictEntry ws 166 16 == negativeEntry &&
    GuardControl.address 0 strictEntry ws 168 16 == negativeEntry + 16)
  guard (st/2^22 == 0xad000000/2^22 && st%32768 == 0x6a0 &&
    tail/2^21 == 0xf8000000/2^21 && tail%4096 == 0x3a8)
  let mov := fun w => w/2^21*2^21 + w%32
  guard (mov m0 == 0xd2800008 && mov m1 == 0xf2a00008 &&
    mov m2 == 0xf2c00008 && mov m3 == 0xf2e00008)
  guard (fixed x8 == 0xd10003a8 && fixed x0 == 0xd10003a0 && fixed x1 == 0x910003e1)
  guard (bl/2^26 == 37 && GuardControl.target (strictEntry+4*179) bl == productEntry)
  let half := GuardConstants.half
  let word := half m0 + 2^16*(half m1 + 2^16*(half m2 + 2^16*half m3))
  let imm := fun w => w/1024%4096
  let i := st/32768%128
  let j := tail/4096%512
  guard (i < 64 && 256 ≤ j)
  return ⟨16*i,512-j,imm x0,imm x1,imm x8,word⟩

def layout : Layout := ⟨144,144,176,176,216,GuardConstants.finalWord⟩

theorem decoded : decode strict = some layout := by decide +kernel

theorem literals {slide : Nat} (v : ScalarLink.Valid slide) :
    GuardControl.address slide strictEntry strict 166 16 = slide+negativeEntry ∧
    GuardControl.address slide strictEntry strict 168 16 = slide+(negativeEntry+16) :=
  ⟨GuardControl.relocated v _ _ _ _ _ (by decide +kernel),
    GuardControl.relocated v _ _ _ _ _ (by decide +kernel)⟩

def materialize (s : Stack) (base fp : Nat) (k : Layout) :=
  let q0 := GuardText.negative.take 16
  let q1 := GuardText.negative.drop 16
  let pair := put s (base+k.pair) (q0++q1)
  put pair (fp-k.last) (writeLE 8 k.word)

theorem built (s : Stack) :
    materialize s 560 880 layout = GuardPre.write s 704 GuardConstants.negative := by
  have data : GuardConstants.negBytes = GuardPre.bytes GuardConstants.negative := by rfl
  have join := (KeyStoreOps.adjacent s 704 GuardText.negative
    (writeLE 8 GuardConstants.finalWord)).1
  rw [← GuardConstants.negBytes, data] at join
  exact join

def operand (b : Fp) := GuardProduct.run GuardConstants.negative b

def effect (s : Stack) (b : Fp) :=
  GuardPre.write (materialize s 560 880 layout) 664 (operand b)

def multiply (s : Stack) (base fp : Nat) (k : Layout) : Option Stack := do
  let t := materialize s base fp k
  let a ← GuardPre.read t (fp-k.left)
  let b ← GuardPre.read t (304+k.right)
  return GuardPre.write t (fp-k.result) (GuardProduct.run a b)

def invoke (s : Stack) (base fp : Nat) := (decode strict).bind (multiply s base fp)

theorem returned (s : Stack) (base fp : Nat) (b : Fp) (reg : base = 560 ∧ fp = 880)
    (den : get s 480 40 = GuardPre.bytes b) :
    invoke s base fp = some (effect s b) := by
  rcases reg with ⟨rfl,rfl⟩
  have hb : GuardPre.read s 480 = some b := by
    rw [GuardPre.read,den,GuardPre.roundtrip]
  rw [invoke,decoded,Option.bind_some,multiply,effect,built]
  simp only [layout,show 880-176 = 704 by decide,show 304+176 = 480 by decide,
    GuardPre.stored,GuardPre.other _ 480 704 _ (by decide),hb,Option.bind_eq_bind,Option.bind_some]
  rfl

theorem result (s : Stack) (b : Fp) :
    GuardPre.read (effect s b) 664 = some (operand b) :=
  GuardPre.stored ..

theorem other (s : Stack) (b : Fp) (p n : Nat) (h : p+n ≤ 664 ∨ 744 ≤ p) :
    get (effect s b) p n = get s p n := by
  rw [effect,built,GuardPre.write,GuardPre.write]
  rw [AffineFrame.apart _ _ _ _ _ (by rw [GuardPre.width];omega),
    AffineFrame.apart _ _ _ _ _ (by rw [GuardPre.width];omega)]

end Fastpq.Security.GuardFactor
