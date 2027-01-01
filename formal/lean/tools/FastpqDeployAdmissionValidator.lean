import FastpqDeployAdmissionCode

/-! The arm at 155 checks the key length and saves the incoming
message, its length and the result pointer in X25, X24 and X27. Word
161 calls the linked validator with the actual stack, registers and
memory. The comparison at its return selects 297 or 164. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployFile (fetch)
open DeployConsumer (Image moveArgs invoke test)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployMach (fileSize)
open DeployWords (validateEntry)
open SignatureInput (Point decodePoint)
open NoritoProof (Bytes)
set_option maxHeartbeats 900000
set_option maxRecDepth 24000

variable {disk : Stack} {a : CPU} {h s : Nat} {k : Bytes} {q : Point}

/-- CMP X19,#32 and the forward B.NE. -/
def keyLength (s : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem s a.pc).bind fun cmp =>
    if cmp = 0xf100827f then
      (fetch a.mem s (a.pc+4)).bind fun branch =>
        if branch/2^24 = 0x54 ∧ branch%32 = 1 ∧ branch/32%2^19 < 2^18 then
          some {a with pc := a.pc+4+(if a.reg 19 = 32 then 4 else 4*(branch/32%2^19))}
        else none
    else none

/-- Stop at the length error target if the key has the wrong size. -/
def validator (s : Nat) (a : CPU) (v w : Volatile) : Option CPU :=
  (keyLength s a).bind fun t =>
    if t.pc = a.pc+8 then ((moveArgs s t).bind (invoke s v w)).bind (test s)
    else some t

theorem keyLength_eq (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 155) :
    keyLength s a = some {a with pc := pc s (if a.reg 19 = 32 then 157 else 243)} := by
  have read : fetch a.mem s (pc s 155) = some 0xf100827f := word img ok 155 (by decide)
  have br : fetch a.mem s (pc s 155+4) = some 0x54000ae1 := word img ok 156 (by decide)
  rw [keyLength,pos,read,Option.bind_some,selected rfl,br,Option.bind_some,
    selected (show (0x54000ae1:Nat)/2^24 = 0x54 ∧ 0x54000ae1%32 = 1 ∧
      0x54000ae1/32%2^19 < 2^18 by decide)]
  by_cases e : a.reg 19 = 32 <;> simp only [e,↓reduceIte] <;> rfl

theorem wrong_length (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 155) (len : a.reg 19 ≠ 32) (v w : Volatile) :
    validator s a v w = some {a with pc := pc s 243} := by
  rw [validator,keyLength_eq img ok pos,Option.bind_some]
  have skipped : pc s 243 ≠ a.pc+8 := by rw [pos]; unfold pc; omega
  simp only [len,skipped,↓reduceIte]

private def beforeCall (s : Nat) (a : CPU) : CPU :=
  {a with pc := pc s 161
          reg := set (set (set (set a.reg 24 (a.reg 3)) 25 (a.reg 2)) 27 (a.reg 8)) 0 (a.reg 23)}

private def validatorRegs (s : Nat) (a : CPU) : Bank :=
  set (beforeCall s a).reg 30 (pc s 162).toUInt64

private theorem copied (img : Image disk a.mem h s) (ok : check fileSize disk = true) :
    moveArgs s {a with pc := pc s 157} = some (beforeCall s a) := by
  have code : ((words.drop 157).take 4).mapM GuardSave.decode =
      some [.mov 24 3,.mov 25 2,.mov 27 8,.mov 0 23] := rfl
  change (DeployFile.instructions a.mem s (pc s 157) 4).bind _ = _
  rw [block img ok 157 4 (by decide),Option.bind_some,GuardSave.run,code,Option.map_some]
  rfl

theorem validator_destination (s : Nat) :
    GuardControl.target (pc s 161) 0x97fbb226 = s+validateEntry := by
  rw [show pc s 161 = s+(entry+4*161) by unfold pc; omega,
    GuardControl.shifted s _ _ (by decide)]
  rfl

