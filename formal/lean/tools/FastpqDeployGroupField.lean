import FastpqDeployWideWrite
import FastpqGroupPath

/-! Paired 64-bit accesses at a caller-supplied address. Both the group
scratch fields and the return coordinates share the two ordered STPs.
The readback uses two LDPs with separate 16-byte permission checks. -/
namespace Fastpq.Security
open IteratorMapping (Process)
open WideStack (get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open PlatformProcess (allow bytes)
open DeployPadReturn (patch patch_allow)
open ReturnPoint (Words limbs)
open ScalarWords (value)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

private theorem permit_join (m : Process) (write : Bool) (p n k : Nat) :
    allow m write p (n+k) = (allow m write p n && allow m write (p+n) k) := by
  apply Bool.eq_iff_iff.mpr
  simp only [allow,List.range_add,List.all_append,List.all_map,
    Function.comp_def,Nat.add_assoc,Bool.and_eq_true,decide_eq_true_eq]
  exact ⟨fun ⟨fit,l,r⟩ => ⟨⟨by omega,l⟩,fit,r⟩,fun ⟨⟨_,l⟩,fit,r⟩ => ⟨fit,l,r⟩⟩

namespace DeployReturn

/-- STP X12,X13,[X22] followed by STP X14,X15,[X22,#16]. -/
def storeRegs (m : Process) (dst : Nat) (v : Words) : Option Process := do
  let (x12,x13,x14,x15) := v
  let t ← DeployWide.pair m dst x12 x13
  DeployWide.pair t (dst+16) x14 x15

/-- Adjacent patches can be combined even when individual addresses
are unmapped. In that case both sides leave the missing cells alone. -/
theorem patch_join (m : Process) (p : Nat) (u v : Bytes) :
    patch (patch m p u) (p+u.length) v = patch m p (u++v) := by
  funext i
  by_cases first : p ≤ i ∧ i < p+u.length
  · simp only [patch,List.length_append,first,
      show ¬ (p+u.length ≤ i ∧ i < p+u.length+v.length) by omega,
      show p ≤ i ∧ i < p+(u.length+v.length) by omega,↓reduceIte,
      WideStack.put,List.getElem?_append_left (show i-p < u.length by omega)]
  by_cases last : p+u.length ≤ i ∧ i < p+u.length+v.length
  · have old : bytes (patch m p u) i = bytes m i := by simp only [bytes,patch,first,↓reduceIte]
    simp only [patch,List.length_append,last,show ¬ i < p+u.length by omega,
      show p ≤ i by omega,show i < p+(u.length+v.length) by omega,
      and_self,and_false,↓reduceIte,WideStack.put,old,
      List.getElem?_append_right (show u.length ≤ i-p by omega),Nat.sub_sub]
  simp only [patch,List.length_append,first,last,
    show ¬ (p ≤ i ∧ i < p+(u.length+v.length)) by omega,↓reduceIte]

private def halfBytes (x y : UInt64) := writeLE 8 x.toNat ++ writeLE 8 y.toNat

private theorem pair_eq (m : Process) (p : Nat) (x y : UInt64) :
    DeployWide.pair m p x y =
      if allow m true p 16 then some (patch m p (halfBytes x y)) else none := by
  have join := patch_join m p (writeLE 8 x.toNat) (writeLE 8 y.toNat)
  rw [CompactFields.width] at join
  cases ok : allow m true p 16 <;>
    simp only [DeployWide.pair,ok,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,halfBytes,join] <;> rfl

/-- The consecutive permission checks and writes have the same result
as one 32-byte write. Neither form returns a process on a denied store. -/
theorem storeRegs_eq (m : Process) (dst : Nat) (v : Words) :
    storeRegs m dst v =
      if allow m true dst 32 then some (patch m dst (writeLE 32 (value (limbs v)))) else none := by
  let lo := halfBytes v.1 v.2.1
  let hi := halfBytes v.2.2.1 v.2.2.2
  have size : lo.length = 16 := by simp [lo,halfBytes,CompactFields.width]
  have pack : lo ++ hi = writeLE 32 (value (limbs v)) := by
    unfold lo hi halfBytes
    rw [List.append_assoc]
    exact ReturnPoint.readBack (ReturnPoint.stored (fun _ => 0) v) 512
  have join := patch_join m dst lo hi
  rw [size,pack] at join
  unfold lo hi at join
  cases left : allow m true dst 16 <;> cases right : allow m true (dst+16) 16 <;>
    simp only [storeRegs,pair_eq,Option.bind_eq_bind,Option.bind_some,
      patch_allow,permit_join m true dst 16 16,left,right,↓reduceIte,join] <;> rfl

#print axioms patch_join
#print axioms storeRegs_eq
end DeployReturn

namespace DeployGroup
open GroupScan (Field unpack)
open GroupWords (Fits)
open ChallengeStack (word)

def putField (m : Process) (p : Nat) (x : Field) : Option Process :=
  DeployReturn.storeRegs m p
    (x.1.1.toUInt64,x.1.2.toUInt64,x.2.1.toUInt64,x.2.2.toUInt64)

def getField (m : Process) (p : Nat) : Option Field := do
  guard (allow m false p 16)
  let lo := ((word (bytes m) p).toNat,(word (bytes m) (p+8)).toNat)
  guard (allow m false (p+16) 16)
  let hi := ((word (bytes m) (p+16)).toNat,(word (bytes m) (p+24)).toNat)
  return (lo,hi)

variable {m : Process} {p : Nat} {x : Field}

theorem putField_eq (fit : Fits x) (wr : allow m true p 32 = true) :
    putField m p x = some (patch m p (writeLE 32 (unpack x))) := by
  obtain ⟨a,b,c,d⟩ := fit
  simp only [putField,DeployReturn.storeRegs_eq,wr,↓reduceIte,limbs,value,unpack,
    Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt a,Nat.mod_eq_of_lt b,
    Nat.mod_eq_of_lt c,Nat.mod_eq_of_lt d,Nat.mul_zero,Nat.add_zero]

private theorem splitWord (s : WideStack.Stack) (p n : Nat) :
    get s p (8+n) = get s p 8 ++ get s (p+8) n := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private theorem readWord (s : WideStack.Stack) (p : Nat) :
    (word s p).toNat = little (get s p 8) := by
  have small := (CompactFields.write_little (get s p 8)).2
  rw [show (get s p 8).length = 8 by simp [WideStack.get]] at small
  rw [word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]

private theorem readValue (s : WideStack.Stack) (p : Nat) :
    unpack (((word s p).toNat,(word s (p+8)).toNat),
      ((word s (p+16)).toNat,(word s (p+24)).toNat)) = little (get s p 32) := by
  rw [splitWord s p 24,splitWord s (p+8) 16,splitWord s (p+8+8) 8]
  have len (q : Nat) : (get s q 8).length = 8 := by simp [WideStack.get]
  simp only [SignatureInput.little_append,unpack,readWord,len]

private theorem unique {a b : Field} (ha : Fits a) (hb : Fits b)
    (eq : unpack a = unpack b) : a = b := by
  obtain ⟨⟨a₁,a₂⟩,⟨a₃,a₄⟩⟩ := a
  obtain ⟨⟨e,f⟩,⟨g,h⟩⟩ := b
  simp only [Fits,unpack,Prod.mk.injEq] at ha hb eq ⊢
  omega

theorem getField_eq (fit : Fits x) (rd : allow m false p 32 = true)
    (mem : get (bytes m) p 32 = writeLE 32 (unpack x)) : getField m p = some x := by
  rw [permit_join m false p 16 16,Bool.and_eq_true] at rd
  simp only [getField,guard,rd.1,rd.2,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,Option.some.injEq]
  apply unique _ fit
  · rw [readValue,mem,CompactFields.little_write _ _ (GroupWords.bound fit)]
  · exact ⟨UInt64.toNat_lt _,UInt64.toNat_lt _,UInt64.toNat_lt _,UInt64.toNat_lt _⟩

#print axioms putField_eq
#print axioms getField_eq
end DeployGroup
end Fastpq.Security
