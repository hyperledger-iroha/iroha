import Iroha.Core.Witness
import Iroha.Isi.Governance.BallotCatalog
import Iroha.Isi.Governance.CitizenReferenda
import Iroha.Isi.Governance.LockCatalog

/-! Success witnesses of the public governance instructions: citizenship bonds, plain ballots and
conviction updates, slashing and restitution of a conviction lock. Referendum 7 is a plain referendum
open from height 50 to 200 whose policy bonds asset 1 into escrow 91 and slashes into account 92; the
asset family admits every movement without maintenance charge (`kernel`). -/

namespace Iroha.Isi.Witness.GovernancePublic
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Public

def alice : AccountId := ⟨1⟩
def bondEscrow : AccountId := ⟨91⟩
def receiver : AccountId := ⟨92⟩
def citizenEscrow : AccountId := ⟨90⟩
def asset : AssetDefId := ⟨1⟩

/-- Asset 1 with scale 28: a quantity is its own unit count. -/
def policy : Policy := ⟨asset, 28, bondEscrow, receiver, 10, 5, 4, 1, 1, 2⟩

def referendum (s : Public.Status) : Referendum := ⟨true, some policy, none, s, 50, 200⟩

def kernel : Kernel Unit := ⟨fun p _ _ _ _ src dst _ => some ⟨src, dst, [], p⟩⟩

def names : Names := ⟨fun _ => true, fun _ => none⟩

def custody : Custody := ⟨true, asset, bondEscrow, receiver⟩

def lock (amount slashed expiry duration : Nat) : Lock :=
  ⟨alice, amount, slashed, expiry, 1, duration, custody⟩

def key (a : AccountId) : AssetKey := ⟨a, asset, .global⟩

def ledger : Ledger :=
  ⟨fun _ => some ⟨some 28⟩,
   fun k => if k = key alice then some 500 else if k = key bondEscrow then some 300
     else if k = key receiver then some 50 else if k = key citizenEscrow then some 400 else none,
   fun _ => 0, fun _ => true⟩

def authz : Authz :=
  ⟨fun a => if a = alice then [canSubmitBallot 7, canSlash 7, canRestitute 7] else [],
   fun _ => [], fun _ => none⟩

def state : State Unit where
  height := 100
  genesis := false
  cfg := { citizenAsset := asset, citizenEscrow, bondAmount := 100, plainEnabled := true
           maxCitizens := 10 }
  citizens := [(alice, ⟨150, 10⟩)]
  retained := fun _ => false
  locks := []
  referenda := fun r => if r = 7 then some (referendum .proposed) else none
  slashes := fun _ => none
  sorafsActive := some false
  sorafsProposals := fun _ => false
  typedRows := fun _ => none
  inTrigger := false
  signed := false
  entry := none
  fastpq := true
  pol := ()

def w (s : State Unit) : World (State Unit) := ⟨ledger, authz, s⟩

