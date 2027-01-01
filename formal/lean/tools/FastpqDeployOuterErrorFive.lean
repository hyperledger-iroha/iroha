import FastpqDeployOuterError

/-! The tag-5 path uses the second word of the dispatcher result.
Follow each signed branch to its first BL. No behavior for the callee
or return value is assumed. -/
namespace Fastpq.Security.DeployFlow.OuterError
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployStrictExit (selected)
open DecoderRefinement (writeLE)
open ChallengeStack (word)
open GuardControl (target)
set_option maxHeartbeats 450000
set_option maxRecDepth 28000

/-- ADRP with signed page displacement, then unshifted ADD.
All referenced pages remain in range in a checked slid image. -/
def literal (pc w v : Nat) : Nat :=
  let d := w/32%524288*4 + w/536870912%4
  (pc/4096+d)*4096 + v/1024%4096 - (if d < 1048576 then 0 else 8589934592)

def small (p x : Nat) (r : Bank) : Bank :=
  let x9 := literal p 0x90062529 0x91190129
  let x11 := literal (p+12) 0x9006252b 0x9119c16b
  let r := set (set r 9 x9.toUInt64) 10 48
  let r := set (set r 11 x11.toUInt64) 12 35
  let r := set r 20 (if x = 1 then 48 else 35)
  set r 21 (if x = 1 then x9 else x11).toUInt64

def large (p x : Nat) (r : Bank) : Bank :=
  let x9 := literal p 0x90062529 0x911a4d29
  let x11 := literal (p+12) 0x9006252b 0x911af16b
  let x13 := literal (p+24) 0x9006252d 0x911bb9ad
  let r := set (set r 9 x9.toUInt64) 10 41
  let r := set (set r 13 x13.toUInt64) 14 64
  let x12 : UInt64 := if x = 4 then 50 else 64
  let x11 := if x = 4 then x11 else x13
  let r := set (set r 11 x11.toUInt64) 12 x12
  let r := set r 20 (if x = 3 then 41 else x12)
  set r 21 (if x = 3 then x9 else x11).toUInt64

def invoke (p : Nat) (b : CPU) (r : Bank) : CPU :=
  {b with pc := target (p+12) 0x95e87de7, reg := set (set r 0 (r 20)) 30 (p+16).toUInt64}

def third (b : CPU) : UInt64 := word b.mem ((b.reg 0).toNat+16)

def localArgs (p : Nat) (b : CPU) : CPU :=
  let m := put b.mem b.sp (writeLE 8 (third b).toNat)
  let fn := (literal (p+12) 0xf0fc1669 0x910f6129).toUInt64
  let m := ReturnSave.store m (b.sp+8) (b.sp.toUInt64,fn)
  let r := set (set b.reg 9 fn) 0 (literal (p+24) 0x900518e0 0x91219000).toUInt64
  let r := set (set r 8 (b.sp+24).toUInt64) 1 (b.sp+8).toUInt64
  ⟨b.sp,target (p+40) 0x96087500,set r 30 (p+44).toUInt64,m⟩

def secondary (a : CPU) := (word a.mem (a.sp+168)).toNat

def dispatch (s : Nat) (b : CPU) (x : Nat) : Option CPU :=
  let r := set b.reg 8 x.toUInt64
  if gt x 2 then
    let p := forward (b.pc+8) 0x5400052c
    if Fetched s b.mem p .high ∧ Fetched s b.mem (p+52) .choose then
      some (invoke (p+52) b (large p x r))
    else none
  else if x = 0 then
    let p := forward (b.pc+12) 0xb40008e8
    if Fetched s b.mem p .zero then some (localArgs p b) else none
  else
    let p := b.pc+16
    let q := target (p+28) 0x1400002d
    if Fetched s b.mem p .low ∧ Fetched s b.mem q .choose then
      some (invoke q b (small p x r))
    else none

def follow (s : Nat) (b : CPU) : Option CPU :=
  if Fetched s b.mem b.pc .other ∧ (b.reg 0).toNat+24 ≤ 2^64 then
    dispatch s b (word b.mem ((b.reg 0).toNat+8)).toNat
  else none

def arg (x : Nat) : Nat × Nat :=
  if gt x 2 then
    if x = 3 then (41,0x1142a5693) else if x = 4 then (50,0x1142a56bc) else (64,0x1142a56ee)
  else if x = 1 then (48,0x1142a5640) else (35,0x1142a5670)

structure Nonzero (s x : Nat) (b z : CPU) : Prop where
  next : z.pc = s+0x10f820a44
  ret : (z.reg 30).toNat = s+0x107e012ac
  x0 : (z.reg 0).toNat = (arg x).1
  x20 : z.reg 20 = z.reg 0
  x21 : (z.reg 21).toNat = s+(arg x).2
  unchanged : z.mem = b.mem

