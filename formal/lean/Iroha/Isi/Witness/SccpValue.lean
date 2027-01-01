import Iroha.Core.Witness
import Iroha.Isi.Governance.SccpInit

/-!
# Success witnesses of the value-moving SCCP instructions

Route 1 has escrow account 100 holding 20 Taira units (`unit = 10^19` ledger units) against a
bidirectional revision 0 with liability 20 and cap 1000. The asset family admits every movement
without maintenance charge. Account 5 holds 50 units; the recipient of inbound messages is account 31.
Proof verification is the state's `event` table: proof 4 authenticates the burn of message 77, proof 5
a void of nonce 0, proof 6 a forged mint of message 78.
-/

namespace Iroha.Isi.Witness.SccpValue
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Sccp

def alice : AccountId := ⟨5⟩
def escrow : AccountId := ⟨100⟩
def xor : AssetDefId := ⟨1⟩
/-- The asset of every route but route 1. -/
def kusd : AssetDefId := ⟨2⟩

def rev0 : Rev := ⟨.bidirectional, 20, 1000, 0, false, false, false, false, 9⟩

def e : Env Unit where
  kernel := ⟨fun p _ _ _ _ src dst _ => some ⟨src, dst, [], p⟩⟩
  asset := fun n => if n = 1 then xor else kusd
  maxLeaves := 100
  messageId := fun _ nonce _ _ _ _ _ => 9000 + nonce
  classify := fun _ _ r => some (.creditable ⟨r⟩ true)
  classifyRefundSender := fun _ _ a => some (.creditable a true)
  refused := fun _ _ _ _ => none
  validRecipient := fun _ _ _ => true
  validSender := fun _ => true
  laneAmount := fun _ _ => true

def ledger : Ledger :=
  ⟨fun _ => some ⟨none⟩,
   fun k => if k = ⟨alice, xor, .global⟩ then some (50 * unit)
     else if k = ⟨escrow, xor, .global⟩ then some (20 * unit) else none,
   fun _ => 0, fun _ => true⟩

def s0 : State Unit where
  height := 100
  now := 1000
  params := some ⟨true, 1, 100, 0⟩
  degraded := 0
  routes := [(1, ⟨escrow, 0, [(0, rev0)]⟩)]
  inbound := fun _ => none
  outbound := fun _ => none
  byNonce := fun _ => none
  pendingIn := fun _ => 0
  pendingOut := fun _ => 0
  refunds := fun _ => 0
  refundShortfall := fun _ => none
  cutoff := fun _ => none
  finality := fun _ _ => ⟨50, 13, 100⟩
  pinned := fun _ => some ⟨50, 13, 100⟩
  sourceHead := fun _ _ => some ⟨51, 14, 101⟩
  checkpoint := fun _ _ _ => some ⟨50, 13, 100⟩
  exposure := fun _ => true
  latestDeadline := fun _ => 0
  clock := 1000
  grace := 60
  unlock := fun _ => none
  released := fun _ => 0
  pendingFace := fun _ => 0
  client := fun _ => ⟨1, some false, 0⟩
  frozenAt := fun _ => 0
  recon := fun _ => none
  forgedMints := fun _ => false
  leaves := 0
  fastTaira := fun _ => false
  fastDestination := fun _ => false
  event := fun n p =>
    if n = 1 ∧ p = 4 then some (.transfer 9 77)
    else if n = 1 ∧ p = 5 then some (.void 9 false 0 1 none)
    else if n = 1 ∧ p = 6 then some (.finalized 9 78 3 (some 5)) else none
  lc := 0
  learned := fun _ _ => 0
  feeSink := none
  selfClaim := false
  pol := ()

/-- The world after a step; a refused step leaves it unchanged. -/
def go (p : Prog (State Unit) Unit) (w : World (State Unit)) : World (State Unit) :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def w (s : State Unit) : World (State Unit) :=
  ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, s⟩

/-- Account 5 locks 5 Taira units for a remote recipient: liability and escrow both grow by 5. -/
theorem record_succeeds : (Record.exec e alice 1 0 5 31).succeeds (w s0) = true := by decide +kernel
witness "iroha.instruction.v1::sccp::RecordSccpMessage" := record_succeeds

/-- A decoded burn of 5 units for recipient 31, authenticated by proof 4. -/
def wire : Wire :=
  ⟨fun _ _ _ => some ⟨77, 5, 31, 32⟩, fun a r => decide (a.id = r)⟩

/-- The proven burn is recorded and released from escrow to its recipient at once. -/
theorem inbound_succeeds : (SubmitInbound.exec e wire alice 1 0 0 4).succeeds (w s0) = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::SubmitSccpInboundMessageV1" := inbound_succeeds

/-- A pending record of message 77, to be settled by anybody. -/
def pending : State Unit :=
  { s0 with inbound := fun i => if i = 77 then some ⟨1, 0, 5, 31, 32, 0, .pending .disabled⟩ else none
            pendingIn := fun k => if k = (1, 0) then 1 else 0
            pendingFace := fun k => if k = (1, 0) then 5 else 0
            unlock := fun i => if i = 77 then some 1060 else none }

