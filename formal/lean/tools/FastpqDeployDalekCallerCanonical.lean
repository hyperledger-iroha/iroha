import FastpqDeployDalekCallerStack

/-! The canonical check uses the original key address, the relocated
literal and the return address produced by the validator's BL. The
precise 160 bytes in the argument survive its stack spill. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}
open DeployWords (oneEntry canonicalEntry)
open DeployDiagnosticBody (pc)
variable {a b : CPU}

/-- Translate link addresses and the frame pointer back to the caller's
coordinates. The input pointer in X0 is already an absolute address. -/
def context (slide : Nat) (a : CPU) (u : State) : CPU :=
  ⟨a.sp,slide+canonicalEntry,fun i =>
    if i = 30 then (slide+u.x 30).toUInt64
    else if i = 29 then a.reg 29
    else (u.x i).toUInt64,overlay a u⟩

structure Canonical (slide : Nat) (k p : Bytes) (a b : CPU) : Prop where
  stack : b.sp = a.sp
  back : b.pc = pc slide 52
  output : b.reg 0 = if GuardCanonical.run k then 1 else 0
  key : b.reg 19 = a.reg 19
  point : get b.mem b.sp 160 = p
  intact : get b.mem (b.reg 19).toNat 32 = k

theorem invoke (h : DeployDiagnosticBody.Input slide a k) (w : k.length = 32)
    (args : Arguments (a.reg 19).toNat p u) :
    ∃ b, DeployCanonical.run slide (context slide a u) = some b ∧ Canonical slide k p a b := by
  have arg : (context slide a u).reg 0 = a.reg 19 := by
    change (u.x 0).toUInt64 = _
    rw [args.arg];simp
  have kept : (context slide a u).reg 19 = a.reg 19 := by
    change (u.x 19).toUInt64 = _
    rw [args.x19];simp
  have link : ((context slide a u).reg 30).toNat = pc slide 52 := by
    change (slide+u.x 30).toUInt64.toNat = _
    rw [args.lr,GuardPowerBytes.repr]
    · simp only [site,pc,Nat.add_assoc]
    · simpa only [site,pc,Nat.add_assoc] using h.link
  have low := h.low
  have sep := h.away
  have key := (outside a u _ _ h.sep).trans h.got
  have lit := (outside a u _ _ h.away).trans h.img
  obtain ⟨b,run,sp,back,out,regs,mem⟩ := DeployCanonical.executed slide (context slide a u) k w
    rfl (by change 32 ≤ a.sp;omega) (by rw [arg];exact h.fits) h.pages
    (by change slide+oneEntry+16 ≤ a.sp-32 ∨ a.sp ≤ slide+oneEntry;omega)
    lit (by rw [arg];exact key)
  have x19 := (regs 19 (by decide)).trans kept
  change b.sp = a.sp at sp
  have stable (pos n : Nat) (ok : pos+n ≤ a.sp-32 ∨ a.sp ≤ pos) :
      get b.mem pos n = get (overlay a u) pos n := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact mem _ (by change pos+i < a.sp-32 ∨ a.sp ≤ pos+i;omega)
  refine ⟨b,run,sp,back.trans link,out,x19,?_,?_⟩
  · rw [sp,stable _ _ (by omega),inside a u h.low args.ready,args.image]
  · rw [x19,stable _ _ (by have := h.sep;omega),key]

#print axioms invoke
end Fastpq.Security.DeployDalekCaller
