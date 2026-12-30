import FastpqDeployGuardWords
import FastpqGuardPack
import FastpqGuardPreMemory
import FastpqGuardSave

/-! Serialization on the deployed arm64 image. Two paired loads and one
single load read X1 before any store through X0. The input and output may
overlap. The local output vector records the stores for comparison with
GuardPackOps. Each STRB also updates the caller's byte-addressed memory. -/
namespace Fastpq.Security.DeployPack
open DeployWords (toBytesEntry toBytes)
open GuardSave (CPU)
open StrictField (Limbs Fp B)
open GuardPackOps (Op code encode arm execute output limb)
open WideStack (Stack get)
open DecoderRefinement (little)
set_option maxRecDepth 32768
set_option maxHeartbeats 420000

/-- Decode the forms present here. Re-encoding rejects unsupported fields
including a different memory base, shift, extension, or return register. -/
def decode (w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let hi := w/65536
  let op ←
    if w = 0xd2800268 then some Op.mov19
    else if w/2^21 = 0xf2e00000/2^21 then some (.movk d (w/32%65536))
    else if w = 0xb24d37ea then some .movSub
    else if w = 0x9280024a then some .movNeg
    else if w/2^22 = 0xa9400000/2^22 ∧ w/32768%128 < 64 then
      some (.ldp d (w/1024%32) (8*(w/32768%128)))
    else if w/2^22 = 0xf9400000/2^22 then some (.ldr d (8*(w/1024%4096)))
    else if w/2^22 = 0x39000000/2^22 then some (.strb d (w/1024%4096))
    else if w = 0xd36cc908 then some .last
    else if hi = 0x9240 then some (.mask d n)
    else if hi = 0x9373 then some (.sign d n)
    else if w/2^22 = 0xd3400000/2^22 then some (.lsr d n (w/65536%64))
    else if w/2^22 = 0x33000000/2^22 then some (.bfi d n (32-m))
    else if w/2^21 = 0x8b000000/2^21 then some (.add d n m)
    else if w/2^21 = 0x8a000000/2^21 then some (.bits d n m)
    else if w/2^21 = 0xcb400000/2^21 then some (.neg d m)
    else if w/2^21 = 0xcb200000/2^21 then some (.sub d n m)
    else if w/2^21 = 0x8b400000/2^21 then some (.shifted d n m)
    else if w = 0xd65f03c0 then some .ret
    else none
  if encode op = w then some op else none

theorem decoded : toBytes.mapM decode = some code := by rfl

def before := code.take 21
def after := (code.drop 21).take 83

def scratch (d : Nat) := decide (8 ≤ d ∧ d ≤ 16)

def valid (reads : Bool) : Op → Bool
  | .ldp d e off => reads && scratch d && scratch e && (off == 0 || off == 16)
  | .ldr d off => reads && scratch d && off == 32
  | .strb _ off => !reads && decide (off < 32)
  | .movk d k => scratch d && decide (k < 65536)
  | .add d .. | .mask d .. | .bits d .. | .neg d .. | .sub d ..
  | .sign d .. | .lsr d .. | .shifted d .. | .bfi d .. => scratch d
  | .ret => false
  | _ => true

def loads : Op → List Nat
  | .ldp _ _ p => [p,p+8]
  | .ldr _ p => [p]
  | _ => []

def stores : Op → Option Nat
  | .strb _ p => some p
  | _ => none

theorem sites :
    toBytes = code.map encode ∧ toBytes.length = 105 ∧
    before.all (valid true) = true ∧ after.all (valid false) = true ∧
    code.flatMap loads = [0,8,16,24,32] ∧
    code.filterMap stores = [1,2,3,4,5,0] ++ (List.range 26).map (6+·) := by
  decide +kernel

theorem splitCode : code = before ++ after ++ [.ret] := by rfl

abbrev Local := GuardPackOps.CPU
structure State where
  pc : Nat
  core : Local
  mem : Stack

def start (s : CPU) : State :=
  ⟨s.pc,⟨fun i => (s.reg i).toNat,fun j => (s.mem ((s.reg 0).toNat+j)).toNat⟩,s.mem⟩

def word (m : Stack) (p off : Nat) := little (get m (p+off) 8)
def source (t : State) : Limbs :=
  let w := word t.mem (t.core.r 1)
  ⟨w 0,w 8,w 16,w 24,w 32⟩

theorem readSource (t : State) (x : Fp) (h : GuardPre.read t.mem (t.core.r 1) = some x) :
    source t = x.raw := by
  have eq : source t = GuardConstants.read (get t.mem (t.core.r 1) 40) := by rfl
  rw [eq]
  simp only [GuardPre.read,GuardPre.parse] at h
  split at h
  · cases h; rfl
  · contradiction

def step (s : State) (op : Op) : State :=
  let u := GuardPackOps.step arm (source s) s.core op
  match op with
  | .ret => ⟨s.core.r 30,u,s.mem⟩
  | .strb d off =>
    ⟨s.pc+4,u,fun i => if i = s.core.r 0+off then (s.core.r d).toUInt8 else s.mem i⟩
  | _ => ⟨s.pc+4,u,s.mem⟩

def finish (s : CPU) (t : State) : CPU := ⟨s.sp,t.pc,fun i => (t.core.r i).toUInt64,t.mem⟩

def run (slide : Nat) (s : CPU) : Option CPU := do
  guard (s.pc = slide+toBytesEntry ∧ s.pc+420 ≤ 2^64 ∧
    (s.reg 1).toNat+40 ≤ 2^64 ∧ (s.reg 0).toNat+32 ≤ 2^64)
  let ops ← toBytes.mapM decode
  return finish s (ops.foldl step (start s))

def Fits (u : Local) := ∀ i, u.r i < 2^64

private theorem writeFits {u : Local} (small : Fits u) (d : Nat) {x : Nat}
    (b : x < 2^64) : Fits (GuardPackOps.put u d x) := by
  intro i
  simp only [GuardPackOps.put]
  split
  · exact b
  · exact small i

private theorem limbFits (x : Fp) (i : Nat) : limb x.raw i < 2^64 := by
  obtain ⟨a,b,c,d,e⟩ := x.tight
  unfold B at *
  unfold limb
  split <;> omega

private theorem fits (x : Fp) {u : Local} (small : Fits u) (b : Bool)
    (op : Op) (ok : valid b op = true) : Fits (GuardPackOps.step arm x.raw u op) := by
  cases op with
  | ldp d e off => exact writeFits (writeFits small d (limbFits x off)) e (limbFits x _)
  | ldr d off => exact writeFits small d (limbFits x off)
  | strb _ _ | ret => exact small
  | bits d n m => exact writeFits small d (Nat.and_lt_two_pow _ (small m))
  | lsr d n k => exact writeFits small d (Nat.lt_of_le_of_lt (Nat.div_le_self _ _) (small n))
  | sign d n =>
    apply writeFits small d
    let v := u.r n/B%256
    have lt : v < 256 := Nat.mod_lt _ (by decide)
    change (if v < 128 then v else 2^64-256+v) < 2^64
    split <;> omega
  | movk d k =>
    simp only [valid,Bool.and_eq_true,decide_eq_true_eq] at ok
    exact writeFits small d (by omega)
  | _ =>
    simp only [GuardPackOps.step]
    apply writeFits small
    try simp only [arm,B]
    first | omega | (split <;> omega)

structure Inv (s : CPU) (t : State) : Prop where
  kept : ∀ i, i < 8 ∨ 16 < i → t.core.r i = (s.reg i).toNat
  width : Fits t.core
  inside : ∀ j, j < 32 → t.mem ((s.reg 0).toNat+j) = (t.core.out j).toUInt8
  outside : ∀ i, i < (s.reg 0).toNat ∨ (s.reg 0).toNat+32 ≤ i → t.mem i = s.mem i

private theorem init (s : CPU) : Inv s (start s) :=
  ⟨fun _ _ => rfl,fun i => (s.reg i).toNat_lt,fun _ _ => by simp [start],fun _ _ => rfl⟩

private theorem unchanged (t : State) (b : Bool) (o : Op) (ok : valid b o = true)
    (i : Nat) (ext : i < 8 ∨ 16 < i) : (step t o).core.r i = t.core.r i := by
  cases o <;> simp only [valid,scratch,Bool.and_eq_true,decide_eq_true_eq,step,
    GuardPackOps.step,GuardPackOps.put] at *
  all_goals repeat' first | split | rfl | omega

private theorem advance (t : State) (b : Bool) (o : Op) (ok : valid b o = true) :
    (step t o).pc = t.pc+4 := by
  cases o <;> simp only [valid,Bool.false_eq_true,step] at *

private theorem loadsFirst (t : State) (o : Op) (ok : valid true o = true) :
    (step t o).mem = t.mem := by
  cases o <;> simp only [valid,Bool.false_and,Bool.not_true,Bool.false_eq_true,step] at *

private theorem projected (t : State) (x : Fp) (b : Bool) (o : Op) (ok : valid b o = true)
    (raw : b = true → GuardPre.read t.mem (t.core.r 1) = some x) :
    (step t o).core = GuardPackOps.step arm x.raw t.core o := by
  cases b with
  | true =>
    have eq := readSource t x (raw rfl)
    cases o <;> simp only [step,eq]
  | false =>
    cases o <;> simp only [valid,Bool.false_and,Bool.false_eq_true,step,GuardPackOps.step] at *

private theorem preserves {s : CPU} {t : State} (h : Inv s t) (x : Fp)
    (b : Bool) (o : Op) (ok : valid b o = true)
    (raw : b = true → GuardPre.read t.mem (t.core.r 1) = some x) : Inv s (step t o) := by
  refine ⟨fun i hi => (unchanged t b o ok i hi).trans (h.kept i hi),?_,?_,?_⟩
  · rw [projected t x b o ok raw]
    exact fits x h.width b o ok
  · intro j hj
    have hit := h.inside j hj
    cases o
    case strb d off =>
      simp only [step,GuardPackOps.step,h.kept 0 (by decide),Nat.add_right_inj]
      split
      · rfl
      · exact hit
    all_goals exact hit
  · intro i hi
    have hit := h.outside i hi
    cases o
    case strb d off =>
      simp only [valid,Bool.and_eq_true,decide_eq_true_eq] at ok
      simp only [step,h.kept 0 (by decide)]
      split
      · omega
      · exact hit
    all_goals exact hit

private theorem slice {s : CPU} (x : Fp) (ops : List Op) (b : Bool)
    (ok : ops.all (valid b) = true) (t : State) (inv : Inv s t)
    (raw : b = true → GuardPre.read t.mem (t.core.r 1) = some x) :
    let u := ops.foldl step t
    Inv s u ∧ u.core = ops.foldl (GuardPackOps.step arm x.raw) t.core ∧
      u.pc = t.pc + ops.length * 4 := by
  induction ops generalizing t with
  | nil => exact ⟨inv,rfl,rfl⟩
  | cons o os ih =>
    simp only [List.all_cons,Bool.and_eq_true] at ok
    obtain ⟨ho,rest⟩ := ok
    have next : b = true → GuardPre.read (step t o).mem ((step t o).core.r 1) = some x := by
      intro eb
      subst b
      rw [loadsFirst t o ho,unchanged t true o ho 1 (by decide)]
      exact raw rfl
    obtain ⟨hi,hr,hp⟩ := ih rest (step t o) (preserves inv x b o ho raw) next
    refine ⟨hi,?_,?_⟩
    · rw [List.foldl_cons,List.foldl_cons,hr,projected t x b o ho raw]
    · rw [List.foldl_cons,hp,advance t b o ho,List.length_cons]
      omega

private theorem compose (s : CPU) (x : Fp)
    (raw : GuardPre.read s.mem (s.reg 1).toNat = some x)
    (a b : List Op) (l : a.all (valid true) = true) (r : b.all (valid false) = true) :
    let ops := a ++ b ++ [.ret]
    let t := ops.foldl step (start s)
    Inv s t ∧ t.core = ops.foldl (GuardPackOps.step arm x.raw) (start s).core ∧
      t.pc = (s.reg 30).toNat := by
  obtain ⟨i,ha,_⟩ := slice (s := s) x a true l (start s) (init s) (fun _ => raw)
  obtain ⟨j,hb,_⟩ := slice x b false r (a.foldl step (start s)) i (by simp)
  rw [ha] at hb
  simp only [List.foldl_append,List.foldl_cons,List.foldl_nil]
  refine ⟨?_,hb,j.kept 30 (by decide)⟩
  exact ⟨j.kept,j.width,j.inside,j.outside⟩

theorem simulation (s : CPU) (x : Fp) (raw : GuardPre.read s.mem (s.reg 1).toNat = some x) :
    let t := code.foldl step (start s)
    Inv s t ∧ t.core = execute arm x.raw (start s).core ∧ t.pc = (s.reg 30).toNat := by
  unfold execute
  rw [splitCode]
  exact compose s x raw before after sites.2.2.1 sites.2.2.2.1

theorem memory {s : CPU} {t : State} (inv : Inv s t) :
    t.mem = WideStack.put s.mem (s.reg 0).toNat (output t.core) := by
  funext i
  by_cases h : i < (s.reg 0).toNat ∨ (s.reg 0).toNat+32 ≤ i
  · rw [inv.outside i h,WideStack.outside _ _ _ _ (by
      simp only [output,List.length_map,List.length_range]; exact h)]
  · obtain ⟨j,rfl⟩ := Nat.exists_eq_add_of_le (show (s.reg 0).toNat ≤ i by omega)
    have hj : j < 32 := by omega
    rw [inv.inside j hj]
    simp [WideStack.put,output,hj]

structure Returned (s : CPU) (x : Fp) (t : CPU) : Prop where
  sp : t.sp = s.sp
  pc : t.pc = (s.reg 30).toNat
  reg : ∀ i, 19 ≤ i → t.reg i = s.reg i
  mem : t.mem = WideStack.put s.mem (s.reg 0).toNat (GuardPack.run x)
  kept : ∀ i, i < 8 ∨ 16 < i → t.reg i = s.reg i
  bytes : get t.mem (s.reg 0).toNat 32 = GuardPack.run x

private theorem finished (s : CPU) (x : Fp) (u : State) (inv : Inv s u)
    (core : u.core = execute arm x.raw (start s).core) (link : u.pc = (s.reg 30).toNat) :
    Returned s x (finish s u) := by
  have kept (i : Nat) (hi : i < 8 ∨ 16 < i) : (finish s u).reg i = s.reg i := by
    simp [finish,inv.kept i hi]
  have bytes : output u.core = GuardPack.run x := by
    rw [core,GuardPack.projected _ x.tight,GuardPack.run,GuardPack.projected _ x.tight]
  have mem : (finish s u).mem = WideStack.put s.mem (s.reg 0).toNat (GuardPack.run x) :=
    (memory inv).trans (congrArg (WideStack.put s.mem (s.reg 0).toNat) bytes)
  refine ⟨rfl,link,fun i hi => kept i (by omega),mem,kept,?_⟩
  rw [mem,← (GuardPack.recovered x).1,WideStack.readBack]

theorem returned (slide : Nat) (s : CPU) (x : Fp)
    (pc : s.pc = slide+toBytesEntry) (valid : s.pc+420 ≤ 2^64)
    (src : (s.reg 1).toNat+40 ≤ 2^64) (dst : (s.reg 0).toNat+32 ≤ 2^64)
    (raw : GuardPre.read s.mem (s.reg 1).toNat = some x) :
    ∃ t, run slide s = some t ∧ Returned s x t := by
  have gate : s.pc = slide+toBytesEntry ∧ s.pc+420 ≤ 2^64 ∧
      (s.reg 1).toNat+40 ≤ 2^64 ∧ (s.reg 0).toNat+32 ≤ 2^64 := ⟨pc,valid,src,dst⟩
  refine ⟨finish s (code.foldl step (start s)),?_,?_⟩
  · unfold run guard
    split
    · rw [decoded]; rfl
    · contradiction
  · have h := simulation s x raw
    exact finished s x _ h.1 h.2.1 h.2.2

#print axioms decoded
#print axioms sites
#print axioms readSource
#print axioms simulation
#print axioms memory
#print axioms returned
end Fastpq.Security.DeployPack
