import FastpqDeployPackSites
import FastpqDeployPack
import FastpqDeployCompareBranches

/-! Root words 25–39 and 74–88. Each site calls the deployed serializer
twice and branches on equality of the two buffers. Both calls use one
absolute byte stack. The second argument of the primary test is borrowed
through X20, while the second test uses an intermediate at SP+80. -/
namespace Fastpq.Security.DeployRootCompare
open GuardSave (CPU Bank set)
open StrictField (Fp)
open GuardPowerSteps (Kept)
open DeployWords (rootEntry productEntry toBytesEntry)
open DeployPackSites (args pointers)
open DeployCompareBranches (Site left right)
open GuardPre (read)
open WideStack (get put Stack)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def site (neg : Bool) : Site := if neg then .negative else .primary
def start (neg : Bool) : Nat := if neg then 74 else 25
def pc (slide i : Nat) := slide+rootEntry+4*i
def src (neg : Bool) (sp : Nat) (r : Bank) := if neg then sp+80 else (r 20).toNat

inductive Op where
  | base (op : GuardPowerCaller.Op)
  | mov (d n : Nat)

/-- Accept MOV Xd,Xm (ORR Xd,XZR,Xm with no shift), in addition
to the existing SP-relative ADD, FP-relative SUB and forward BL. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/65536%32
  if w/2^21 = 0xaa000000/2^21 ∧ w/32%2048 = 31 ∧ d < 31 ∧ n < 31 then
    some (.mov d n)
  else (GuardPowerCaller.decode w).map Op.base

def step (s : CPU) : Op → CPU
  | .base op => GuardPowerCaller.step s op
  | .mov d n => {s with pc := s.pc+4, reg := set s.reg d (s.reg n)}

def code (i : Nat) := ((DeployWords.root.drop i).take 3).mapM decode
def issue (i : Nat) (s : CPU) := (code i).map fun ops => ops.foldl step s
def call (slide i : Nat) (s : CPU) := (issue i s).bind (DeployPack.run slide)
def pack (neg : Bool) (slide : Nat) (s : CPU) :=
  (call slide (start neg) s).bind (call slide (start neg+3))
def run (neg : Bool) (slide : Nat) (s : CPU) :=
  (pack neg slide s).bind (DeployCompareBranches.run (site neg))

theorem sites :
    code 25 = some [.base (.sub 0 48),.base (.add 1 40),.base (.bl (4*0x452a))] ∧
    code 28 = some [.base (.add 0 80),.mov 1 20,.base (.bl (4*0x4527))] ∧
    code 74 = some [.base (.sub 0 80),.base (.add 1 40),.base (.bl (4*0x44f9))] ∧
    code 77 = some [.base (.sub 0 48),.base (.add 1 80),.base (.bl (4*0x44f6))] :=
  ⟨rfl,rfl,rfl,rfl⟩

theorem first (neg : Bool) (s : CPU) (sp slide : Nat)
    (pos : s.pc = pc slide (start neg)) (stk : s.sp = sp)
    (fp : s.reg 29 = (sp+208).toUInt64) :
    issue (start neg) s = some ⟨sp,slide+toBytesEntry,
      args s.reg (sp+left (site neg)) (sp+40) (pc slide (start neg+3)),s.mem⟩ := by
  cases neg <;>
    simp only [issue,start,Bool.false_eq_true,↓reduceIte,sites.1,sites.2.2.1,Option.map_some,
      List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,GuardSave.step,
      GuardPowerFrame.subStep,show (1:Nat) ≠ 31 by decide,stk,pos,fp,site,left,
      DeployStrictTail.sub (sp+160) 48,DeployStrictTail.sub (sp+128) 80,
      args,pc,rootEntry,toBytesEntry,Nat.add_assoc] <;> rfl

theorem second (neg : Bool) (s : CPU) (sp slide : Nat)
    (pos : s.pc = pc slide (start neg+3)) (stk : s.sp = sp)
    (fp : s.reg 29 = (sp+208).toUInt64) :
    issue (start neg+3) s = some ⟨sp,slide+toBytesEntry,
      args s.reg (sp+right (site neg)) (src neg sp s.reg) (pc slide (start neg+6)),s.mem⟩ := by
  have old (v) : set s.reg 0 v 20 = s.reg 20 := rfl
  cases neg <;>
    simp only [issue,start,Bool.false_eq_true,↓reduceIte,Nat.reduceAdd,sites.2.1,sites.2.2.2,
      Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,GuardSave.step,
      GuardPowerFrame.subStep,show (0:Nat) ≠ 31 by decide,show (1:Nat) ≠ 31 by decide,
      stk,pos,fp,site,right,old,src,show (s.reg 20).toNat.toUInt64 = s.reg 20 by simp,
      DeployStrictTail.sub (sp+160) 48,args,pc,rootEntry,toBytesEntry,Nat.add_assoc] <;> rfl

