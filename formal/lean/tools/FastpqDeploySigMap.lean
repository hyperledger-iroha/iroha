import FastpqDeployPadReturnAccess

/-! The verifier also reads the second half of the signature and the
two key coordinates. Place those bytes read-only before mapping the
writable challenge inputs, the stack, the image and the libraries. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open DeployService (Inside place)
open DeployConsumer (adapterRegs)
open PlatformSlices (Live Public)
open ImportLoader (platform dyld)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def Span (a : Caller) (i : Nat) : Prop :=
  ((a.reg 1).toNat+32 ≤ i ∧ i < (a.reg 1).toNat+64) ∨
  ((a.reg 0).toNat ≤ i ∧ i < (a.reg 0).toNat+64)

instance (a : Caller) (i : Nat) : Decidable (Span a i) := by
  unfold Span
  infer_instance

def extra (a : Caller) (b : Stack) (prior : Process) : Process := fun i =>
  if Span a i then some ⟨b i,1,none⟩ else prior i

structure Space (a : Caller) (s cache : Nat) : Prop where
  key : (a.reg 0).toNat+64 ≤ 2^64
  sig : (a.reg 1).toNat+64 ≤ 2^64
  exe : ∀ i, Span a i → ¬ Inside s i
  lib : ∀ i, Span a i → i < platform cache ∨ platform cache+0x9554 ≤ i
  live : ∀ i, Span a i → ¬ Live a i
  frame : ∀ i, Span a i → i < sp a-1696 ∨ sp a+641 ≤ i

variable {a : Caller} {s cache p : Nat}

private theorem layout (gap : DeployService.Space p s cache)
    (stk : a.sp = p+4096+1216) (key : (a.reg 0).toNat = a.sp+112)
    (sigAt : (a.reg 1).toNat = p+32) (msgAt : (a.reg 2).toNat = p+96) :
    Space a s cache := by
  have room := gap.room
  have pos : sp a = p+4448 := by unfold sp; omega
  have bounds (i : Nat) (hit : Span a i) : p ≤ i ∧ i < p+5792 := by
    unfold Span at hit
    omega
  refine ⟨by omega,by omega,?_,?_,?_,?_⟩
  · intro i hit
    have := bounds i hit
    have := gap.exe
    unfold Inside
    omega
  · intro i hit
    have := bounds i hit
    have := gap.lib
    have order : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    omega
  · intro i hit
    unfold Span at hit
    unfold Live Public PlatformBorrow.sigPtr PlatformBorrow.keyPtr PlatformBorrow.msgPtr
    omega
  · intro i hit
    unfold Span at hit
    omega

theorem space {b : GuardSave.CPU} (gap : DeployService.Space p s cache)
    (stk : b.sp = p+4096+1216) (key : (b.reg 0).toNat = b.sp+112)
    (sigPtr : b.reg 1 = adapterRegs p 1) (msgPtr : b.reg 2 = adapterRegs p 2)
    (al : b.sp % 16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64) :
    Space (DeployVerify.caller b al deep fit) s cache := by
  have room := gap.room
  have sigAt : (b.reg 1).toNat = p+32 := by
    rw [sigPtr]
    change (p+32).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  have msgAt : (b.reg 2).toNat = p+96 := by
    rw [msgPtr]
    change (p+96).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  exact layout gap stk key sigAt msgAt

theorem cell (r : Space a s cache) (b : Stack) (prior : Process) (i : Nat) (hit : Span a i) :
    place s cache a b (DeployPadReturn.extra a b (extra a b prior)) i = some ⟨b i,1,none⟩ := by
  have frame := r.frame i hit
  have live := r.live i hit
  unfold Live at live
  rw [place,PlatformLink.outside _ _ _ (r.lib i hit)]
  simp only [live,DeployService.base,r.exe i hit,DeployPadReturn.extra,extra,hit,↓reduceIte]
  split <;> first | rfl | omega

theorem mapped (r : Space a s cache) (b : Stack) (prior : Process) :
    let m := place s cache a b (DeployPadReturn.extra a b (extra a b prior))
    allow m false ((a.reg 1).toNat+32) 32 = true ∧
    get (bytes m) ((a.reg 1).toNat+32) 32 = get b ((a.reg 1).toNat+32) 32 ∧
    allow m false (a.reg 0).toNat 64 = true ∧
    get (bytes m) (a.reg 0).toNat 64 = get b (a.reg 0).toNat 64 := by
  intro m
  have read (addr n : Nat) (fit : addr+n ≤ 2^64) (hit : ∀ i, i < n → Span a (addr+i)) :
      allow m false addr n = true ∧ get (bytes m) addr n = get b addr n := by
    constructor
    · exact PlatformProcess.allowed fit (fun i hi => ⟨_,cell r b prior _ (hit i hi),rfl⟩)
    · apply List.map_congr_left
      intro i hi
      exact PlatformProcess.bytes_at (cell r b prior _ (hit i (List.mem_range.mp hi)))
  have sig := r.sig
  obtain ⟨rd,data⟩ := read ((a.reg 1).toNat+32) 32 (by omega) (fun i hi => .inl (by omega))
  exact ⟨rd,data,read _ 64 r.key (fun i hi => .inr (by omega))⟩

#print axioms space
#print axioms cell
#print axioms mapped
end Fastpq.Security.DeploySig
