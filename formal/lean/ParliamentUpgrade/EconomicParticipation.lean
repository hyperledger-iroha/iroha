import Std.Tactic

/-! Civic servicing. These projections start after bounded decoding and identity checks.
The eligible case count excludes reservations, ended cases and expired deadlines. The
docket's availability flag refers to the complete, unchanged record. The projected
recipient is the original account from the retained deposit or attestation. The proofs
assume the native clock snapshot and current Parliament references are authentic. -/

-- Rust: crates/iroha_data_model/src/governance/economics/civic.rs::impl CivicPolicyV1
-- Rust: crates/iroha_data_model/src/governance/economics/civic/petition.rs::impl PetitionStatusV1
-- Rust: crates/iroha_core/src/executor_execution_fee.rs::pub(crate) fn begin_execution_fee_meter(
-- Rust: crates/iroha_core/src/executor_execution_fee.rs::pub(crate) fn admitted_fee_sponsor(
-- Rust: crates/iroha_core/src/governance/economic_participation.rs::pub fn apply(
-- Rust: crates/iroha_core/src/governance/economic_participation.rs::pub(crate) fn apply_with_filing_sponsor(
-- Rust: crates/iroha_core/src/governance/economic_participation/petition.rs::pub(super) fn petition(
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
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::impl Invitation
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::impl ServiceTotals
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::fn totals(
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::pub(super) fn validate(
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::pub fn participation_report_at(
-- Rust: crates/iroha_core/src/governance/economic_participation/service.rs::pub(super) fn service(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn live_terms(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn grant_policy(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn check_frozen_campaign(
-- Rust: crates/iroha_core/src/governance/parliament.rs::pub const fn aligned_sortition_pulse_height_v1(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn obligation_step(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn prepare(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) struct CivicInputs
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn apply_with_payouts(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn verify(

namespace ParliamentUpgrade.EconomicParticipation

/- E1.3. Identities abstract exact equality. Fee admission and applicant or delegate
authorization precede this projection. Only the fee-funded interest is added here.
The outer option distinguishes a refusal from a successful unsponsored step. -/
structure FeeKey where
  owner : Nat
  program : Nat
  revision : Nat
  deriving DecidableEq

def filingFee (filing opened charged : Bool) (source : Nat) (current : Option Nat)
    (intent : Option FeeKey) : Option (Option FeeKey) :=
  if filing ∧ opened ∧ charged then
    match intent with
    | none => some none
    | some key => if current = some source then some (some key) else none
  else some none

theorem filing_sponsor_provenance (filing opened charged source current intent key) :
    filingFee filing opened charged source current intent = some (some key) ↔
      (filing ∧ opened ∧ charged) ∧ current = some source ∧ intent = some key := by
  by_cases active : filing ∧ opened ∧ charged
  · cases intent <;> simp [filingFee, active]
  · simp [filingFee, active]

theorem wrong_source_cannot_erase_sponsor {current source} (key : FeeKey)
    (different : current ≠ some source) :
    filingFee true true true source current (some key) = none := by
  simp [filingFee, different]

/-- Standing at filing returns a disclosed group for an accredited owner.
The independent groups are those of the underwriter, custodian and attestor. -/
def freezeFee (standing : Nat → Option Nat) (independent : List Nat) (key : FeeKey) :
    Option (FeeKey × Nat) :=
  match standing key.owner with
  | none => none
  | some group =>
    if 0 < key.revision ∧ group ∉ independent then some (key, group) else none

theorem fee_requires_disclosure {standing independent key kept group}
    (accepted : freezeFee standing independent key = some (kept, group)) :
    key = kept ∧ 0 < key.revision ∧ standing key.owner = some group ∧ group ∉ independent := by
  cases h : standing key.owner with
  | none => simp [freezeFee, h] at accepted
  | some g =>
    simp [freezeFee, h] at accepted
    obtain ⟨⟨pos, disjoint⟩, rfl, rfl⟩ := accepted
    exact ⟨rfl, pos, rfl, disjoint⟩

/-- Both the agenda and the review panel test membership of the frozen
group set. Superseding or expiring standing cannot remove this interest. -/
def eligibleGroups (officers interests : List Nat) (frozen : FeeKey × Nat) : List Nat :=
  officers.filter fun g => decide (g ∉ frozen.2 :: interests)

theorem sponsor_group_recused {standing independent key frozen} (officers interests : List Nat)
    (accepted : freezeFee standing independent key = some frozen) :
    standing key.owner = some frozen.2 ∧ frozen.2 ∉ eligibleGroups officers interests frozen := by
  obtain ⟨kept, group⟩ := frozen
  exact ⟨(fee_requires_disclosure accepted).2.2.1, by simp [eligibleGroups]⟩

/-- Replay checks the immutable revision table, then reproduces the original
private case. Its owner, local program name and revision must all agree.
This statement assumes the retained case and revision table are authentic. -/
def replayFee (archive : FeeKey → Option FeeKey) (standing : Nat → Option Nat)
    (independent : List Nat) (logged : FeeKey) : Option (FeeKey × Nat) :=
  if archive logged = some logged then freezeFee standing independent logged else none

theorem replay_preserves_program {archive standing independent logged kept group}
    (same : replayFee archive standing independent logged = some (kept, group)) :
    logged = kept ∧ archive kept = some kept ∧ standing kept.owner = some group := by
  unfold replayFee at same
  split at same
  · rename_i archived
    obtain ⟨rfl, _, disclosed, _⟩ := fee_requires_disclosure same
    exact ⟨rfl, archived, disclosed⟩
  · contradiction

/-- With the active pointer and enrollment gone, the retained revision still
replays under the original standing. Changing even the program name fails. -/
theorem archived_fee_survives_closure {archive : FeeKey → Option FeeKey}
    {standing independent key group} (logged : FeeKey)
    (accepted : freezeFee standing independent key = some (key, group))
    (kept : archive key = some key) :
    replayFee archive standing independent logged = some (key, group) ↔ logged = key := by
  constructor
  · intro ok
    exact (replay_preserves_program ok).1
  · rintro rfl
    simp [replayFee, kept, accepted]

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

/- C2. The input has passed the bounded count and checked payment additions.
Each invited person's event flags contribute zero or one to the corresponding
count. A ranked substitute who was never invited contributes no row. -/
structure Outcomes where
  available : Nat
  declined : Nat
  attended : Nat
  departed : Nat
  completed : Nat
  unanswered : Nat
  paid : Nat

structure Cohort where
  invited : Nat
  outcomes : Outcomes

def tallyAlternates : List (Option Outcomes) → Cohort
  | [] => ⟨0, ⟨0, 0, 0, 0, 0, 0, 0⟩⟩
  | none :: rows => tallyAlternates rows
  | some r :: rows =>
    let c := tallyAlternates rows
    let o := c.outcomes
    ⟨c.invited + 1, ⟨o.available + r.available, o.declined + r.declined,
      o.attended + r.attended, o.departed + r.departed, o.completed + r.completed,
      o.unanswered + r.unanswered, o.paid + r.paid⟩⟩

theorem only_invited_substitutes_count (rows : List (Option Outcomes)) :
    (tallyAlternates rows).invited = (rows.filterMap id).length := by
  induction rows with
  | nil => rfl
  | cons row rows ih => cases row <;> simp [tallyAlternates, ih]

structure TrialReport where
  prepaid : Cohort
  ordinary : Cohort
  beforeSeal : Nat
  afterSeal : Nat
  alternates : Option Cohort

/-- The two original cohorts keep their denominators. The split by seal time
is public even when the substitute outcomes and payments are withheld. -/
def publish (snapshot serviceEnd height floor beforeSeal afterSeal : Nat)
    (prepaid ordinary alternates : Cohort) : Option TrialReport :=
  if snapshot ≤ height ∧ serviceEnd < height ∧ 2 ≤ floor ∧ floor ≤ prepaid.invited ∧
      floor ≤ ordinary.invited ∧ beforeSeal + afterSeal = alternates.invited then
    some ⟨prepaid, ordinary, beforeSeal, afterSeal,
      if floor ≤ alternates.invited then some alternates else none⟩
  else none

theorem report_release {snapshot serviceEnd height floor beforeSeal afterSeal
    prepaid ordinary alternates report}
    (ok : publish snapshot serviceEnd height floor beforeSeal afterSeal
      prepaid ordinary alternates = some report) :
    snapshot ≤ height ∧ serviceEnd < height ∧ 2 ≤ floor ∧
    floor ≤ prepaid.invited ∧ floor ≤ ordinary.invited ∧
    report.prepaid = prepaid ∧ report.ordinary = ordinary ∧
    report.beforeSeal + report.afterSeal = alternates.invited ∧
    (report.alternates = some alternates ↔ floor ≤ alternates.invited) ∧
    (report.alternates = none ↔ alternates.invited < floor) := by
  unfold publish at ok
  split at ok
  · rename_i gates
    obtain ⟨current, ended, minimum, first, second, total⟩ := gates
    injection ok with eq
    subst report
    exact ⟨current, ended, minimum, first, second, rfl, rfl, total, by simp, by simp⟩
  · contradiction

/-- With the public substitution counts fixed, changing any outcome or
payment of a below-floor cohort cannot change the entire public response. -/
theorem small_cohort_private (snapshot serviceEnd height floor beforeSeal afterSeal
    prepaid ordinary invited left right) (small : invited < floor) :
    publish snapshot serviceEnd height floor beforeSeal afterSeal
      prepaid ordinary ⟨invited, left⟩ =
    publish snapshot serviceEnd height floor beforeSeal afterSeal
      prepaid ordinary ⟨invited, right⟩ := by
  simp [publish, Nat.not_le.mpr small]

/-- Before refund, validation uses all three private payment totals, including
archived substitute payments. Redaction cannot increase the refundable cash. -/
def reconciled (funded cash : Nat) (prepaid ordinary alternates : Cohort) : Prop :=
  let paid := prepaid.outcomes.paid + ordinary.outcomes.paid + alternates.outcomes.paid
  paid ≤ funded ∧ funded - paid = cash

theorem redaction_preserves_liability {snapshot serviceEnd height floor beforeSeal afterSeal
    prepaid ordinary alternates report funded cash}
    (ok : publish snapshot serviceEnd height floor beforeSeal afterSeal
      prepaid ordinary alternates = some report)
    (hidden : report.alternates = none)
    (valid : reconciled funded cash prepaid ordinary alternates) :
    alternates.invited < floor ∧
    funded - (report.prepaid.outcomes.paid + report.ordinary.outcomes.paid) =
      cash + alternates.outcomes.paid := by
  obtain ⟨_, _, _, _, _, advance, standard, _, _, withheld⟩ := report_release ok
  refine ⟨withheld.mp hidden, ?_⟩
  rw [advance, standard]
  unfold reconciled at valid
  omega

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
