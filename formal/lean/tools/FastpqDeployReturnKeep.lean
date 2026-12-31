import FastpqDeploySigAffine

/-! The borrowed signature head lies outside the verifier's work area.
Reduction and the subsequent affine setup preserve every such 32-byte
interval, including one adjacent to either edge of the frame. -/
namespace Fastpq.Security
open IteratorMapping (Process)
open PlatformProcess (bytes)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open SignatureInput.Sha (State)
open DeployPadReturn (patch_away)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

variable {a : Caller} {s cache k x : Nat} {b d : Stack} {m out : Process}
  {sig : Bytes} {t : State}

theorem DeployWide.Reduced.keep32 (h : DeployWide.Reduced a s cache b d m out t)
    (ptr : Nat) (sep : ptr+32 ≤ sp a ∨ sp a+641 ≤ ptr) :
    get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  rw [h.all]
  unfold DeployWide.output WideStack.write WideStack.src WideStack.dst
    ChallengeStack.store ChallengeStack.pair
  repeat rw [AffineFrame.apart _ _ _ _ _
    (by simp only [CompactFields.width,WideStack.width,List.length_replicate]; omega)]

theorem DeploySig.AffineReady.keep32 (h : DeploySig.AffineReady a s cache b m out sig k x)
    (ptr : Nat) (sep : ptr+32 ≤ sp a ∨ sp a+641 ≤ ptr) :
    get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  have run := h.run
  unfold DeploySig.affineSetup at run
  obtain ⟨_,_,run⟩ := Option.bind_eq_some_iff.mp run
  obtain ⟨_,_,run⟩ := Option.bind_eq_some_iff.mp run
  obtain ⟨_,_,run⟩ := Option.bind_eq_some_iff.mp run
  obtain ⟨first,begin,run⟩ := Option.bind_eq_some_iff.mp run
  obtain ⟨z,_,last⟩ := Option.bind_eq_some_iff.mp run
  obtain ⟨v,load,begin⟩ := Option.bind_eq_some_iff.mp begin
  obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp load
  have width : v.length = 32 := by
    rw [← Option.some.inj eq]
    simp [WideStack.get]
  obtain ⟨_,w1,begin⟩ := Option.bind_eq_some_iff.mp begin
  obtain ⟨_,w2,begin⟩ := Option.bind_eq_some_iff.mp begin
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp begin
  rw [← Option.some.inj done] at last
  obtain ⟨_,w3,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨lo,readX,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w4,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨hi,readY,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w5,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w6,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w7,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w8,last⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,w9,w10⟩ := Option.bind_eq_some_iff.mp last
  obtain ⟨_,_,loEq⟩ := Option.bind_eq_some_iff.mp readX
  obtain ⟨_,_,hiEq⟩ := Option.bind_eq_some_iff.mp readY
  have low : lo.length = 32 := by
    rw [← Option.some.inj loEq]
    simp [WideStack.get]
  have high : hi.length = 32 := by
    rw [← Option.some.inj hiEq]
    simp [WideStack.get]
  obtain ⟨_,_,p1⟩ := Option.bind_eq_some_iff.mp w1
  obtain ⟨_,_,p2⟩ := Option.bind_eq_some_iff.mp w2
  obtain ⟨_,_,p3⟩ := Option.bind_eq_some_iff.mp w3
  obtain ⟨_,_,p4⟩ := Option.bind_eq_some_iff.mp w4
  obtain ⟨_,_,p5⟩ := Option.bind_eq_some_iff.mp w5
  obtain ⟨_,_,p6⟩ := Option.bind_eq_some_iff.mp w6
  obtain ⟨_,_,p7⟩ := Option.bind_eq_some_iff.mp w7
  obtain ⟨_,_,p8⟩ := Option.bind_eq_some_iff.mp w8
  obtain ⟨_,_,p9⟩ := Option.bind_eq_some_iff.mp w9
  obtain ⟨_,_,p10⟩ := Option.bind_eq_some_iff.mp w10
  rw [← Option.some.inj p10,← Option.some.inj p9,← Option.some.inj p8,← Option.some.inj p7,
    ← Option.some.inj p6,← Option.some.inj p5,← Option.some.inj p4,← Option.some.inj p3,
    ← Option.some.inj p2,← Option.some.inj p1]
  repeat rw [patch_away _ _ _ _ _
    (by try simp only [CompactFields.width,AffineFrame.zero,List.length_replicate,List.length_take]
        omega)]

#print axioms DeployWide.Reduced.keep32
#print axioms DeploySig.AffineReady.keep32
end Fastpq.Security
