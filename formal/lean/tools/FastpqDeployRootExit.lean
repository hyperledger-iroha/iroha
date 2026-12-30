import FastpqGuardPowerCopy
import FastpqGuardPowerInput
import FastpqGuardPowerSteps

/-! The three exit blocks of the deployed root routine. SP denotes the
base of its 224-byte frame. The result buffer above this frame contains
an eight-byte tag followed by 40 payload bytes. The direct copy starts
at word 91, the correction path rejoins at 102 and refusal jumps over
both payload stores and the success MOVZ. -/
namespace Fastpq.Security.DeployRootExit
open WideStack (Stack put get)
open GuardSave (CPU Bank set)
open GuardPowerCopy (Address atAddr)
open GuardPowerSteps (Kept)
open StrictField (Fp)
open ReturnSave (load)
open DeployWords (root rootEntry)
open ChallengeStack (word)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 450000

/-- Forward B, without a link. Return the displacement in bytes. -/
def branch (w : Nat) : Option Nat :=
  if w/2^25 = 0x14000000/2^25 then some (4*(w%2^26)) else none

/-- Unshifted MOVZ targeting either X8 or W8. Both forms zero-extend. -/
def immediate (w : Nat) : Option UInt64 :=
  if (w/2^21 = 0xd2800000/2^21 ∨ w/2^21 = 0x52800000/2^21) ∧ w%32 = 8 then
    some (w/32%65536).toUInt64
  else none

/-- STUR Qd, [Xn, #simm9]. -/
def vector (d w : Nat) : Option Address :=
  if w/2^21 = 0x3c800000/2^21 ∧ w/1024%4 = 0 ∧ w%32 = d then
    let n := w/32%32
    let k := w/4096%512
    some (if k < 256 then .plus n k else .minus n (512-k))
  else none

structure Plan where
  source : Address
  low : Address
  high : Address
  scalar : Address
  sink : Address
  delta : Nat
  deriving DecidableEq, Repr

def decode : List Nat → Option Plan
  | [a,b,c,d,e,f] => do
    return ⟨← GuardPowerCopy.pair true a,← vector 0 b,← vector 1 c,
      ← GuardPowerCopy.scalar d,← GuardPowerCopy.sink e,← branch f⟩
  | _ => none

def plan : Plan := ⟨.plus 31 0,.plus 19 8,.plus 19 24,.plus 31 32,.plus 19 40,24⟩

def closing : List GuardSave.Op :=
  [.ldp 29 30 208,.ldp 20 19 192,.addSP 31 224,.ret 30]

structure Linked : Prop where
  fail : root[89]?.bind immediate = some 0
  skip : root[90]?.bind branch = some 52
  move : decode ((root.drop 91).take 6) = some plan
  pass : root[102]?.bind immediate = some 1
  tag : root[103]?.bind GuardPowerCopy.sink = some (.plus 19 0)
  done : (root.drop 104).mapM GuardSave.decode = some closing

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

def Intact (s : Stack) (sp : Nat) (r : Bank) (m : Stack) : Prop :=
  ∀ i, sp+192 ≤ i → i < sp+224 → m i = GuardPowerCaller.save .root s sp r i

private theorem kept (s m : Stack) (sp p : Nat)
    (h : ∀ i, sp+192 ≤ i → i < sp+224 → m i = s i)
    (lo : sp+192 ≤ p) (hi : p+16 ≤ sp+224) : load m p = load s p := by
  have wordEq (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,wordEq]

theorem recovered (s m : Stack) (sp : Nat) (r : Bank) (h : Intact s sp r m) :
    load m (sp+208) = (r 29,r 30) ∧ load m (sp+192) = (r 20,r 19) := by
  unfold Intact at h
  simp (disch := omega) only [kept _ _ _ _ h,GuardPowerCaller.save,GuardPowerCaller.scratch,
    show sp+192+16 = sp+208 by rfl,ReturnSave.stored,ReturnSave.disjoint,and_self]

theorem Intact.above {s m : Stack} {sp : Nat} {r : Bank} (h : Intact s sp r m)
    {p : Nat} (lo : sp+224 ≤ p) (bs : NoritoProof.Bytes) : Intact s sp r (put m p bs) := by
  intro i a b
  rw [WideStack.outside _ _ _ _ (.inl (by omega))]
  exact h i a b

private theorem selected {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

/-- A pair load precedes *both* vector stores. The scalar load uses the
result of those stores, and STR uses the bank after LDR writes X8. -/
def execute (s : CPU) (p : Plan) : CPU :=
  let addr := atAddr s.sp s.reg
  let q0 := get s.mem (addr p.source) 16
  let q1 := get s.mem (addr p.source+16) 16
  let m := put (put s.mem (addr p.low).toUInt64.toNat q0) (addr p.high).toUInt64.toNat q1
  let x := word m (addr p.scalar)
  let r := set s.reg 8 x
  ⟨s.sp,s.pc+20+p.delta,r,put m (atAddr s.sp r p.sink).toUInt64.toNat (writeLE 8 x.toNat)⟩

def copy (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+rootEntry+4*91 then
    (decode ((root.drop 91).take 6)).map (execute s)
  else none

theorem transferred (slide : Nat) (s : CPU)
    (pc : s.pc = slide+rootEntry+4*91)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64) :
    copy slide s = some ⟨s.sp,slide+rootEntry+4*102,set s.reg 8 (word s.mem (s.sp+32)),
      put s.mem ((s.reg 19).toNat+8) (get s.mem s.sp 40)⟩ := by
  have effect := GuardPowerCopy.memory s.mem s.sp ((s.reg 19).toNat+8) (.inl (by omega))
  have addr (k : Nat) (h : k ≤ 40) :
      ((s.reg 19).toNat+k).toUInt64.toNat = (s.reg 19).toNat+k :=
    GuardPowerBytes.repr (by omega)
  rw [copy,selected pc,sites.move]
  simp (disch := omega) only [Option.map_some,execute,plan,GuardPowerCopy.atAddr,
    GuardPowerCopy.base,GuardSave.set,show (19 : Nat) ≠ 31 by decide,
    show (19 : Nat) ≠ 8 by decide,↓reduceIte,Nat.add_zero,addr,pc]
  rw [effect.2,effect.1]

theorem copied (slide : Nat) (s : CPU) (x : Fp)
    (pc : s.pc = slide+rootEntry+4*91) (read : GuardPre.read s.mem s.sp = some x)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64) :
    ∃ t, copy slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+rootEntry+4*102 ∧
      t.mem = GuardPre.write s.mem ((s.reg 19).toNat+8) x ∧ Kept s.reg t.reg := by
  refine ⟨_,transferred slide s pc lo hi,rfl,rfl,?_,?_⟩
  · rw [GuardPre.write,GuardPowerInput.raw read]
  · intro i ge _
    change set s.reg 8 _ i = _
    simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte]