private theorem invoked (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (depth : 2576 ≤ a.sp) (v w : Volatile) :
    invoke s v w (beforeCall s a) =
      DeployPhysicalLinked.run v w a.mem (a.sp-1216) s (validatorRegs s a) := by
  have call : DeployConsumer.link s (beforeCall s a) =
      some (CPU.mk a.sp (s+validateEntry) (validatorRegs s a) a.mem) := by
    have rd : fetch a.mem s (pc s 161) = some 0x97fbb226 := word img ok 161 (by decide)
    rw [DeployConsumer.link]
    simp only [beforeCall,rd,Option.bind_some,validator_destination]
    rfl
  rw [invoke,call,Option.bind_some]
  exact selected (show s+validateEntry = s+validateEntry ∧ 1216 ≤ a.sp from ⟨rfl,by omega⟩)

theorem validator_test (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 162) :
    test s a =
      some {a with pc := pc s (if GuardDecision.proceeds (a.reg 0) then 297 else 164)} := by
  have cmp : DeployConsumer.compare s a =
      some ({a with pc := pc s 163},GuardDecision.proceeds (a.reg 0)) := by
    have rd : fetch a.mem s (pc s 162) = some 0xb100041f := word img ok 162 (by decide)
    rw [DeployConsumer.compare,pos,rd]
    rfl
  have br : fetch a.mem s (pc s 163) = some 0x540010c0 := word img ok 163 (by decide)
  rw [test,cmp,Option.bind_some,DeployConsumer.branchEq]
  simp only [br,Option.bind_some]
  cases GuardDecision.proceeds (a.reg 0) <;> rfl

structure ValidatorState (a b : CPU) : Prop where
  stack : b.sp = a.sp
  outside : ∀ i, i < a.sp-2576 ∨ a.sp ≤ i → b.mem i = a.mem i
  kept : ∀ i, 19 ≤ i → i ≤ 29 → i ≠ 24 → i ≠ 25 → i ≠ 27 → b.reg i = a.reg i
  x24 : b.reg 24 = a.reg 3
  x25 : b.reg 25 = a.reg 2
  x27 : b.reg 27 = a.reg 8

structure Validated (s : Nat) (a b : CPU) : Prop extends ValidatorState a b where
  next : b.pc = pc s 297

theorem validator_decision (img : Image disk a.mem (a.sp-1216) s)
    (ok : check fileSize disk = true) (pos : a.pc = pc s 155) (depth : 2576 ≤ a.sp)
    (len : a.reg 19 = 32) (fits : (a.reg 23).toNat+32 ≤ 2^64)
    (apart : (a.reg 23).toNat+32 ≤ a.sp-2576 ∨ a.sp ≤ (a.reg 23).toNat)
    (key : get a.mem (a.reg 23).toNat 32 = k) (v w : Volatile) :
    ∃ b, validator s a v w = some b ∧ ValidatorState a b ∧
      b.pc = pc s (if (decodePoint k).isSome then 297 else 164) := by
  have arg : DeployMapped.Argument k a.mem (a.sp-1216) (validatorRegs s a) := by
    refine ⟨fits,?_,key⟩
    change (a.reg 23).toNat+32 ≤ a.sp-1216-1360 ∨ a.sp-1216+1216 ≤ (a.reg 23).toNat
    omega
  obtain ⟨c,exe,ret,_,loaded,_,iff⟩ := DeployPhysicalLinked.decision img.base arg v w
  have retPC : c.pc = pc s 162 := by
    have hi := img.layout.fits
    exact ret.ret.trans (GuardPowerBytes.repr (show pc s 162 < 2^64 by unfold pc entry; omega))
  have updated : Image disk c.mem (a.sp-1216) s :=
    ⟨img.accepted,img.layout,loaded.imageBytes⟩
  have verdict : GuardDecision.proceeds (c.reg 0) = (decodePoint k).isSome := by
    apply Bool.eq_iff_iff.mpr
    exact iff.trans Option.isSome_iff_exists.symm
  let b := {c with pc := pc s (if (decodePoint k).isSome then 297 else 164)}
  refine ⟨b,?_,⟨ret.stack.trans (by omega),fun i hi => ret.outside i (by omega),?_,
    ret.restored 24 (by decide) (by decide),ret.restored 25 (by decide) (by decide),
    ret.restored 27 (by decide) (by decide)⟩,rfl⟩
  · rw [validator,keyLength_eq img ok pos,selected len,Option.bind_some,
      selected (show pc s 157 = a.pc+8 by rw [pos];rfl),
      copied img ok,Option.bind_some,invoked img ok depth,exe,Option.bind_some,
      validator_test updated ok retPC,verdict]
  · intro i lo hi x y z
    change c.reg i = a.reg i
    rw [ret.restored i lo (by omega)]
    simp only [validatorRegs,beforeCall,GuardSave.set,x,y,z,show i ≠ 0 by omega,
      show i ≠ 30 by omega,↓reduceIte]

theorem validator_eq (img : Image disk a.mem (a.sp-1216) s)
    (ok : check fileSize disk = true) (pos : a.pc = pc s 155) (depth : 2576 ≤ a.sp)
    (len : a.reg 19 = 32) (fits : (a.reg 23).toNat+32 ≤ 2^64)
    (apart : (a.reg 23).toNat+32 ≤ a.sp-2576 ∨ a.sp ≤ (a.reg 23).toNat)
    (key : get a.mem (a.reg 23).toNat 32 = k) (valid : decodePoint k = some q)
    (v w : Volatile) :
    ∃ b, validator s a v w = some b ∧ Validated s a b := by
  obtain ⟨b,exe,state,next⟩ := validator_decision img ok pos depth len fits apart key v w
  rw [valid] at next
  exact ⟨b,exe,state,next⟩

#print axioms keyLength_eq
#print axioms wrong_length
#print axioms validator_destination
#print axioms validator_test
#print axioms validator_decision
#print axioms validator_eq
end Fastpq.Security.DeployAdmission
