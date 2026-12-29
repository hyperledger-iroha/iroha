import Iroha.Isi.Nexus.FeeProgress
import Iroha.Isi.Nexus.FeePrivate
import Iroha.Isi.Nexus.FeeStranded

/-! Family invariant over reachable Global states and the catalog entries.
The executable models and their witnesses describe the Global selection. Separate lemmas
in `Private` cover the additional guards and principal movements of an independently
signed private root. A private program cannot grant a relay lease. -/

namespace Iroha.Isi.Nexus.Fee

def Advances (w w' : W) : Prop := Lawful w' ∧
  ∀ p r, w.fam.programs.get p = some r → ∃ r', w'.fam.programs.get p = some r' ∧ Forward r r'

theorem Lawful.write {w w' : W} {p r r'} (hw : Lawful w) (hp : w.fam.programs.get p = some r)
    (hf : r'.Coherent ∧ Forward r r') (he : w'.fam.programs = w.fam.programs.put p r')
    (hv : w'.fam.revisions = w.fam.revisions) : Advances w w' :=
  ⟨⟨he ▸ coherent_put hw.programs hf.1, hv ▸ hw.revisions⟩, he ▸ forward_put hp hf.2⟩

theorem Lawful.same {w w' : W} (hw : Lawful w) (he : w'.fam.programs = w.fam.programs)
    (hv : w'.fam.revisions = w.fam.revisions) : Advances w w' :=
  ⟨⟨he ▸ hw.programs, hv ▸ hw.revisions⟩, he ▸ forward_same _⟩

theorem Create.advances {a r} {w w' : W} (hw : Lawful w)
    (h : (Create.exec a r).run w = .ok ((), w')) : Advances w w' := by
  have hf := Create.fresh h
  have hc := Create.coherent h
  obtain ⟨_, rfl⟩ := (Create.ok_iff ..).1 h
  refine ⟨⟨coherent_put hw.programs hc, hw.revisions⟩, fun p x hp => ⟨x, ?_, .refl x⟩⟩
  have hne : r.id ≠ p := fun e => by rw [← e, hf.1] at hp; cases hp
  simp [State.setProgram, hne, hp]

theorem Stage.advances {a r} {w w' : W} (hw : Lawful w)
    (h : (Stage.exec a r).run w = .ok ((), w')) : Advances w w' := by
  obtain ⟨_, p, hp, hg, rfl⟩ := (Stage.ok_iff ..).1 h
  have hf := Program.stage_ok (r := p) (n := r.number) (hg.nth 0 rfl) (hg.nth 1 rfl) (hg.nth 3 rfl)
  refine ⟨⟨coherent_put hw.programs hf.1, ?_⟩, forward_put hp hf.2⟩
  intro k v hv
  have hv : (w.fam.revisions.put (r.program, r.number) r).get k = some v := hv
  rw [Table.get_put] at hv
  split at hv
  · rename_i he; cases hv; rw [← he]
  · exact hw.revisions k v hv

theorem Activate.advances {a p n q} {w w' : W} (hw : Lawful w)
    (h : (Activate.exec a p n q).run w = .ok ((), w')) : Advances w w' := by
  obtain ⟨_, r, hp, hs, h1, h2, v, hv, _, k, _, rfl⟩ := (Activate.ok_iff ..).1 h
  have hn : v.number = n := hw.revisions _ _ hv
  have hl : r.lifecycle ≠ .closing ∧ r.lifecycle ≠ .closed := ⟨by simpa using h1, by simpa using h2⟩
  rw [hn]
  unfold Activate.next
  split
  · exact hw.write hp (Program.switch_ok (hw.programs p r hp) hs hl) rfl rfl
  · exact hw.write hp (Program.schedule_ok (hw.programs p r hp) hs hl) rfl rfl

theorem Pause.advances {a p} {w w' : W} (hw : Lawful w)
    (h : (Pause.exec a p).run w = .ok ((), w')) : Advances w w' := by
  obtain ⟨_, r, hp, hl, rfl⟩ := (Pause.ok_iff ..).1 h
  exact hw.write hp (Program.pause_ok (hw.programs p r hp) hl) rfl rfl

theorem BeginClose.advances {a p} {w w' : W} (hw : Lawful w)
    (h : (BeginClose.exec a p).run w = .ok ((), w')) : Advances w w' := by
  obtain ⟨_, r, hp, hl, rfl⟩ := (BeginClose.ok_iff ..).1 h
  exact hw.write hp (Program.beginClose_ok hl) rfl rfl

theorem Close.advances {a p} {w w' : W} (hw : Lawful w)
    (h : (Close.exec a p).run w = .ok ((), w')) : Advances w w' := by
  obtain ⟨_, r, hp, hg, rfl⟩ := (Close.ok_iff ..).1 h
  exact hw.write hp (Program.close_ok (by simpa using hg.nth 0 rfl)) rfl rfl

theorem Step.advances {K C c} {w w' : W} (hw : Lawful w) (h : Step K C c w w') : Advances w w' := by
  cases h with
  | create a r _ h => exact Create.advances hw h
  | stage a r h => exact Stage.advances hw h
  | activate a p n q h => exact Activate.advances hw h
  | pause a p h => exact Pause.advances hw h
  | beginClose a p h => exact BeginClose.advances hw h
  | close a p h => exact Close.advances hw h
  | enroll a p b h => exact hw.same (Enroll.frame h).2.1 (Enroll.frame h).2.2
  | unenroll a p b h =>
    obtain ⟨_, _, rfl⟩ := (Unenroll.ok_iff ..).1 h
    exact hw.same rfl rfl
  | register a m h => exact hw.same (Register.frame h).2.1 (Register.frame h).2.2
  | fund a p d q h =>
    obtain ⟨_, r, _, _, c, _, _, l, t, _, b, _, rfl⟩ := (Fund.ok_iff ..).1 h
    exact hw.same rfl rfl
  | withdraw a p d q h =>
    obtain ⟨_, r, _, _, v, _, rem, _, lk, _, _, c, _, l, t, _, rfl⟩ := (Withdraw.ok_iff ..).1 h
    unfold Withdraw.store
    split <;> exact hw.same rfl rfl
  | charge x el h =>
    obtain ⟨p, _, _, v, _, _, b, _, _, left, _, cust, _, hrun⟩ := Charge.ok_iff.1 h
    obtain ⟨l, t, rfl, _⟩ := Charge.settle_ok hrun
    exact hw.same rfl rfl
  | block p h =>
    subst h
    have := blockStart_ok (s := w.fam) (p := p) hw.programs
    exact ⟨⟨this.1, by rw [(blockStart_frame w.fam p).2.2]; exact hw.revisions⟩, this.2⟩
  | env h => exact hw.same h.programs h.revisions

/-- In every reachable state each program row is a forward evolution of any earlier one: a closed
program is frozen, a closing program never reopens, the active revision never decreases, and the
payout account never changes. -/
theorem Reachable.forward {K C c} {s w : W} (hs : Lawful s) (h : Reachable K C c s w) :
    Lawful w ∧ ∀ p r, s.fam.programs.get p = some r →
      ∃ r', w.fam.programs.get p = some r' ∧ Forward r r' := by
  induction h with
  | start => exact ⟨hs, forward_same _⟩
  | step _ hstep ih =>
    obtain ⟨hw, hf⟩ := ih
    obtain ⟨hw', hf'⟩ := hstep.advances hw
    refine ⟨hw', fun p r hp => ?_⟩
    obtain ⟨y, hy, f⟩ := hf p r hp
    obtain ⟨z, hz, g⟩ := hf' p y hy
    exact ⟨z, hz, f.trans g⟩

/-! ## Finding: custody has no source guard of its own

`Env.balance` is a real assumption. An ordinary transfer out of the custody account, by its own key or
by a holder of a definition-wide transfer permission, is admitted by the asset family, and any such
movement breaks coverage when the vault rows claim the whole balance. -/

theorem custody_drain_counterexample {c : AccountId} {d : AssetDefId} {q : Nat} {dst : AssetKey}
    {w : W} {l : Ledger} (tight : w.fam.claims d = w.ledger.amount (custodyKey c d)) (hq : q ≠ 0)
    (hne : custodyKey c d ≠ dst) (hm : w.ledger.move (custodyKey c d) dst q = .ok l) :
    ¬ Solvent c { w with ledger := l } := by
  intro hs
  have h1 := hs.covered d
  obtain ⟨_, hle, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
  have h2 := ham (custodyKey c d)
  rw [if_neg hne, if_pos rfl] at h2
  have h3 : w.fam.claims d ≤ l.amount (custodyKey c d) := h1
  omega

isi "nexus::RegisterVerifiedFeeSponsorVaultAllocation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::RegisterVerifiedFeeSponsorVaultAllocation", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn fee_sponsor_vault_allocation_admission(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn fee_sponsor_vault_allocation_conflicts_on_live_route(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn locked_fee_sponsor_vault_capacity(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn store_fee_sponsor_vault_allocation("]
  model := Register.exec
  characterization := [Register.ok_iff]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.capacity, Register.lease_unique, Register.route_exclusive]
  property := [Register.active, Register.verified]

isi "nexus::CreateFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::CreateFeeSponsorProgram", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_fee_sponsor_program_owner(",
    "crates/iroha_core/src/smartcontracts/isi/mod.rs::fn refuse_private_fee_program(",
    "crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_private_sponsorship(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::fn owns_family(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn custody_protected(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn check_transition(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn check_governed_transition(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::fn drained(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn check_foundation(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn check_snapshot(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn private_fee_sponsor_scope(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn manages_fee_sponsor_program(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_account_not_retained_by_private_sponsorship("]
  model := Create.exec
  characterization := [Create.ok_iff]
  effects := [Create.within]
  authority := [Create.authority]
  invariant := [Create.fresh, Create.advances]

isi "nexus::StageFeeSponsorProgramRevision" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::StageFeeSponsorProgramRevision", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_fee_sponsor_revision(", "crates/iroha_data_model/src/nexus/fee_sponsor_program.rs::impl FeeSponsorProgramRevision {",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn local_asset(",
    "crates/iroha_core/src/executor.rs::fn private_payment_sponsor_movement<'a>(",
    "crates/iroha_core/src/executor.rs::fn bare_private_registration(",
    "crates/iroha_core/src/executor.rs::fn private_self_registration(",
    "crates/iroha_core/src/executor.rs::fn fee_sponsor_selector_matches_operation(",
    "crates/iroha_core/src/executor.rs::fn validate_fee_sponsor_rules("]
  model := Stage.exec
  characterization := [Stage.ok_iff]
  effects := [Stage.within]
  authority := [Stage.authority]
  invariant := [Stage.monotone, Stage.immutable, Stage.advances]
  property := [Stage.budgets]

isi "nexus::ActivateFeeSponsorProgramRevision" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::ActivateFeeSponsorProgramRevision",
    "crates/iroha_core/src/state.rs::pub(crate) fn fee_sponsor_revision_safe_activation_height(",
    "crates/iroha_core/src/state.rs::pub(crate) fn store_fee_sponsor_program(",
    "crates/iroha_core/src/state.rs::pub(crate) fn fee_sponsor_activation_index_storage(",
    "crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn activation_ready(",
    "crates/iroha_core/src/executor.rs::fn effective_fee_sponsor_revision("]
  model := Activate.exec
  characterization := [Activate.ok_iff]
  effects := [Activate.within]
  authority := [Activate.authority]
  invariant := [Activate.advances, Activate.drained]
  property := [Activate.funded]

isi "nexus::PauseFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::PauseFeeSponsorProgram"]
  model := Pause.exec
  characterization := [Pause.ok_iff]
  effects := [Pause.within]
  authority := [Pause.authority]
  invariant := [Pause.advances]

isi "nexus::BeginCloseFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::BeginCloseFeeSponsorProgram"]
  model := BeginClose.exec
  characterization := [BeginClose.ok_iff]
  effects := [BeginClose.within]
  authority := [BeginClose.authority]
  invariant := [BeginClose.advances]

isi "nexus::CloseFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::CloseFeeSponsorProgram", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn fee_sponsor_program_has_unsettled_relay_usage("]
  model := Close.exec
  characterization := [Close.ok_iff]
  effects := [Close.within]
  authority := [Close.authority]
  invariant := [Close.advances, Close.empty]

isi "nexus::EnrollFeeSponsorBeneficiary" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::EnrollFeeSponsorBeneficiary", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_fee_sponsor_enrollment_authority("]
  model := Enroll.exec
  characterization := [Enroll.ok_iff]
  effects := [Enroll.within]
  authority := [Enroll.authority]
  invariant := [Enroll.enrolled, Enroll.frame]

isi "nexus::UnenrollFeeSponsorBeneficiary" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::UnenrollFeeSponsorBeneficiary"]
  model := Unenroll.exec
  characterization := [Unenroll.ok_iff]
  effects := [Unenroll.within]
  authority := [Unenroll.authority]
  invariant := [Unenroll.removed]

isi "nexus::FundFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::FundFeeSponsorProgram", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_initial_genesis_fee_sponsor_funding_transfer(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn ensure_user_numeric_asset_source_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn fee_sponsor_asset_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_private_fee_sponsor_funding(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody("]
  model := Fund.exec
  characterization := [Fund.ok_iff]
  effects := [Fund.within]
  authority := [Fund.authority]
  conservation := [Fund.conserves]
  invariant := [Fund.solvent]
  property := [Fund.self_sponsor_counterexample]

isi "nexus::WithdrawFeeSponsorProgram" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for nexus::WithdrawFeeSponsorProgram", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_fee_sponsor_withdrawal_authority(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_fee_sponsor_vault_withdrawal("]
  model := Withdraw.exec
  characterization := [Withdraw.ok_iff]
  effects := [Withdraw.within]
  authority := [Withdraw.authority]
  conservation := [Withdraw.conserves]
  invariant := [Withdraw.solvent, Withdraw.backed]
  property := [Withdraw.locked_forever_counterexample, stranded_counterexample]

end Iroha.Isi.Nexus.Fee
