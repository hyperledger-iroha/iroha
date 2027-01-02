import ParliamentUpgrade.G3RustProgram
import ParliamentUpgrade.ParliamentBallot

/-! Economic authority, headroom and loss accounting.

The Rust lowering supplies the literal G3 qualification, authentication, execution,
constitutional clock, activation and reservation functions. Identities, custody,
claim disjointness, original board recovery and correct installation of the service
are hypotheses. These theorems concern accepted integer operations in one unit and
a single ordered State transaction. They do not certify external valuations, voters'
identities, the empirical benefits of credit, or selection of an economic regime.
The paid-cost projection takes eligibility, the allocator's map and current
index lookups as inputs. It verifies the checked clearing fold, seal window,
receipt availability, reimbursement ceiling and loss protection independently
of the allocation formula and of evidence quality. The origin projection checks
the same seal and mandate calendar before and after a posting. The count fold consumes the certified map in key order. Distinct
keys, the map's provenance, complete chronological replay and the remaining
full-row validity checks are host obligations.
The book receives both BTreeMaps with distinct keys. The producer, group and amounts in each
discharge are the lookups and cash legs of the submitted commitment. -/

-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn validate_retained(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn validate_attempt(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn head_matches(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn check_authorization(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn validate_approval(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn check_retained(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn currency(
-- Rust: crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check_recusals(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn selected(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn check_transition(
-- Rust: crates/iroha_data_model/src/governance/economics/authority.rs::pub fn required_recusals(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn admit(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn assembly(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(super) fn rebuild(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(super) fn stage(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn parties(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::fn requests(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::fn eligible(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/market.rs::pub fn allocate(

namespace ParliamentUpgrade.Economics
open Enactment G3Rust Parliament

/-- A fixed enrollment window cannot admit a new grant after its last block. -/
theorem grant_admission (h cutoff : Nat) :
    rustEconomicEnrollment true h (some cutoff) ↔ h ≤ cutoff := by
  simp [rustEconomicEnrollment]

/-- A launch with a fixed experiment must leave at least the inclusive
enrollment cutoff. The identity checks apply to every revision. -/
theorem grant_by_cutoff {a : EconomicAuthorization} {cutoff : Nat}
    (ok : rustEconomicAuthorization a) (grant : a.grant)
    (campaign : a.cutoff = some cutoff) :
    a.activated ≠ 0 ∧ a.activated ≤ cutoff ∧ a.predecessor = none ∧
      a.previous = none ∧ a.certificate ≠ 0 ∧ a.attempt ≠ 0 := by
  simp [rustEconomicAuthorization, rustEconomicEnrollment, grant, campaign] at ok
  grind

/-- An expired enrollment clock alone cannot veto service of an existing order. -/
theorem later_service (a : EconomicAuthorization) (later : a.grant = false) :
    rustEconomicAuthorization a = rustEconomicAuthorization { a with cutoff := none } := by
  simp [rustEconomicAuthorization, rustEconomicEnrollment, later]

/-- A posted change in any balance column exactly matches the facility change.
No debit can consume more than the balance of the original mandate. -/
theorem original_balance {balance before after posted : Nat}
    (ok : rustEconomicMovement balance before after = some posted) :
    posted + before = balance + after ∧ before ≤ balance + after := by
  unfold rustEconomicMovement at ok
  split at ok <;> split at ok <;> simp at ok <;> omega

/-- A successful posting names the same order, mandate and facility. Both
administration and reserved payouts belong solely to the facility. -/
theorem origin_identity {s : OriginPosting} (ok : rustEconomicPost s) :
    s.previousId = s.orderId ∧ s.orderId = s.opId ∧ s.orderBusiness = s.business ∧
    s.previousFacility = s.opFacility ∧ s.opFacility = s.termsFacility ∧
    s.business ≠ s.termsFacility ∧ s.sameCurrency ∧ s.sameFunding ∧
    s.sameSequence ∧ s.samePredecessor ∧ s.administration = s.nextAdministration ∧
    s.nextOriginAdministration = 0 ∧ s.nextOriginReserved = 0 := by
  simp [rustEconomicPost, rustEconomicOriginBound] at ok
  grind

/-- An unsealed paid-cost mandate cannot have a previous filing or gain
its first filing through a posting. Confirmed orders use a different policy. -/
theorem unsealed_origin_has_no_filings {s : OriginPosting} (ok : rustEconomicPost s)
    (paid : s.confirmed = false) (missing : s.clearing = none) :
    s.previousFiled = 0 ∧ s.postedFiled = 0 := by
  simp [rustEconomicPost, rustEconomicOriginBound, rustEconomicClearingBound,
    missing, paid] at ok
  grind

/-- A positive seal leaves room for a quote and selection by the inclusive
review height. The last usable block cannot exceed the original mandate's end. -/
theorem positive_origin_seal_window {s : OriginPosting} {c : OriginClearing}
    (ok : rustEconomicPost s) (sealed : s.clearing = some c) (positive : c.positive ≠ 0) :
    s.confirmed = false ∧ s.starts < c.sealedAt ∧ c.sealedAt + 2 ≤ s.review ∧
      c.expiresAt ≤ s.expires + 1 := by
  have bound : rustEconomicClearingBound s s.postedFiled := by
    simp only [rustEconomicPost, rustEconomicOriginBound, Bool.and_eq_true] at ok
    exact ok.2.1.2
  simp [rustEconomicClearingBound, sealed, positive] at bound
  obtain ⟨paid, entered, _, expiry, room⟩ := bound
  exact ⟨paid, entered, by omega, Nat.le_trans expiry (Nat.min_le_right ..)⟩

/-- Every individual column, including junior recoveries, preserves all
other mandates' shares. In the custody column the aggregate is already
net of all payout debts on each side of this posting. -/
theorem origin_isolation {s : OriginPosting} (ok : rustEconomicPost s)
    (c : OriginColumn) (opening : s.original c ≤ s.before c) :
    s.posted c ≤ s.after c ∧ s.after c - s.posted c = s.before c - s.original c := by
  have all : ∀ col ∈ originColumns, rustEconomicMovement (s.original col)
      (s.before col) (s.after col) = some (s.posted col) := by
    simp only [rustEconomicPost, Bool.and_eq_true, List.all_eq_true, beq_iff_eq] at ok
    exact ok.1.1.1.1.2
  have mem : c ∈ originColumns := by cases c <;> decide
  have := original_balance (all c mem)
  omega

/-- Retaining an order refund in the vault and increasing the reserved sum
has the same effect on that order's custody as paying the refund immediately.
Both guarded subtractions must be defined. No other mandate finances it. -/
theorem withheld_order_debit {s : OriginPosting} (ok : rustEconomicPost s)
    {vault prior amount : Nat}
    (backed : prior + amount ≤ vault)
    (opening : s.before .custody = vault - prior)
    (closing : s.after .custody = vault - (prior + amount))
    (part : s.original .custody ≤ s.before .custody) :
    s.posted .custody + amount = s.original .custody := by
  have isolated := origin_isolation ok .custody part
  omega

/-- Neither a purchase nor a stabilization intervention has loan authority. -/
theorem loan_only (funding : EconomicFunding) :
    rustEconomicLoanFunding funding ↔ funding = .subscribed ∨ funding = .productive := by
  cases funding <;> decide

/-- Passing the economic G3 branch requires exactly the owner-qualified release,
the original certifying attempt and its independently recovered board. -/
theorem authority {c p s} (ok : rustEconomicAuthenticate c p s) :
    (∃ digest, p = .qualified digest ∧ c.qualification = some digest) ∧
    s.qualifiedRecord ∧ s.sameCertificate ∧ s.checkedCertificate ∧ s.originalOpening := by
  cases p <;> simp_all [rustEconomicAuthenticate, rustEconomicQualified, rustProduction, rustValidate]

theorem unavailable (c : Context) (p : Purpose) (s : EconomicChecks)
    (unqualified : c.qualification = none) : rustEconomicAuthenticate c p s = false := by
  cases p <;> simp [rustEconomicAuthenticate, rustEconomicQualified, rustProduction,
    rustValidate, unqualified]

/-- Authority alone never overrides a local deferral or the result owner's preflight. -/
theorem enacted_iff (effect storage execution) :
    rustEconomicEnact effect storage execution = some .enacted ↔
      effect = .accept ∧ storage ∧ execution := by
  cases effect <;> cases storage <;> cases execution <;> decide

theorem activation_iff (s height) :
    rustEconomicActivation s height = .active ↔
      ∃ h, s = some (.activated h) ∧ h ≤ height := by
  cases s with
  | none => simp [rustEconomicActivation]
  | some status =>
    cases status <;> simp [rustEconomicActivation] <;> split <;> simp_all

/-- Each of the two links contributes its own clock and exact motion equality.
A single vote cannot serve as the predecessor of citizen assent. -/
theorem constitutional_chain {firstStage secondStage : EconomicStage} {initial revised final : Nat}
    {interval notice firstReceipt secondStart secondReceipt citizenStart : Nat}
    (assembly : rustEconomicPredecessor true (initial == revised) secondStage firstStage
      interval notice firstReceipt secondStart)
    (citizens : rustEconomicPredecessor true (revised == final) .citizens secondStage
      interval notice secondReceipt citizenStart) :
    firstStage = .first ∧ secondStage = .second ∧ initial = final ∧
      firstReceipt + interval ≤ secondStart ∧ secondReceipt + notice ≤ citizenStart := by
  cases firstStage <;> cases secondStage <;> simp_all [rustEconomicPredecessor]

/-- Neither of the first two approvals can authorize a facility. -/
theorem assemblies_without_assent :
    rustEconomicFinal .first = false ∧ rustEconomicFinal .second = false := by decide

/-- Each lookup is by the identifier in the signed motion. A matching head
alone cannot replace an enacted predecessor or its own production authority. -/
theorem receipt_link {c stage} {s : EconomicLink}
    (later : stage = .second ∨ stage = .citizens)
    (ok : rustEconomicLink c stage s) :
    s.attempt = s.id ∧ s.receipt = s.id ∧ s.previousHead = s.head ∧
      s.enacted ∧ s.receiptEnacted ∧ s.verified ∧
      (∃ d, s.purpose = .qualified d ∧ c.qualification = some d) ∧
      rustEconomicPredecessor s.terms s.sameText stage s.previous s.interval s.notice s.prior s.created := by
  rcases later with rfl | rfl <;> cases h : s.purpose <;>
    simp [rustEconomicLink, h, rustEconomicBinds, rustEconomicQualified, rustProduction, rustValidate] at ok <;>
    simp <;> grind

/-- All seats of the earlier assembly count, even on a public body.
The list observations come from the authenticated generation and board. -/
theorem independent_draw (eligible conflicts early roll drawn : List Nat)
    (bodies : List (List Nat))
    (draw : ∀ a ∈ drawn, a ∈ (rustEconomicFilter .second eligible conflicts early
      (some roll) (rustEconomicAssembly bodies)).1) :
    ∀ a ∈ drawn, a ∈ eligible ∧ a ∉ conflicts ∧ a ∈ roll ∧ ∀ seats ∈ bodies, a ∉ seats := by
  intro a ha
  have accepted := draw a ha
  simp [rustEconomicFilter, rustEconomicAssembly] at accepted
  exact ⟨accepted.1, accepted.2.2, accepted.2.1⟩

theorem missing_assembly (eligible conflicts early prior) :
    (rustEconomicFilter .second eligible conflicts early none prior).1 = [] ∧
    (rustEconomicFilter .citizens eligible conflicts early none prior).1 = [] := by
  simp [rustEconomicFilter]

theorem first_draw {a eligible conflicts early prior} :
    a ∈ (rustEconomicFilter .first eligible conflicts early none prior).1 ↔
    a ∈ eligible ∧ a ∉ conflicts ∧ a ∈ early := by
  simp [rustEconomicFilter, and_comm]

/-- A release with no ballot qualification cannot retain the economic State. -/
theorem no_ballot_record : rustEconomicBallotsBind none = false := rfl

/-- A locally deferred ID never turns into a successful empty lookup. -/
theorem deferred_attempt {ε : Type} (reason : ε) (lookup : Nat → Option (List (List Nat))) :
    rustEconomicAttemptOf (.error reason) lookup = .error reason := rfl

/-- Only a first assembly with no prior cut can take a roll. -/
theorem take_roll_iff (stage : EconomicStage) (roll : Option (List Nat)) :
    rustEconomicTakeRoll stage roll = true ↔ stage = .first ∧ roll = none := by
  cases stage <;> cases roll <;> simp [rustEconomicTakeRoll]

/-- No prior request leaves the current attempt free to take its first cut.
A missing attempt never confers that permission. -/
theorem earliest_cut (own : List (List Nat)) (history : List (Option (List (List Nat)))) :
    rustEconomicRollOf own [] = some own.head? ∧
    rustEconomicTaken own (none :: history) = none := by
  simp [rustEconomicRollOf, rustEconomicTaken]

/-- A failed vote, including one preceded by any number of requestless
attempts, fixes the electorate for subsequent votes of the same round. -/
theorem first_request_frozen (own : List (List Nat)) (roll : List Nat)
    (later : List (List Nat)) (afterVotes : List (Option (List (List Nat)))) (missed : Nat) :
    rustEconomicTaken own
      (List.replicate missed (some []) ++ some (roll :: later) :: afterVotes) =
        some (some roll) := by
  induction missed with
  | zero => simp [rustEconomicTaken]
  | succ n ih => simp only [List.replicate_succ, List.cons_append, rustEconomicTaken, ih]

theorem exclusive_rounds (start now stop : Nat)
    (valid : rustEconomicWindow start = some stop) :
    rustEconomicLater start stop = true ∧
    rustEconomicRetry start stop = false ∧
    rustEconomicRound start stop = true ∧
    (rustEconomicRetry start now = true ↔ rustEconomicRound start now = false) := by
  simp [rustEconomicLater, rustEconomicRetry, rustEconomicRound, valid]

theorem clock_overflow (start now : Nat) (invalid : rustEconomicWindow start = none) :
    rustEconomicLater start now = false ∧ rustEconomicRetry start now = false ∧
      rustEconomicRound start now = false := by
  simp [rustEconomicLater, rustEconomicRetry, rustEconomicRound, invalid]

/-- Later invitations intersect the roll with live eligibility. A newly
registered account increases the current denominator without gaining a vote. -/
theorem citizen_cut (eligible conflicts early roll prior : List Nat) :
    let cut := rustEconomicFilter .citizens eligible conflicts early (some roll) prior
    (∀ a, a ∈ cut.1 ↔ a ∈ eligible ∧ a ∉ conflicts ∧ a ∈ roll) ∧
      cut.2 = (eligible.filter fun a => !conflicts.contains a).length := by
  simp [rustEconomicFilter, and_comm]

theorem citizen_coverage {n present current : Nat} (size : rustEconomicRollSize n)
    (subset : present ≤ n) :
    rustEconomicPresent n present current ↔
      0 < current ∧ present ≤ n ∧ present ≤ current ∧ 2 * n ≤ 3 * present ∧ 2 * current ≤ 3 * present := by
  simp [rustEconomicRollSize, rustEconomicPresent, rustEconomicQuorum] at *
  omega

theorem decided_with_full_roll {n votes : Nat} (size : rustEconomicRollSize n) :
    rustEconomicDecided n votes = some true ↔ 2 * n ≤ 3 * votes := by
  simp [rustEconomicDecided, rustEconomicNeeded, size, rustEconomicQuorum]
  omega

/-- A quorate no or narrow yes of all citizens is terminal even though
an ordinary jury would be allowed to seek fresh confirmation capacity. -/
theorem citizen_verdict_terminal {n votes : Nat} (size : rustEconomicRollSize n)
    (turnout : 2 * n ≤ 3 * votes) (noQuorum : Bool) :
    rustEconomicRepeat true n votes (.ballot noQuorum) = some false ∧
    rustEconomicRepeat true n votes .noCapacity = some false := by
  simp [rustEconomicRepeat, (decided_with_full_roll size).mpr turnout]

theorem slots_for_continuations (limit : Nat) (positive : 1 ≤ limit) :
    rustEconomicAttemptLimit (some .first) limit = (if limit = 1 then 1 else limit - 1) ∧
    rustEconomicAttemptLimit (some .second) limit = limit ∧
    rustEconomicAttemptLimit (some .citizens) limit = limit ∧
    rustEconomicAttemptLimit none limit = limit := by
  simp [rustEconomicAttemptLimit]
  split <;> omega

/-- Every approving ballot passes the original quorum independently of other approvals. -/
theorem citizen_quorum {t n} (ok : decideBallot .policy false t = some (.approved, n)) :
    3 ≤ t.turnout ∧ 2 * t.seats ≤ 3 * t.turnout ∧ t.nay < t.aye := by
  have h := ((approval_iff ..).mp ok).1
  exact ⟨h.2.2.2.2.1, h.2.2.2.2.2.1, h.2.2.2.2.2.2.1⟩

/-- The three checked subtractions on a single ceiling are necessary and sufficient.
Writing the result as an equality avoids saturating an overspent budget to zero. -/
theorem room_iff (limit realized reserved requested left : Nat) :
    rustEconomicRoom limit realized reserved requested = some left ↔
      realized + reserved + requested + left = limit := by
  unfold rustEconomicRoom
  by_cases r : realized ≤ limit
  · by_cases s : reserved ≤ limit - realized
    · by_cases t : requested ≤ limit - realized - reserved
      · simp [guard, r, s, t]
        omega
      · simp [guard, failure, r, s, t]
        omega
    · simp [guard, failure, r, s]
      omega
  · simp [guard, failure, r]
    omega

private theorem sum_le {limit realized reserved : Nat}
    (ok : (rustEconomicRoom limit realized reserved 0).isSome) :
    realized + reserved ≤ limit := by
  cases h : rustEconomicRoom limit realized reserved 0 with
  | none => simp [h] at ok
  | some left => rw [room_iff] at h; omega

/-- All four ceilings hold simultaneously on the same facility snapshot,
including realized loss plus reserved risk against explicit replenishment.
The exposure in all the control clusters exactly matches the live principal. -/
theorem four_limits {b : EconomicBook} (ok : rustEconomicBook b) :
    b.issued + b.reserved ≤ b.gross ∧ b.outstanding + b.undrawn ≤ b.outstandingLimit ∧
    b.released + b.undrawn ≤ b.lifetime ∧ b.realized + b.atRisk ≤ b.loss + b.replenishment ∧
    b.clusters = b.outstanding + b.undrawn ∧ b.clusterBounded ∧ b.periodsBounded ∧
    b.retired ≤ b.issued ∧ b.recovered ≤ b.realized := by
  simp only [rustEconomicBook, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq, and_assoc] at ok
  rcases ok with ⟨_, gross, outstanding, lifetime, _, loss, rest⟩
  exact ⟨sum_le gross, sum_le outstanding, sum_le lifetime, sum_le loss, by grind⟩

/-- Every positive producer balance belongs to a recorded control cluster.
The cluster total is the sum across all of its producers, so affiliated
accounts share one cap. The two indexes cannot drift apart on admission. -/
theorem balanced_producers {b : EconomicBook} (ok : rustEconomicBook b) :
    b.producers.length ≤ 1024 ∧
    (∀ p ∈ b.producers, 0 < p.2.2 ∧ (b.clusterRows.lookup p.2.1).isSome) ∧
    (∀ c ∈ b.clusterRows, b.groupSum c.1 = c.2 ∧ 0 < c.2 ∧ c.2 ≤ b.clusterLimit) := by
  have indexes : b.producersReconcile ∧ b.clusterBounded := by
    simp only [rustEconomicBook, Bool.and_eq_true] at ok
    exact ⟨ok.1.1.1.1.1.1.1.2, ok.1.1.1.1.1.1.2⟩
  simp only [EconomicBook.producersReconcile, EconomicBook.clusterBounded, List.all_eq_true,
    Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at indexes
  exact ⟨indexes.1.1.1, indexes.1.1.2, fun c hc => ⟨(indexes.1.2 c hc).2, indexes.2 c hc⟩⟩

/-- Civic escrow and all reserved payouts are separate liabilities. Removing
both private components from public custody still covers administration and
every remaining financial credit, leaving exactly the same unallocated cash. -/
theorem payout_coverage {b : EconomicBook} (ok : rustEconomicBook b) :
    b.admin + b.civicEscrow + b.reservedPayouts ≤ b.custody ∧
    b.civicReserved ≤ b.reservedPayouts ∧
    b.admin + (b.reservedPayouts - b.civicReserved) ≤ b.custody - (b.civicEscrow + b.civicReserved) ∧
    b.custody - (b.civicEscrow + b.civicReserved) - b.admin - (b.reservedPayouts - b.civicReserved) =
      b.custody - b.admin - b.civicEscrow - b.reservedPayouts := by
  simp only [rustEconomicBook, Bool.and_eq_true, decide_eq_true_eq, and_assoc] at ok
  have cover : b.admin + b.civicEscrow + b.reservedPayouts ≤ b.custody ∧
      b.civicReserved ≤ b.reservedPayouts := by grind
  omega

/-- Subscribed financing neither issues nor reserves future issue. -/
theorem funded {b : EconomicBook} (ok : rustEconomicBook b) (kind : b.productive = false) :
    b.issued = 0 ∧ b.reserved = 0 ∧ b.retired = 0 ∧
    b.juniorReleased = 0 ∧ b.juniorUndrawn = 0 := by
  have retired := (four_limits ok).2.2.2.2.2.2.2.1
  simp only [rustEconomicBook, Bool.and_eq_true, beq_iff_eq, kind, Bool.false_eq_true, if_false] at ok
  grind

/-- A productive order splits principal between actual funded junior money and
issued senior money. Protection is outside both sums. Recovery of junior principal
cannot exceed the recorded junior loss. -/
theorem junior_principal {b : EconomicBook} (ok : rustEconomicBook b)
    (kind : b.productive = true) :
    b.reserved + b.juniorUndrawn = b.undrawn ∧
    b.issued + b.juniorReleased = b.released ∧
    b.juniorRecovered ≤ b.juniorLost ∧ b.juniorLost ≤ b.juniorReleased := by
  simp only [rustEconomicBook, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq, kind, if_true] at ok
  grind

/-- In the article's financed 3,600-unit commitment with 360 funded units,
the ceiling is charged for exactly 3,240 of new issue. -/
theorem i10 {b : EconomicBook} (ok : rustEconomicBook b) (kind : b.productive = true)
    (full : b.released = 3600) (existing : b.juniorReleased = 360) :
    b.issued = 3240 := by
  have h := (junior_principal ok kind).2.1
  omega

private theorem fills_checked {rows : List EconomicFill} {backed left : Nat}
    (ok : rustEconomicFills backed rows = some left) :
    (rows.map EconomicFill.fill).sum + left = backed ∧ ∀ r ∈ rows, r.fill ≤ r.requested := by
  induction rows generalizing backed with
  | nil => simp [rustEconomicFills] at ok; simp [ok]
  | cons row rows ih =>
    rw [rustEconomicFills] at ok
    split at ok
    · rename_i bound
      obtain ⟨total, within⟩ := ih ok
      simp only [List.map_cons, List.sum_cons, List.mem_cons]
      exact ⟨by omega, fun r membership => by
        rcases membership with rfl | rest
        · exact bound.1
        · exact within r rest⟩
    · contradiction

/-- Even an erroneous allocator cannot seal a map whose observed fills
exceed the available backing or any individual signed request. Every awarded
order identity commits to this facility and the row's producer. -/
theorem paid_clearing {batch : EconomicBatch} {review height left : Nat}
    (ok : rustEconomicClear batch review height = some left) :
    batch.sameMandate ∧ batch.samePriority ∧ batch.ownIdentities ∧ batch.deadline < height ∧
    height < batch.expiresAt ∧ height ≤ batch.mandateEnd ∧
    (batch.rows.map EconomicFill.fill).sum + left = batch.backed ∧
    ∀ r ∈ batch.rows, r.fill ≤ r.requested := by
  unfold rustEconomicClear at ok
  simp only [guard] at ok
  split at ok
  · rename_i limits
    cases consumed : batch.allGrantsConsumed <;> simp [consumed, failure] at ok
    exact ⟨limits.1, limits.2.1, limits.2.2.2.1, by grind, by grind, by omega, fills_checked ok⟩
  · simp [failure] at ok

theorem auditor_seal {b : EconomicBook} {action : EconomicAction} {batch : EconomicBatch}
    {review height signer auditor left : Nat} {already : Bool}
    {g : EconomicGuidance}
    (ok : rustEconomicSeal b action batch review height signer auditor already g = some left) :
    signer = auditor ∧ rustEconomicReady b ∧ already = false ∧
    rustEconomicClear batch review height = some left ∧
    (b.productive → batch.rows.any (fun r => r.fill != 0) → rustEconomicGuidance g) := by
  unfold rustEconomicSeal at ok
  split at ok <;> grind

/-- For any positive award, filing at the seal block leaves a block to
close quotes and a later block to select. The review block is usable,
while the expiry block is already too late. -/
theorem positive_seal_window {batch : EconomicBatch} {review height left : Nat}
    (ok : rustEconomicClear batch review height = some left)
    (positive : batch.rows.any (fun r => r.fill != 0)) :
    height + 2 ≤ Iroha.Isi.Runtime.u64Max ∧ height + 2 ≤ review ∧
      height + 2 < batch.expiresAt := by
  unfold rustEconomicClear at ok
  simp only [guard] at ok
  split at ok
  · grind
  · simp [failure] at ok

/-- A positive plant fill admits an earliest quote close, draw deadline
and maturity within the mandate term. The next two heights remain available
to expire the last undrawn amount and observe that result before certifying.
The witness covers the calendar. It does not imply that officers sign. -/
theorem plant_seal_window {batch : EconomicBatch} {review height left : Nat}
    (ok : rustEconomicClear batch review height = some left)
    (plant : batch.rows.any (fun r => r.plant && r.fill != 0)) :
    height + 2 ≤ review ∧ height + 2 < batch.expiresAt ∧
    height + 4 ≤ (height + 1) + batch.termBlocks ∧
    height + 4 < Iroha.Isi.Runtime.u64Max := by
  have positive : batch.rows.any (fun r => r.fill != 0) := by
    obtain ⟨r, hr, h⟩ := List.any_eq_true.mp plant
    exact List.any_eq_true.mpr ⟨r, hr, (Bool.and_eq_true_iff.mp h).2⟩
  obtain ⟨_, inReview, inBatch⟩ := positive_seal_window ok positive
  refine ⟨inReview, inBatch, ?_⟩
  unfold rustEconomicClear at ok
  simp only [guard] at ok
  split at ok
  · grind
  · simp [failure] at ok

/-- Missing map entries are refused. Only an explicit zero is an exclusion,
which can be published even if the corresponding receipt is occupied. -/
theorem seal_available {rows : List EconomicSealRow} {row : EconomicSealRow}
    {facility : Nat} {fill : Nat → Option Nat} {orders titles : Nat → Bool}
    (ok : rustEconomicAvailable (some rows) facility fill orders titles)
    (member : row ∈ rows) :
    ∃ n, fill row.order = some n ∧
      (0 < n → row.order ≠ facility ∧ orders row.order = false ∧ titles row.receipt = false) := by
  simp only [rustEconomicAvailable, Option.any_some, List.all_eq_true] at ok
  have one := ok row member
  cases h : fill row.order with
  | none => simp [h] at one
  | some n =>
    refine ⟨n, rfl, fun positive => ?_⟩
    simp [h, Nat.ne_of_gt positive, and_assoc] at one
    exact one

theorem exclusion_needs_no_title (row : EconomicSealRow) (facility : Nat) :
    rustEconomicAvailable (some [row]) facility (fun _ => some 0)
      (fun _ => true) (fun _ => true) := by
  simp [rustEconomicAvailable]

theorem clearing_key_scope (facility priority other rule : Nat) :
    rustEconomicClearingKey facility priority = rustEconomicClearingKey other rule ↔
    facility = other ∧ priority = rule := by simp [rustEconomicClearingKey]

/-- The live keys and the journal's reconstructed set cover the original
title and every individual draw under one common title namespace. -/
theorem title_coverage (title id : Nat) (claims : List Nat) :
    ("title", id) ∈ rustEconomicEncumbrances title claims ↔ id = title ∨ id ∈ claims := by
  simp [rustEconomicEncumbrances, rustEconomicTitles]

theorem closed_title_retention (upfront : Bool) (payments : List Bool) :
    rustEconomicRetained true true upfront payments ↔ upfront ∨ true ∈ payments := by
  simp [rustEconomicRetained, rustEconomicHasPaid, List.any_eq_true]

theorem selected_deadline (height first title quote : Nat) :
    (∃ deadline, rustEconomicDeadline (some first) title true (some quote) = some deadline ∧
      height ≤ deadline) ↔ height ≤ first ∧ height ≤ title ∧ height ≤ quote := by
  simp [rustEconomicDeadline]
  omega

/-- Limb arithmetic in the Rust budget does not introduce a second
minor-unit rounding, even when the path and every brake are fractional. -/
theorem exact_budget (q : EconomicQuota) :
    rustEconomicBudget q = q.annualScaled * rustEconomicFactors q / (4 * 10000^6) := by
  let r := 10000 * 10000
  let f := rustEconomicFactors q
  let n := q.annualScaled
  have limb : n * f / r = n / r * f + n % r * f / r := by
    calc n * f / r = (r * (n / r) + n % r) * f / r := by rw [Nat.div_add_mod]
         _ = _ := by rw [Nat.add_mul, Nat.mul_assoc, Nat.mul_add_div (by decide : 0 < r)]
  change (n / r * f + n % r * f / r) / (4 * 10000^4) = n * f / _
  have denominator : r * (4 * 10000^4) = 4 * 10000^6 := by decide +kernel
  rw [← limb, Nat.div_div_eq_div_mul, denominator]

/-- Correct prior history can delay a recovery, never override a breach. -/
theorem reserve_stop (q : EconomicQuota)
    (breach : q.capital.resolution ∨ q.capital.equity < 0 ∨ !q.capital.healthy ∨
      q.capital.queued > q.capital.senior ∨ q.capital.gap ≠ 0 ∨ q.capital.cash < q.capital.due ∨
      q.capital.protection < q.capital.protectionFloor ∨
      q.capital.cash - q.capital.due < q.capital.cashFloor ∨
      q.capital.equity < q.capital.juniorFloor) :
    rustEconomicBudget q = 0 := by
  have h : 2 ≤ rustEconomicSeverity q.capital := by
    unfold rustEconomicSeverity
    dsimp only
    split
    · decide
    · split
      · decide
      · grind
  have stopped : rustEconomicCredit q.capital = 0 := by
    unfold rustEconomicCredit
    dsimp only
    split <;> split <;> first | omega | split <;> omega
  simp [exact_budget, rustEconomicFactors, stopped]

/-- A successful productive reservation is tied to a positive recomputed
quota with exactly the stored brake state and the projected senior amount. -/
theorem current_guidance {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (productive : s.funding = .productive) :
    let g := s.schedule.guidance
    g.quotaAccepted ∧ g.sameBrakes ∧ g.sameReserves ∧ g.budget = g.storedBudget ∧ 0 < g.budget ∧
    s.schedule.projected = some (s.principal - s.junior) := by
  simp only [rustEconomicReserve, productive, if_true, Bool.and_eq_true] at ok
  have hs := ok.1.1.2.1
  simp only [rustEconomicSchedule, rustEconomicGuidance, Bool.and_eq_true, beq_iff_eq,
             bne_iff_ne] at hs
  exact ⟨hs.1.1.1.1.1.1.1.2, hs.1.1.1.1.1.2, hs.1.1.1.1.2, hs.1.1.1.1.1.1.2,
    Nat.pos_of_ne_zero hs.1.1.1.2, hs.1.2⟩

/-- Even a numerically unchanged quota loses authority when its path
changes. A later amendment alone cannot restore that approval. -/
theorem path_change_invalidates_close {s : EconomicChange}
    (ok : rustEconomicSuccessor s) (action : s.action = .amend ∨ s.action = .transfer)
    (changed : s.pathChanged) (observed : s.hadVintage) :
    rustEconomicSuperseded s := by
  rcases action with h | h <;> simp [rustEconomicSuperseded, ok, h, changed, observed]

theorem amendment_cannot_restore_close {s : EconomicChange} (stale : s.supersededBefore) :
    rustEconomicSuperseded s := by simp [rustEconomicSuperseded, stale]

theorem stale_close_blocks_new_reservations (b : EconomicBook) (s : EconomicReservation)
    (productive : s.funding = .productive) (stale : s.schedule.guidance.superseded) :
    rustEconomicReserve b s = false := by
  simp [rustEconomicReserve, productive, rustEconomicSchedule, rustEconomicGuidance, stale]

theorem stale_close_blocks_positive_seals {b : EconomicBook} {action : EconomicAction}
    {batch : EconomicBatch} {review height signer auditor : Nat} {already : Bool}
    {g : EconomicGuidance} (productive : b.productive) (stale : g.superseded)
    (positive : batch.rows.any (fun r => r.fill != 0)) :
    rustEconomicSeal b action batch review height signer auditor already g = none := by
  unfold rustEconomicSeal
  split
  · rename_i admitted
    have accepted := admitted.2.2.2.2 productive positive
    simp [rustEconomicGuidance, stale] at accepted
  · rfl

private theorem first_slot_room {initial budget carry amount : Nat}
    {lead tail : List EconomicSlot} {first : EconomicSlot}
    (empty : ∀ s ∈ lead, s.proposed = 0) (draw : 0 < first.proposed)
    (ok : rustEconomicSlots initial budget (lead ++ first :: tail) carry 0 = some amount) :
    initial + first.due + first.proposed ≤ budget := by
  induction lead generalizing carry with
  | nil =>
    simp only [List.nil_append, rustEconomicSlots, rustEconomicQuarter, draw,
      and_self, if_true] at ok
    split at ok
    · contradiction
    split at ok
    · contradiction
    · rename_i _ _ _ eq
      split at eq
      · simp only [Option.some.injEq, Prod.mk.injEq] at eq
        split at ok
        · omega
        · contradiction
      · contradiction
  | cons s rest ih =>
    have zero := empty s (by simp)
    have remaining : ∀ t ∈ rest, t.proposed = 0 :=
      fun t ht => empty t (List.mem_cons_of_mem _ ht)
    simp only [List.cons_append, rustEconomicSlots, zero, Nat.add_zero] at ok
    split at ok
    · contradiction
    split at ok
    · contradiction
    · split at ok
      · exact ih remaining ok
      · contradiction

/-- A delayed first issue cannot consume existing carry by projecting
empty quarters. Only an actual close pays down the admission charge. -/
theorem delayed_first_issue {b : EconomicBook} {s : EconomicReservation}
    {lead tail : List EconomicSlot} {first : EconomicSlot}
    (ok : rustEconomicReserve b s) (productive : s.funding = .productive)
    (slots : s.schedule.slots = lead ++ first :: tail)
    (empty : ∀ d ∈ lead, d.proposed = 0) (draw : 0 < first.proposed) :
    s.schedule.carry + first.due + first.proposed ≤ s.schedule.guidance.storedBudget := by
  have accepted := (current_guidance ok productive).2.2.2.2.2
  unfold EconomicSchedule.projected rustEconomicProjection at accepted
  rw [slots] at accepted
  split at accepted
  · contradiction
  · exact first_slot_room empty draw accepted

example :
    rustEconomicProjection 70 50 [⟨0, 0, none⟩, ⟨0, 30, none⟩] = none ∧
    rustEconomicProjection 20 60 [⟨0, 0, none⟩, ⟨0, 40, none⟩, ⟨0, 60, none⟩] = some 100 ∧
    rustEconomicProjection 20 60 [⟨0, 0, none⟩, ⟨0, 41, none⟩] = none :=
  by decide +kernel

/-- A paid-cost award may be smaller than the sealed maximum. It never
finances a second customer deposit, own contribution or junior tranche. -/
theorem reimbursement {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (paid : s.award.confirmedOrder = false) :
    s.award.sealed ∧ s.award.sameMandate ∧ s.award.currentTerms ∧
    s.award.height < s.award.expiresAt ∧ s.award.quoteUntil + 1 < s.award.expiresAt ∧
    s.award.sameReceipt ∧ s.award.sameProducer ∧
    s.award.own = 0 ∧ s.award.deposits = 0 ∧ s.junior = 0 ∧
    s.principal ≤ s.award.fill ∧
    (s.principal * s.award.firstLossBp + 9999) / 10000 ≤ s.protection := by
  simp only [rustEconomicReserve, Bool.and_eq_true] at ok
  have award := ok.1.1.1.1.1.2
  simp only [rustEconomicAward, paid, Bool.false_or, Bool.and_eq_true, decide_eq_true_eq,
    beq_iff_eq] at award
  have award := award.2
  have limit := award.2
  unfold rustEconomicCeil at limit
  simp [guard] at limit
  by_cases high : (s.principal * s.award.firstLossBp + 9999) / 10000 ≤ Iroha.Isi.Runtime.u64Max
  · simp [high] at limit
    grind
  · simp [high, failure] at limit

private theorem admitted_plant_calendar {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (paid : s.award.confirmedOrder = false)
    (plant : s.award.plant = true) :
    rustEconomicCalendar s.award.deadlines s.award.due = true := by
  simp only [rustEconomicReserve, Bool.and_eq_true] at ok
  have award := ok.1.1.1.1.1.2
  simp only [rustEconomicAward, paid, plant, Bool.not_true, Bool.false_or,
    Bool.and_eq_true] at award
  exact award.2.1.1.2

/-- The translated admission guard leaves time for expiry at the first
strictly later height and certification on a subsequently committed view.
It cannot promise that an external reconciliation or certificate will arrive. -/
theorem plant_calendar {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (paid : s.award.confirmedOrder = false)
    (plant : s.award.plant = true) {d : Nat} (claim : d ∈ s.award.deadlines) :
    d + 2 ≤ s.award.due := by
  have calendar := admitted_plant_calendar ok paid plant
  simp only [rustEconomicCalendar, Bool.and_eq_true, List.all_eq_true,
    decide_eq_true_eq] at calendar
  exact (calendar.2 d claim).2

/-- For every admitted paid-cost plant the translated review rule gives the
inspector a height after every draw deadline and the reviewer at least the
maturity height. The maturity is an authenticated Rust u64. The result
concerns eligible heights, independent of when the last draw is resolved. -/
theorem plant_review_window {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (paid : s.award.confirmedOrder = false)
    (plant : s.award.plant = true) (bounded : s.award.due ≤ Iroha.Isi.Runtime.u64Max) :
    ∃ cutoff, rustEconomicReviewAt s.award.deadlines s.award.due = some cutoff ∧
      (∀ d ∈ s.award.deadlines, d < cutoff) ∧ cutoff < s.award.due := by
  cases lastRow : s.award.deadlines.max? with
  | none =>
    have calendar := admitted_plant_calendar ok paid plant
    simp [rustEconomicCalendar, List.max?_eq_none_iff.mp lastRow] at calendar
  | some last =>
    obtain ⟨claim, greatest⟩ := List.max?_eq_some_iff.mp lastRow
    have room := plant_calendar ok paid plant claim
    let cutoff := last + max 1 ((s.award.due - last + 1) / 2)
    have windows : last < cutoff ∧ cutoff < s.award.due := by
      dsimp [cutoff]
      omega
    have checked : last ≤ s.award.due ∧ cutoff ≤ Iroha.Isi.Runtime.u64Max := by omega
    refine ⟨cutoff, ?_, fun d row => Nat.lt_of_le_of_lt (greatest d row) windows.1, windows.2⟩
    unfold rustEconomicReviewAt
    rw [lastRow]
    exact if_pos checked

/-- Reservation and final draw use the same authenticated application. Later
batches cannot classify an order that is already in service. -/
theorem certified_plant_waits {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (paid : s.award.confirmedOrder = false)
    (plant : s.award.plant = true) {n : Nat} (debt : 0 < n) :
    rustEconomicPurpose s.award = some true ∧
    rustEconomicDrawsResolved s.award.plant 0 n = .commissioning := by
  obtain ⟨sealed, mandate, current, _, _, receipt, producer, _⟩ := reimbursement ok paid
  simp only [rustEconomicReserve, Bool.and_eq_true] at ok
  have award := ok.1.1.1.1.1.2
  simp only [rustEconomicAward, paid, Bool.false_or, Bool.and_eq_true] at award
  have found : s.award.hasApplication = true := by grind
  simp [rustEconomicPurpose, paid, sealed, mandate, current, found, receipt, producer,
    plant, guard, rustEconomicDrawsResolved, Nat.ne_of_gt debt]

theorem unfinished_draw_stays_open (plant : Bool) (undrawn outstanding : Nat)
    (pending : 0 < undrawn) :
    rustEconomicDrawsResolved plant undrawn outstanding = .unchanged := by
  simp [rustEconomicDrawsResolved, Nat.ne_of_gt pending]

private theorem add_cluster_total (g n : Nat) (rows : List (Nat × Nat)) :
    ((addCluster g n rows).map Prod.snd).sum = (rows.map Prod.snd).sum + n := by
  induction rows with
  | nil => simp [addCluster]
  | cons row rows ih =>
    obtain ⟨key, amount⟩ := row
    simp only [addCluster]
    split <;> simp [ih, Nat.add_assoc, Nat.add_comm, Nat.add_left_comm]

/-- The published reservation counts both tranches against principal and
concentration, but only the senior exposure against the gross issue budget.
Collectible protection offsets senior risk once. -/
theorem reservation {b : EconomicBook} {s : EconomicReservation}
    (ok : rustEconomicReserve b s) (productive : s.funding = .productive) :
    let next := rustEconomicCommit b s
    rustEconomicBook next ∧
    next.reserved + s.junior = b.reserved + s.principal ∧
    next.juniorUndrawn = b.juniorUndrawn + s.junior ∧
    next.undrawn = b.undrawn + s.principal ∧ next.clusters = b.clusters + s.principal ∧
    next.atRisk + s.protection + s.junior = b.atRisk + s.principal := by
  simp only [rustEconomicCommit, ok, if_true]
  simp only [rustEconomicReserve, Bool.and_eq_true, decide_eq_true_eq] at ok
  have bounds := ok.1.1.1.2
  refine ⟨ok.2, ?_, ?_, rfl, add_cluster_total _ _ _, ?_⟩
  · simp [reserveCopy, productive, Nat.add_assoc, Nat.sub_add_cancel bounds.1]
  · simp [reserveCopy, productive]
  · change b.atRisk + (s.principal - s.junior - s.protection) + s.protection + s.junior = _
    rw [Nat.add_assoc b.atRisk _ s.protection, Nat.sub_add_cancel bounds.2,
        Nat.add_assoc, Nat.sub_add_cancel bounds.1]

theorem failed_reservation {b : EconomicBook} {s : EconomicReservation}
    (failed : rustEconomicReserve b s = false) : rustEconomicCommit b s = b := by
  simp [rustEconomicCommit, failed]

/-- The award check rejects a conflicting group, even before funds are locked,
for either a confirmed order or an eligible reimbursement. -/
theorem award_pinned {b : EconomicBook} {producer prior amount group : Nat}
    (held : b.producers.lookup producer = some (prior, amount)) (changed : prior ≠ group)
    (a : EconomicAward) (principal junior : Nat) (locked : Option Nat) :
    rustEconomicAward b producer group a principal junior locked = false := by
  simp [rustEconomicAward, held, changed]

/-- A producer cannot change groups to restore headroom while it still
owes any principal or has any authorized draw. The refused copy is discarded. -/
theorem producer_pinned {b : EconomicBook} {s : EconomicReservation} {group amount : Nat}
    (held : b.producers.lookup s.producer = some (group, amount)) (changed : group ≠ s.group) :
    rustEconomicReserve b s = false ∧ rustEconomicCommit b s = b := by
  have refused : rustEconomicReserve b s = false := by
    simp [rustEconomicReserve, award_pinned held changed]
  exact ⟨refused, failed_reservation refused⟩

/-- Reservation charges the whole amount to this producer. A subsequent
reservation from the same account cannot substitute another group. -/
theorem reservation_pins {b : EconomicBook} {s other : EconomicReservation}
    (ok : rustEconomicReserve b s) (same : other.producer = s.producer)
    (changed : s.group ≠ other.group) :
    let next := rustEconomicCommit b s
    next.producers.lookup s.producer = some (s.group, (b.binding s).2 + s.principal) ∧
    rustEconomicReserve next other = false := by
  have inserted : (rustEconomicCommit b s).producers.lookup s.producer =
      some (s.group, (b.binding s).2 + s.principal) := by
    simp [rustEconomicCommit, ok, reserveCopy]
  exact ⟨inserted, (producer_pinned (by rw [same]; exact inserted) changed).1⟩

/-- Each account remains pinned through a partial discharge. A full discharge
removes only its own binding, even if other producers still owe this cluster.
The release of risk is bounded by the senior component alone. -/
theorem serviced {before amount junior protection risk group held principal exposure afterRisk : Nat}
    {producer : Option (Nat × Nat)} {cluster : Option Nat}
    (ok : rustEconomicDischarge before amount junior protection risk group
      (some (held, principal)) (some exposure) = some (afterRisk, producer, cluster)) :
    held = group ∧ amount ≤ principal ∧ amount ≤ exposure ∧
    producer = (if amount = principal then none else some (group, principal - amount)) ∧
    cluster = (if amount = exposure then none else some (exposure - amount)) ∧
    afterRisk ≤ risk ∧ risk - afterRisk + junior ≤ amount ∧
    risk - afterRisk + rustEconomicUncovered (before - (amount - junior)) protection =
      rustEconomicUncovered before protection := by
  simp [rustEconomicDischarge, guard, failure, rustEconomicUncovered] at ok
  simp only [rustEconomicUncovered]
  iterate 6
    split at ok <;> simp at ok
  have binding : held = group ∧ amount ≤ principal := by assumption
  have settled : principal - amount = 0 ↔ amount = principal := by omega
  have paid : exposure - amount = 0 ↔ amount = exposure := by omega
  refine ⟨binding.1, binding.2, by assumption, ?_, ?_, ?_⟩
  · simp only [← ok.2.1, binding.1, settled]
  · simp only [← ok.2.2, paid]
  · omega

example :
    rustEconomicDischarge 800 300 0 500 300 7 (some (7, 800)) (some 1000) =
      some (0, some (7, 500), some 700) ∧
    rustEconomicDischarge 500 500 0 500 0 7 (some (7, 500)) (some 700) =
      some (0, none, some 200) ∧
    rustEconomicDischarge 500 500 0 500 0 8 (some (7, 500)) (some 700) = none := by
  decide +kernel

/-- Transfer follows explicit extinction, names a new manager, carries the old
head and increments its version. The updated book must still pass every limit. -/
theorem succession {s : EconomicChange} (ok : rustEconomicSuccessor s)
    (change : s.action = .transfer ∨ s.sameManager = false) :
    s.action = .transfer ∧ s.previous = .terminate ∧ s.sameManager = false ∧
      s.predecessorMatches ∧ s.version = s.oldVersion + 1 ∧ s.sameFacility ∧
      s.sameRoot ∧ rustEconomicBook s.updated := by
  cases h : s.action <;> simp [rustEconomicSuccessor, h] at ok <;> grind

/-- A prior reserve, including one paid by the same manager, never by itself
authorizes fresh work under amended terms or successor management. -/
theorem new_consent {s : EconomicChange} (ok : rustEconomicSuccessor s)
    (changed : s.action = .amend ∨ s.action = .transfer) :
    rustEconomicReady s.updated = false := by
  have same : s.updated.renewalRequired = s.updated.administrator := by
    simp only [rustEconomicSuccessor, Bool.and_eq_true, beq_iff_eq, if_pos changed] at ok
    exact ok.1.2
  cases old : s.updated.administrator <;> simp [rustEconomicReady, same, old]

theorem pause_cannot_clear_renewal {s : EconomicChange} (ok : rustEconomicSuccessor s)
    (pause : s.action = .suspend ∨ s.action = .resume) (pending : s.renewalBefore) :
    rustEconomicReady s.updated = false := by
  have untouched : ¬ (s.action = .amend ∨ s.action = .transfer) := by grind
  simp only [rustEconomicSuccessor, Bool.and_eq_true, beq_iff_eq, if_neg untouched] at ok
  simp [rustEconomicReady, ok.1.2, pending]

theorem manager_only (signer manager : Nat) (owner : Option Nat) (renewal : Bool)
    (n : Nat) (different : signer ≠ manager) :
    rustEconomicFund signer manager owner renewal n = none := by
  simp [rustEconomicFund, guard, different, failure]

theorem voluntary_renewal (manager n : Nat) :
    rustEconomicFund manager manager (some manager) true n =
      some ⟨some manager, n, false, []⟩ := by
  simp [rustEconomicFund, guard]

/-- A successor's cash arrives first. The second leg can pay only the
old owner, exactly once, and the same amount remains reserved. -/
theorem replacement (manager previous n : Nat) (changed : previous ≠ manager) :
    rustEconomicFund manager manager (some previous) true n =
      some ⟨some manager, n, false, [.lock manager n, .refund previous n]⟩ ∧
    rustEconomicFund manager manager (some manager) false n = none := by
  simp [rustEconomicFund, guard, changed]

theorem unpaid_service_blocks_exit (signer : Nat) (owner : Option Nat) (n live civic : Nat)
    (renewal : Bool) (height expires : Nat) (action : EconomicAction) :
    rustEconomicClose signer owner n live civic true renewal height expires action = none := by
  simp [rustEconomicClose, guard, failure]

theorem owner_exit (owner n height expires : Nat) (action : EconomicAction) :
    rustEconomicClose owner (some owner) n 0 0 false true height expires action =
      some ⟨none, 0, false, [.refund owner n]⟩ := by
  simp [rustEconomicClose, guard]

theorem refund_destination {signer owner n live civic height expires : Nat}
    {service renewal : Bool} {action : EconomicAction} {effect : EconomicReserveResult}
    (ok : rustEconomicClose signer (some owner) n live civic service renewal
      height expires action = some effect) :
    effect = ⟨none, 0, false, [.refund owner n]⟩ ∧ live = 0 ∧ civic = 0 ∧ service = false := by
  unfold rustEconomicClose at ok
  simp only [guard] at ok
  split at ok <;> simp_all [failure] <;> grind

theorem extinction_persists {termination transfer : EconomicChange}
    (closed : rustEconomicSuccessor termination)
    (stop : termination.action = .terminate)
    (same : transfer.extinguishedThrough = rustEconomicExtinction termination)
    (next : transfer.action = .transfer) :
    rustEconomicExtinction transfer = termination.version := by
  simp [rustEconomicExtinction, same, closed, stop, next]

theorem rejected_change_preserves_extinction (s : EconomicChange)
    (failed : rustEconomicSuccessor s = false) :
    rustEconomicExtinction s = s.extinguishedThrough := by simp [rustEconomicExtinction, failed]

theorem transfer_cannot_reopen {termination transfer : EconomicChange}
    (closed : rustEconomicSuccessor termination)
    (stop : termination.action = .terminate)
    (same : transfer.extinguishedThrough = rustEconomicExtinction termination)
    (next : transfer.action = .transfer) (order expiry height : Nat)
    (old : order ≤ termination.version) :
    rustEconomicCanRelease transfer.action order (rustEconomicExtinction transfer) expiry height =
      false := by
  rw [extinction_persists closed stop same next]
  simp [rustEconomicCanRelease, Nat.not_lt_of_ge old]

theorem stopped (start review height : Nat) :
    rustEconomicAdmits .terminate start review height = false ∧
    rustEconomicAdmits .suspend start review height = false := by simp [rustEconomicAdmits]

theorem expired (action start review height) (late : review < height) :
    rustEconomicAdmits action start review height = false := by
  simp [rustEconomicAdmits, Nat.not_le_of_lt late]

/-- Replacing reserved loss with no more than the covered realization releases only
the difference. Realized loss remains charged to the cumulative limit. -/
theorem loss_exchange {limit realized other hold left actual : Nat}
    (reserved : rustEconomicRoom limit realized other hold = some left)
    (bounded : actual ≤ hold) :
    rustEconomicRoom limit (realized + actual) other 0 = some (left + (hold - actual)) := by
  rw [room_iff] at *
  omega

/-- For an atomic ordered admission, a second request larger than the residual
fails under either order. A caller must supply the first committed reservation. -/
theorem contention {limit realized prior a b left : Nat}
    (first : rustEconomicRoom limit realized prior a = some left) (excess : left < b) :
    rustEconomicRoom limit realized (prior + a) b = none := by
  rw [room_iff] at first
  cases second : rustEconomicRoom limit realized (prior + a) b with
  | none => rfl
  | some x => rw [room_iff] at second; omega

/-- Releasing risk after principal settlement cannot free a second copy of the
same collateral. The discharged exposure and residual sum to the original risk. -/
theorem discharge (before amount protection : Nat) :
    let after := before - amount
    let previous := rustEconomicUncovered before protection
    let remaining := rustEconomicUncovered after protection
    previous - remaining + remaining = previous ∧ previous - remaining ≤ amount := by
  simp only [rustEconomicUncovered]
  omega

/-- The funding source selects either an existing-money payment or an issue.
The release consumes the reserved part of gross authority exactly once. -/
theorem release (issued reserved amount : Nat) (bound : amount ≤ reserved) :
    issued + amount + (reserved - amount) = issued + reserved := by omega

theorem i16 :
    rustEconomicRoom 5000 4800 0 200 = some 0 ∧
    rustEconomicRoom 5000 4800 0 201 = none ∧
    rustEconomicRoom 5000 4800 150 150 = none := by decide

theorem i18 :
    rustEconomicRoom 599 0 0 (rustEconomicUncovered 800 200) = none ∧
    rustEconomicRoom 600 0 0 (rustEconomicUncovered 800 200) = some 0 ∧
    500 + 300 - 200 = 600 := by decide

end ParliamentUpgrade.Economics
