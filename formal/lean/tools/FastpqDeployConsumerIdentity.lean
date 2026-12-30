import FastpqDeployConsumerWords
import FastpqDeployPhysicalLinked

/-! The fixed-width native adapter compares R against the compressed
identity before entering the constructor. The two final unaligned STUR
instructions overlap by one byte. The last CCMP compares against XZR. -/
namespace Fastpq.Security.DeployConsumerIdentity
open DeployConsumer (words pc)
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open ChallengeStack (word)
open DeployStrictCompare (zero conditional)
set_option maxRecDepth 16000
set_option maxHeartbeats 80000

inductive Op where
  | mov (d imm : Nat)
  | strb (src off : Nat)
  | sturZero (off : Nat)
  | ldur (d off : Nat)
  | ldp (d e base off : Nat)
  | cmp (l r : Nat)
  | ccmp (l r : Nat)
  | beq (off : Nat)
  deriving DecidableEq, Repr

/-- Decode the forms reached here. SP-relative single accesses use
nonnegative offsets. Paired loads use an ordinary address register.
The EQ branch has a forward word displacement. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let m := w/65536%32
  let k := w/4096%512
  let p := w/32768%128
  if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.mov d (w/32%65536))
  else if w/2^22 = 0x39000000/2^22 ∧ n = 31 ∧ d < 31 then some (.strb d (w/1024%4096))
  else if w/2^21 = 0xf8000000/2^21 ∧ w%4096 = 1023 ∧ k < 256 then some (.sturZero k)
  else if w/2^21 = 0xf8400000/2^21 ∧ w/32%128 = 31 ∧ d < 31 ∧ k < 256 then some (.ldur d k)
  else if w/2^22 = 0xa9400000/2^22 ∧ p < 64 ∧ n < 31 ∧ d < 31 ∧ e < 31 ∧ d ≠ e then
    some (.ldp d e n (8*p))
  else if w/2^21 = 0xeb000000/2^21 ∧ w/1024%64 = 0 ∧ d = 31 ∧ n < 31 ∧ m < 31 then
    some (.cmp n m)
  else if w/2^21 = 0xfa400000/2^21 ∧ w/1024%64 = 0 ∧ d = 0 ∧ n < 31 then
    some (.ccmp n m)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 0 then some (.beq (4*(w/32%2^19)))
  else none

def body : List Op := [
  .mov 8 1,.strb 8 10,.sturZero 11,.sturZero 19,.sturZero 27,.sturZero 34,
  .ldp 8 9 24 0,.ldur 10 10,.ldur 11 18,.ldp 12 13 24 16,.ldur 14 26,
  .cmp 8 10,.ccmp 9 11,.ccmp 12 14,.ccmp 13 31,.beq 2164]

theorem sites : ((words.drop 18).take 16).mapM decode = some body := by rfl

def byte (m : Stack) (p : Nat) (v : UInt8) : Stack := fun i => if i = p then v else m i
def clear (m : Stack) (p : Nat) : Stack := fun i => if p ≤ i ∧ i < p+8 then 0 else m i

def target (pos : Nat) (z : Bool) (k : Nat) := if z then pos+k else pos+4

def step (s : CPU × Bool) (op : Op) : CPU × Bool :=
  let a := s.1
  let z := s.2
  let t := {a with pc := a.pc+4}
  match op with
  | .mov d imm => ({t with reg := set a.reg d imm.toUInt64},z)
  | .strb d k => ({t with mem := byte a.mem (a.sp+k) (a.reg d).toUInt8},z)
  | .sturZero k => ({t with mem := clear a.mem (a.sp+k)},z)
  | .ldur d k => ({t with reg := set a.reg d (word a.mem (a.sp+k))},z)
  | .ldp d e n k =>
    let p := (a.reg n).toNat+k
    ({t with reg := set (set a.reg d (word a.mem p)) e (word a.mem (p+8))},z)
  | .cmp l r => (t,zero (a.reg l) (a.reg r))
  | .ccmp l r => (t,conditional z (a.reg l) (if r = 31 then 0 else a.reg r))
  | .beq k => ({a with pc := target a.pc z k},z)

def run (slide : Nat) (a : CPU) : Option CPU :=
  if a.sp+42 ≤ 2^64 ∧ (a.reg 24).toNat+32 ≤ 2^64 then
    ((DeployFile.instructions a.mem slide a.pc 16).bind
      (List.mapM decode)).map fun ops => (ops.foldl step (a,false)).1
  else none

def marker (m : Stack) (sp : Nat) :=
  let t := byte m (sp+10) 1
  clear (clear (clear (clear t (sp+11)) (sp+19)) (sp+27)) (sp+34)

theorem outside (m : Stack) (sp i : Nat) (sep : i < sp+10 ∨ sp+42 ≤ i) :
    marker m sp i = m i := by
  simp only [marker,byte,clear]
  repeat' split
  all_goals first | rfl | omega

def literal : Stack := fun i => if i = 0 then 1 else 0

