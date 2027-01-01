import FastpqDeploySigMap
import FastpqDeployPadReturnWrite
import FastpqReturnFrame

/-! Address and permission consequences of installing the group and helper frames.
The permission facts hold across changes to the underlying byte values. -/
namespace Fastpq.Security.DeployPadReturn
open ScalarMachine (Caller)
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open WideStack (Stack sp get)
open ReturnFrame (groupSP)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 650000

variable {a : Caller} {m : Process} {s cache : Nat}

theorem frameStart (a : Caller) : groupSP a = sp a-1504 := by
  unfold groupSP
  omega

theorem frameLayout (r : Space a s cache) :
    groupSP a + 1440 = sp a-64 ∧ groupSP a+1504 = sp a := by
  have := r.depth
  rw [frameStart]
  omega

/-- The largest local callee uses the 192 bytes immediately below group SP. -/
theorem helperStart (a : Caller) : groupSP a-192 = sp a-1696 := by
  rw [frameStart]
  omega

theorem helperLayout (r : Space a s cache) :
    groupSP a-192 + 192 = groupSP a ∧
    groupSP a-192 + 1696 = sp a ∧ groupSP a-192 = a.sp-2560 := by
  have := r.helperDepth
  rw [helperStart,frameStart]
  unfold sp at *
  omega

theorem helperPermissions (r : Space a s cache) (h : Access a m)
    (write : Bool) (off n : Nat) (hi : off+n ≤ 192) :
    allow m write (groupSP a-192+off) n = true := by
  have := helperLayout r
  rw [helperStart] at *
  exact h _ _ _ (by omega) (by omega)

/-- X23 selects 160 or 192. X24 selects the shared operand at 288.
The save area starts at 1440, above all three fields. -/
theorem productPermissions (r : Space a s cache) (h : Access a m)
    (off : Nat) (slot : off = 160 ∨ off = 192 ∨ off = 288) :
    allow m false (groupSP a+off) 32 = true ∧
    allow m true (groupSP a+off) 32 = true ∧
    groupSP a+off+32 ≤ sp a-64 := by
  have := frameLayout r
  rw [frameStart] at *
  exact ⟨h _ _ _ (by omega) (by omega),h _ _ _ (by omega) (by omega),by omega⟩

/-- A general borrowed signature need only avoid the 1344 bytes below
the outer SP. Its mapped tail supplies the remaining separation. -/
theorem signatureHelperOutside (r : DeploySig.Space a s cache)
    {b : Stack} {sig k msg : Bytes} (borrow : ChallengeInputs.Borrow a b sig k msg) :
    (a.reg 1).toNat+64 ≤ groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat := by
  have edge := r.frame ((a.reg 1).toNat+63) (.inl ⟨by omega,by omega⟩)
  have old := borrow.signatureRegion
  have room : 1344 ≤ a.sp := borrow.room
  unfold ChallengeInputs.below at old
  rw [helperStart]
  unfold sp at *
  omega

theorem signatureOutside (r : DeploySig.Space a s cache)
    {b : Stack} {sig k msg : Bytes} (borrow : ChallengeInputs.Borrow a b sig k msg) :
    (a.reg 1).toNat+64 ≤ groupSP a ∨ sp a+641 ≤ (a.reg 1).toNat := by
  have := signatureHelperOutside r borrow
  omega

/-- The adapter puts all three public spans outside the group and helper workspaces. -/
theorem helperOutsideLive {p : Nat} (stk : a.sp = p+4096+1216)
    (key : (a.reg 0).toNat = a.sp+112) (sigAt : (a.reg 1).toNat = p+32)
    (msgAt : (a.reg 2).toNat = p+96)
    (i : Nat) (lo : groupSP a-192 ≤ i) (hi : i < sp a) : ¬ PlatformSlices.Live a i := by
  rw [helperStart] at lo
  unfold PlatformSlices.Live PlatformSlices.Public PlatformBorrow.sigPtr
    PlatformBorrow.keyPtr PlatformBorrow.msgPtr
  unfold sp at *
  omega

theorem outsideLive {p : Nat} (stk : a.sp = p+4096+1216)
    (key : (a.reg 0).toNat = a.sp+112) (sigAt : (a.reg 1).toNat = p+32)
    (msgAt : (a.reg 2).toNat = p+96)
    (i : Nat) (lo : groupSP a ≤ i) (hi : i < sp a) : ¬ PlatformSlices.Live a i :=
  helperOutsideLive stk key sigAt msgAt i (by omega) hi

/-- A helper store preserves the signature head and every range at
or above group SP, including the nested register pairs. -/
theorem helperKeep {p ptr : Nat} {v : Bytes}
    (lo : groupSP a-192 ≤ p) (hi : p+v.length ≤ groupSP a)
    (sep : ptr+32 ≤ groupSP a-192 ∨ sp a+641 ≤ ptr) :
    get (bytes (patch m p v)) ptr 32 = get (bytes m) ptr 32 ∧
    ∀ q n, groupSP a ≤ q → get (bytes (patch m p v)) q n = get (bytes m) q n := by
  have bound := frameStart a
  exact ⟨patch_away _ _ _ _ _ (by omega),fun _ _ h => patch_away _ _ _ _ _ (by omega)⟩

theorem initialHelper (r : Space a s cache) (b : Stack) (prior : Process) :
    get (bytes (DeployService.place s cache a b (extra a b prior))) (groupSP a-192) 192 =
      get b (groupSP a-192) 192 := by
  have limit := helperLayout r
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  exact PlatformProcess.bytes_at (mapped r b prior _ (by rw [helperStart]; omega) (by omega))

/-- Establish the initial contents only. Later operands need their own writes. -/
theorem initialGroup (r : Space a s cache) (b : Stack) (prior : Process) :
    get (bytes (DeployService.place s cache a b (extra a b prior))) (groupSP a) 1440 =
      get b (groupSP a) 1440 := by
  have limit := frameLayout r
  have depth := r.depth
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  exact PlatformProcess.bytes_at (mapped r b prior _ (by rw [frameStart]; omega) (by omega))

#print axioms frameStart
#print axioms frameLayout
#print axioms helperStart
#print axioms helperLayout
#print axioms helperPermissions
#print axioms signatureHelperOutside
#print axioms helperOutsideLive
#print axioms helperKeep
#print axioms initialHelper
#print axioms productPermissions
#print axioms signatureOutside
#print axioms outsideLive
#print axioms initialGroup
end Fastpq.Security.DeployPadReturn
