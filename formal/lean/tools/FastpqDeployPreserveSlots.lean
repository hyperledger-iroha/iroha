import FastpqDeploySpillCodec
import FastpqDeploySpillFrame
import FastpqDeployPadReturnResume

/-! The padding routine has one more saved pair than the update routine.
Its X28,X27 pair precedes the same four pairs used by update. The five
stores and loads use separate permission checks on either side of the
two platform jobs. The values on return are decoded from those bytes. -/
namespace Fastpq.Security.DeployPreserve.Pad
open ContextPad (Saved)
open DecoderRefinement (little writeLE)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open PlatformProcess (bytes allow)
open IteratorMapping (Process)
open DeployService (Resident)
open DeployPadReturn (Space Access patch patch_live patch_read patch_allow)
set_option maxRecDepth 24000
set_option maxHeartbeats 650000

def incoming (v : GuardSave.Bank) (ptr lr : Nat) : Saved :=
  ⟨(v 19).toNat,(v 20).toNat,ptr,(v 22).toNat,(v 23).toNat,(v 24).toNat,
    (v 27).toNat,(v 28).toNat,(v 29).toNat,lr⟩

abbrev Pairs := Nat → Option (Nat × Nat)

def slots (r : Saved) : Pairs := fun i =>
  if i = 448 then some (r.x29,r.x30)
  else if i = 432 then some (r.x20,r.x19)
  else if i = 416 then some (r.x22,r.x21)
  else if i = 400 then some (r.x24,r.x23)
  else if i = 384 then some (r.x28,r.x27)
  else none

private def four (r : Saved) : ContextUpdate.Saved :=
  ⟨r.x19,r.x20,r.x21,r.x22,r.x23,r.x24,r.x29,r.x30⟩

def encode (r : Saved) :=
  writeLE 8 r.x28 ++ (writeLE 8 r.x27 ++ DeploySpill.encode (four r))

def pack (stack : Pairs) : Option Bytes := do
  let (x28,x27) ← stack 384
  let (x24,x23) ← stack 400
  let (x22,x21) ← stack 416
  let (x20,x19) ← stack 432
  let (x29,x30) ← stack 448
  return encode ⟨x19,x20,x21,x22,x23,x24,x27,x28,x29,x30⟩

def decode (v : Bytes) : Option Pairs := do
  let rest := v.drop 8
  let r ← DeploySpill.decode (rest.drop 8)
  return slots ⟨r.x19,r.x20,r.x21,r.x22,r.x23,r.x24,little (rest.take 8),
    little (v.take 8),r.x29,r.x30⟩

theorem width (r : Saved) : (encode r).length = 80 := by
  simp only [encode,List.length_append,CompactFields.width,DeploySpill.width]

theorem decoded (v : GuardSave.Bank) {ptr lr : Nat} (f : ptr < 2^64) (g : lr < 2^64) :
    decode (encode (incoming v ptr lr)) = some (slots (incoming v ptr lr)) := by
  have word (x : UInt64) : little (writeLE 8 x.toNat) = x.toNat :=
    CompactFields.little_write 8 _ x.toNat_lt
  have fit (x : UInt64) : x.toNat%2^64 = x.toNat := Nat.mod_eq_of_lt x.toNat_lt
  simp only [decode,encode,incoming,List.take_left' (CompactFields.width 8 (v 28).toNat),
    List.drop_left' (CompactFields.width 8 (v 28).toNat),
    List.take_left' (CompactFields.width 8 (v 27).toNat),
    List.drop_left' (CompactFields.width 8 (v 27).toNat),DeploySpill.roundtrip,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def,DeploySpill.normalize,four,
    word,fit,Nat.mod_eq_of_lt f,Nat.mod_eq_of_lt g]

def save (m : Process) (base : Nat) (stack : Pairs) : Option Process := do
  guard (464 ≤ base)
  let v ← pack stack
  guard (allow m true (base-80) v.length)
  return patch m (base-80) v

def load (m : Process) (base : Nat) : Option Pairs := do
  guard (464 ≤ base)
  guard (allow m false (base-80) 80)
  decode (get (bytes m) (base-80) 80)

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process} {sig k msg : Bytes}

theorem separate (borrow : ChallengeInputs.Borrow a b sig k msg)
    {p : Nat} (lo : sp a-80 ≤ p) (hi : p < sp a) : ¬ PlatformSlices.Live a p := by
  have room : 1344 ≤ a.sp := borrow.room
  have first := borrow.signatureRegion
  have second := borrow.keyRegion
  have third := borrow.messageRegion
  unfold ChallengeInputs.below at first second third
  intro hit
  unfold PlatformSlices.Live PlatformSlices.Public PlatformBorrow.sigPtr PlatformBorrow.keyPtr
    PlatformBorrow.msgPtr at hit
  unfold sp at lo hi hit
  omega

theorem saved (room : Space a s cache) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Resident a s cache b m d) (acc : Access a m) (r : Saved) :
    ∃ t, save m (sp a) (slots r) = some t ∧ Resident a s cache b t d ∧ Access a t ∧
      get (bytes t) (sp a-80) 80 = encode r ∧ (DeploySig.Key a b m → DeploySig.Key a b t) := by
  have len := width r
  have lo := room.low
  have wr := acc true (sp a-80) (encode r).length (by omega) (by omega)
  have live := patch_live room h (sp a-80) (encode r) (by omega) (by omega)
  have read := patch_read wr
  rw [len] at read
  refine ⟨_,?_,⟨live.host,live.image,?_⟩,acc.same (patch_allow _ _ _),read,
    fun k => k.patch _ _ (by omega) (by omega)⟩
  · have packed : pack (slots r) = some (encode r) := rfl
    simp only [save,lo,packed,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some]
  · intro p hit
    have apart : p < sp a-80 ∨ sp a-80+(encode r).length ≤ p := by
      apply Classical.byContradiction
      intro overlap
      exact separate borrow (by omega) (by omega) hit
    rw [live.stored p hit,WideStack.outside _ _ _ _ apart]

theorem loaded (lo : 464 ≤ sp a) (acc : Access a m)
    (v : GuardSave.Bank) {ptr lr : Nat} (f : ptr < 2^64) (g : lr < 2^64)
    (read : get (bytes m) (sp a-80) 80 = encode (incoming v ptr lr)) :
    load m (sp a) = some (slots (incoming v ptr lr)) := by
  have rd := acc false (sp a-80) 80 (by omega) (by omega)
  simp only [load,lo,rd,read,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,decoded v f g]

#print axioms width
#print axioms decoded
#print axioms separate
#print axioms saved
#print axioms loaded
end Fastpq.Security.DeployPreserve.Pad
