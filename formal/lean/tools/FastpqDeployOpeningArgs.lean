import FastpqDeployFromBytes
import FastpqGuardPowerInput
import FastpqGuardPowerCopy

/-! Deployed caller words 11–18 and 19–27. The initial LDP reads both
halves of the key before STP. No separation between the key and the
frame is needed. After the field loader returns, two unscaled vector
loads and a separate scalar load move the five limbs for the square. -/
namespace Fastpq.Security.DeployOpeningArgs
open NoritoProof (Bytes)
open GuardSave (Bank CPU set)
open GuardPowerCopy (Address atAddr)
open WideStack (get put)
open DeployWords (strict strictEntry fromBytesEntry squareNEntry)
open DecoderRefinement (writeLE)
open ChallengeStack (word)
set_option maxHeartbeats 360000
set_option maxRecDepth 16384

/-- MOVN Xd, #u16 followed by MOVK Xd, #u16, LSL #48. -/
def literal (a b : Nat) : Option (Nat × UInt64) :=
  if a/2^21 = 0x92800000/2^21 ∧ b/2^21 = 0xf2e00000/2^21 ∧ a%32 < 31 ∧ a%32 = b%32 then
    let x := 2^64-1-a/32%65536
    some (a%32,(x%2^48+b/32%65536*2^48).toUInt64)
  else none

def constOp : Option (Nat × UInt64) := do
  literal (← strict[12]?) (← strict[13]?)

def keyOp : Option (Address × Address) := do
  return (← GuardPowerCopy.pair true (← strict[14]?),← GuardPowerCopy.pair false (← strict[15]?))

/-- LDUR Qt with signed byte displacement. -/
def vector (d w : Nat) : Option Address :=
  if w/2^21 = 0x3cc00000/2^21 ∧ w/1024%4 = 0 ∧ w%32 = d then
    let n := w/32%32
    let k := w/4096%512
    some (if k < 256 then .plus n k else .minus n (512-k))
  else none

structure Plan where
  q0 : Address
  q1 : Address
  pair : Address
  load : Address
  store : Address
  deriving DecidableEq, Repr

def decode : List Nat → Option Plan
  | [a,b,c,d,e] => do
    return ⟨← vector 0 a,← vector 1 b,← GuardPowerCopy.pair false c,
      ← GuardPowerCopy.scalar d,← GuardPowerCopy.sink e⟩
  | _ => none

def plan : Plan := ⟨.plus 31 88,.plus 31 104,.plus 20 48,.plus 31 120,.plus 31 368⟩

/-- Unshifted MOVZ Wd. -/
def movz (w : Nat) : Option (Nat × UInt64) :=
  if w/2^21 = 0x52800000/2^21 ∧ w%32 < 31 then some (w%32,(w/32%65536).toUInt64)
  else none

def part (i n : Nat) := (strict.drop i).take n

structure Linked : Prop where
  base : (part 11 1).mapM GuardSave.decode = some [.addSP 20 288]
  value : constOp = some (21,(2^52-38 : Nat).toUInt64)
  key : keyOp = some (.plus 19 0,.plus 20 48)
  load : (part 16 3).mapM GuardSave.decode = some [.addSP 8 88,.addSP 0 336,.call 72028]
  copy : decode (part 19 5) = some plan
  params : (part 24 2).mapM GuardSave.decode = some [.addSP 0 128,.addSP 1 336]
  count : strict[26]?.bind movz = some (2,1)
  square : (part 27 1).mapM GuardSave.decode = some [.call 72748]

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def setup (s : CPU) : Option CPU :=
  (GuardSave.run s (part 11 1)).bind fun t => constOp.map fun a =>
    {t with pc := t.pc+8,reg := set t.reg a.1 a.2}

def initial (r : Bank) (sp : Nat) := set (set r 20 (sp+288).toUInt64) 21 (2^52-38 : Nat).toUInt64

theorem started (s : CPU) :
    setup s = some ⟨s.sp,s.pc+12,initial s.reg s.sp,s.mem⟩ := by
  rw [setup,GuardSave.run,sites.base,sites.value]
  rfl

def borrow (s : CPU) : Option CPU :=
  keyOp.bind fun a =>
    let p := atAddr s.sp s.reg a.1
    let d := atAddr s.sp s.reg a.2
    if p+32 ≤ 2^64 ∧ d+32 ≤ 2^64 then
      let q0 := get s.mem p 16
      let q1 := get s.mem (p+16) 16
      some {s with pc := s.pc+8, mem := put (put s.mem d q0) (d+16) q1}
    else none

theorem borrowed (s : CPU) (key : Bytes) (room : s.sp+1216 < 2^64)
    (x20 : s.reg 20 = (s.sp+288).toUInt64) (fit : (s.reg 19).toNat+32 ≤ 2^64)
    (arg : get s.mem (s.reg 19).toNat 32 = key) :
    borrow s = some {s with pc := s.pc+8,mem := put s.mem (s.sp+336) key} := by
  have valid : (s.sp+288).toUInt64.toNat = s.sp+288 := GuardPowerBytes.repr (by omega)
  have endAddr : s.sp+288+48+32 ≤ 2^64 := by omega
  rw [borrow,sites.key]
  simp only [Option.bind_some,GuardPowerCopy.atAddr,GuardPowerCopy.base,
    show (19 : Nat) ≠ 31 by decide,show (20 : Nat) ≠ 31 by decide,↓reduceIte,Nat.add_zero,
    x20,valid,fit,endAddr,and_self,(KeyStoreOps.halves ..).1,arg]