theorem initialized (m : Stack) (sp p n : Nat) (hi : p+n ≤ 32) :
    get (marker m sp) (sp+10+p) n = get literal p n := by
  apply List.map_congr_left
  intro i h
  have := List.mem_range.mp h
  simp only [marker,byte,clear,literal]
  repeat' split
  all_goals first | rfl | omega

theorem contents (m : Stack) (sp : Nat) :
    get (marker m sp) (sp+10) 32 = writeLE 32 1 ∧ word (marker m sp) (sp+34) = 0 := by
  constructor
  · exact (initialized m sp 0 32 (by decide)).trans (by rfl)
  · rw [ChallengeStack.word,show sp+34 = sp+10+24 from rfl,initialized m sp 24 8 (by decide)]
    rfl

def registers (r : Bank) (t : Stack) (sp p : Nat) : Bank :=
  let r := set r 8 1
  let r := set (set r 8 (word t p)) 9 (word t (p+8))
  let r := set (set r 10 (word t (sp+10))) 11 (word t (sp+18))
  let r := set (set r 12 (word t (p+16))) 13 (word t (p+24))
  set r 14 (word t (sp+26))

def flag (t : Stack) (sp p : Nat) :=
  let z := zero (word t p) (word t (sp+10))
  let z := conditional z (word t (p+8)) (word t (sp+18))
  let z := conditional z (word t (p+16)) (word t (sp+26))
  conditional z (word t (p+24)) 0

def finish (a : CPU) : CPU :=
  let t := marker a.mem a.sp
  let p := (a.reg 24).toNat
  ⟨a.sp,target (a.pc+60) (flag t a.sp p) 2164,registers a.reg t a.sp p,t⟩

theorem folded (a : CPU) : (body.foldl step (a,false)).1 = finish a := by
  simp only [body,List.foldl_cons,List.foldl_nil,step,finish,marker,registers,flag,
    GuardSave.set,Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,Nat.add_zero,
    show Nat.toUInt64 1 = 1 by rfl,show (1 : UInt64).toUInt8 = 1 by rfl] <;> rfl

theorem compared (m : Stack) (sp p : Nat) (sep : p+32 ≤ sp+10 ∨ sp+42 ≤ p) :
    flag (marker m sp) sp p = (get m p 32 == writeLE 32 1) := by
  obtain ⟨lit,last⟩ := contents m sp
  have read : get (marker m sp) p 32 = get m p 32 := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact outside _ _ _ (by omega)
  have eq := DeployStrictCompare.flag_bytes (marker m sp) p (sp+10)
  rw [read,lit] at eq
  unfold DeployStrictCompare.flags at eq
  rw [show sp+10+16+8 = sp+34 from rfl,last] at eq
  exact eq

theorem kept (a : CPU) (i : Nat) (hi : 19 ≤ i) : (finish a).reg i = a.reg i := by
  simp only [finish,registers,GuardSave.set,↓reduceIte,
    show i ≠ 8 by omega,show i ≠ 9 by omega,show i ≠ 10 by omega,
    show i ≠ 11 by omega,show i ≠ 12 by omega,show i ≠ 13 by omega,show i ≠ 14 by omega]

theorem executed {slide : Nat} {a : CPU} {r : Bytes}
    (pos : a.pc = pc slide 18)
    (code : DeployFile.instructions a.mem slide a.pc 16 = some ((words.drop 18).take 16))
    (stk : a.sp+42 ≤ 2^64) (fits : (a.reg 24).toNat+32 ≤ 2^64)
    (sep : (a.reg 24).toNat+32 ≤ a.sp+10 ∨ a.sp+42 ≤ (a.reg 24).toNat)
    (read : get a.mem (a.reg 24).toNat 32 = r) :
    ∃ b, run slide a = some b ∧ b.pc = pc slide (if r = writeLE 32 1 then 574 else 34) ∧
      b.sp = a.sp ∧ b.reg 0 = a.reg 0 ∧ (∀ i, 19 ≤ i → i ≤ 30 → b.reg i = a.reg i) ∧
      ∀ i, i < a.sp+10 ∨ a.sp+42 ≤ i → b.mem i = a.mem i := by
  have result : run slide a = some (finish a) := by
    rw [run,DeployStrictExit.selected (show a.sp+42 ≤ 2^64 ∧ (a.reg 24).toNat+32 ≤ 2^64
      from ⟨stk,fits⟩),code,Option.bind_some,sites,Option.map_some]
    exact congrArg some (folded a)
  have val : (finish a).reg 0 = a.reg 0 := by
    simp only [finish,registers,GuardSave.set,Nat.reduceEqDiff,↓reduceIte]
  refine ⟨finish a,result,?_,?_,val,fun i lo _ => kept a i lo,?_⟩
  · simp only [finish]
    rw [compared _ _ _ sep,read,pos,target]
    simp only [beq_iff_eq]
    split <;> rfl
  · simp only [finish]
  · simp only [finish]
    exact outside a.mem a.sp

#print axioms sites
#print axioms outside
#print axioms initialized
#print axioms contents
#print axioms folded
#print axioms compared
#print axioms kept
#print axioms executed
end Fastpq.Security.DeployConsumerIdentity