def move (i : Nat) (s : CPU) : Option CPU :=
  (root[i]?.bind immediate).map fun x => {s with pc := s.pc+4, reg := set s.reg 8 x}

def skip (s : CPU) : Option CPU :=
  (root[90]?.bind branch).map fun n => {s with pc := s.pc+n}

def store (s : CPU) : Option CPU :=
  (root[103]?.bind GuardPowerCopy.sink).bind fun a =>
    let p := atAddr s.sp s.reg a
    if p+8 ≤ 2^64 then
      some {s with pc := s.pc+4, mem := put s.mem p (writeLE 8 (s.reg 8).toNat)}
    else none

/-- The tag store occurs before the two paired loads. -/
def tail (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+rootEntry+4*103 then
    (store s).bind fun t => GuardSave.run t (root.drop 104)
  else none

def leave (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+rootEntry+4*102 then (move 102 s).bind (tail slide) else none

def refuse (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+rootEntry+4*89 then ((move 89 s).bind skip).bind (tail slide) else none

theorem stored (s : CPU) (hi : (s.reg 19).toNat+8 ≤ 2^64) :
    store s = some {s with pc := s.pc+4, mem := put s.mem (s.reg 19).toNat (writeLE 8 (s.reg 8).toNat)} := by
  rw [store,sites.tag,Option.bind_some]
  simp only [GuardPowerCopy.atAddr,GuardPowerCopy.base,show (19 : Nat) ≠ 31 by decide,
    ↓reduceIte,Nat.add_zero,hi]

theorem closed (orig : Stack) (entry : Bank) (s : CPU) (h : Intact orig s.sp entry s.mem) :
    GuardSave.run s (root.drop 104) =
      some ⟨s.sp+224,(entry 30).toNat,GuardSave.reload s.reg (GuardSave.saved entry),s.mem⟩ := by
  obtain ⟨fp,mid⟩ := recovered orig s.mem s.sp entry h
  rw [GuardSave.run,sites.done]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardSave.step,fp,mid]
  rfl

theorem returned (orig : Stack) (entry : Bank) (slide : Nat) (s : CPU)
    (pc : s.pc = slide+rootEntry+4*103) (h : Intact orig s.sp entry s.mem)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+8 ≤ 2^64) :
    tail slide s = some ⟨s.sp+224,(entry 30).toNat,GuardSave.reload s.reg (GuardSave.saved entry),
      put s.mem (s.reg 19).toNat (writeLE 8 (s.reg 8).toNat)⟩ := by
  rw [tail,selected pc,stored s hi,Option.bind_some]
  exact closed orig entry {s with pc := s.pc+4, mem := put s.mem (s.reg 19).toNat (writeLE 8 (s.reg 8).toNat)}
    (h.above lo (writeLE 8 (s.reg 8).toNat))

theorem success (s : CPU) : move 102 s = some {s with pc := s.pc+4,reg := set s.reg 8 1} := by
  rw [move,sites.pass]; rfl

theorem failure (s : CPU) :
    (move 89 s).bind skip = some {s with pc := s.pc+4+52,reg := set s.reg 8 0} := by
  rw [move,sites.fail,Option.map_some,Option.bind_some,skip,sites.skip]; rfl

private theorem unchanged (entry last : Bank) (tag : UInt64) (i : Nat)
    (lo : 21 ≤ i) (hi : i ≤ 28) :
    GuardSave.reload (set last 8 tag) (GuardSave.saved entry) i = last i := by
  simp only [GuardSave.reload,GuardSave.set,show i ≠ 8 by omega,show i ≠ 19 by omega,
    show i ≠ 20 by omega,show i ≠ 29 by omega,show i ≠ 30 by omega,↓reduceIte]

theorem accepted (orig : Stack) (entry : Bank) (slide : Nat) (s : CPU)
    (pc : s.pc = slide+rootEntry+4*102) (h : Intact orig s.sp entry s.mem)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64) :
    ∃ t, leave slide s = some t ∧ t.sp = s.sp+224 ∧ t.pc = (entry 30).toNat ∧
      t.mem = put s.mem (s.reg 19).toNat (writeLE 8 1) ∧
      t.reg 19 = entry 19 ∧ t.reg 20 = entry 20 ∧ t.reg 29 = entry 29 ∧
      t.reg 30 = entry 30 ∧ ∀ i, 21 ≤ i → i ≤ 28 → t.reg i = s.reg i := by
  have atStore : s.pc+4 = slide+rootEntry+4*103 := by rw [pc]
  have fits : (s.reg 19).toNat+8 ≤ 2^64 := by omega
  rw [leave,selected pc,success,Option.bind_some]
  refine ⟨_,returned orig entry slide {s with pc := s.pc+4,reg := set s.reg 8 1}
    atStore h lo fits,rfl,rfl,rfl,rfl,rfl,rfl,rfl,unchanged entry s.reg 1⟩

