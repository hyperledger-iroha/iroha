import Iroha.Isi.Governance.HoldProposals
import Iroha.Isi.Governance.FeeProposals
import Iroha.Isi.Governance.RuntimeProposals

/-! Every proposal instruction keeps the register canonical and never rewrites a record. The
Parliament lifecycle, which moves a record's status, is a different transition system. -/

namespace Iroha.Isi.Governance.Proposal

inductive Step (c : Codec) (rc : RuntimeCodec) : World (State RT) → World (State RT) → Prop
  | deploy : (ProposeDeployContract.exec c a i).run w = .ok ((), w') → Step c rc w w'
  | lifecycle : (ProposeContractLifecycleGovernance.exec c a i).run w = .ok ((), w') → Step c rc w w'
  | hold : (ProposeContractEmergencyHold.exec c a i).run w = .ok ((), w') → Step c rc w w'
  | trigger : (ProposeGlobalDataTriggerPermissionGovernance.exec c a x g).run w = .ok ((), w') →
      Step c rc w w'
  | feePolicy : (ProposeValidationFeePolicy.exec c a i).run w = .ok ((), w') → Step c rc w w'
  | feePayout : (ProposeValidationFeePayoutLifecycle.exec c a i).run w = .ok ((), w') →
      Step c rc w w'
  | runtime : (ProposeRuntimeUpgradeProposal.exec c rc a x).run w = .ok ((), w') → Step c rc w w'
  | endorsed : (ProposeEndorsedRuntimeUpgradeProposal.exec c rc a x es).run w = .ok ((), w') →
      Step c rc w w'
  | sccp : (ProposeSccpRouteGovernance.exec e a i).run w = .ok ((), w') → Step c rc w w'
  | delegation : (SetContractParliamentDelegation.exec a x r d).run w = .ok ((), w') →
      Step c rc w w'
  /-- Anything else that leaves the register alone; heights do not go back. -/
  | other : w'.fam.proposals = w.fam.proposals → w'.fam.feeIndex = w.fam.feeIndex →
      w.fam.height ≤ w'.fam.height → Step c rc w w'

/-- The register after a proposal: canonical, and an extension. -/
def Good (c : Codec) (s s' : State RT) : Prop :=
  Canonical c s' ∧ ∀ id r, s.proposals id = some r → s'.proposals id = some r

theorem good_submitted {c : Codec} {a k same} {s : State RT} (hi : Canonical c s)
    (hc : ∀ g ∈ submitChecks c a k same s, g.1 = true) : Good c s (submitted c a k s) :=
  ⟨submitted_canonical hc hi, (submitted_extends c a k s).2⟩

theorem after_keeps (x : Nat) (d : Bool) (s : State RT) :
    (SetContractParliamentDelegation.after x d s).proposals = s.proposals ∧
    (SetContractParliamentDelegation.after x d s).feeIndex = s.feeIndex ∧
    (SetContractParliamentDelegation.after x d s).height = s.height := by
  unfold SetContractParliamentDelegation.after
  cases s.contracts x with
  | none => exact ⟨rfl, rfl, rfl⟩
  | some k => dsimp only; split <;> exact ⟨rfl, rfl, rfl⟩

theorem canonical_congr {c : Codec} {s s' : State RT} (hi : Canonical c s)
    (hp : s'.proposals = s.proposals) (hf : s'.feeIndex = s.feeIndex) (hh : s.height ≤ s'.height) :
    Canonical c s' := by
  refine ⟨fun id r hr => ?_, fun h id => ?_⟩
  · obtain ⟨h₁, h₂, h₃⟩ := hi.bound id r (hp ▸ hr)
    exact ⟨h₁, h₂, Nat.le_trans h₃ hh⟩
  · rw [hf, hp]; exact hi.index h id

theorem runtime_good {c rc a x es w w'} (hi : Canonical c w.fam)
    (h : RuntimeOk c rc a x es w w') : Good c w.fam w'.fam := by
  obtain ⟨⟨_, hs⟩, rfl⟩ := h
  obtain ⟨hp, hh, hf⟩ := reviewed_keeps x w.fam
  have hi' := canonical_congr hi hp hf (Nat.le_of_eq hh.symm)
  refine ⟨submitted_canonical hs hi', fun id r hr => ?_⟩
  exact (submitted_extends c a _ (reviewed x w.fam)).2 id r (hp ▸ hr)

theorem step_good {c rc w w'} (hi : Canonical c w.fam) (h : Step c rc w w') :
    Good c w.fam w'.fam := by
  cases h with
  | deploy h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeDeployContract.ok_iff ..).1 h; exact good_submitted hi hs
  | lifecycle h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeContractLifecycleGovernance.ok_iff ..).1 h
    exact good_submitted hi hs
  | hold h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeContractEmergencyHold.ok_iff ..).1 h; exact good_submitted hi hs
  | trigger h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeGlobalDataTriggerPermissionGovernance.ok_iff ..).1 h
    exact good_submitted hi hs
  | feePolicy h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeValidationFeePolicy.ok_iff ..).1 h; exact good_submitted hi hs
  | feePayout h =>
    obtain ⟨⟨_, hs⟩, rfl⟩ := (ProposeValidationFeePayoutLifecycle.ok_iff ..).1 h
    exact good_submitted hi hs
  | runtime h => exact runtime_good hi ((ProposeRuntimeUpgradeProposal.ok_iff ..).1 h)
  | endorsed h => exact runtime_good hi ((ProposeEndorsedRuntimeUpgradeProposal.ok_iff ..).1 h)
  | sccp h =>
    obtain ⟨hp, hf, hh⟩ := ProposeSccpRouteGovernance.keeps_register h
    exact ⟨canonical_congr hi hp hf (Nat.le_of_eq hh.symm), fun id r hr => by rw [hp]; exact hr⟩
  | delegation h =>
    obtain ⟨_, rfl⟩ := (SetContractParliamentDelegation.ok_iff ..).1 h
    obtain ⟨hp, hf, hh⟩ := after_keeps _ _ w.fam
    exact ⟨canonical_congr hi hp hf (Nat.le_of_eq hh.symm), fun id r hr => by rw [hp]; exact hr⟩
  | other hp hf hh => exact ⟨canonical_congr hi hp hf hh, fun id r hr => by rw [hp]; exact hr⟩

inductive Reachable (c : Codec) (rc : RuntimeCodec) (start : World (State RT)) :
    World (State RT) → Prop
  | start : Reachable c rc start start
  | step : Reachable c rc start w → Step c rc w w' → Reachable c rc start w'

/-- In every reachable state the register is canonical and holds every earlier record unchanged:
a proposal is created once, under its own fingerprint, by its bound operator. -/
theorem reachable_good {c rc start w} (hi : Canonical c start.fam) (h : Reachable c rc start w) :
    Good c start.fam w.fam := by
  induction h with
  | start => exact ⟨hi, fun _ _ h => h⟩
  | step _ hs ih =>
    obtain ⟨h₁, h₂⟩ := step_good ih.1 hs
    exact ⟨h₁, fun id r hr => h₂ id r (ih.2 id r hr)⟩

end Iroha.Isi.Governance.Proposal
