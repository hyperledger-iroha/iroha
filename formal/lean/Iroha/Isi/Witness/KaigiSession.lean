import Iroha.Isi.Witness.KaigiBase
import Iroha.Isi.KaigiSession.Catalog

/-! Success witnesses of typed Kaigi calls. The base world is the one of the earlier witnesses with one
typed call, hosted by account 1, in which account 2 has a live seat and an open deposit of two units. -/

namespace Iroha.Isi.Witness.KaigiSession
open Iroha Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId)
open Iroha.Isi.Witness.Kaigi (host guest relay1 callId newId route noArtifacts kstate kauthz)

def custody : AccountId := ⟨900⟩
def coin : AssetDefId := ⟨1⟩
/-- One whole unit of the coin. -/
def unit : Nat := 10 ^ maxScale
def tariff : Tariff := ⟨coin, unit, minWindow⟩

/-- An asset kernel without fees or controls. -/
def kernel : Kernel Unit := ⟨fun _ _ _ => ([], ()), fun _ _ _ _ => true, fun _ _ _ => ()⟩

def ctxAt (now : Nat) : Ctx Unit where
  base := { Witness.Kaigi.ctx with now := now }
  instanceOf := fun _ _ _ => 5
  profileOf := fun _ => 100
  keyHash := fun k => k
  custody := custody
  voucherKeyOk := fun _ => true
  voucherOk := fun _ _ => true
  kernel := kernel

def ctx : Ctx Unit := ctxAt 100

/-- An open public call without members. -/
def call : Call where
  id := callId
  inst := 5
  host := host
  hostMediaKey := none
  hostCommitment := none
  rest := 0
  profile := 100
  limit := 8
  rate := 36000
  isPrivate := false
  authenticated := false
  route := none
  ended := false
  createdAt := 50
  endedAt := none
  epoch := 0
  pages := []
  retained := 0
  duration := 0
  gas := 0
  segments := 0
  tariff := none
  nextDeposit := 0
  openDeposits := 0

def tstate (r : Room) : State Unit where
  base := { kstate with calls := fun _ => none }
  selected := true
  calls := fun id => if id = callId then some r.call else none
  roster := fun id => if id = callId then r.pages else fun _ => []
  seats := fun id => if id = callId then r.seats else []
  deposits := fun id => if id = callId then r.deposits else []
  deps := fun a id => decide (id = callId) && r.needs a
  unfollowable := fun _ => false
  globalScoped := fun _ => true
  asset := ()

/-- The guest holds ten coins, and custody two. -/
def ledger : Ledger :=
  ⟨fun d => if d = coin then some ⟨some 2⟩ else none,
   fun k => if k = ⟨guest, coin, .global⟩ then some (10 * unit)
     else if k = ⟨custody, coin, .global⟩ then some (2 * unit) else none,
   fun _ => 12 * unit, fun a => decide (a.id ≤ 100) || a == custody⟩

def world (r : Room) : World (State Unit) := ⟨ledger, kauthz, tstate r⟩

def empty : Room := ⟨call, fun _ => [], [], []⟩

/-- The guest has a live seat. -/
def seated : Room where
  call := { call with epoch := 1, pages := [1], retained := 1 }
  pages := fun p => if p = 0 then [(guest, ⟨none, none, 1, 1⟩)] else []
  seats := [(guest, { page := some 0 })]
  deposits := []

/-- The guest has also paid two coins. -/
def paid : Room :=
  { seated with
    call := { seated.call with tariff := some tariff, nextDeposit := 1, openDeposits := 1 }
    deposits := [(guest, ⟨0, 7, 2 * unit, 0, 0, 0, some 50, none⟩)] }

/-- The call has ended with the deposit still open. -/
def over : Room :=
  { paid with
    call := { paid.call with ended := true, endedAt := some 90, epoch := 2, pages := [] }
    pages := fun _ => []
    deposits := [(guest, ⟨0, 7, 2 * unit, 0, 0, 40, none, some 90⟩)] }

theorem create_succeeds : (create ctx host ⟨newId, host, none, some 8, false, none, 0, false, 0, noArtifacts⟩).succeeds
    (world empty) = true := by decide +kernel
witness "iroha.instruction.v1::kaigi::CreateKaigi" / "typed" := create_succeeds

theorem join_succeeds : (join ctx guest ⟨callId, guest, noArtifacts⟩).succeeds (world empty) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::JoinKaigi" / "typed" := join_succeeds

theorem leave_succeeds : (leave ctx guest ⟨callId, guest, noArtifacts⟩).succeeds (world seated) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::LeaveKaigi" / "typed" := leave_succeeds

-- The host removes the guest, whose deposit stays open.
example : (leave ctx host ⟨callId, guest, noArtifacts⟩).succeeds (world paid) = true := by decide +kernel

