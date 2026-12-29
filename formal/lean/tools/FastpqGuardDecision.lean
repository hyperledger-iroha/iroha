import FastpqGuardImage
import FastpqGuardStack
import FastpqGuardWiring
import FastpqGuardCanonical
import FastpqGuardZero
import FastpqGuardCopy
import FastpqGuardRead
import FastpqGuardField
import FastpqGuardPoint

/-! First call of verify_borrowed. On rejection the point decoder
and small-order predicate affect the reported reason. Quantify over
all their return values when proving the Boolean decision.
TODO: establish the external diagnostic routines' own return values. -/
namespace Fastpq.Security.GuardDecision
open NoritoProof (Bytes)
open IteratorMapping (Process)
open ScalarLink (Valid)
open SignatureInput (decodePoint signBit yPart)
open DecoderRefinement (little writeLE)
open GuardText (validate)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

def strict (key : Bytes) :=
  if width : key.length = 32 then
    GuardCanonical.run key && GuardField.member (GuardRead.run key width)
  else false

theorem strict_eq (key : Bytes) : strict key = StrictSource.strict key := by
  rw [StrictSource.strict_eq,strict,FiatPoint.strict]
  split
  · rename_i width
    rw [GuardCanonical.correct key width,GuardField.member_eq,GuardRead.correct]
  · rfl

theorem point (key : Bytes) : strict key = true ↔ ∃ p, decodePoint key = some p := by
  rw [strict_eq]
  constructor
  · exact GuardPoint.exists_point
  · rintro ⟨p,h⟩
    rw [StrictSource.criterion]
    cases eq : SignatureInput.canonicalBytes key && SignatureInput.member (SignatureInput.yPart key) with
    | true => rfl
    | false =>
      simp [decodePoint,eq,guard] at h
      exact nomatch (show none = some p from h)

/-- Packing discards the sign. Reattaching exactly the submitted bit
to the canonical residue reconstructs the original accepted key. -/
theorem reassemble (key : Bytes) (pass : strict key = true) :
    ∃ h : key.length = 32,
      let bs := GuardPack.run (GuardRead.run key h)
      little bs = yPart key ∧ writeLE 32 (little bs + 2^255 * signBit key) = key := by
  obtain ⟨p,ok⟩ := (point key).mp pass
  obtain ⟨h,lt,_,_,_,back⟩ := SignatureInput.strict ok
  refine ⟨h,?_⟩
  simp only [(GuardPack.recovered _).2,GuardRead.correct,FiatPoint.read_eq,
    StrictField.val_decode,Nat.mod_eq_of_lt lt,back,and_self]

def Sites : Prop :=
  BorrowedLink.borrowed.take 2 = [0xf100803f,0x540005a1] ∧
  (BorrowedLink.borrowed.drop 12).take 4 = [0xaa0003f6,0x97f8efde,0xb100041f,0x54000321] ∧
  (BorrowedLink.borrowed.drop 46).take 2 = [0xd2800000,0xd65f03c0] ∧
  validate.take 9 = [0xd10643ff,0xa9174ff4,0xa9187bfd,0x910603fd,0xaa0003f3,
    0x940000e8,0x36000060,0x92800000,0x14000038] ∧
  validate.drop 51 = [0x9400022c,0x36000160,0x910003e0,0x94125557,0x7100001f,
    0x52800088,0x9a881500,0x14000006,0x52800020,0x14000004,0x52800040,0x14000002,
    0x52800060,0xa9587bfd,0xa9574ff4,0x910643ff,0xd65f03c0]
  deriving Decidable

theorem sites : Sites := by decide +kernel

/-- MOVN on the success path, MOVZ and CINC on the error paths. -/
def imm (i : Nat) : UInt64 := (validate[i]! / 32 % 65536).toUInt64

def status (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) : UInt64 :=
  if pass then ~~~(imm 7)
  else if zero then imm 59
  else if tag = 0 then imm 61
  else if !canonical then imm 63
  else if small = 0 then imm 56 + 1 else imm 56

/-- CMN X0, #1 followed by B.NE to the adapter epilogue. -/
def proceeds (x : UInt64) := x + 1 == 0

theorem independent (pass zero : Bool) (tag : UInt64) (canonical : Bool) (small : UInt32) :
    proceeds (status pass zero tag canonical small) = pass := by
  cases pass <;> cases zero <;> cases canonical <;>
    by_cases t : tag = 0 <;> by_cases s : small = 0 <;>
    simp only [status,t,s,↓reduceIte,Bool.not_true,Bool.not_false,Bool.false_eq_true] <;> rfl

def result (key : Bytes) (tag : UInt64) (small : UInt32) :=
  if key.length = 32 then
    status (strict key) (GuardZero.run key) tag (GuardCanonical.run key) small
  else 0

def reason (key : Bytes) (tag : UInt64) (small : UInt32) : UInt64 :=
  if key.length ≠ 32 then 0
  else if StrictSource.strict key then 0xffffffffffffffff
  else if key.all (· == 0) then 1
  else if tag = 0 then 2
  else if !SignatureInput.canonicalBytes key then 3
  else if small ≠ 0 then 4 else 5

