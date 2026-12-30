import Iroha.Isi.SorafsMarket.Replication.Types
import Iroha.Isi.SorafsMarket.Book.Receipt
import Iroha.Isi.SorafsPin.Reliability

/-!
# SoraFS reliability selection — reassignment, recovery and acknowledged delivery

Only the governed successor uses these guards. The original transaction verifier, policy
digest, payload decoder and metadata shape are abstract inputs. This models accepted
transitions on the existing records. It does not give a new authority to a relayer.
-/

namespace Iroha.Isi.SorafsMarket.Reliability

open Replication
open Iroha.Isi.SorafsPin.Reliability (Candidate admitted independent Placement)

def stored (r : Rec) (c : Completion) : Prop :=
  0 < c.revision ∧ c.revision ≤ r.revision ∧
  ∃ a ∈ r.order.assigns, a.provider = c.provider

/-- The metadata contains only the canonical marker for the new automatic revision. -/
def revised (r : Rec) (slots : List Assign) (mark : List (List UInt8 × List UInt8)) : Rec :=
  { r with revision := r.revision + 1, order := { r.order with assigns := slots, metadata := mark } }

structure Replacement (r : Rec) (expected now retention : Nat) (newSlots : List Assign)
    (candidates : List Candidate) (authorised : Bool) : Prop where
  permission : authorised = true
  window : r.issued ≤ now ∧ now ≤ r.deadline
  pending : r.status = .pending
  compare : r.revision = expected
  room : expected + 1 ≤ u64Max
  changed : newSlots ≠ r.order.assigns
  size : newSlots.length = r.order.assigns.length
  sorted : sortedAssigns newSlots = true
  history : ∀ c ∈ r.done, stored r c
  retained : ∀ c ∈ r.done, ∃ a ∈ newSlots, a.provider = c.provider
  placed : Placement retention candidates
  exactProviders : (newSlots.map Assign.provider).Perm (candidates.map Candidate.provider)
  current : ∀ c ∈ candidates, (∀ a ∈ r.order.assigns, a.provider ≠ c.provider) →
    admitted c.admission c.owner now = true

theorem retained_receipts {r e now term slots providers authorised}
    (h : Replacement r e now term slots providers authorised) (mark) :
    let next := revised r slots mark
    next.revision = e + 1 ∧ next.done = r.done ∧ next.deadline = r.deadline ∧
    next.order.target = r.order.target ∧
    (∀ c ∈ next.done, stored next c ∧ c.revision < next.revision) := by
  refine ⟨by simp [revised, h.compare], rfl, rfl, rfl, ?_⟩
  intro c member
  obtain ⟨pos, le, _⟩ := h.history c member
  exact ⟨⟨pos, Nat.le_succ_of_le le, h.retained c member⟩, Nat.lt_succ_of_le le⟩

/-- New completions compare the current revision. An old signed receipt remains evidence. -/
theorem stale_cas_rejected {r e now term slots providers authorised}
    (h : Replacement r e now term slots providers authorised) (mark) :
    (revised r slots mark).revision ≠ e := by
  simp [revised, h.compare]

/-- A provider without a current admission can only keep a slot that it already had. -/
theorem unadmitted_gets_no_slot {r e now term slots providers authorised}
    (h : Replacement r e now term slots providers authorised) {c : Candidate}
    (member : c ∈ providers) (ended : admitted c.admission c.owner now = false) :
    ∃ a ∈ r.order.assigns, a.provider = c.provider := by
  apply Classical.byContradiction
  intro absent
  have := h.current c member fun a mem same => absent ⟨a, mem, same⟩
  simp [ended] at this

inductive Outcome where
  | repaired | failed | escalated
  deriving DecidableEq

structure Ticket where
  manifest : Nat
  lost : Nat
  finalized : Nat
  outcome : Outcome

