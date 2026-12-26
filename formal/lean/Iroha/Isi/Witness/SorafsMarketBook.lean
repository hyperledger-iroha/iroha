import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Book.SubmitFacts
import Iroha.Isi.SorafsMarket.Book.Reachable

/-! Success witnesses of the orderbook instructions: a pricing authority activates the first policy,
a buyer escrows a bid and a provider owner posts a crossing ask, the matcher matches them into a
trade with a settlement channel, and the provider's receipt settles one tenth of it. Branches from
the same worlds cancel a bid and sweep an expired bid. Amounts are `10^-28` units. -/

namespace Iroha.Isi.Witness.SorafsMarket.Book
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Book
open Iroha.Isi.Witness.SorafsPin.Custody (adv)

def pricer : AccountId := ⟨1⟩
def buyer : AccountId := ⟨10⟩
def seller : AccountId := ⟨20⟩
def treasury : AccountId := ⟨101⟩
def matcher : AccountId := ⟨200⟩
def settler : AccountId := ⟨201⟩
def xor : AssetDefId := ⟨1⟩

def K : Kernel := ⟨fun _ _ _ _ _ => true, fun _ _ _ _ => []⟩

def policy : Policy :=
  ⟨1, 1, none, 1, false, 1, 1000, 1, 100, 100, 1000000, 100000, 60, 1099511627776, 100, matcher,
    settler⟩

def op : Opaque where
  policy := fun _ => 3131
  orderId := fun a n => 1000 + a.id * 10 + n
  signed := fun _ => true
  cancelSigned := fun _ _ _ => true
  receiptSigned := fun _ _ => true
  orderEscrow := fun id => 90000 + id
  channelEscrow := fun id => 7000 + id
  custody := fun id _ => ⟨100000 + id⟩
  tradeId := fun seq _ _ _ => 600 + seq
  channelId := fun tid _ _ _ => 800 + tid

def state0 : State where
  op := op
  feeAsset := xor
  treasury := treasury
  policy := none
  status := none
  orders := []
  nonces := []
  trades := []
  channels := []
  indexes := []
  receipts := []
  events := []
  head := none
  locks := []
  orderMarks := []
  channelMarks := []
  owners := [(5, seller)]
  reserve := [(5, (seller, false))]

def ledger : Ledger where
  spec := fun d => if d = xor then some ⟨none⟩ else none
  bal := fun k => if k = ⟨buyer, xor, .global⟩ then some (10 ^ 32) else none
  supply := fun d => if d = xor then 10 ^ 32 else 0
  account := fun a => a = buyer || a = seller || a = treasury || a = settler

def authz : Authz where
  direct := fun a => if a = pricer then [prices] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at second `s`. -/
def blk (h s : Nat) : Block := ⟨h, h - 1, s * 1000⟩

theorem setPolicy_succeeds : (SetPolicy.exec (blk 10 1000) pricer policy).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsOrderbookPolicy" := setPolicy_succeeds

def world1 : World State := adv (SetPolicy.exec (blk 10 1000) pricer policy) world0

/-- Buy 10 GiB of hot storage at 1 XOR per GiB, 0.5 percent fees, valid until second 50 000. -/
def bid : Order := ⟨1101, buyer, 1, .bid, .hot, none, 10 ^ 28, 10, 10, 50, 50, 50000⟩

theorem submitBid_succeeds :
    (Submit.exec K (blk 11 1010) buyer ⟨bid, 3131⟩).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsOrderbookOrder" := submitBid_succeeds

def world2 : World State := adv (Submit.exec K (blk 11 1010) buyer ⟨bid, 3131⟩) world1

def ask : Order := ⟨1201, seller, 1, .ask, .hot, some 5, 10 ^ 28, 10, 10, 50, 50, 60000⟩

def world3 : World State := adv (Submit.exec K (blk 12 1020) seller ⟨ask, 3131⟩) world2

theorem cancel_succeeds :
    (CancelOrder.exec K (blk 12 1020) buyer ⟨⟨1101, 2, 0, 0⟩, .owner, 3131⟩).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::CancelSorafsOrderbookOrder" := cancel_succeeds

theorem maintain_succeeds :
    (Maintain.exec K (blk 12 50001) matcher ⟨10, 3131, 1⟩).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::MaintainSorafsOrderbook" := maintain_succeeds

/-! ## Matching

`List.mergeSort` is defined by well-founded recursion on the list length, so the kernel cannot
evaluate it on two orders. `State.loaded` sorts exactly the two active orders; `loaded_eq` replaces
that one sort by the explicit ordering of at most two elements, and the rest is evaluated by the
kernel. -/

def sort2 {α : Type} (le : α → α → Bool) : List α → List α
  | [a, b] => if le a b then [a, b] else [b, a]
  | l => l

