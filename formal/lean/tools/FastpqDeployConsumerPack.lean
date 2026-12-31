import FastpqDeployConsumerWords
import FastpqDeployPhysicalLinked

/-! The native adapter packs two 32-byte chunks of point data followed
by the original 32-byte key. Track each Q lane across the unaligned
temporary at SP+117, the aligned copy at SP+16 and the result at SP+112. -/
namespace Fastpq.Security.DeployConsumerPack
open DeployConsumer (words pc)
open WideStack (Stack get put)
open NoritoProof (Bytes)
set_option maxRecDepth 22000
set_option maxHeartbeats 640000

inductive Op where
  | ldp (d e n k : Nat)
  | stp (d e n k : Nat)
  | ldur (d n k : Nat)
  | stur (d n k : Nat)
  deriving DecidableEq, Repr

/-- Decode nonnegative offsets for the three bases used by this block.
Paired transfers scale their displacement by the 16-byte vector width. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let p := w/32768%128
  let k := w/4096%512
  if n = 31 ∨ n = 27 ∨ n = 25 then
    if w/2^22 = 0xad400000/2^22 ∧ p < 64 ∧ d ≠ e then some (.ldp d e n (16*p))
    else if w/2^22 = 0xad000000/2^22 ∧ p < 64 then some (.stp d e n (16*p))
    else if w/2^21 = 0x3cc00000/2^21 ∧ w/1024%4 = 0 ∧ k < 256 then some (.ldur d n k)
    else if w/2^21 = 0x3c800000/2^21 ∧ w/1024%4 = 0 ∧ k < 256 then some (.stur d n k)
    else none
  else none

def body : List Op := [
  .ldp 0 1 27 176,.stp 0 1 27 112,.ldp 2 3 27 208,.stp 2 3 27 144,
  .stp 0 1 27 176,.stp 2 3 27 208,.ldp 4 5 25 0,.stp 4 5 27 240,
  .stur 3 27 53,.stur 2 27 37,.stur 1 31 133,.stur 0 31 117,
  .stur 5 27 85,.stur 4 27 69,.ldur 0 31 117,.ldur 1 31 133,
  .ldur 2 27 37,.ldur 3 27 53,.stp 2 3 31 48,.stp 0 1 31 16,
  .ldur 0 27 69,.ldur 1 27 85,.stp 0 1 31 80,.ldp 0 1 31 80,
  .stp 0 1 27 64,.ldp 0 1 31 16,.stp 0 1 31 112,.ldp 0 1 31 48,.stp 0 1 27 32]

theorem sites : ((words.drop 534).take 29).mapM decode = some body := by rfl

abbrev Bank := Nat → Bytes
def set (r : Bank) (d : Nat) (v : Bytes) : Bank := fun i => if i = d then v else r i

def addr (base ptr n k : Nat) :=
  (if n = 25 then ptr else if n = 27 then base+112 else base)+k

def step (base ptr : Nat) (s : Stack × Bank) (op : Op) : Stack × Bank :=
  let m := s.1
  let r := s.2
  match op with
  | .ldp d e n k =>
    let p := addr base ptr n k
    (m,set (set r d (get m p 16)) e (get m (p+16) 16))
  | .stp d e n k =>
    let p := addr base ptr n k
    (put (put m p (r d)) (p+16) (r e),r)
  | .ldur d n k => (m,set r d (get m (addr base ptr n k) 16))
  | .stur d n k => (put m (addr base ptr n k) (r d),r)

def move (base ptr : Nat) (m : Stack) (r : Bank) (ops : List Op) :=
  (ops.foldl (step base ptr) (m,r)).1

def run (slide base ptr : Nat) (m : Stack) : Option Stack :=
  if base+480 ≤ 2^64 ∧ ptr+32 ≤ 2^64 then
    ((DeployFile.instructions m slide (pc slide 534) 29).bind
      (List.mapM decode)).map (move base ptr m (fun _ => List.replicate 16 0))
  else none

theorem pair (m : Stack) (p : Nat) :
    get m p 32 = get m p 16 ++ get m (p+16) 16 :=
  (DeployLiftCopy.join m p 16 16).symm

theorem pointLanes (m : Stack) (p : Nat) :
    get m p 64 = get m p 32 ++ get m (p+32) 32 :=
  (DeployLiftCopy.join m p 32 32).symm

theorem resultLanes (m : Stack) (p : Nat) :
    get m p 96 = get m p 64 ++ get m (p+64) 32 :=
  (DeployLiftCopy.join m p 64 32).symm

theorem lane (m t : Stack) (p q : Nat) :
    get (put m p (get t q 16)) p 16 = get t q 16 :=
  AffineFrame.read _ _ _ _ (KeyStoreOps.width ..)

theorem packed (base ptr : Nat) (m : Stack) (r : Bank) (sep : ptr+32 ≤ base ∨ base+480 ≤ ptr) :
    get (move base ptr m r body) (base+112) 96 = get m (base+288) 64 ++ get m ptr 32 := by
  simp (disch := simp only [KeyStoreOps.width];omega) only
    [resultLanes,pointLanes,pair,move,body,List.foldl_cons,List.foldl_nil,step,addr,set,
      Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,Nat.add_zero,
      lane,AffineFrame.apart]

theorem untouched (base ptr : Nat) (m : Stack) (r : Bank) (i : Nat)
    (sep : i < base+16 ∨ base+384 ≤ i) : move base ptr m r body i = m i := by
  simp (disch := simp only [KeyStoreOps.width];omega) only
    [move,body,List.foldl_cons,List.foldl_nil,step,addr,set,Nat.reduceEqDiff,↓reduceIte,
      Nat.add_assoc,Nat.reduceAdd,Nat.add_zero,WideStack.outside]

theorem executed {slide base ptr : Nat} {m : Stack} {pt key : Bytes}
    (code : DeployFile.instructions m slide (pc slide 534) 29 = some ((words.drop 534).take 29))
    (frame : base+480 ≤ 2^64) (fits : ptr+32 ≤ 2^64)
    (sep : ptr+32 ≤ base ∨ base+480 ≤ ptr)
    (point : get m (base+288) 64 = pt) (publicKey : get m ptr 32 = key) :
    ∃ t, run slide base ptr m = some t ∧ get t (base+112) 96 = pt ++ key ∧
      ∀ i, i < base+16 ∨ base+384 ≤ i → t i = m i := by
  let r : Bank := fun _ => List.replicate 16 0
  refine ⟨move base ptr m r body,?_,?_,untouched base ptr m r⟩
  · rw [run,DeployStrictExit.selected (show base+480 ≤ 2^64 ∧ ptr+32 ≤ 2^64
      from ⟨frame,fits⟩),code,Option.bind_some,sites,Option.map_some]
  · rw [packed _ _ _ _ sep,point,publicKey]

#print axioms sites
#print axioms pair
#print axioms pointLanes
#print axioms resultLanes
#print axioms lane
#print axioms packed
#print axioms untouched
#print axioms executed
end Fastpq.Security.DeployConsumerPack