/-- The ordinary order issuer must additionally prove a terminal failed-copy ticket.
The occupied list comes from the original and already active supplemental assignments. -/
structure Recovery (t : Ticket) (original fresh : Rec) (spare : Candidate)
    (occupied : List Candidate) (term now : Nat) (authorised : Bool) : Prop where
  issuer : authorised = true
  unsuccessful : t.outcome = .failed ∨ t.outcome = .escalated
  delivered : ∃ e, original.status = .completed e ∧ e ≤ t.finalized
  lost : ∃ c ∈ original.done, c.provider = t.lost
  freshId : original.id ≠ fresh.id
  manifest : t.manifest = original.manifest ∧ fresh.manifest = t.manifest
  spareOnly : fresh.order.target = 1 ∧ ∃ a, fresh.order.assigns = [a] ∧ a.provider = spare.provider
  newProvider : ∀ c ∈ original.done, c.provider ≠ spare.provider
  separate : ∀ x ∈ occupied, independent x spare
  window : t.finalized ≤ fresh.issued ∧ fresh.issued ≤ now ∧ now < fresh.deadline
  horizon : term ≤ spare.validUntil
  current : admitted spare.admission spare.owner now = true

/-- Issuing the replacement leaves the original completed record and all its signatures intact. -/
theorem original_preserved {t original fresh spare used term now granted}
    (h : Recovery t original fresh spare used term now granted)
    (orders : Table Nat Rec) (present : orders.get original.id = some original) :
    (orders.put fresh.id fresh).get original.id = some original ∧
    (orders.put fresh.id fresh).get fresh.id = some fresh ∧
    t.lost ≠ spare.provider ∧ t.finalized ≤ now := by
  obtain ⟨c, mem, e⟩ := h.lost
  exact ⟨by simp [h.freshId.symm, present], Table.get_put_same ..,
    e ▸ h.newProvider c mem, Nat.le_trans h.window.1 h.window.2.1⟩

open Book

/-- The capture hook accepts only an original, directly signed, singleton transaction
at the committed network and entrypoint. The receipt and policy digests are both bound. -/
structure BuyerAck where
  buyer : AccountId
  direct : Bool
  singleton : Bool
  networkMatches : Bool
  originalVerified : Bool
  entrypoint : Nat
  policy : Nat
  receipt : Receipt

def consumes (ack : Option BuyerAck) : Option BuyerAck × Option BuyerAck := (ack, none)

theorem one_use (ack : Option BuyerAck) : (consumes (consumes ack).2).1 = none := rfl

/-- The buyer must sign the exact receipt already authenticated by the channel provider. -/
structure Delivery (K : Kernel) (b : Block) (a : AccountId) (x : ReceiptArgs)
    (entry : Nat) (ack : BuyerAck) (w w' : World Book.State) : Prop where
  direct : ack.direct = true ∧ ack.singleton = true ∧ ack.networkMatches = true
  verified : ack.originalVerified = true ∧ ack.entrypoint = entry ∧ ack.buyer = a
  canonical : ack.policy = x.digest ∧ ack.receipt = x.receipt
  buyer : ∃ c, w.fam.channel x.receipt.channel = some c ∧ a = c.buyer ∧ c.opened ≤ x.receipt.issued
  settled : (Receipt.exec K b a x).run w = .ok ((), w')

theorem delivery_authority {K b a x entry ack w w'} (h : Delivery K b a x entry ack w w') :
    ∃ c, w.fam.channel x.receipt.channel = some c ∧
    ack.originalVerified = true ∧ ack.buyer = c.buyer ∧ ack.receipt = x.receipt ∧
    c.opened ≤ x.receipt.issued ∧ w.fam.op.receiptSigned c.seller x.receipt = true := by
  obtain ⟨c, channel, buyer, time⟩ := h.buyer
  obtain ⟨other, _, source, sig, _⟩ := Receipt.authority h.settled
  rw [channel] at source
  cases source
  exact ⟨c, channel, h.verified.1, h.verified.2.2.trans buyer, h.canonical.2, time, sig⟩

theorem delivery_conservation {K b a x entry ack w w'} (h : Delivery K b a x entry ack w w') :
    w'.ledger.supply = w.ledger.supply ∧ w.fam.receipts.get x.receipt.id = none ∧
    (w'.fam.receipts.get x.receipt.id).isSome = true :=
  ⟨Receipt.conserves h.settled, (Receipt.once h.settled).1, (Receipt.once h.settled).2.1⟩

theorem no_second_payment {K b a x entry ack w w'} (h : Delivery K b a x entry ack w w')
    (K' b' a' entry' ack' next) : ¬ Delivery K' b' a' x entry' ack' w' next := by
  intro again
  have present := (Receipt.once h.settled).2.1
  rw [(Receipt.once again.settled).1] at present
  contradiction

end Iroha.Isi.SorafsMarket.Reliability