structure Zero (s : Nat) (a b z : CPU) : Prop where
  stack : z.sp = b.sp
  owner : z.reg 19 = b.reg 19
  next : z.pc = s+0x10001e70c
  ret : (z.reg 30).toNat = s+0x107e01310
  x0 : (z.reg 0).toNat = s+0x11211d864
  x1 : (z.reg 1).toNat = b.sp+8
  x8 : (z.reg 8).toNat = b.sp+24
  value : get z.mem b.sp 8 = writeLE 8 (word a.mem (a.sp+176)).toNat
  args : ReturnSave.load z.mem (b.sp+8) = (b.sp.toUInt64,(s+0x1000d03d8).toUInt64)

variable {disk : Stack} {a b : CPU} {h s x : Nat}

private theorem pairSmall (r : Bank) (page : s%4096 = 0) (x : Nat) :
    small (s+0x107e011cc) x r 20 = (if x = 1 then 48 else 35) ∧
    small (s+0x107e011cc) x r 21 =
      (s+(if x = 1 then 0x1142a5640 else 0x1142a5670)).toUInt64 := by
  have nine : literal (s+0x107e011cc) 0x90062529 0x91190129 = s+0x1142a5640 := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  have eleven : literal (s+0x107e011cc+12) 0x9006252b 0x9119c16b = s+0x1142a5670 := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  change _ = _ ∧ (if x = 1 then literal (s+0x107e011cc) 0x90062529 0x91190129
    else literal (s+0x107e011cc+12) 0x9006252b 0x9119c16b).toUInt64 = _
  rw [nine,eleven]
  refine ⟨rfl,?_⟩
  split <;> first | rfl | split <;> rfl

private theorem pairLarge (r : Bank) (page : s%4096 = 0) (x : Nat) :
    large (s+0x107e01268) x r 20 = (if x = 3 then 41 else if x = 4 then 50 else 64) ∧
    large (s+0x107e01268) x r 21 =
      (s+(if x = 3 then 0x1142a5693 else if x = 4 then 0x1142a56bc else 0x1142a56ee)).toUInt64 := by
  have nine : literal (s+0x107e01268) 0x90062529 0x911a4d29 = s+0x1142a5693 := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  have eleven : literal (s+0x107e01268+12) 0x9006252b 0x911af16b = s+0x1142a56bc := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  have thirteen : literal (s+0x107e01268+24) 0x9006252d 0x911bb9ad = s+0x1142a56ee := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  change _ = _ ∧ (if x = 3 then literal (s+0x107e01268) 0x90062529 0x911a4d29 else
    if x = 4 then literal (s+0x107e01268+12) 0x9006252b 0x911af16b
    else literal (s+0x107e01268+24) 0x9006252d 0x911bb9ad).toUInt64 = _
  rw [nine,eleven,thirteen]
  refine ⟨rfl,?_⟩
  split <;> first | rfl | split <;> rfl

private theorem called (r : Bank) (hi : s+0x118d08000 ≤ 2^64)
    (len : r 20 = (arg x).1.toUInt64) (ptr : r 21 = (s+(arg x).2).toUInt64) :
    Nonzero s x b (invoke (s+0x107e0129c) b r) ∧
      (invoke (s+0x107e0129c) b r).sp = b.sp ∧
      (invoke (s+0x107e0129c) b r).reg 19 = r 19 := by
  have fit : (arg x).1 < 2^64 ∧ s+(arg x).2 < 2^64 := by
    unfold arg
    split <;> split
    all_goals try split
    all_goals simp only <;> constructor <;> omega
  have bl : target (s+0x107e0129c+12) 0x95e87de7 = s+0x10f820a44 := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  refine ⟨⟨bl,GuardPowerBytes.repr (by omega),?_,rfl,?_,rfl⟩,rfl,rfl⟩
  · change (r 20).toNat = _
    rw [len,GuardPowerBytes.repr fit.1]
  · change (r 21).toNat = _
    rw [ptr,GuardPowerBytes.repr fit.2]

private theorem localCall (img : Image disk b.mem h s)
    (r : Routed s 5 a b) (depth : 96 ≤ a.sp) (fit : a.sp+192 ≤ 2^64) :
    Zero s a b (localArgs (s+0x107e012e4) b) := by
  have cap : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have sp := r.stack
  have page : s%4096 = 0 := by have := img.layout.page; omega
  have fn : literal (s+0x107e012e4+12) 0xf0fc1669 0x910f6129 = s+0x1000d03d8 := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  have data : literal (s+0x107e012e4+24) 0x900518e0 0x91219000 = s+0x11211d864 := by
    simp only [literal,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,Nat.reduceLT,↓reduceIte]
    omega
  have bl : target (s+0x107e012e4+40) 0x96087500 = s+0x10001e70c := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have val : third b = word a.mem (a.sp+176) := by
    rw [third,r.x0,r.bytes,word,unchanged _ _ _ _ (by omega) depth]
    rfl
  dsimp only [localArgs]
  rw [fn,data,val,bl]
  refine ⟨rfl,rfl,rfl,GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega),
    GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega),?_,ReturnSave.stored ..⟩
  simp (disch := omega) only [ReturnSave.elsewhere]
  exact AffineFrame.read _ _ _ _ (CompactFields.width ..)

