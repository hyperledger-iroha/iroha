import Iroha.Isi.SorafsMarket.Book.Match

/-! # SoraFS orderbook: maintenance -/

namespace Iroha.Isi.SorafsMarket.Book

structure MaintainArgs where
  items : Nat
  digest : Nat
  revision : Nat

/-- The ask's provider may no longer advertise. -/
def Rec.revokedBy (r : Rec) (s : State) : Bool :=
  r.req.side == .ask && r.provider.any (fun p => !s.eligible p r.req.owner)

def Rec.retire (r : Rec) (s : State) (now : Nat) : Rec :=
  { r with updated := now, status := if r.revokedBy s then .revoked else .expired }

def Status.retire (c : Status) (r : Rec) (s : State) : Option Status := do
  let c ← c.leave r.status
  if r.revokedBy s then (addMax u64Max c.revoked 1).map (fun n => { c with revoked := n })
  else (addMax u64Max c.expired 1).map (fun n => { c with expired := n })

/-- Expired and revoked orders in key order, up to the item budget. -/
def sweepOrders (s : State) (now : Nat) : Nat → Status → List Rec → Option (List Rec × Status × Nat)
  | 0, c, _ => some ([], c, 0)
  | n, c, [] => some ([], c, n)
  | n + 1, c, r :: t =>
    if r.revokedBy s || decide (r.req.expiry ≤ now) then do
      let c' ← c.retire r s
      let x ← sweepOrders s now n c' t
      some (r.retire s now :: x.1, x.2.1, x.2.2)
    else sweepOrders s now (n + 1) c t

/-- Custody of an expired channel is an active exact refund. -/
def State.channelBacked (s : State) (c : Channel) : Bool :=
  s.channelMarks.contains (s.op.channelEscrow c.id) &&
  (s.locks.get (s.op.channelEscrow c.id)).any (fun r => r.id == s.op.channelEscrow c.id &&
    r.asset == s.feeAsset && r.seller == c.buyer && r.buyer == some c.seller &&
    r.release == some c.settler && r.amount == c.xor0 && decide (c.expires * 1000 ≤ u64Max) &&
    r.expires == some (c.expires * 1000) && r.status == .locked && r.closed.isNone &&
    r.remaining == c.xor)

def Channel.expire (c : Channel) (now : Nat) : Channel :=
  { c with status := .expired, xor := 0, fee := 0, updated := now }

/-- Expired open channels in key order; every stored channel must decode on the way. -/
def sweepChannels (s : State) (now : Nat) : Nat → Status → List (Nat × Channel) →
    Option (List Channel × Status)
  | 0, c, _ => some ([], c)
  | _, c, [] => some ([], c)
  | n + 1, c, (id, _) :: t => do
    let ch ← s.channel id
    if ch.status == .open_ && decide (ch.expires ≤ now) then do
      chk (s.channelBacked ch)
      let k ← subNat c.openChannels 1
      let x ← sweepChannels s now n { c with openChannels := k } t
      some (ch.expire now :: x.1, x.2)
    else sweepChannels s now (n + 1) c t

structure Swept where
  orders : List Rec
  channels : List Channel
  status : Status
  deriving DecidableEq

def Swept.empty (x : Swept) : Bool := x.orders.isEmpty && x.channels.isEmpty

def MaintainArgs.plan (x : MaintainArgs) (b : Block) (s : State) : Option Swept := do
  let c ← s.live b.now
  chk (x.revision == c.revision)
  let os ← s.loaded
  let r ← sweepOrders s b.now x.items c os
  let q ← sweepChannels s b.now r.2.2 r.2.1
    (s.channels.mergeSort (fun y z => decide (y.1 ≤ z.1)))
  some ⟨r.1, q.1, q.2⟩

def eachExpired (K : Kernel) (b : Block) : List Rec → Prog State Unit
  | [] => pure ()
  | r :: t => do closeBid K b r .expired false; eachExpired K b t

def eachChannel (K : Kernel) (b : Block) (o : Opaque) : List Channel → Prog State Unit
  | [] => pure ()
  | c :: t => do closeLock K b (o.channelEscrow c.id) false .expired; eachChannel K b o t

def Swept.state (x : Swept) (c : Status) (s : State) : State :=
  { s with
    orders := putAll s.orders (·.req.id) x.orders
    channels := putAll s.channels (·.id) x.channels
    status := some c }

def Swept.events (x : Swept) (rev : Nat) (a : AccountId) : List Event :=
  (x.orders.filter (·.status == .expired)).map (fun r =>
    { event .expired rev a with order := some r.req.id }) ++
  (x.orders.filter (·.status == .revoked)).map (fun r =>
    { event .revoked rev a with order := some r.req.id, provider := r.provider }) ++
  x.channels.map (fun c => { event .channelExpired rev a with
    trade := some c.trade, channel := some c.id, provider := some c.provider })

/-- Refunds, records and events of a non-empty sweep. -/
def settleSweep (K : Kernel) (b : Block) (a : AccountId) (x : Swept) : Prog State Unit := do
  let n ← expect (addMax u64Max x.status.revision 1) .arithmetic
  let w ← view
  eachExpired K b (x.orders.filter (·.status == .expired))
  eachChannel K b w.fam.op x.channels
  let m ← view
  let s ← expect ((x.state { x.status with revision := n, updated := b.now } m.fam).emits b
    (x.events n a)) .policy
  setFam s

def Maintain.exec (K : Kernel) (b : Block) (a : AccountId) (x : MaintainArgs) :
    Prog State Unit := do
  require (1 ≤ x.items ∧ x.items ≤ 512) .malformed
  let w ← view
  let p ← expect (active b w.fam x.digest) .policy
  require (a == p.policy.matcher) .unauthorized
  let r ← expect (x.plan b w.fam) .policy
  if r.empty then pure () else settleSweep K b a r