theorem settle_succeeds : (Settle.exec e wire alice (.inbound 77)).succeeds (w pending) = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::SettleSccpV1" := settle_succeeds

def limits : Void.Limits := ⟨fun _ => 10, 5, fun _ => true⟩

/-- Message recorded by `record_succeeds`, then voided by the proven void (proof 5) and refunded. -/
theorem void_succeeds :
    (Void.exec e limits 1 0 5).succeeds (go (Record.exec e alice 1 0 5 31) (w s0)) = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::SubmitSccpOutboundVoidV1" := void_succeeds

/-! Policy boundaries on the same route and proof as the success witnesses above. -/

example : (Record.exec e alice 1 0 5 31).succeeds
    (w { s0 with exposure := fun _ => false }) = false := by decide +kernel

example : decideInbound e { pending with released := fun _ => 96 } ledger 77 =
    .hold .held none := by decide +kernel

/-- An attested network releases nothing before its delay, and at most a tenth of the cap after it. -/
example :
    let s := { s0 with clock := 100, released := fun _ => 4, unlock := fun _ => some 100 }
    releaseAllowed s 77 8 0 100 6 = true ∧ releaseAllowed s 77 8 0 100 7 = false ∧
    releaseAllowed { s with clock := 99 } 77 8 0 100 1 = false ∧
    releaseAllowed { s with clock := 99 } 77 1 0 100 6 = true ∧
    releaseAllowed s 77 1 0 100 96 = true := by decide +kernel

example : (SubmitInbound.exec e wire alice 1 0 0 4).succeeds
    (w { s0 with cutoff := fun _ => some 49 }) = false := by decide +kernel

example : (SubmitInbound.exec e wire alice 1 0 0 4).succeeds
    (w { s0 with checkpoint := fun _ _ _ => some ⟨50, 99, 100⟩ }) = false := by decide +kernel

/-- Two discharges must not transfer a rounding remainder from one claimant to the next. -/
example : reconPayout { s0 with recon := fun _ => some ⟨1, 0, some (1, 2), 1⟩ }
    1 0 1 1 = some (some 0) := by decide +kernel

private def shortRefund : OutRec :=
  ⟨1, 0, 0, 5, alice, 31, 1010, .voided (some .refundDeferred)⟩

private def shortPool : State Unit :=
  { s0 with
    routes := [(1, ⟨escrow, 0, [(0, { rev0 with liability := 3 })]⟩)]
    outbound := fun _ => some shortRefund
    pendingOut := fun _ => 1
    refunds := fun _ => 5
    recon := fun _ => some ⟨1, 0, some (0, 1), 0⟩
    refundShortfall := fun _ => some (3, 5) }

example : decideRefund e shortPool ledger 1 true = .release alice none 3 ∧
    (closeRefund shortPool shortRefund 3).refunds (1, 0) = 0 := by decide +kernel

example : decideRefund e { shortPool with refundShortfall := fun _ => some (0, 5) }
    ledger 1 true = .strand 0 := by decide +kernel

private def attestedRefund : OutRec := { shortRefund with network := 8 }

private def attestedPool (cap clock : Nat) : State Unit :=
  { s0 with
    clock := clock
    routes := [(8, ⟨escrow, 0, [(0, { rev0 with liability := 5, cap := cap })]⟩)]
    outbound := fun _ => some attestedRefund
    pendingOut := fun _ => 1
    refunds := fun _ => 5
    unlock := fun _ => some 100
    released := fun _ => 0 }

/-- A refund of an attested network waits for its delay and counts the whole lock. -/
example :
    decideRefund e (attestedPool 50 99) ledger 1 true = .hold .held none ∧
    decideRefund e (attestedPool 49 100) ledger 1 true = .hold .held none ∧
    decideRefund e (attestedPool 50 100) ledger 1 true = .release alice none 5 ∧
    (refundAfter 1 attestedRefund (.release alice none 5) (attestedPool 50 100)).released (8, 0) = 5 ∧
    (refundAfter 1 attestedRefund (.release alice none 5) (attestedPool 50 100)).unlock 1 = none := by
  decide +kernel

example : Void.freezes { s0 with
    routes := [(1, ⟨escrow, 0, [(0, { rev0 with activation := .inboundOnly, destinationFrozen := true })]⟩)] }
    1 0 = true := by decide +kernel

/-- A pending profile does not block drainage. A fresh observation after
activation can establish the new revision without another change to the route. -/
example :
    let s := { s0 with
      height := 99
      client := fun _ => ⟨2, some false, 100⟩
      frozenAt := fun _ => 1 }
    let drained := Void.freeze 1 0 s
    Void.freezes s 1 0 = true ∧ drained.frozenAt (1, 0) = 1 ∧
    Void.freezes drained 1 0 = false ∧ Void.freezes { drained with height := 100 } 1 0 = true ∧
    (Void.freeze 1 0 { drained with height := 100 }).frozenAt (1, 0) = 2 := by
  decide +kernel

end Iroha.Isi.Witness.SccpValue
