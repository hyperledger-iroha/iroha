import Iroha.Isi.Governance.Solvency
import Iroha.Isi.Governance.ProposalReach
import Iroha.Isi.Governance.AnonReach
import Iroha.Isi.Governance.MusubiPolicy

/-! Counterexamples behind `findings/governance.md`. -/

namespace Iroha.Isi.Governance.Findings

/-! ## A seated member of an anonymous jury takes the bond back -/

/-- Both families side by side, as in one World. -/
structure Joint (P : Type) where
  pub : Public.State P
  anon : Anonymous.State

def pubLens (P : Type) : Lens (Joint P) (Public.State P) where
  get := Joint.pub
  put s p := { s with pub := p }
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- `who` holds an accepted seat of a binding jury of a nonterminal attempt. -/
def Seated (s : Anonymous.State) (who : AccountId) : Prop :=
  ∃ id a b x seat, s.attempts id = some a ∧ Anonymous.terminal a.status = false ∧ Anonymous.binding b = true ∧
    a.active b = some x ∧ seat ∈ x.2.primaries ++ x.2.alternates ∧ seat.member = who ∧
    seat.assignment ∈ x.2.accepted

/-- `UnregisterCitizen` does not read the anonymous family: whenever the plain checks pass, an
accepted juror of an anonymous attempt releases its citizenship bond and stays seated. -/
theorem seated_member_unregisters_counterexample {P : Type} {K : Kernel P} {a o : AccountId}
    {w w' : World (Public.State P)} (h : (Public.UnregisterCitizen.exec K a o).run w = .ok ((), w'))
    (s : Anonymous.State) (hs : Seated s o) :
    ((Public.UnregisterCitizen.exec K a o).lift (pubLens P)).run ⟨w.ledger, w.authz, ⟨w.fam, s⟩⟩ =
        .ok ((), ⟨w'.ledger, w'.authz, ⟨w'.fam, s⟩⟩) ∧
      w'.fam.citizens.get o = none ∧ Seated s o := by
  refine ⟨?_, ?_, hs⟩
  · rw [Prog.run_lift]
    have : (Public.UnregisterCitizen.exec K a o).run ⟨w.ledger, w.authz, w.fam⟩ = .ok ((), w') := h
    simp only [pubLens, this]
  · obtain ⟨_, pol, l, _, rfl⟩ := (Public.UnregisterCitizen.ok_iff ..).1 h
    simp [Public.UnregisterCitizen.removed, Table.get_del]

/-! ## Custody is an ordinary account and bonds do not remember it -/

/-- The custodian of the citizenship escrow can record a bond for itself that adds no value: the
movement is from the escrow to itself. The `custodian` hypothesis of `Public.Step` is needed. -/
theorem custodian_bond_counterexample {P : Type} {K : Kernel P} {q : Nat} {w w' : World (Public.State P)}
    (hK : ∀ pol l z p a s t n plan, K.prepare pol l z p a s t n = some plan →
      plan.src = s ∧ plan.dst = t ∧ plan.charges = [])
    (h : (Public.RegisterCitizen.exec K w.fam.cfg.citizenEscrow w.fam.cfg.citizenEscrow q).run w = .ok ((), w'))
    (hk : w.fam.citizens.Keyed) (hq : Public.bonded w.fam w.fam.cfg.citizenEscrow < q) :
    w'.ledger.amount (Public.citizenKey w.fam) = w.ledger.amount (Public.citizenKey w.fam) ∧
      Public.owed (Public.citizenKey w.fam) w.fam < Public.owed (Public.citizenKey w.fam) w'.fam := by
  obtain ⟨_, hb⟩ := (Public.RegisterCitizen.ok_iff ..).1 h
  rcases hb with ⟨hz, _⟩ | ⟨_, _, pol, l, ⟨_, plan, m, hp, hr, hm, _⟩, rfl⟩
  · omega
  · obtain ⟨hs, ht, hc⟩ := hK _ _ _ _ _ _ _ _ _ hp
    refine ⟨?_, ?_⟩
    · have hsame : plan.src = plan.dst := by rw [hs, ht]; rfl
      obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
      have hk := ham (Public.citizenKey w.fam)
      rw [if_pos hsame] at hk
      rw [hc] at hr
      simp only [chargeEvents, List.map_nil, replay, Except.ok.injEq] at hr
      show l.amount _ = _
      rw [hk, hr]
    · have hsum := Public.sum_citizens_set w.fam hk w.fam.cfg.citizenEscrow
        ⟨q, ((w.fam.citizens.get w.fam.cfg.citizenEscrow).map Public.Citizen.bondedHeight).getD w.fam.height⟩
      unfold Public.owed Public.citizenOwed
      simp only [Public.RegisterCitizen.recorded, Public.citizenKey, if_true]
      simp only at hsum
      omega

/-- A citizen record keeps no custody identity, so after a configuration change the same record is
released from whatever escrow is configured then: all recorded bonds become claims on the new
escrow, which never received them. -/
theorem config_change_uncovers_counterexample {P : Type} (s : Public.State P) (cfg : Public.Config) (l : Ledger)
    (h0 : l.amount (Public.citizenKey { s with cfg := cfg }) = 0)
    (hpos : 0 < s.citizens.sum (fun _ c => c.amount)) :
    ¬ Public.owed (Public.citizenKey { s with cfg := cfg }) { s with cfg := cfg } ≤
        l.amount (Public.citizenKey { s with cfg := cfg }) := by
  unfold Public.owed Public.citizenOwed
  simp only [if_true, h0]
  omega

/-- The unlock sweep deletes the lock with its `slashed` counter: a restitution decided after the
lock expired can no longer be executed. -/
theorem restitution_lost_after_unlock_counterexample {P : Type} {K : Kernel P} {n : Public.Names} {r : Public.RefId}
    {o : AccountId} {w w' : World (Public.State P)} (h : (Public.Unlock.apply K r o).run w = .ok ((), w')) :
    ∀ a q reason v, (Public.RestituteGovernanceLock.exec K n a r o q reason).run w' ≠ .ok ((), v) := by
  intro a q reason v hv
  obtain ⟨_, k, hk, _⟩ := (Public.RestituteGovernanceLock.ok_iff ..).1 hv
  obtain ⟨_, _, _, hu⟩ := (Public.Unlock.apply_ok ..).1 h
  rcases hu with ⟨_, rfl⟩ | ⟨_, pol, l, _, rfl⟩ <;>
    simp [Public.Unlock.swept, Table.get_del] at hk

/-! ## Musubi Parliament proposals have no admission path -/

open Proposal in
/-- No proposal instruction stores a record of a kind other than the eight it names; in particular
none stores `ProposalKind::MusubiRegistryGovernance` (`Kind.other`). -/
theorem submitted_kind {R : Type} (c : Codec) (a : AccountId) (k : Kind) (s : State R) (id : Nat) (r : Row) (x : Nat)
    (hk : ∀ y, k ≠ .other y) (h : (submitted c a k s).proposals id = some r) (hr : r.kind = .other x) :
    s.proposals id = some r := by
  unfold submitted at h
  split at h
  · exact h
  · by_cases e : id = c.fingerprint k
    · subst e
      simp only [stored, put_same, Option.some.injEq] at h
      rw [← h] at hr
      exact absurd hr (hk x)
    · simp only [stored, put_ne _ _ e] at h; exact h

open Proposal in
theorem no_other_kind_counterexample {c : Codec} {rc : RuntimeCodec} {w w' : World (State RT)} (h : Step c rc w w')
    (id : Nat) (r : Row) (x : Nat) (hr : w'.fam.proposals id = some r) (hk : r.kind = .other x) :
    w.fam.proposals id = some r := by
  cases h with
  | deploy h =>
    obtain ⟨_, rfl⟩ := (ProposeDeployContract.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp [ProposeDeployContract.kind]) hr hk
  | lifecycle h =>
    obtain ⟨_, rfl⟩ := (ProposeContractLifecycleGovernance.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp [ProposeContractLifecycleGovernance.kind]) hr hk
  | hold h =>
    obtain ⟨_, rfl⟩ := (ProposeContractEmergencyHold.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp [ProposeContractEmergencyHold.kind]) hr hk
  | trigger h =>
    obtain ⟨_, rfl⟩ := (ProposeGlobalDataTriggerPermissionGovernance.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp) hr hk
  | feePolicy h =>
    obtain ⟨_, rfl⟩ := (ProposeValidationFeePolicy.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp [ProposeValidationFeePolicy.kind]) hr hk
  | feePayout h =>
    obtain ⟨_, rfl⟩ := (ProposeValidationFeePayoutLifecycle.ok_iff ..).1 h
    exact submitted_kind _ _ _ _ _ _ _ (by intro y; simp [ProposeValidationFeePayoutLifecycle.kind]) hr hk
  | runtime h =>
    obtain ⟨_, rfl⟩ := (ProposeRuntimeUpgradeProposal.ok_iff ..).1 h
    have := submitted_kind _ _ _ _ _ _ _ (by intro y; simp [runtimeKind]) hr hk
    rwa [(reviewed_keeps _ _).1] at this
  | endorsed h =>
    obtain ⟨_, rfl⟩ := (ProposeEndorsedRuntimeUpgradeProposal.ok_iff ..).1 h
    have := submitted_kind _ _ _ _ _ _ _ (by intro y; simp [runtimeKind]) hr hk
    rwa [(reviewed_keeps _ _).1] at this
  | sccp h => rwa [(ProposeSccpRouteGovernance.keeps_register h).1] at hr
  | delegation h =>
    obtain ⟨_, rfl⟩ := (SetContractParliamentDelegation.ok_iff ..).1 h
    rwa [(after_keeps _ _ w.fam).1] at hr
  | other hp _ _ => rwa [hp] at hr

/-- And without such a record every Musubi Parliament instruction is refused. -/
theorem musubi_unreachable_counterexample {c : Musubi.Codec} {d : Musubi.Decision} {pkg : Nat}
    {owners : List AccountId} {rev : Nat} {w : World Musubi.State}
    (hn : ∀ p, w.fam.proposals d.id = some p → p.action = none) :
    ∀ w', (Musubi.RecoverPackage.exec c d pkg owners rev).run w ≠ .ok ((), w') :=
  Musubi.governed_needs_proposal hn

end Iroha.Isi.Governance.Findings