theorem end_succeeds : (endCall ctx host ⟨callId, none, noArtifacts⟩).succeeds (world paid) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::EndKaigi" / "typed" := end_succeeds

theorem usage_succeeds : (recordUsage ctx host ⟨callId, 5, 3, none, none⟩).succeeds (world seated) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::RecordKaigiUsage" / "typed" := usage_succeeds

theorem route_succeeds : (setRoute ctx host callId (some route)).succeeds (world seated) = true := by
  decide +kernel
witness "iroha.instruction.v1::kaigi::SetKaigiRelayManifest" / "typed" := route_succeeds

theorem health_succeeds : (reportHealth ctx host ⟨callId, relay1, 1, 90, 0, 0⟩).succeeds
    (world { seated with call := { seated.call with route := some route } }) = true := by decide +kernel
witness "iroha.instruction.v1::kaigi::ReportKaigiRelayHealth" / "typed" := health_succeeds

theorem mediaKey_succeeds : (setMediaKey ctx guest callId (some 9)).succeeds (world seated) = true ∧
    (setMediaKey ctx host callId (some 9)).succeeds (world seated) = true := by decide +kernel
witness "iroha.kaigi.media_key.set.v1" := mediaKey_succeeds

theorem tariff_succeeds : (setTariff ctx host callId tariff).succeeds (world seated) = true := by
  decide +kernel
witness "iroha.kaigi.tariff.set.v1" := tariff_succeeds

theorem fund_succeeds : (fund ctx guest ⟨callId, 5, tariff, 7, unit⟩).succeeds
      (world { seated with call := { seated.call with tariff := some tariff } }) = true ∧
    (fund ctx guest ⟨callId, 5, tariff, 7, unit⟩).succeeds (world paid) = true := by decide +kernel
witness "iroha.kaigi.usage.fund.v1" := fund_succeeds

/-- One minute was acknowledged and metered. -/
def voucher : Voucher := ⟨1, 5, guest, 0, 60000, 0⟩

theorem claim_succeeds : (claim (ctxAt 60050) guest callId voucher).succeeds (world paid) = true := by
  decide +kernel
witness "iroha.kaigi.usage.claim.v1" := claim_succeeds

theorem refund_succeeds : (refund (ctxAt (90 + minWindow)) guest callId guest).succeeds (world over) = true := by
  decide +kernel
witness "iroha.kaigi.usage.refund.v1" := refund_succeeds

theorem prune_succeeds : (prune (ctxAt (90 + retention)) guest callId).succeeds
    (world { over with call := { over.call with openDeposits := 0 }, deposits := [] }) = true := by
  decide +kernel
witness "iroha.kaigi.prune.v1" := prune_succeeds

/-- Balance of an account in the coin. -/
def coins (w : World (State Unit)) (a : AccountId) : Nat := w.ledger.amount ⟨a, coin, .global⟩

/-- The run, or the world as it was. -/
def after (p : Prog (State Unit) Unit) (w : World (State Unit)) : World (State Unit) :=
  match p.run w with
  | .ok (_, v) => v
  | .error _ => w

-- One minute of service costs one coin. The same voucher again pays nothing.
example : let w := after (claim (ctxAt 60050) guest callId voucher) (world paid)
    coins w host = unit ∧ coins w custody = unit ∧
      coins (after (claim (ctxAt 60050) guest callId voucher) w) host = unit := by decide +kernel

-- The host returns what is left at once. Anyone else has to wait for the claim time.
example : let w := after (claim (ctxAt 60050) guest callId voucher) (world paid)
    coins (after (refund (ctxAt 60060) host callId guest) w) guest = 11 * unit ∧
      (refund (ctxAt 60060) guest callId guest).succeeds w = false := by decide +kernel

-- A member whom the host removed from a public room cannot come back until the ban is lifted.
example : let w := after (leave ctx host ⟨callId, guest, noArtifacts⟩) (world paid)
    (join ctx guest ⟨callId, guest, noArtifacts⟩).succeeds w = false ∧
      (join ctx guest ⟨callId, guest, noArtifacts⟩).succeeds
        (after (join ctx host ⟨callId, guest, noArtifacts⟩) w) = true := by decide +kernel

-- Nobody removes a row before the retention time, nor a call with an open deposit.
example : (prune (ctxAt (89 + retention)) guest callId).succeeds
      (world { over with call := { over.call with openDeposits := 0 }, deposits := [] }) = false ∧
    let w := after (prune (ctxAt (90 + retention)) guest callId) (world over)
    (w.fam.seats callId).length = 0 ∧ (w.fam.calls callId).isSome = true ∧
      (prune (ctxAt (90 + retention)) guest callId).succeeds w = false := by decide +kernel

end Iroha.Isi.Witness.KaigiSession