/-- Alice bonds 150 (at least the 100 required) into the citizenship escrow. -/
theorem register_succeeds :
    (RegisterCitizen.exec kernel alice alice 150).succeeds (w { state with citizens := [] }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::RegisterCitizen" := register_succeeds

/-- Alice, bonded and without ballots, takes her bond back. -/
theorem unregister_succeeds : (UnregisterCitizen.exec kernel alice alice).succeeds (w state) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::UnregisterCitizen" := unregister_succeeds

/-- A first ballot of 50 for 100 blocks, direction 1, locks the bond for the rest of the window. -/
theorem cast_succeeds :
    (CastPlainBallot.exec kernel names alice ⟨7, alice, 50, 100, 1, 0⟩).succeeds (w state) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::CastPlainBallot" := cast_succeeds

/-- An existing position of 50 over 50 blocks is raised to 80 over 100 blocks. -/
theorem update_succeeds :
    (UpdatePlainConviction.exec kernel names alice ⟨7, alice, 80, 100, 1, 0⟩).succeeds
      (w { state with locks := [((7, alice), lock 50 0 150 50)]
                      referenda := fun r => if r = 7 then some (referendum .open) else none }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::UpdatePlainConviction" := update_succeeds

/-- A root with the addition, a notice of 50 blocks and windows up to 200 blocks. -/
def selected : State Unit :=
  { state with selected := true
               cfg := { state.cfg with delay := 50, span := 200, voting := some policy } }

/-- The referendum 7 of the citizen table. -/
def citizenRow : RefId → Option CitizenRow := fun r =>
  if r = 7 then some ⟨alice, ['L', 'i', 'g', 'h', 't', 's'], ['O', 'n', '?'], none, 0⟩ else none

/-- Referendum 8 for heights 150 to 199, with a question of two lines. -/
def draft : CreateCitizenReferendum.Draft :=
  ⟨8, ['L', 'i', 'g', 'h', 't', 's'], ['O', 'n', '?', '\n', 'O', 'f', 'f', '?'], none, 150, 199⟩

/-- Alice, a citizen without an open referendum, creates referendum 8. -/
theorem create_succeeds :
    (CreateCitizenReferendum.exec names alice draft).succeeds (w selected) = true := by
  decide +kernel
witness "iroha.governance.citizen_referendum.create.v1" := create_succeeds

/-- A pair of distinct protocol roles succeeds, while a repeated role or a controller fails. -/
theorem keyless_creation_checks :
    let withRoles := fun r ok => { selected with
      keylessRoles := some (⟨100⟩, ⟨r⟩), protocolRole := fun _ => ok }
    (CreateCitizenReferendum.exec names alice draft).succeeds (w (withRoles 101 true)) = true ∧
    (CreateCitizenReferendum.exec names alice draft).succeeds (w (withRoles 100 true)) = false ∧
    (CreateCitizenReferendum.exec names alice draft).succeeds (w (withRoles 101 false)) = false := by
  decide +kernel

/-- The old asset and the citizenship asset have different scales. Only the selected
definition has to exist, and a missing fixed scale on that definition refuses creation. -/
theorem selected_denomination :
    let template := { policy with minimumBond := 10 ^ 28 }
    let original := { selected with
      cfg := { selected.cfg with citizenAsset := ⟨2⟩, voting := some template } }
    let keyless := { original with
      keylessRoles := some (⟨100⟩, ⟨101⟩), protocolRole := fun _ => true }
    let defs := fun (old citizen : Option NumericSpec) =>
      { ledger with spec := fun id => if id = asset then old else if id = ⟨2⟩ then citizen else none }
    let old : Option NumericSpec := some ⟨some 6⟩
    let citizen : Option NumericSpec := some ⟨some 9⟩
    let succeeds := fun s l => (CreateCitizenReferendum.exec names alice draft).succeeds
      { w s with ledger := l }
    CreateCitizenReferendum.frozen (defs old citizen) original = some { template with scale := 6 } ∧
    CreateCitizenReferendum.frozen (defs old citizen) keyless =
      some { template with asset := ⟨2⟩, scale := 9, bondEscrow := ⟨100⟩, slashReceiver := ⟨101⟩ } ∧
    succeeds keyless (defs none citizen) = true ∧
    succeeds original (defs none citizen) = false ∧
    succeeds original (defs old none) = true ∧
    succeeds keyless (defs old none) = false ∧
    succeeds keyless (defs old (some ⟨none⟩)) = false := by
  decide +kernel

/-- Each rule alone refuses the same creation: a start one block early or beyond the span, a window
one block short or one block long, a title of two lines, a hidden direction change, a padded title,
an empty question, an oversized title of 54 three-byte characters, and a used selector. -/
theorem create_refusals :
    ∀ d ∈ [{ draft with hStart := 149 }, { draft with hStart := 301, hEnd := 350 },
        { draft with hEnd := 198 }, { draft with hEnd := 350 },
        { draft with title := ['a', '\n', 'b'] }, { draft with question := ['a', '\u202e', 'b'] },
        { draft with title := [' ', 'a'] }, { draft with question := [] },
        { draft with title := List.replicate 54 '灯' }, { draft with rid := 7 }],
      (CreateCitizenReferendum.exec names alice d).succeeds (w selected) = false := by
  decide +kernel

/-- So does each fact outside the instruction: a root without the addition, a selector shaped like a
typed fingerprint, no citizenship, and an unfinished earlier referendum of the same proposer. -/
theorem create_context_refusals :
    (CreateCitizenReferendum.exec names alice draft).succeeds (w { selected with selected := false }) = false ∧
    (CreateCitizenReferendum.exec ⟨fun _ => true, some⟩ alice draft).succeeds (w selected) = false ∧
    (CreateCitizenReferendum.exec names alice draft).succeeds (w { selected with citizens := [] }) = false ∧
    (CreateCitizenReferendum.exec names alice draft).succeeds
      (w { selected with proposers := fun _ => some 7 }) = false := by
  decide +kernel

/-- Alice keeps her bond while her own referendum 7 runs, also with no ballot in it, and gets it back
after the last voting height. -/
theorem unregister_waits :
    (UnregisterCitizen.exec kernel alice alice).succeeds
      (w { selected with proposers := fun _ => some 7 }) = false ∧
    (UnregisterCitizen.exec kernel alice alice).succeeds
      (w { selected with proposers := fun _ => some 7, height := 200 }) = false ∧
    (UnregisterCitizen.exec kernel alice alice).succeeds
      (w { selected with proposers := fun _ => some 7, height := 201 }) = true := by
  decide +kernel

/-- The first ballot again, in a citizen referendum and by a citizen without any permission. -/
theorem citizen_cast_succeeds :
    (CitizenCast.exec kernel names alice ⟨7, alice, 50, 100, 1, 0⟩).succeeds
      ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩,
        { selected with citizenRows := citizenRow }⟩ = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::CastPlainBallot" / "citizen" := citizen_cast_succeeds

/-- The same raise as above, in a citizen referendum. -/
theorem citizen_update_succeeds :
    (CitizenUpdate.exec kernel names alice ⟨7, alice, 80, 100, 1, 0⟩).succeeds
      ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩,
        { selected with citizenRows := citizenRow
                        locks := [((7, alice), lock 50 0 150 50)]
                        referenda := fun r => if r = 7 then some (referendum .open) else none }⟩ =
      true := by
  decide +kernel
witness "iroha.instruction.v1::governance::UpdatePlainConviction" / "citizen" := citizen_update_succeeds

/-- The fault that the single list of ballots removed. The rejection tail once had a list without the
conviction update, so a signed update stopped the block. With the one list the tail reserves the
penalty of alice's lock for all three kinds of ballot, and nothing where she has no lock. -/
theorem update_is_a_ballot :
    let s : State Unit := { state with locks := [((7, alice), lock 50 0 150 50)] }
    let b : Ballot := ⟨7, alice, 80, 100, 1, 0⟩
    let former : Direct → Option RefId := fun
      | .update _ => none
      | i => i.selector
    bound (.instructions [.update b]) = .ok (some (.update b)) ∧
      tailWith former s alice (some (.update b)) = .fault ∧
      (∀ i ∈ [Direct.cast b, .update b, .zk 7], tail s alice (some i) = .reserve custody) ∧
      tail state alice (some (.update b)) = .clear := by
  refine ⟨rfl, ?_⟩
  decide +kernel

/-- One block more than the longest lock is refused in a citizen referendum, for a first ballot and
for a raise, and accepted elsewhere. Here the window decides: a ballot in its first block needs 150
blocks, and full conviction needs 15. -/
theorem longest_lock :
    let s : State Unit := { selected with citizenRows := citizenRow }
    let held : State Unit → State Unit := fun s =>
      { s with locks := [((7, alice), lock 50 0 150 50)]
               referenda := fun r => if r = 7 then some (referendum .open) else none }
    longestIn (referendum .open) policy = 150 ∧ policy.fullConviction = 15 ∧
      (CitizenCast.exec kernel names alice ⟨7, alice, 50, 150, 1, 0⟩).succeeds (w s) = true ∧
      (CitizenCast.exec kernel names alice ⟨7, alice, 50, 151, 1, 0⟩).succeeds (w s) = false ∧
      (CitizenCast.exec kernel names alice ⟨7, alice, 50, 151, 1, 0⟩).succeeds (w state) = true ∧
      (CitizenUpdate.exec kernel names alice ⟨7, alice, 80, 150, 1, 0⟩).succeeds (w (held s)) =
        true ∧
      (CitizenUpdate.exec kernel names alice ⟨7, alice, 80, 151, 1, 0⟩).succeeds (w (held s)) =
        false ∧
      (CitizenUpdate.exec kernel names alice ⟨7, alice, 80, 151, 1, 0⟩).succeeds (w (held state)) =
        true := by
  decide +kernel

/-- The minimum read for block 100 is accepted in block 101 and in the last block of the window too.
An earlier wording of the rule took the limit from the current height. There the only duration legal
in block 100 was refused in block 101. -/
theorem a_read_minimum_lasts :
    let s : Nat → State Unit := fun h => { selected with height := h, citizenRows := citizenRow }
    let earlier : Nat → Nat := fun h => max policy.fullConviction (shortestLock policy 200 h none)
    shortestLock policy 200 100 none = 100 ∧ earlier 100 = 100 ∧ earlier 101 = 99 ∧
      ∀ h ∈ [100, 101, 200],
        (CitizenCast.exec kernel names alice ⟨7, alice, 50, 100, 1, 0⟩).succeeds (w (s h)) = true := by
  decide +kernel

/-- In a short window full conviction decides, and a longer lock adds no weight. -/
theorem full_conviction_decides :
    longestIn { referendum .open with hStart := 190 } policy = 15 ∧
      policy.weight 50 15 = some 28 ∧ policy.weight 50 1000 = some 28 ∧
      policy.weight 50 14 = some 21 := by
  decide +kernel

/-- 20 of alice's locked 50 are slashed to the receiver. -/
theorem slash_succeeds :
    (SlashGovernanceLock.exec kernel names alice 7 alice 20 1).succeeds
      (w { state with locks := [((7, alice), lock 50 0 150 50)] }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::SlashGovernanceLock" := slash_succeeds

/-- 10 of the 20 slashed units are restituted. -/
theorem restitute_succeeds :
    (RestituteGovernanceLock.exec kernel names alice 7 alice 10 2).succeeds
      (w { state with locks := [((7, alice), lock 30 20 150 50)]
                      slashes := fun x => if x = (7, alice) then some ⟨20, 0, 1, 90⟩ else none }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::RestituteGovernanceLock" := restitute_succeeds

end Iroha.Isi.Witness.GovernancePublic
