import FastpqDeployGuardWords
import FastpqGuardRoot
import FastpqGuardPowerSteps

/-! The deployed square-root helper's fall-through at word 40.
The scalar instructions address the five input words through X20.
Two store pairs and one STR write the negation into SP+80..SP+119.
Only the base register X20 is relative to SP inside the register model.
The byte stack, entry registers and returned registers are absolute. -/
namespace Fastpq.Security.DeployRootNeg
open GuardInlineOps (Op encode negation load)
open GuardSave (CPU)
open StrictField (Fp Limbs)
open DeployWords (rootEntry productEntry)
open WideStack (Stack get put)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

def words := (DeployWords.root.drop 40).take 34

/-- Decode only the forms used by this slice. Re-encoding also checks
reserved fields, the immediate in MOVK, and the selected logical masks. -/
def decode (w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let a := w/1024%32
  let k := w/32768%128
  let op ←
    if w/2^22 = 0xa9400000/2^22 then some (Op.ldp d a n k)
    else if w/2^22 = 0xa9000000/2^22 then some (.stp d a n k)
    else if w/2^22 = 0xf9400000/2^22 then some (.ldr d n (w/1024%4096*8))
    else if w/2^22 = 0xf9000000/2^22 then some (.str d n (w/1024%4096*8))
    else if w/2^21 = 0x92800000/2^21 then some (.negImm d (w/32%65536+1))
    else if w/2^21 = 0xf2e00000/2^21 then some (.movk d)
    else if w/2^21 = 0x52800000/2^21 then some (.mov19 d)
    else if w/2^21 = 0xb2600000/2^21 then some (.movTop d)
    else if w/2^21 = 0x8b000000/2^21 then some (.add d n m)
    else if w/2^21 = 0xcb000000/2^21 then some (.sub d n m)
    else if w/2^22 = 0xd3400000/2^22 then some (.lsr d n (w/65536%64))
    else if w/2^21 = 0x8b400000/2^21 then some (.right d n m (w/1024%64))
    else if w/2^21 = 0x92400000/2^21 then some (.mask d n)
    else if w/2^21 = 0x9ba00000/2^21 then some (.umaddl d n m a)
    else none
  if encode op = w then some op else none

theorem decoded : words.mapM decode = some negation := by rfl

def front := negation.take 30
def back : List Op := [.stp 8 13 31 10,.mask 8 12,.stp 9 10 31 12,.str 8 31 112]

def readonly : Op → Bool
  | .ldp _ _ 20 k => k == 0 || k == 2
  | .ldr _ 20 32 | .negImm _ 38 | .movk _ | .movTop _ | .mov19 _
  | .sub .. | .add .. | .lsr _ _ 51 | .mask .. | .right _ _ _ 51 | .umaddl .. => true
  | _ => false

theorem layout : negation = front ++ back ∧ negation.length = 34 ∧
    words = (GuardText.root.drop 40).take 34 ∧ front.all readonly = true :=
  ⟨rfl,rfl,rfl,rfl⟩

structure State where
  r : Nat → Nat
  mem : Stack

def start (s : CPU) : State :=
  ⟨fun i => if i = 20 then (s.reg 20).toNat-s.sp else (s.reg i).toNat,s.mem⟩

def view (sp : Nat) (u : State) : GuardInlineOps.State :=
  ⟨u.r,fun p => little (get u.mem (sp+p) 8)⟩

def step (sp : Nat) (u : State) (o : Op) : State :=
  let q := view sp u
  let r := (GuardInlineOps.step q o).r
  match o with
  | .stp a b n k =>
    let p := sp + GuardInlineOps.atPair q n k
    ⟨r,put (put u.mem p (writeLE 8 (q.r a))) (p+8) (writeLE 8 (q.r b))⟩
  | .str d n i =>
    ⟨r,put u.mem (sp + GuardInlineOps.addr q n+i) (writeLE 8 (q.r d))⟩
  | _ => ⟨r,u.mem⟩

def finish (s : CPU) (n : Nat) (u : State) : CPU :=
  ⟨s.sp,s.pc+4*n,fun i => (if i = 20 then s.sp+u.r i else u.r i).toUInt64,u.mem⟩

def run (slide : Nat) (s : CPU) : Option CPU := do
  guard (s.pc = slide+rootEntry+4*40 ∧ s.pc+4*34 ≤ 2^64 ∧
    s.sp+224 < 2^64 ∧ s.sp+224 ≤ (s.reg 20).toNat ∧ (s.reg 20).toNat+40 ≤ 2^64)
  let ops ← words.mapM decode
  return finish s ops.length (ops.foldl (step s.sp) (start s))

private theorem advance (sp : Nat) (u : State) (o : Op) (h : readonly o = true) :
    view sp (step sp u o) = GuardInlineOps.step (view sp u) o ∧ (step sp u o).mem = u.mem := by
  cases o
  case stp => cases h
  case str => cases h
  case stur => cases h
  all_goals exact ⟨rfl,rfl⟩

private theorem advanceAll (sp : Nat) (u : State) (ops : List Op) (h : ops.all readonly = true) :
    let t := ops.foldl (step sp) u
    view sp t = GuardInlineOps.run (view sp u) ops ∧ t.mem = u.mem := by
  induction ops generalizing u with
  | nil => exact ⟨rfl,rfl⟩
  | cons o os ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    obtain ⟨a,b⟩ := advance sp u o h.1
    obtain ⟨c,d⟩ := ih (step sp u o) h.2
    rw [a] at c
    exact ⟨c,d.trans b⟩

def bytes (x : Limbs) :=
  writeLE 8 x.a ++ writeLE 8 x.b ++ writeLE 8 x.c ++ writeLE 8 x.d ++ writeLE 8 x.e

private theorem stores (m : Stack) (p : Nat) (x : Limbs) :
    put (put (put (put (put m p (writeLE 8 x.a)) (p+8) (writeLE 8 x.b))
      (p+16) (writeLE 8 x.c)) (p+24) (writeLE 8 x.d)) (p+32) (writeLE 8 x.e) =
    put m p (bytes x) := by
  have adj (n : Nat) (a b : NoritoProof.Bytes) (len : a.length = n) :
      put (put m p a) (p+n) b = put m p (a ++ b) := len ▸ (KeyStoreOps.adjacent m p a b).1
  rw [adj 8 _ _ (CompactFields.width ..),adj 16 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 24 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 32 _ _ (by simp only [List.length_append,CompactFields.width])]
  rfl

private theorem written (sp : Nat) (u : State) :
    let v := GuardInlineOps.run (view sp u) back
    let t := back.foldl (step sp) u
    t.r = v.r ∧ t.mem = put u.mem (sp+80) (bytes (load v 80)) := by
  simp only [back,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,step,view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,
    GuardInlineOps.atPair,load,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    Nat.add_zero,↓reduceIte,true_and]
  exact stores u.mem (sp+80) ⟨u.r 8,u.r 13,u.r 9,u.r 10,u.r 12 % StrictField.B⟩

private theorem combine (sp : Nat) (u : State) (ops : List Op) (h : ops.all readonly = true) :
    let v := GuardInlineOps.run (view sp u) (ops ++ back)
    let t := (ops ++ back).foldl (step sp) u
    t.r = v.r ∧ t.mem = put u.mem (sp+80) (bytes (load v 80)) := by
  have eq := written sp (ops.foldl (step sp) u)
  have p := advanceAll sp u ops h
  simp only [p.1,p.2,GuardInlineOps.run,List.foldl_append] at eq ⊢
  exact eq

theorem projection (sp : Nat) (u : State) :
    let v := GuardInlineOps.run (view sp u) negation
    let t := negation.foldl (step sp) u
    t.r = v.r ∧ t.mem = put u.mem (sp+80) (bytes (load v 80)) := by
  rw [layout.1]
  exact combine sp u front layout.2.2.2

private theorem raw (m : Stack) (p : Nat) (x : Fp) (h : GuardPre.read m p = some x) :
    GuardConstants.read (get m p 40) = x.raw := by
  simp only [GuardPre.read,GuardPre.parse] at h
  split at h
  · cases h;rfl
  · contradiction

theorem loaded (s : CPU) (x : Fp) (above : s.sp+224 ≤ (s.reg 20).toNat)
    (arg : GuardPre.read s.mem (s.reg 20).toNat = some x) :
    let q := view s.sp (start s)
    load q (q.r 20) = x.raw := by
  refine Eq.trans ?_ (raw _ _ x arg)
  have off : s.sp + ((s.reg 20).toNat-s.sp) = (s.reg 20).toNat :=
    Nat.add_sub_of_le (by omega)
  simp only [load,view,start,↓reduceIte,← Nat.add_assoc,off]
  rfl

private theorem transfer (sp : Nat) (x : Fp) (u t : State) (v : GuardInlineOps.State)
    (steps : t.r = v.r ∧ t.mem = put u.mem (sp+80) (bytes (load v 80)))
    (arg : load (view sp u) ((view sp u).r 20) = x.raw)
    (arithmetic : load v 80 = GuardCarry.negRaw (load (view sp u) ((view sp u).r 20)))
    (kept : ∀ i, i < 8 ∨ 14 < i → v.r i = (view sp u).r i) :
    t.mem = GuardPre.write u.mem (sp+80) (GuardCarry.neg x) ∧
      ∀ i, i < 8 ∨ 14 < i → t.r i = u.r i := by
  rw [steps.1,steps.2,arithmetic,arg]
  exact ⟨rfl,kept⟩

theorem effect (s : CPU) (x : Fp) (above : s.sp+224 ≤ (s.reg 20).toNat)
    (arg : GuardPre.read s.mem (s.reg 20).toNat = some x) :
    let t := negation.foldl (step s.sp) (start s)
    t.mem = GuardPre.write s.mem (s.sp+80) (GuardCarry.neg x) ∧
      ∀ i, i < 8 ∨ 14 < i → t.r i = (start s).r i := by
  let q := view s.sp (start s)
  have e := GuardRoot.negEffect q
  exact transfer s.sp x (start s) (negation.foldl (step s.sp) (start s))
    (GuardInlineOps.run q negation) (projection s.sp (start s))
    (loaded s x above arg) e.1 e.2.2

private theorem rebase (s : CPU) (t : State) (above : s.sp+224 ≤ (s.reg 20).toNat)
    (same : ∀ i, i < 8 ∨ 14 < i → t.r i = (start s).r i) (i : Nat) (hi : i < 8 ∨ 14 < i) :
    (finish s 34 t).reg i = s.reg i := by
  simp only [finish,same i hi,start]
  by_cases h : i = 20
  · subst i
    simp [Nat.add_sub_of_le (show s.sp ≤ (s.reg 20).toNat by omega)]
  · simp [h]

theorem negated (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+rootEntry+4*40) (room : s.sp+224 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (above : s.sp+224 ≤ (s.reg 20).toNat)
    (fits : (s.reg 20).toNat+40 ≤ 2^64) (arg : GuardPre.read s.mem (s.reg 20).toNat = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+rootEntry+4*74 ∧
      GuardPowerSteps.Kept s.reg t.reg ∧ t.mem = GuardPre.write s.mem (s.sp+80) (GuardCarry.neg x) := by
  let v := negation.foldl (step s.sp) (start s)
  have eff := effect s x above arg
  refine ⟨finish s 34 v,?_,rfl,?_,fun i hi _ => rebase s v above eff.2 i (by omega),eff.1⟩
  · have ok : s.pc = slide+rootEntry+4*40 ∧ s.pc+4*34 ≤ 2^64 ∧
        s.sp+224 < 2^64 ∧ s.sp+224 ≤ (s.reg 20).toNat ∧ (s.reg 20).toNat+40 ≤ 2^64 := by
      refine ⟨pos,?_,room,above,fits⟩
      unfold rootEntry at pos
      unfold productEntry at valid
      omega
    unfold run guard
    split
    · simp only [decoded,bind,pure,Option.bind_some,layout.2.1,v]
    · rename_i h;exact False.elim (h ok)
  · change s.pc+4*34 = _
    rw [pos]

#print axioms decoded
#print axioms layout
#print axioms projection
#print axioms loaded
#print axioms effect
#print axioms negated
end Fastpq.Security.DeployRootNeg
