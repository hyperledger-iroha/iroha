import FastpqDeployOuterError

/-! A direct byte tag, three actual pair reloads, RET and the caller's
LDURB/CMP/B.EQ. Stop at the next BL without predicting a library return. -/
namespace Fastpq.Security.DeployFlow.OuterError
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DecoderRefinement (writeLE)
open DeployStrictExit (selected)
open ReturnSave (load)
set_option maxHeartbeats 900000
set_option maxRecDepth 30000

def recover (b : CPU) (m : Stack) : CPU :=
  let fp := load m (b.sp+80)
  let twenty := load m (b.sp+64)
  let last := load m (b.sp+48)
  let r := set (set (set b.reg 8 5) 29 fp.1) 30 fp.2
  let r := set (set r 20 twenty.1) 19 twenty.2
  ⟨b.sp+96,fp.2.toNat,set (set r 22 last.1) 21 last.2,m⟩

def leave (s : Nat) (b : CPU) : Option CPU :=
  let m := put b.mem (b.reg 19).toNat [5]
  let tail := GuardControl.target (b.pc+8) 0x14000031
  if Fetched s b.mem b.pc .store ∧ Fetched s m tail .restore then
    some (recover b m)
  else none

def pass (s : Nat) (c : CPU) : Option CPU :=
  let z := c.mem (dst c).toNat
  let p := if z = 255 then forward (c.pc+8) 0x54000260 else c.pc+12
  if Fetched s c.mem c.pc .checkByte ∧ z ≠ 255 ∧ Fetched s c.mem p .pass ∧
      (dst c).toNat+32 ≤ 2^64 ∧ c.sp+192 ≤ 2^64 then
    let data := get c.mem (dst c).toNat 32
    let r := set (set (set c.reg 0 (c.sp+160).toUInt64) 8 (c.reg 19)) 30 (p+20).toUInt64
    some ⟨c.sp,GuardControl.target (p+16) 0x9589de9e,r,put c.mem (c.sp+160) data⟩
  else none

variable {disk : Stack} {a b c : CPU} {h s : Nat}

structure Back (s : Nat) (a c : CPU) : Prop where
  stack : c.sp = a.sp
  next : c.pc = s+0x1019963f4
  fp : c.reg 29 = a.reg 29
  reg19 : c.reg 19 = a.reg 19
  byte : c.mem (dst a).toNat = 5
  bytes : c.mem = put (spill a (s+0x1019963f4).toUInt64) (dst a).toNat [5]

private theorem untouched (m : Stack) (p q : Nat) (sep : q < p ∨ p+16 ≤ q) :
    load (put m q [5]) p = load m p := by
  simp (disch := simp only [List.length_cons,List.length_nil]; omega) only
    [load,ChallengeStack.word,AffineFrame.apart]

theorem returned (img : Image disk b.mem h s) (ok : check disk = true)
    (r : Routed s 10 a b) (depth : 96 ≤ a.sp)
    (aside : (dst a).toNat < a.sp-48 ∨ a.sp ≤ (dst a).toNat)
    (sep : (dst a).toNat < s+0x100000000 ∨ s+0x118d08000 ≤ (dst a).toNat) :
    ∃ c, leave s b = some c ∧ Back s a c ∧ Image disk c.mem h s := by
  let m := put b.mem (dst a).toNat [5]
  have live : Image disk m h s := ⟨img.accepted,img.layout,img.text.afterReturn
    (fun i lo hi => WideStack.outside b.mem (dst a).toNat [5] i
      (by simp only [List.length_cons,List.length_nil]; omega))⟩
  have start : b.pc = s+addr .store := r.next
  have tail : GuardControl.target (s+addr .store+8) 0x14000031 = s+addr .restore := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have fp : load m (b.sp+80) = (a.reg 29,(s+0x1019963f4).toUInt64) := by
    simp (disch := omega) only [m,r.stack,untouched,r.bytes,spill,ReturnSave.stored]
  have twenty : load m (b.sp+64) = (a.reg 20,a.reg 19) := by
    simp (disch := omega) only [m,r.stack,untouched,r.bytes,spill,ReturnSave.stored,ReturnSave.disjoint]
  have valid : s+0x118d08000 ≤ 2^64 := img.layout.fits
  refine ⟨recover b m,?_,?_,live⟩
  · dsimp only [leave]
    rw [start,r.x19,tail,selected (And.intro (fetched img ok .store) (fetched live ok .restore))]
  · dsimp only [recover]
    rw [fp,twenty]
    refine ⟨?_,GuardPowerBytes.repr (by omega),rfl,rfl,?_,?_⟩
    · exact (congrArg (·+96) r.stack).trans (Nat.sub_add_cancel depth)
    · change m (dst a).toNat = 5
      simp [m,WideStack.put]
    · change m = _
      rw [show m = put b.mem (dst a).toNat [5] from rfl,r.bytes]

theorem passed (img : Image disk c.mem h s) (ok : check disk = true)
    (r : Back s a c) (fit : a.sp+192 ≤ 2^64) (room : (dst a).toNat+32 ≤ 2^64) :
    ∃ z, pass s c = some z ∧ z.pc = s+0x107c0de88 ∧ z.sp = a.sp ∧
      z.reg 8 = a.reg 19 ∧ (z.reg 0).toNat = a.sp+160 ∧
      (z.reg 30).toNat = s+0x101996414 ∧
      get z.mem (a.sp+160) 32 = get c.mem (dst a).toNat 32 ∧
      z.mem (a.sp+160) = 5 := by
  have dstEq : dst c = dst a := by rw [dst,r.fp]; rfl
  have bl : GuardControl.target (s+addr .pass+16) 0x9589de9e = s+0x107c0de88 := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have valid : s+0x118d08000 ≤ 2^64 := img.layout.fits
  let data := get c.mem (dst a).toNat 32
  let regs := set (set (set c.reg 0 (a.sp+160).toUInt64) 8 (a.reg 19)) 30 (s+0x101996414).toUInt64
  refine ⟨⟨a.sp,s+0x107c0de88,regs,put c.mem (a.sp+160) data⟩,?_,rfl,rfl,rfl,
    GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega),?_,?_⟩
  · dsimp only [pass]
    rw [dstEq,r.byte,r.next,r.stack,r.reg19,
      show (if (5:UInt8) = 255 then forward (s+0x1019963f4+8) 0x54000260
        else s+0x1019963f4+12) = s+addr .pass from rfl,bl]
    exact selected ⟨fetched img ok .checkByte,by decide,fetched img ok .pass,room,fit⟩
  · exact AffineFrame.read _ _ 32 data (by simp [data,WideStack.get])
  · change put c.mem (a.sp+160) data (a.sp+160) = 5
    have first : data[0]? = some (c.mem (dst a).toNat) := rfl
    simp [WideStack.put,first,r.byte]

#print axioms returned
#print axioms passed
end Fastpq.Security.DeployFlow.OuterError
