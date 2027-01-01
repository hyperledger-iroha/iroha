import FastpqDeployAdmissionCode
import FastpqDeployConsumerPack

/-! Execute words 824 through 862 of the borrowed-signature dispatcher.
The first four vectors hold the two coordinates. Two further vectors
come from X23. The stores via X26 and the unaligned SP temporaries all
use the current memory, before the final three paired stores. -/
namespace Fastpq.Security.DeployAdmission
open WideStack (Stack get put)
open GuardSave (CPU)
open DeployConsumer (Image encoding)
open DeployConsumerPack (Op Bank lane pair pointLanes resultLanes)
open SignatureInput (Point)
open NoritoProof (Bytes)
set_option maxRecDepth 40000
set_option maxHeartbeats 1200000

/-- Decode the nonnegative immediate vector transfers. The unscaled
and scaled single-register forms share the same byte-offset operation. -/
def vector (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let p := w/32768%128
  let u := w/4096%512
  let k := 16*(w/1024%4096)
  if n = 31 ∨ n = 23 ∨ n = 26 then
    if w/2^22 = 0xad400000/2^22 ∧ p < 64 ∧ d ≠ e then some (.ldp d e n (16*p))
    else if w/2^22 = 0xad000000/2^22 ∧ p < 64 then some (.stp d e n (16*p))
    else if w/2^22 = 0x3dc00000/2^22 then some (.ldur d n k)
    else if w/2^22 = 0x3d800000/2^22 then some (.stur d n k)
    else if w/2^21 = 0x3cc00000/2^21 ∧ w/1024%4 = 0 ∧ u < 256 then some (.ldur d n u)
    else if w/2^21 = 0x3c800000/2^21 ∧ w/1024%4 = 0 ∧ u < 256 then some (.stur d n u)
    else none
  else none

def vectors : List Op := [
  .ldp 0 1 31 192, .stur 0 31 128, .stur 1 26 21, .ldp 2 3 31 224,
  .stur 2 26 37, .stur 3 26 53, .stp 0 1 31 192, .stp 2 3 31 224,
  .ldur 4 23 0, .stur 4 31 256, .ldur 5 23 16, .stur 5 31 272,
  .stur 3 31 69, .stur 2 31 53, .stur 1 31 37, .stur 0 31 21,
  .stur 5 31 101, .stur 4 31 85, .ldur 0 31 21, .ldur 1 31 37,
  .ldur 2 31 53, .ldur 3 31 69, .stur 3 26 219, .stur 2 26 203,
  .stur 1 26 187, .stur 0 26 171, .ldur 0 31 85, .ldur 1 31 101,
  .stur 1 26 251, .stur 0 26 235, .ldur 0 26 235, .ldur 1 26 251,
  .stp 0 1 31 80, .ldur 0 26 171, .ldur 1 26 187, .stp 0 1 31 16,
  .ldur 0 26 203, .ldur 1 26 219, .stp 0 1 31 48]

theorem vector_sites : ((words.drop 824).take 39).mapM vector = some vectors := by rfl

def vectorAddress (sp ptr temp n k : Nat) :=
  (if n = 23 then ptr else if n = 26 then temp else sp) + k

def vectorStep (sp ptr temp : Nat) (state : Stack × Bank) (op : Op) : Stack × Bank :=
  let m := state.1
  let r := state.2
  let addr := vectorAddress sp ptr temp
  match op with
  | .ldp d e n k =>
    let p := addr n k
    (m,DeployConsumerPack.set (DeployConsumerPack.set r d (get m p 16)) e (get m (p+16) 16))
  | .stp d e n k =>
    let p := addr n k
    (put (put m p (r d)) (p+16) (r e),r)
  | .ldur d n k => (m,DeployConsumerPack.set r d (get m (addr n k) 16))
  | .stur d n k => (put m (addr n k) (r d),r)

def vectorMove (sp ptr temp : Nat) (m : Stack) (r : Bank) (ops : List Op) :=
  (ops.foldl (vectorStep sp ptr temp) (m,r)).1

theorem vector_bytes (sp ptr : Nat) (m : Stack) (r : Bank)
    (sep : ptr+32 ≤ sp ∨ sp+528 ≤ ptr) :
    get (vectorMove sp ptr (sp+123) m r vectors) (sp+16) 96 =
      get m (sp+192) 64 ++ get m ptr 32 := by
  simp (disch := simp only [KeyStoreOps.width];omega) only
    [resultLanes,pointLanes,pair,vectorMove,vectors,List.foldl_cons,List.foldl_nil,
      vectorStep,vectorAddress,DeployConsumerPack.set,Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,
      Nat.reduceAdd,Nat.add_zero,lane,AffineFrame.apart]

theorem vector_frame (sp ptr : Nat) (m : Stack) (r : Bank) (i : Nat)
    (away : i < sp+16 ∨ sp+390 ≤ i) :
    vectorMove sp ptr (sp+123) m r vectors i = m i := by
  simp (disch := simp only [KeyStoreOps.width];omega) only
    [vectorMove,vectors,List.foldl_cons,List.foldl_nil,vectorStep,vectorAddress,DeployConsumerPack.set,
      Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,Nat.add_zero,WideStack.outside]

def pack (s : Nat) (a : CPU) : Option CPU :=
  let ptr := (a.reg 23).toNat
  let temp := (a.reg 26).toNat
  if a.sp+288 ≤ 2^64 ∧ ptr+32 ≤ 2^64 ∧ temp+267 ≤ 2^64 then
    ((DeployFile.instructions a.mem s a.pc 39).bind (List.mapM vector)).map fun ops =>
      {a with pc := a.pc+4*ops.length,
              mem := vectorMove a.sp ptr temp a.mem (fun _ => List.replicate 16 0) ops}
  else none

structure Packed (disk : Stack) (s : Nat) (a t : CPU) (q : Point) (k : Bytes) : Prop where
  position : t.pc = pc s 863
  stack : t.sp = a.sp
  regs : t.reg = a.reg
  key : get t.mem (t.sp+16) 96 = encoding q ++ k
  outside : ∀ i, i < a.sp ∨ a.sp+528 ≤ i → t.mem i = a.mem i
  image : Image disk t.mem (a.sp-1216) s

theorem packed {disk : Stack} {s : Nat} {a : CPU} {q : Point} {k : Bytes}
    (h : Image disk a.mem (a.sp-1216) s) (ok : check DeployMach.fileSize disk = true)
    (pos : a.pc = pc s 824) (x26 : a.reg 26 = (a.sp+123).toUInt64)
    (fit : (a.reg 23).toNat+32 ≤ 2^64)
    (sep : (a.reg 23).toNat+32 ≤ a.sp ∨ a.sp+528 ≤ (a.reg 23).toNat)
    (point : get a.mem (a.sp+192) 64 = encoding q)
    (key : get a.mem (a.reg 23).toNat 32 = k) :
    ∃ t, pack s a = some t ∧ Packed disk s a t q k := by
  have room := h.layout.room
  have temp : (a.reg 26).toNat = a.sp+123 := by
    rw [x26]
    exact Nat.mod_eq_of_lt (by omega : a.sp+123 < 2^64)
  let r : Bank := fun _ => List.replicate 16 0
  let m := vectorMove a.sp (a.reg 23).toNat (a.sp+123) a.mem r vectors
  let t : CPU := {a with pc := pc s 863, mem := m}
  have same (i : Nat) (outside : i < a.sp+16 ∨ a.sp+390 ≤ i) : t.mem i = a.mem i :=
    vector_frame _ _ _ _ i outside
  refine ⟨t,?_,rfl,rfl,rfl,?_,?_,?_⟩
  · have good : a.sp+288 ≤ 2^64 ∧ (a.reg 23).toNat+32 ≤ 2^64 ∧ a.sp+123+267 ≤ 2^64 :=
      ⟨by omega,fit,by omega⟩
    unfold pack
    dsimp only
    rw [temp,DeployStrictExit.selected good,pos,block h ok 824 39 (by decide),Option.bind_some,
      vector_sites,Option.map_some]
    have endpc : pc s 824 + 4*vectors.length = pc s 863 := by
      rw [show vectors.length = 39 from rfl]
      unfold pc
      omega
    rw [endpc]
  · exact (vector_bytes a.sp _ a.mem r sep).trans (by rw [point,key])
  · exact fun i hi => same i (by omega)
  · exact h.kept (fun i hi => same i (by omega))

#print axioms vector_sites
#print axioms vector_bytes
#print axioms vector_frame
#print axioms packed
end Fastpq.Security.DeployAdmission
