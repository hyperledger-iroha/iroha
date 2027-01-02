import ParliamentUpgrade.CertifiedActivation

/-! Executable witnesses for a narrow Policy decision, a fresh Confirmation decision,
a production enactment receipt and unanimous validator support for the same change.
Cryptographic verification, the active bootstrap authority, the selected result owner
and the native transition checks take concrete values at the model's interfaces. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn produce(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.Examples

open Iroha.Isi.Runtime.ChangeSets
open Enactment (Rows)

def change : ChangeSet := ⟨7, 1, .universal, 8, 30, 31, false, false, [19], []⟩
def notice : Notice := ⟨2, 400, 100⟩

/-- Policy approves by 21 to 20, then a separately requested Confirmation jury approves.
Each public finding carries three distinct endorsements from four seats. -/
def claims : BallotBinding.Claims := ⟨1, 17, 201, 202⟩

def ballots : BallotBinding.Bodies := {
  requiredPublic := [0, 1, 2, 3, 7]
  findings := [0, 1, 2, 3, 7].map fun role =>
    ⟨role, 4, 3, 3, [10 * role + 1, 10 * role + 2, 10 * role + 3], 3⟩
  policy := ⟨⟨⟨41, 21, 20, 0⟩, 101, 1, 0, 4, 400, 2⟩, claims⟩
  confirmation := some ⟨⟨⟨4, 4, 0, 0⟩, 102, 4, 0, 5, 500, 1⟩, claims⟩
}

def proposal : Proposal :=
  ⟨17, .bootstrap 51 52, false, ballots, 100, .schedule change 100 notice, none,
    ⟨81, 0, 82, 201, 202, 203⟩⟩

def context : BallotBinding.AuthenticatedContext := {
  requestedAttempt := 17
  atPass := ⟨6, 1, 600⟩
  network := 1
  global := true
  qualification := none
  ownerAuthorization := 51
  otherOwnerAuthorization := 52
  operatorAuthorization := 53
  activeBootstrap := some 52
  selected := true
  hashes := {
    fingerprint := fun operator action extra =>
      if operator = 81 ∧ action = .schedule change 100 notice ∧ extra = 82
      then some ⟨201, 202, 203⟩ else some ⟨301, 302, 303⟩
    attemptId := fun content sequence => if content = 201 ∧ sequence = 0 then some 17 else none }
  fingerprint := fun _ => some 90
  supportWindow := fun _ => 1
  admitSchedule := fun cs => if cs.network = change.network then .accept else .reject
  admitReceipt := fun receipt => receipt.attempt == 17
}

def empty : Rows := ⟨none, none, none⟩
def scheduled : Record := Enactment.scheduled context.atPass change 100 notice 1
def enacted : Rows :=
  ⟨some scheduled, some .enacted, some ⟨17, context.atPass, .enacted⟩⟩

def committee : List Nat := [1, 2, 3, 4]

/-- Only the four statements in this witness are recognized as verified inputs. -/
def vote (v : Nat) : Attestation := ⟨1, .universal, 7, 30, 31, 7, 9, 6, v, 90 + v⟩
def votes : List Attestation := committee.map vote
def crypto : Crypto := {
  verify := fun a => votes.contains a
  projects := fun _ _ _ _ => false
  certified := fun _ _ => false
  ownerDigest := 51
  operatorRule := 53
  authorized := fun _ _ _ => false
  framed := fun _ => false
}

def duringSupport (xs : List Attestation) : State := {
  network := 1, height := 7, nowMs := 650, committee := committee, selection := 30
  bindings := [], records := fun id => if id = change.id then some { scheduled with attestations := xs } else none
  containments := fun _ => none, childEntry := none, ordinary := true, childService := false
  identity := none, foundation := true, admin := none, taira := false, chain := 1
  roster := committee, boundary := none, receipts := fun _ => none
}

def block : Upgrade.Block := ⟨8, 700, committee, crypto.verify⟩
def store : Upgrade.Store := ⟨30, fun _ => none⟩
def checks : Upgrade.Checks := ⟨true, [(19, 42)], some 31, true, false, some true⟩
def successor : Upgrade.Store := ⟨31, Upgrade.publish store.definitions checks.publications⟩

private theorem recordVote {xs} (prior : Recorded scheduled xs) (v : Nat) (member : v ∈ committee)
    (rank : noRegression (vote v) xs = true) :
    Recorded scheduled (recordAtt (vote v) xs) := by
  apply Recorded.attest prior crypto (duringSupport xs) rfl rfl
  apply attestGuards_ok.mpr
  refine ⟨{ scheduled with attestations := xs }, rfl,
    ⟨rfl, rfl, rfl, rfl, rfl, member, rfl, (by change 7 ≤ 8 ∧ 8 + 1 ≤ 9; decide), rank, ?_⟩⟩
  exact List.contains_iff_mem.mpr (List.mem_map.mpr ⟨v, member, rfl⟩)

/-- The exact four votes arise from four admitted submissions to the scheduled row. -/
theorem four_votes_recorded : Recorded scheduled votes := by
  exact recordVote (recordVote (recordVote (recordVote .empty 1 (by decide) (by decide))
    2 (by decide) (by decide)) 3 (by decide) (by decide)) 4 (by decide) (by decide)

/-- All hypotheses connecting the stored proposal to activation hold in one execution.
Both the previous and resulting selection and the newly published content are observable. -/
theorem certified_change_activates :
    proposal.action = .schedule change 100 notice ∧
    enactCertified proposal context empty = some enacted ∧ enacted.terminal = some .enacted ∧
    Recorded scheduled votes ∧
    activateScheduled enacted votes block store checks = some (.activated, successor) ∧
    store.selection = 30 ∧ successor.selection = 31 ∧ successor.definitions 19 = some 42 :=
  ⟨rfl, rfl, rfl, four_votes_recorded, rfl, rfl, rfl, rfl⟩

/-- Removing Confirmation from the very same narrow approval prevents a receipt. -/
theorem missing_confirmation :
    enactCertified { proposal with ballots := { ballots with confirmation := none } } context empty = none := rfl

/-- A different change can pass local admission while the original juries and receipt
owner remain in place. Its fingerprints disagree with the original proposal. -/
theorem swapped_action :
    let other := { change with successor := 32 }
    context.admitSchedule other = .accept ∧
      enactCertified { proposal with action := .schedule other 100 notice } context empty = none := ⟨rfl, rfl⟩

/-- The candidate purpose and an unselected result owner both exclude enactment. -/
theorem candidate_or_unselected :
    enactCertified { proposal with purpose := .candidate } context empty = none ∧
    enactCertified proposal { context with selected := false } empty = none := ⟨rfl, rfl⟩

/-- A changed subject head terminalizes as superseded while preserving the original row. -/
theorem stale_head :
    enactCertified proposal context { empty with record := some scheduled } =
      some ⟨some scheduled, some .superseded, some ⟨17, context.atPass, .superseded⟩⟩ := rfl

/-- A full receipt owner cannot commit the prepared schedule. -/
theorem refused_receipt :
    enactCertified proposal { context with admitReceipt := fun _ => false } empty = none := rfl

/-- A second copy of another validator's vote cannot replace the missing fourth signature. -/
theorem missing_validator :
    activateScheduled enacted ([1, 2, 3, 3].map vote) block store checks = some (.lapsed, store) := rfl

end ParliamentUpgrade.Examples