def Maintain.Done (K : Kernel) (b : Block) (a : AccountId) (r : Swept) (w w' : World State) : Prop :=
  if r.empty = true then w' = w else (settleSweep K b a r).run w = .ok ((), w')

theorem Maintain.ok_iff (K b a x w w') : (Maintain.exec K b a x).run w = .ok ((), w') ↔
    (1 ≤ x.items ∧ x.items ≤ 512) ∧
    ∃ p, active b w.fam x.digest = some p ∧ a = p.policy.matcher ∧
    ∃ r, x.plan b w.fam = some r ∧ Maintain.Done K b a r w w' := by
  isi_ok [Maintain.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => exists_congr fun p =>
    and_congr_right fun _ => and_congr_right fun _ => exists_congr fun r =>
    and_congr_right fun _ => ?_
  unfold Maintain.Done
  by_cases h : r.empty = true
  · simp only [h, if_true, pure_ok_iff, true_and]
  · rw [if_neg h, if_neg h]

theorem eachExpired_within {K b} : ∀ {rs}, (eachExpired K b rs).Within Effects.transfers
  | [] => Prog.Within.pure _
  | _ :: _ => Prog.Within.bind closeBid_within (fun _ => eachExpired_within)

theorem eachChannel_within {K b o} : ∀ {cs}, (eachChannel K b o cs).Within Effects.transfers
  | [] => Prog.Within.pure _
  | _ :: _ => Prog.Within.bind closeLock_within (fun _ => eachChannel_within)

theorem Maintain.within (K b a x) : (Maintain.exec K b a x).Within Effects.transfers := by
  unfold Maintain.exec settleSweep; effects [eachExpired_within, eachChannel_within]

theorem Maintain.conserves {K b a x w w'} (h : (Maintain.exec K b a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Maintain.within K b a x).supply_eq rfl rfl rfl h

theorem Maintain.authority {K b a x w w'} (h : (Maintain.exec K b a x).run w = .ok ((), w')) :
    ∃ p, active b w.fam x.digest = some p ∧ a = p.policy.matcher := by
  obtain ⟨_, p, hp, ha, _⟩ := (Maintain.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

/-- Deadline discipline: only orders that expired or lost their provider are retired, with the same
request and remainder. -/
theorem sweepOrders_spec {s now} : ∀ {n c os x}, sweepOrders s now n c os = some x →
    ∀ r ∈ x.1, ∃ r0 ∈ os, r = r0.retire s now ∧ (r0.revokedBy s = true ∨ r0.req.expiry ≤ now)
  | 0, c, os, x, h => by cases os <;> (cases h; intro r hr; cases hr)
  | n + 1, c, [], x, h => by cases h; intro r hr; cases hr
  | n + 1, c, r0 :: t, x, h => by
    unfold sweepOrders at h
    split at h
    · rename_i hc
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
      obtain ⟨c', _, y, hy, rfl⟩ := h
      intro r hr
      rcases List.mem_cons.1 hr with rfl | hr
      · exact ⟨r0, List.mem_cons_self, rfl, by simpa using hc⟩
      · obtain ⟨q, hq, e⟩ := sweepOrders_spec hy r hr
        exact ⟨q, List.mem_cons_of_mem _ hq, e⟩
    · intro r hr
      obtain ⟨q, hq, e⟩ := sweepOrders_spec h r hr
      exact ⟨q, List.mem_cons_of_mem _ hq, e⟩

theorem Maintain.discipline {K b a x w w'} (h : (Maintain.exec K b a x).run w = .ok ((), w')) :
    ∃ r os, x.plan b w.fam = some r ∧ w.fam.loaded = some os ∧
      ∀ q ∈ r.orders, ∃ r0 ∈ os, q = r0.retire w.fam b.now ∧
        (r0.revokedBy w.fam = true ∨ r0.req.expiry ≤ b.now) := by
  obtain ⟨_, p, _, _, r, hr, _⟩ := (Maintain.ok_iff ..).1 h
  have hr' := hr
  simp only [MaintainArgs.plan, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hr'
  obtain ⟨c, _, _, _, os, hos, y, hy, z, _, rfl⟩ := hr'
  exact ⟨_, os, hr, hos, sweepOrders_spec hy⟩

isi "iroha.instruction.v1::sorafs::MatchSorafsOrderbook" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for MatchSorafsOrderbook",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn load_active_orders(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn best_crossing_pair_with_work(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn validate_active_order_bindings(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn validate_fill_custody(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn transition_filled_order(",
    "crates/sorafs_manifest/src/orderbook.rs::pub fn match_orders_v1(",
    "crates/sorafs_manifest/src/orderbook.rs::pub fn trade_escrow_requirement_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn partition_orderbook_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn close_filled_orderbook_order_asset_lock("]
  model := Match.exec
  characterization := [Match.ok_iff]
  effects := [Match.within]
  authority := [Match.authority]
  conservation := [Match.conserves]
  invariant := [Match.no_overfill]

isi "iroha.instruction.v1::sorafs::MaintainSorafsOrderbook" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for MaintainSorafsOrderbook",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn read_channel(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn expire_orderbook_order_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn expire_orderbook_channel_asset_lock("]
  model := Maintain.exec
  characterization := [Maintain.ok_iff]
  effects := [Maintain.within]
  authority := [Maintain.authority]
  conservation := [Maintain.conserves]
  invariant := [Maintain.discipline]

end Iroha.Isi.SorafsMarket.Book
