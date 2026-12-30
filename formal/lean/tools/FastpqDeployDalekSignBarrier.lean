import FastpqDeployGuardWords
import FastpqGuardDalek

/-! The byte barrier invoked by the deployed decompressor. Word 12
borrows key byte 31 through X20. The barrier allocates 16 bytes, stores
one byte at the last address, reloads it into W0 and returns via X30. -/
namespace Fastpq.Security.DeployDalekSign
open WideStack (Stack get put)
open DeployWords (decompress decompressEntry blackBox blackBoxEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

inductive ByteOp where
  | sub (n : Nat)
  | strb (off : Nat)
  | ldrb (off : Nat)
  | add (n : Nat)
  | ret

def ByteOp.encode : ByteOp → Nat
  | .sub n => 0xd10003ff + n*1024
  | .strb n => 0x390003e0 + n*1024
  | .ldrb n => 0x394003e0 + n*1024
  | .add n => 0x910003ff + n*1024
  | .ret => 0xd65f03c0

def decodeByte (w : Nat) : Option ByteOp := do
  let k := w/1024%4096
  let o ← if w/2^22 = 0xd1000000/2^22 then some (ByteOp.sub k)
          else if w/2^22 = 0x39000000/2^22 then some (.strb k)
          else if w/2^22 = 0x39400000/2^22 then some (.ldrb k)
          else if w/2^22 = 0x91000000/2^22 then some (.add k)
          else if w = 0xd65f03c0 then some .ret else none
  if o.encode = w then some o else none

structure Returned where
  sp : Nat
  pc : Nat
  w0 : UInt32
  mem : Stack

def byteStep (link : Nat) (s : Returned) : ByteOp → Returned
  | .sub n => {s with pc := s.pc+4,sp := s.sp-n}
  | .strb n => {s with pc := s.pc+4,mem := put s.mem (s.sp+n) [s.w0.toUInt8]}
  | .ldrb n => {s with pc := s.pc+4,w0 := (s.mem (s.sp+n)).toUInt32}
  | .add n => {s with pc := s.pc+4,sp := s.sp+n}
  | .ret => {s with pc := link}

def bytes : List ByteOp := [.sub 16,.strb 15,.ldrb 15,.add 16,.ret]

theorem decodedByte : blackBox.mapM decodeByte = some bytes ∧
    bytes.map ByteOp.encode = blackBox := ⟨rfl,rfl⟩

/-- PCs internal to this branch-free helper are relative to its entry.
The return address is the caller's absolute link. -/
def barrier (m : Stack) (sp link : Nat) (w0 : UInt32) : Option Returned := do
  let ops ← blackBox.mapM decodeByte
  return ops.foldl (byteStep link) ⟨sp,0,w0,m⟩

theorem returned (m : Stack) (sp link : Nat) (w0 : UInt32) (deep : 16 ≤ sp) :
    barrier m sp link w0 =
      some ⟨sp,link,w0.toUInt8.toUInt32,put m (sp-1) [w0.toUInt8]⟩ := by
  have loaded (p : Nat) : put m p [w0.toUInt8] p = w0.toUInt8 := by
    simp only [put,Nat.le_refl,↓reduceIte,Nat.sub_self]; rfl
  simp only [barrier,decodedByte.1,bind,pure,Option.bind_some,bytes,List.foldl_cons,
    List.foldl_nil,byteStep,loaded,Nat.sub_add_cancel deep,show sp-16+15 = sp-1 by omega]

def callWords : List Nat := [
  0x39400000+31*1024+20*32+8,
  0x53007c00+7*65536+8*32,
  0x94000000+0x7eb,
  0x92401c00+8]

def site (slide : Nat) := slide+decompressEntry+4*14
def link (slide : Nat) := site slide+4

theorem caller (slide : Nat) : (decompress.drop 12).take 4 = callWords ∧
    GuardControl.target (site slide) decompress[14]! = slide+blackBoxEntry := by
  refine ⟨rfl,?_⟩
  change site slide+4*0x7eb = slide+blackBoxEntry
  unfold site decompressEntry blackBoxEntry
  omega

def signWord (last : UInt8) := last.toUInt32 >>> 7
def sign (last : UInt8) : UInt64 := if last.toNat < 128 then 0 else 1

theorem sign_eq (last : UInt8) :
    (signWord last).toUInt8.toUInt32.toUInt64 &&& 255 = sign last ∧
    (signWord last).toUInt8 = last >>> 7 := by
  have bound := last.toNat_lt
  have x : (signWord last).toUInt8 = last >>> 7 := by
    rw [← UInt8.toNat_inj,UInt8.toNat_shiftRight,signWord,UInt32.toNat_toUInt8,
      UInt32.toNat_shiftRight,UInt8.toNat_toUInt32]
    change (last.toNat >>> 7)%256 = last.toNat >>> 7
    rw [Nat.shiftRight_eq_div_pow]
    omega
  refine ⟨?_,x⟩
  rw [x,← UInt64.toNat_inj,UInt64.toNat_and,UInt32.toNat_toUInt64,UInt8.toNat_toUInt32,
    UInt8.toNat_shiftRight,show (255:UInt64).toNat = 2^8-1 from rfl,Nat.and_two_pow_sub_one_eq_mod]
  change (last.toNat >>> 7)%256 = _
  rw [Nat.shiftRight_eq_div_pow]
  unfold sign
  split
  · change _ = 0
    omega
  · change _ = 1
    omega

def atCall (slide : Nat) :=
  (decompress.drop 12).take 4 = callWords ∧
    GuardControl.target (site slide) decompress[14]! = slide+blackBoxEntry

instance (slide : Nat) : Decidable (atCall slide) := by unfold atCall;infer_instance

def invoke (slide : Nat) (last : UInt8) (m : Stack) (sp : Nat) : Option UInt64 :=
  if atCall slide then
    (barrier m sp (link slide) (signWord last)).bind fun t =>
      if t.pc = link slide then some (t.w0.toUInt64 &&& 255) else none
  else none

theorem taken {p : Prop} [Decidable p] (h : p) {α : Type} {x y : α} :
    (if p then x else y) = x := by simp only [h,↓reduceIte]

theorem invoked (slide : Nat) (last : UInt8) (m : Stack) (sp : Nat) (deep : 16 ≤ sp) :
    invoke slide last m sp = some (sign last) := by
  have h : atCall slide := caller slide
  rw [invoke,taken h,returned _ _ _ _ deep,Option.bind_some]
  simp only [↓reduceIte,(sign_eq last).1]

theorem scratch (slide : Nat) (last : UInt8) (m : Stack) (sp : Nat) (deep : 16 ≤ sp) :
    barrier m sp (link slide) (signWord last) =
      some ⟨sp,slide+decompressEntry+4*15,(last >>> 7).toUInt32,put m (sp-1) [last >>> 7]⟩ := by
  rw [returned _ _ _ _ deep,(sign_eq last).2]
  rfl

#print axioms decodedByte
#print axioms returned
#print axioms caller
#print axioms sign_eq
#print axioms invoked
#print axioms scratch
end Fastpq.Security.DeployDalekSign