theorem refused (orig : Stack) (entry : Bank) (slide : Nat) (s : CPU)
    (pc : s.pc = slide+rootEntry+4*89) (h : Intact orig s.sp entry s.mem)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64) :
    ∃ t, refuse slide s = some t ∧ t.sp = s.sp+224 ∧ t.pc = (entry 30).toNat ∧
      t.mem = put s.mem (s.reg 19).toNat (writeLE 8 0) ∧
      t.reg 19 = entry 19 ∧ t.reg 20 = entry 20 ∧ t.reg 29 = entry 29 ∧
      t.reg 30 = entry 30 ∧ ∀ i, 21 ≤ i → i ≤ 28 → t.reg i = s.reg i := by
  have atStore : s.pc+4+52 = slide+rootEntry+4*103 := by rw [pc]
  have fits : (s.reg 19).toNat+8 ≤ 2^64 := by omega
  rw [refuse,selected pc,failure,Option.bind_some]
  refine ⟨_,returned orig entry slide {s with pc := s.pc+4+52,reg := set s.reg 8 0}
    atStore h lo fits,rfl,rfl,rfl,rfl,rfl,rfl,rfl,unchanged entry s.reg 0⟩

#print axioms sites
#print axioms kept
#print axioms recovered
#print axioms Intact.above
#print axioms selected
#print axioms transferred
#print axioms copied
#print axioms stored
#print axioms closed
#print axioms returned
#print axioms success
#print axioms failure
#print axioms unchanged
#print axioms accepted
#print axioms refused
end Fastpq.Security.DeployRootExit