theorem serialize (s : CPU) (sp slide i d p link : Nat) (x : Fp)
    (valid : slide+productEntry+520 < 2^64)
    (setup : issue i s = some ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩)
    (input : p+40 ≤ 2^64) (dst : d+32 ≤ 2^64) (ret : link < 2^64)
    (operand : read s.mem p = some x) :
    ∃ t, call slide i s = some t ∧ t.sp = sp ∧ t.pc = link ∧ Kept s.reg t.reg ∧
      t.mem = put s.mem d (GuardPack.run x) := by
  have codeBound : slide+toBytesEntry+420 ≤ 2^64 := by
    unfold productEntry at valid
    unfold toBytesEntry
    omega
  obtain ⟨a,b,c,kept⟩ := pointers s.reg d p link (by omega) (by omega) ret
  let entry : CPU := ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩
  have dp : (entry.reg 0).toNat = d := a
  have pp : (entry.reg 1).toNat = p := b
  obtain ⟨t,halt,out⟩ := DeployPack.returned slide entry x rfl codeBound
    (by rw [pp];exact input) (by rw [dp];exact dst) (by rw [pp];exact operand)
  refine ⟨t,?_,out.sp,out.pc.trans c,?_,?_⟩
  · rw [call,setup,Option.bind_some];exact halt
  · exact fun j lo ne => (out.reg j lo).trans (kept j lo ne)
  · rw [out.mem,dp]

theorem layout (neg : Bool) :
    128 ≤ left (site neg) ∧ left (site neg) ≤ 160 ∧
    80 ≤ right (site neg) ∧ right (site neg) ≤ 160 ∧
    (left (site neg)+32 ≤ right (site neg) ∨ right (site neg)+32 ≤ left (site neg)) ∧
    start neg ≤ 74 := by cases neg <;> decide

theorem compared (neg : Bool) (slide : Nat) (s : CPU) (x y : Fp)
    (pos : s.pc = slide+rootEntry+4*(if neg then 74 else 25))
    (fp : (s.reg 29).toNat = s.sp+208)
    (room : s.sp+224 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (above : neg = false → s.sp+224 ≤ (s.reg 20).toNat)
    (fits : neg = false → (s.reg 20).toNat+40 ≤ 2^64)
    (a : read s.mem (s.sp+40) = some x)
    (b : read s.mem (if neg then s.sp+80 else (s.reg 20).toNat) = some y) :
    ∃ t, run neg slide s = some t ∧ t.sp = s.sp ∧
      t.pc = slide+rootEntry+4*(if GuardCompare.run x y then (if neg then 97 else 91)
        else (if neg then 89 else 40)) ∧ Kept s.reg t.reg ∧
      (∀ i, i < s.sp+80 ∨ s.sp+192 ≤ i → t.mem i = s.mem i) := by
  obtain ⟨lo,hi,lo',hi',separate,count⟩ := layout neg
  have bounds : pc slide (start neg+3) < 2^64 ∧ pc slide (start neg+6) < 2^64 := by
    unfold productEntry at valid
    unfold pc rootEntry
    omega
  have frame : s.reg 29 = (s.sp+208).toUInt64 := by rw [← fp];simp
  obtain ⟨u,h1,stk1,pos1,k1,mem1⟩ := serialize s s.sp slide _ _ _ _ x valid
    (first neg s s.sp slide pos rfl frame) (by omega) (by omega) bounds.1 a
  have source : src neg s.sp u.reg = src neg s.sp s.reg := by
    rw [src,k1 20 (by decide) (by decide)];rfl
  have span : src neg s.sp s.reg+40 ≤ 2^64 ∧
      (src neg s.sp s.reg+40 ≤ s.sp+left (site neg) ∨
        s.sp+left (site neg)+32 ≤ src neg s.sp s.reg) := by
    unfold src
    split
    · omega
    · have n : neg = false := by simp_all only [Bool.not_eq_true]
      exact ⟨fits n,.inr (by have := above n;omega)⟩
  have secondRead : read u.mem (src neg s.sp u.reg) = some y := by
    rw [source,mem1,GuardPre.read,AffineFrame.apart _ _ _ _ _
      (by rw [(GuardPack.recovered x).1];exact span.2)]
    exact b
  obtain ⟨v,h2,stk2,pos2,k2,mem2⟩ := serialize u s.sp slide _ _ _ _ y valid
    (second neg u s.sp slide pos1 stk1 ((k1 29 (by decide) (by decide)).trans frame))
    (by rw [source];exact span.1) (by omega) bounds.2 secondRead
  have firstBytes : get v.mem (s.sp+left (site neg)) 32 = GuardPack.run x := by
    rw [mem2,AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered y).1];omega),mem1]
    exact AffineFrame.read _ _ _ _ (GuardPack.recovered x).1
  have secondBytes : get v.mem (s.sp+right (site neg)) 32 = GuardPack.run y := by
    rw [mem2]
    exact AffineFrame.read _ _ _ _ (GuardPack.recovered y).1
  have k := DeployCalls.kept k1 k2
  obtain ⟨t,h3,pos3,stk3,mem3,k3⟩ :=
    DeployCompareBranches.compared (site neg) v s.sp slide x y
      (by rw [pos2];cases neg <;> rfl) stk2
      (by rw [k 29 (by decide) (by decide),fp];cases neg <;> rfl) firstBytes secondBytes
  refine ⟨t,?_,stk3,?_,?_,?_⟩
  · rw [run,pack,h1,Option.bind_some,h2,Option.bind_some,h3]
  · rw [pos3]
    cases neg <;> cases GuardCompare.run x y <;> rfl
  · exact fun i ge ne => (k3 i (by omega)).trans (k i ge ne)
  · intro i out
    rw [mem3,mem2,mem1,WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered y).1];omega),
      WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered x).1];omega)]

#print axioms sites
#print axioms first
#print axioms second
#print axioms serialize
#print axioms layout
#print axioms compared
end Fastpq.Security.DeployRootCompare