theorem followed (img : Image disk b.mem h s) (ok : check disk = true)
    (r : Routed s 5 a b) (depth : 96 ≤ a.sp) (fit : a.sp+192 ≤ 2^64) :
    ∃ z, follow s b = some z ∧ z.sp = b.sp ∧ z.reg 19 = dst a ∧
      (if secondary a = 0 then Zero s a b z else Nonzero s (secondary a) b z) := by
  have hi : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page : s%4096 = 0 := by have := img.layout.page; omega
  have start : b.pc = s+0x107e011bc := r.next
  have good : Fetched s b.mem b.pc .other ∧ (b.reg 0).toNat+24 ≤ 2^64 := by
    rw [r.x0,start]
    exact ⟨fetched img ok .other,by omega⟩
  have value : (word b.mem ((b.reg 0).toNat+8)).toNat = secondary a := by
    rw [r.x0,r.bytes,word,unchanged _ _ _ _ (by omega) depth]
    rfl
  rw [follow,selected good,value]
  let regs := set b.reg 8 (secondary a).toUInt64
  by_cases top : gt (secondary a) 2 = true
  · have nz : secondary a ≠ 0 := by intro eq; rw [eq] at top; contradiction
    have dest : forward (b.pc+8) 0x5400052c = s+0x107e01268 := by
      rw [start]; simp only [forward,Nat.add_assoc,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd]
    have reads : Fetched s b.mem (s+0x107e01268) .high ∧
        Fetched s b.mem (s+0x107e0129c) .choose :=
      ⟨fetched img ok .high,fetched img ok .choose⟩
    have sel := pairLarge regs page (secondary a)
    let lr := large (s+0x107e01268) (secondary a) regs
    have ln : lr 20 = (arg (secondary a)).1.toUInt64 := by
      rw [arg,selected top,show lr 20 = _ from sel.1]
      split
      · rfl
      · split <;> rfl
    have ptr : lr 21 = (s+(arg (secondary a)).2).toUInt64 := by
      rw [arg,selected top,show lr 21 = _ from sel.2]
      split
      · rfl
      · split <;> rfl
    have call := called (b:=b) lr hi ln ptr
    refine ⟨invoke (s+0x107e0129c) b lr,?_,rfl,r.x19,?_⟩
    · rw [dispatch,selected top]
      dsimp only
      rw [dest,show s+0x107e01268+52 = s+0x107e0129c by omega,selected reads]
    · simpa only [nz,↓reduceIte] using call.1
  by_cases z : secondary a = 0
  · have dest : forward (b.pc+12) 0xb40008e8 = s+0x107e012e4 := by
      rw [start]; simp only [forward,Nat.add_assoc,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd]
    have rd : Fetched s b.mem (s+0x107e012e4) .zero := fetched img ok .zero
    have keep := localCall img r depth fit
    refine ⟨localArgs (s+0x107e012e4) b,?_,keep.stack,keep.owner.trans r.x19,?_⟩
    · rw [dispatch,DeployPhysical.otherwise top,selected z]
      dsimp only
      rw [dest,selected rd]
    · rw [selected z]
      exact keep
  have dest : b.pc+16 = s+0x107e011cc := by omega
  have jump : target (s+0x107e011cc+28) 0x1400002d = s+0x107e0129c := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have reads : Fetched s b.mem (s+0x107e011cc) .low ∧
      Fetched s b.mem (s+0x107e0129c) .choose :=
    ⟨fetched img ok .low,fetched img ok .choose⟩
  have sel := pairSmall regs page (secondary a)
  let lr := small (s+0x107e011cc) (secondary a) regs
  have ln : lr 20 = (arg (secondary a)).1.toUInt64 := by
    rw [arg,DeployPhysical.otherwise top,show lr 20 = _ from sel.1]
    split <;> rfl
  have ptr : lr 21 = (s+(arg (secondary a)).2).toUInt64 := by
    rw [arg,DeployPhysical.otherwise top,show lr 21 = _ from sel.2]
    split <;> rfl
  have call := called (b:=b) lr hi ln ptr
  refine ⟨invoke (s+0x107e0129c) b lr,?_,rfl,r.x19,?_⟩
  · rw [dispatch,DeployPhysical.otherwise top,DeployPhysical.otherwise z]
    dsimp only
    rw [dest,jump,selected reads]
  · simpa only [z,↓reduceIte] using call.1

#print axioms followed
end Fastpq.Security.DeployFlow.OuterError