theorem classification (key : Bytes) (tag : UInt64) (small : UInt32) :
    result key tag small = reason key tag small := by
  by_cases width : key.length = 32
  · simp only [result,reason,width,ne_eq,not_true_eq_false,↓reduceIte,strict_eq,
      GuardZero.correct _ width,GuardCanonical.correct _ width,status,ite_not]
    rfl
  · simp only [result,reason,width,ne_eq,not_false_eq_true,↓reduceIte]

theorem observed (key : Bytes) (tag : UInt64) (small : UInt32) :
    proceeds (result key tag small) = strict key := by
  by_cases h : key.length = 32
  · simp only [result,h,↓reduceIte,independent]
  · simp only [result,strict,h,↓reduceIte]
    rfl

/-- The result of the observation above, with diagnostics erased. The
image check is a precondition for interpreting these words. -/
def run (m : Process) (slide : Nat) (key : Bytes) : Option Bool := do
  let code ← ContextLink.words m (slide+BorrowedLink.entry) 66
  guard (code = BorrowedLink.borrowed)
  if key.length ≠ 32 then return false
  guard (GuardImage.check m slide)
  return strict key

variable {m : Process} {slide : Nat}

theorem decision (h : GuardLink.Mapped m slide) (v : Valid slide) (key : Bytes) :
    run m slide key = some (strict key) := by
  simp only [run,(BorrowedLink.code h.1 v).1,Option.bind_some,guard,↓reduceIte,
    GuardImage.ready h v,bind,pure]
  by_cases n : key.length = 32
  · simp [n]
  · simp [n,strict]

theorem returned (h : GuardLink.Mapped m slide) (v : Valid slide) (key : Bytes)
    (tag : UInt64) (small : UInt32) : run m slide key = some (proceeds (result key tag small)) := by
  rw [decision h v,observed]

theorem accepts (h : GuardLink.Mapped m slide) (v : Valid slide) (key : Bytes) :
    run m slide key = some true ↔ ∃ p, decodePoint key = some p := by
  rw [decision h v,Option.some.injEq,point]

structure Checked (m : Process) (slide : Nat) : Prop where
  image : GuardImage.Checked m slide
  constant : (GuardText.strict.drop 171).take 5 =
    [0xd296dfe8,0xf2b9dc48,0xf2c406c8,0xf2e000a8,0xf81703a8] ∧
    GuardConstants.finalWord = 0x52036cee2b6ff
  sameKey : ∀ key, strict key = true → ∃ h : key.length = 32,
    let bs := GuardPack.run (GuardRead.run key h)
    little bs = yPart key ∧ writeLE 32 (little bs + 2^255 * signBit key) = key
  sites : Sites
  canonical : GuardCanonical.Checked
  zero : GuardZero.Checked
  copy : GuardCopy.Checked
  read : GuardRead.Checked
  stack : GuardStack.Checked
  pack : GuardPack.Checked
  inlineProof : GuardWiring.Checked
  carry : GuardCarry.Checked
  product : GuardProduct.Checked
  square : GuardSquare.Checked
  writes : ∀ (f : GuardPower.Frame StrictField.Fp) src dst n x, f.slot src = some x →
    ∃ g, GuardPower.execute GuardSquare.run GuardProduct.run f (.sq dst src n) = some g ∧
      g.slot src = some (GuardSquare.run x n) ∧ g.slot dst = some (GuardSquare.run x n)
  counts : GuardPower.body.all GuardPower.safe = true
  power : GuardPower.code = GuardText.pow58
  compare : (GuardText.strict.drop 98).take 4 = GuardCompare.sequence ∧
    (GuardText.strict.drop 114).take 4 = GuardCompare.sequence ∧
    (GuardText.root.drop 35).take 4 = GuardCompare.sequence ∧
    (GuardText.root.drop 84).take 4 = GuardCompare.sequence ∧
    (GuardText.preimage.drop 158).take 5 = GuardCompare.sequence ++ [0x1a9f17e0]
  diagnostic : ∀ key tag small, result key tag small = reason key tag small
  independent : ∀ key tag small, run m slide key = some (proceeds (result key tag small))
  exact : ∀ key, run m slide key = some true ↔ ∃ p, decodePoint key = some p

theorem checked (h : GuardLink.Mapped m slide) (v : Valid slide) : Checked m slide :=
  ⟨GuardImage.checked h v,GuardConstants.build,reassemble,sites,GuardCanonical.checked,GuardZero.checked,GuardCopy.checked,
    GuardRead.checked,GuardStack.checked,GuardPack.checked,GuardWiring.checked,GuardCarry.checked,
    GuardProduct.checked,GuardSquare.checked,GuardPower.both GuardSquare.run GuardProduct.run,GuardPower.ranges,
    GuardPower.linked,GuardCompare.sites,classification,returned h v,accepts h v⟩

end Fastpq.Security.GuardDecision
