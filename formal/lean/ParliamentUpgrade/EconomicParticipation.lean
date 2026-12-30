import Std.Tactic

/-! Civic servicing. These projections start after bounded decoding and identity checks.
The eligible case count excludes reservations, ended cases and expired deadlines. The
docket's availability flag refers to the complete, unchanged record. The projected
recipient is the original account from the retained deposit or attestation. The proofs
assume the native clock snapshot and current Parliament references are authentic. -/

-- Rust: crates/iroha_data_model/src/governance/economics/civic.rs::impl CivicPolicyV1
-- Rust: crates/iroha_data_model/src/governance/economics/civic/petition.rs::impl PetitionStatusV1
-- Rust: crates/iroha_core/src/governance/economic_participation.rs::pub fn apply(
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::fn clocks(
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::fn review_window(
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::impl Case
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::pub(crate) fn funds_pending_hearings(
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::pub(super) fn unreserved_investigation_cash(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn exclude_retained_bonds(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn any_bond_source(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn exclude_references(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::fn refresh_references(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::fn can_hold(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn replay_verified(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn bond_action(
-- Rust: crates/iroha_core/src/governance/economic_participation/backing.rs::pub(crate) fn sync_pulse(
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::pub(super) fn service(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn live_terms(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn grant_policy(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn check_frozen_campaign(
-- Rust: crates/iroha_core/src/governance/parliament.rs::pub const fn aligned_sortition_pulse_height_v1(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn obligation_step(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn prepare(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn apply_entry(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn verify(

namespace ParliamentUpgrade.EconomicParticipation

/-- After intake only an existing case can justify a new investigation deposit. -/
def deposit (pending cost free amount : Nat) : Option Nat :=
  if 0 < amount ∧ free + amount ≤ pending * cost then some (free + amount) else none

theorem deposit_bound {pending cost free amount after : Nat}
    (accepted : deposit pending cost free amount = some after) :
    0 < pending ∧ free < after ∧ after = free + amount ∧ after ≤ pending * cost := by
  simp [deposit] at accepted
  have : pending ≠ 0 := by
    intro h
    simp [h] at accepted
    omega
  omega

theorem no_excess_deposit (pending cost amount : Nat) :
    deposit pending cost (pending * cost) amount = none := by
  simp [deposit]

/-- A challenge replaces the missed-decision remedy. Votes commit to one basis. -/
inductive Basis where
  | missed (decisionBy : Nat)
  | challenged (reason : Nat)
  deriving DecidableEq

def endorse (basis vote : Basis) (prior quorum free cost : Nat) : Option (Nat × Nat) :=
  if basis ≠ vote then none
  else if prior + 1 < quorum then some (prior + 1, free)
  else if cost ≤ free then some (prior + 1, free - cost)
  else none

theorem superseded_votes_cannot_compel (decision reason prior quorum free cost : Nat) :
    endorse (.challenged reason) (.missed decision) prior quorum free cost = none := by
  simp [endorse]

theorem final_vote_reserves_exactly_once (basis : Basis) (prior cost : Nat) :
    endorse basis basis prior (prior + 1) cost cost = some (prior + 1, 0) := by
  simp [endorse]

/-- An open hearing reserves one cost. Lapse consumes the hearing. A missing
attestation unreserves the cost but cannot withdraw it from the civic account. -/
structure Hearing where
  due : Nat
  attestor : Nat
  cost : Nat
  available : Bool

def lapse (atHeight free : Nat) (row : Option Hearing) :
    Option (Option Hearing × Nat × Option (Nat × Nat)) :=
  match row with
  | none => none
  | some h =>
    if atHeight ≤ h.due then none
    else if h.available then some (none, free, some (h.attestor, h.cost))
    else some (none, free + h.cost, none)

theorem inclusive_deadline (h : Hearing) (free : Nat) :
    lapse h.due free (some h) = none := by simp [lapse]

theorem lapse_discharges_once {h : Hearing} {atHeight : Nat} (free : Nat)
    (late : h.due < atHeight) :
    lapse atHeight free (some h) =
      some (none, if h.available then free else free + h.cost,
        if h.available then some (h.attestor, h.cost) else none) ∧
    ∀ later next, lapse later next none = none := by
  cases a : h.available <;> simp [lapse, a, Nat.not_le.mpr late]

/-- The policy must leave at least one representable height beyond the
latest possible panel order followed by its full publication interval. -/
theorem terminal_height {lastAppeal interval order : Nat}
    (policy : lastAppeal + interval + interval + 1 < 2^64)
    (timely : order ≤ lastAppeal + interval) :
    ∃ endHeight, order + interval < endHeight ∧ endHeight < 2^64 := by
  exact ⟨order + interval + 1, by omega⟩

/-- Claiming an eligible deposit consumes the recorded liability. Caller
identity may authenticate the transaction but never changes its beneficiary. -/
def refund (_caller : Nat) (released : Bool) (row : Option (Nat × Nat)) :
    Option ((Nat × Nat) × Option (Nat × Nat)) :=
  if released then row.map (fun payment => (payment, none)) else none

theorem refund_to_owner {caller owner amount recipient paid : Nat} {released : Bool}
    {next : Option (Nat × Nat)}
    (ok : refund caller released (some (owner, amount)) = some ((recipient, paid), next)) :
    released ∧ recipient = owner ∧ paid = amount ∧ ∀ signer, refund signer true next = none := by
  cases released <;> simp [refund] at ok
  obtain ⟨⟨rfl, rfl⟩, rfl⟩ := ok
  simp [refund]

def canHold (checked prior personal : Bool) : Bool := !checked || prior || personal

theorem released_pool_cannot_relock (current : Bool) :
    (canHold true false false && current) = false := by simp [canHold]

theorem own_bond_covers_later_duty (checked prior current : Bool) :
    (canHold checked prior true && current) = current := by simp [canHold]

/-- Alignment uses the native block period. The successor height must also fit. -/
def campaignSlot (cutoff period : Nat) : Option Nat :=
  let first := cutoff + 1
  let slot := first + (period - 1 - first % period)
  if 3 ≤ period ∧ slot + 1 < 2^64 then some slot else none

theorem grant_slot {cutoff period slot : Nat}
    (ok : campaignSlot cutoff period = some slot) :
    cutoff < slot ∧ slot ≤ cutoff + period ∧ slot % period = period - 1 ∧ slot + 1 < 2^64 := by
  simp only [campaignSlot] at ok
  split at ok
  · rename_i enabled
    injection ok with eq
    subst slot
    have h := Nat.mod_lt (cutoff + 1) (show 0 < period by omega)
    refine ⟨by omega, by omega, ?_, by omega⟩
    rw [Nat.add_mod, Nat.mod_eq_of_lt (show period - 1 - (cutoff + 1) % period < period by omega)]
    rw [Nat.mod_eq_of_lt (by omega)]
    omega
  · contradiction

end ParliamentUpgrade.EconomicParticipation
