import FastpqInvColumns
import FastpqInvCode
import FastpqGroupArithmetic
import FastpqGroupWindows

/-! Inversion between the final signed window and the two products.
The evaluator projects the scratch space onto the live fields. Only the
point and the output at SP+288 are read after the last reduction. -/
namespace Fastpq.Security.InvMachine
open GroupLookup (Stack)
open GroupScan (Field unpack)
open GroupPointBase (Extended Bounded view val)
open GroupVariable (field)
open GroupWindows (loaded)
open GroupRecode (limbs)
open SignatureInput (Point prime mul invert)
open IteratorMapping (Process)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def read (t : InvSetup.State) : InvLoop.Frame :=
  ⟨⟨t.x22,unpack (field t.stack 0),unpack (field t.stack 32)⟩,
    unpack (field t.stack 64),unpack (field t.stack 96)⟩

def write (s : Stack) (dst : Nat) (a : Field) : Stack := fun i =>
  if i = dst then a.1.1 else if i = dst+8 then a.1.2
  else if i = dst+16 then a.2.1 else if i = dst+24 then a.2.2 else s i

theorem stored (s : Stack) (a : Field) :
    field (write s 288 a) 288 = a ∧ loaded (write s 288 a) = loaded s ∧
    ∀ i, i < 288 ∨ 320 ≤ i → write s 288 a i = s i := by
  refine ⟨rfl,rfl,?_⟩
  intro i hi
  unfold write
  repeat first | rfl | omega | split

/-- The live reads are independent of scratch registers and of the
registers clobbered by the first weak reduction. -/
def rounds (s : InvColumns.State) (dead : InvColumns.Bank) (a : InvLoop.Frame) : Nat → Int
  | 0 => InvColumns.last s dead a
  | n+1 => rounds s dead (InvColumns.advance s dead a) n

theorem rounds_eq (s : InvColumns.State) (dead : InvColumns.Bank) (a : InvLoop.Frame) (n : Nat) :
    rounds s dead a n = InvLoop.evaluate a n := by
  induction n generalizing a with
  | zero => exact InvColumns.last_eq s dead a
  | succ n ih => rw [rounds,InvColumns.advance_eq,ih,InvLoop.evaluate]

def run (t : InvSetup.State) : Stack :=
  let r := rounds InvColumns.zeroState InvColumns.zeroBank (read t) (t.x21-1)
  write t.stack t.x20 (limbs r.toNat)

def execute (m : Process) (slide : Nat) (s : Stack) : Option Stack := do
  let t ← InvSetup.execute m slide s
  let ws ← ContextLink.words m (slide+GroupText.entry) 5546
  guard (InvCode.check ws)
  return run t

theorem entered {s : Stack} {t : InvSetup.State} (h : InvSetup.Initialized s t) :
    read t = ⟨InvSteps.initial (unpack (field s 224)),0,InvSetup.seed⟩ := by
  obtain ⟨_,_,d,_,f,g,u,v,_⟩ := h
  rw [read,d,f,g,u,v]
  rfl

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) :
    execute m slide s = some (run (InvSetup.run s)) := by
  simp only [execute,InvSetup.fetch h v,GroupLink.group h v,bind,Option.bind_some,guard,
    InvCode.checked,↓reduceIte,pure]

theorem slots (s : Stack) (ha : GroupWords.Fits (loaded s).z) :
    let out := run (InvSetup.run s)
    field out 288 = limbs (invert (unpack (loaded s).z)) ∧ loaded out = loaded s ∧
    ∀ i, 128 ≤ i → i < 288 ∨ 320 ≤ i → out i = s i := by
  have e := InvSetup.initialized s ha
  have r := entered e
  obtain ⟨dst,c,_,_,_,_,_,_,_,_,_,_,p,unchanged⟩ := e
  dsimp only [run]
  rw [dst,c,r,show 10-1 = 9 by decide,rounds_eq,InvLoop.reciprocal,Int.toNat_natCast]
  obtain ⟨a,b,w⟩ := stored (InvSetup.run s).stack (limbs (invert (unpack (field s 224))))
  exact ⟨a,b.trans p,fun i lo hi => (w i hi).trans (unchanged i lo)⟩

def products (regs : GroupOps.State) (out : Stack) : Point :=
  GroupArithmetic.finish regs regs (loaded out).x (loaded out).y (field out 288)

def complete (m : Process) (slide : Nat) (regs : GroupOps.State) (s : Stack) :=
  (execute m slide s).map (products regs)

theorem reduced (x : Nat) : invert (x%prime) = invert x := by
  rw [SignatureInput.invert_eq,SignatureInput.invert_eq,← Nat.pow_mod]

theorem coordinates (regs : GroupOps.State) (a : Extended) (ha : Bounded a) :
    GroupArithmetic.finish regs regs a.x a.y (limbs (invert (unpack a.z))) =
      GroupArithmetic.result regs (view a) := by
  have b : invert (unpack a.z) < prime := by
    rw [SignatureInput.invert_eq]
    exact Nat.mod_lt _ (by decide)
  obtain ⟨fit,eq,_⟩ := GroupArithmetic.packed _ b
  rw [GroupArithmetic.finish_eq _ _ _ _ _ ha.1.1 ha.2.1.1 fit,eq,
    GroupArithmetic.result_eq _ _ (GroupCurve.view_canonical a)]
  simp only [view,val,reduced,mul,Nat.mod_mul_mod]

theorem output {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (regs : GroupOps.State) (s : Stack) (ha : Bounded (loaded s)) :
    complete m slide regs s = some (GroupArithmetic.result regs (view (loaded s))) := by
  obtain ⟨a,b,_⟩ := slots s ha.2.2.1.1
  rw [complete,fetch h v,Option.map_some,products,a,b,coordinates regs _ ha]

structure Checked (m : Process) (slide : Nat) : Prop where
  setup : InvSetup.Checked
  code : InvCode.Checked m slide
  packing : InvPacked.Checked
  columns : InvColumns.Checked
  linear : InvLinear.Checked
  extract : InvExtract.Checked
  reduction : InvFold.Checked
  sign : InvSign.Checked
  result : ∀ regs s, Bounded (loaded s) →
    complete m slide regs s = some (GroupArithmetic.result regs (view (loaded s)))

theorem checked {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) : Checked m slide :=
  ⟨InvSetup.checked,InvCode.schedule h v,InvPacked.checked,InvColumns.checked,
    InvLinear.checked,InvExtract.checked,InvFold.checked,InvSign.checked,output h v⟩

end Fastpq.Security.InvMachine