theorem mergeSort_le2 {α : Type} (le : α → α → Bool) (l : List α) (h : l.length ≤ 2) :
    l.mergeSort le = sort2 le l := by
  match l, h with
  | [], _ => simp [sort2]
  | [a], _ => simp [sort2]
  | [a, b], _ =>
    simp [sort2, List.mergeSort]
    by_cases hab : le a b = true <;> simp [hab]

def sortedLoaded (s : State) : Option (List Rec) := do
  let l ← loadActive s s.orders
  chk (l.length ≤ 4096)
  some (sort2 (fun x y => decide (x.req.id ≤ y.req.id)) l)

theorem loaded_eq (s : State)
    (h : (loadActive s s.orders).all (fun l => decide (l.length ≤ 2)) = true) :
    s.loaded = sortedLoaded s := by
  unfold State.loaded sortedLoaded
  cases hl : loadActive s s.orders with
  | none => simp
  | some l =>
    rw [hl] at h
    simp only [Option.all_some, decide_eq_true_eq] at h
    simp [mergeSort_le2 _ l h]

/-- `MatchArgs.plan` with the sorted load made explicit. -/
def planS (x : MatchArgs) (b : Block) (s : State) (l : Ledger) (p : PolicyRec) :
    Option (Plan × Bool × Status × Nat) := do
  let c ← s.live b.now
  chk (x.revision == c.revision && c.scanned != x.revision)
  let rev ← addMax u64Max c.revision 1
  let os ← sortedLoaded s
  chk (c.open_ + c.partial_ == os.length)
  chk (os.all (s.backed l))
  let r ← planFills b s p rev x.fills ⟨os, c, [], []⟩
  some (r.1, r.2, c, rev)

theorem plan_eq (x : MatchArgs) (b : Block) (s : State) (l : Ledger) (p : PolicyRec)
    (h : (loadActive s s.orders).all (fun l => decide (l.length ≤ 2)) = true) :
    x.plan b s l p = planS x b s l p := by
  unfold MatchArgs.plan planS
  rw [loaded_eq s h]

def active3 : PolicyRec := ⟨policy, 3131, 1000, pricer⟩

def margs : MatchArgs := ⟨1, 3131, 2⟩

/-- The plan, as the kernel computes it (`planS` always succeeds here; see `plan_some`). -/
def theMatch : Plan × Bool × Status × Nat :=
  match planS margs (blk 13 1030) world3.fam world3.ledger active3 with
  | some r => r
  | none => (⟨[], ⟨0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1⟩, [], []⟩, false, ⟨0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1⟩, 0)

theorem plan_some : planS margs (blk 13 1030) world3.fam world3.ledger active3 = some theMatch := by
  decide +kernel

theorem settle_succeeds :
    (settlePlan K (blk 13 1030) matcher theMatch.1 theMatch.2.1 theMatch.2.2.2).succeeds world3 = true := by
  decide +kernel

theorem fills_ne : theMatch.1.fills ≠ [] := by decide +kernel

theorem match_succeeds :
    (Match.exec K (blk 13 1030) matcher margs).succeeds world3 = true := by
  obtain ⟨_, w', hs⟩ := Prog.succeeds_iff.1 settle_succeeds
  refine Prog.succeeds_iff.2 ⟨(), w', (Match.ok_iff K _ matcher margs world3 w').2 ?_⟩
  refine ⟨by decide, active3, by decide +kernel, rfl, theMatch, ?_, ?_⟩
  · rw [plan_eq _ _ _ _ _ (by decide +kernel)]; exact plan_some
  · unfold Match.Done
    rw [if_neg fills_ne]
    exact hs

witness "iroha.instruction.v1::sorafs::MatchSorafsOrderbook" := match_succeeds

/-- The world after the match: the channel, trade and custody legs exist. -/
def world4 : World State :=
  match (settlePlan K (blk 13 1030) matcher theMatch.1 theMatch.2.1 theMatch.2.2.2).run world3 with
  | .ok (_, w) => w
  | .error _ => world3

/-- Settlement of the first GiB of the 10 GiB trade: 1.01 XOR debited, 0.01 XOR of it fees. -/
def receipt : Receipt :=
  ⟨1, 1401, 601, 0, 1073741824, 1073741824, 101 * 10 ^ 26, 100 * 10 ^ 26, 10 ^ 26, 1040⟩

theorem receipt_succeeds :
    (Receipt.exec K (blk 14 1040) seller ⟨receipt, 3131⟩).succeeds world4 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RecordSorafsOrderbookSettlementReceipt" := receipt_succeeds

end Iroha.Isi.Witness.SorafsMarket.Book