def readArgs (r : Bank) (sp slide : Nat) :=
  set (set (set (initial r sp) 8 (sp+88).toUInt64) 0 (sp+336).toUInt64)
    30 (slide+strictEntry+4*19).toUInt64

def readSite (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*11 then
    ((setup s).bind borrow).bind fun t => GuardSave.run t (part 16 3)
  else none

theorem issued (slide : Nat) (s : CPU) (key : Bytes)
    (pos : s.pc = slide+strictEntry+4*11) (room : s.sp+1216 < 2^64)
    (fit : (s.reg 19).toNat+32 ≤ 2^64) (arg : get s.mem (s.reg 19).toNat 32 = key) :
    readSite slide s = some ⟨s.sp,slide+fromBytesEntry,readArgs s.reg s.sp slide,
      put s.mem (s.sp+336) key⟩ := by
  have b := borrowed ⟨s.sp,s.pc+12,initial s.reg s.sp,s.mem⟩ key room rfl fit arg
  rw [readSite,started,Option.bind_some,b]
  simp only [pos,↓reduceIte,Option.bind_some,GuardSave.run,sites.load,Option.map_some,
    List.foldl_cons,List.foldl_nil,GuardSave.step,show (8 : Nat) ≠ 31 by decide,
    show (0 : Nat) ≠ 31 by decide]
  rfl

def transfer (s : CPU) (p : Plan) : CPU :=
  let addr := atAddr s.sp s.reg
  let q0 := get s.mem (addr p.q0) 16
  let q1 := get s.mem (addr p.q1) 16
  let d := addr p.pair
  let m := put (put s.mem d q0) (d+16) q1
  let x := word m (addr p.load)
  let r := set s.reg 8 x
  ⟨s.sp,s.pc+20,r,put m (atAddr s.sp r p.store) (writeLE 8 x.toNat)⟩

def duplicate (s : CPU) : Option CPU := (decode (part 19 5)).map (transfer s)

theorem moved (s : CPU) (room : s.sp+1216 < 2^64) (x20 : s.reg 20 = (s.sp+288).toUInt64) :
    duplicate s = some ⟨s.sp,s.pc+20,set s.reg 8 (word s.mem (s.sp+120)),
      put s.mem (s.sp+336) (get s.mem (s.sp+88) 40)⟩ := by
  have valid : (s.sp+288).toUInt64.toNat = s.sp+288 := GuardPowerBytes.repr (by omega)
  have copied := GuardPowerCopy.memory s.mem (s.sp+88) (s.sp+336) (.inl (by omega))
  rw [duplicate,sites.copy]
  simp only [Option.map_some,transfer,plan,GuardPowerCopy.atAddr,GuardPowerCopy.base,
    show (20 : Nat) ≠ 31 by decide,↓reduceIte,x20,valid,
    show s.sp+288+48 = s.sp+336 by rfl,show s.sp+104 = s.sp+88+16 by rfl,
    show s.sp+120 = s.sp+88+32 by rfl,show s.sp+368 = s.sp+336+32 by rfl]
  rw [copied.2,copied.1]

def count (s : CPU) : Option CPU :=
  (strict[26]?.bind movz).map fun a => {s with pc := s.pc+4,reg := set s.reg a.1 a.2}

def squareSite (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*19 then
    (((duplicate s).bind (fun t => GuardSave.run t (part 24 2))).bind count).bind
      (fun t => GuardSave.run t (part 27 1))
  else none

def sqArgs (s : CPU) (slide : Nat) :=
  let r := set s.reg 8 (word s.mem (s.sp+120))
  let r := set (set r 0 (s.sp+128).toUInt64) 1 (s.sp+336).toUInt64
  set (set r 2 1) 30 (slide+strictEntry+4*28).toUInt64

theorem prepared (slide : Nat) (s : CPU) (x : StrictField.Fp)
    (pos : s.pc = slide+strictEntry+4*19) (room : s.sp+1216 < 2^64)
    (x20 : s.reg 20 = (s.sp+288).toUInt64) (read : GuardPre.read s.mem (s.sp+88) = some x) :
    squareSite slide s = some ⟨s.sp,slide+squareNEntry,sqArgs s slide,
      GuardPre.write s.mem (s.sp+336) x⟩ := by
  rw [squareSite,moved s room x20,GuardPowerInput.raw read]
  simp only [pos,↓reduceIte,Option.bind_some,GuardSave.run,sites.params,Option.map_some,
    List.foldl_cons,List.foldl_nil,GuardSave.step,show (0 : Nat) ≠ 31 by decide,
    show (1 : Nat) ≠ 31 by decide,count,sites.count,sites.square]
  rfl

theorem retained (s : CPU) (slide : Nat) : GuardPowerSteps.Kept s.reg (sqArgs s slide) := by
  intro i ge ne
  simp only [sqArgs,GuardSave.set,ne,show i ≠ 8 by omega,show i ≠ 0 by omega,
    show i ≠ 1 by omega,show i ≠ 2 by omega,↓reduceIte]

#print axioms sites
#print axioms started
#print axioms borrowed
#print axioms issued
#print axioms moved
#print axioms prepared
#print axioms retained
end Fastpq.Security.DeployOpeningArgs
