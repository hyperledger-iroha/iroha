import Iroha.Isi.SorafsMarket.Book.Submit

/-! # SoraFS orderbook: cancellation -/

namespace Iroha.Isi.SorafsMarket.Book

inductive Reason where | owner | expired | governance
  deriving DecidableEq, Repr

structure CancelArgs where
  cancel : Cancel
  reason : Reason
  digest : Nat

/-- Counters without one active order in this status. -/
def Status.leave (c : Status) (st : OStatus) : Option Status :=
  match st with
  | .open_ => (subNat c.open_ 1).map (fun n => { c with open_ := n })
  | .partial_ => (subNat c.partial_ 1).map (fun n => { c with partial_ := n })
  | _ => none

def Status.cancel (c : Status) (st : OStatus) (now : Nat) : Option Status := do
  let c ← c.leave st
  let n ← addMax u64Max c.cancelled 1
  let r ← addMax u64Max c.revision 1
  some { c with cancelled := n, revision := r, updated := now }

def reasonOk (z : Authz) (a : AccountId) : Reason → Bool
  | .owner => true
  | .expired => false
  | .governance => z.holds a prices

/-- Close the custody of a bid: validate the exact binding, then refund. -/
def closeBid (K : Kernel) (b : Block) (r : Rec) (c : Close) (drawn : Bool) : Prog State Unit :=
  match r.bid with
  | none => pure ()
  | some bd => do
    require (r.req.expiry * 1000 ≤ u64Max) .arithmetic
    let w ← view
    let _ ← expect (w.fam.bound w.ledger bd r.req.owner (r.req.expiry * 1000) drawn) .policy
    closeLock K b bd.escrow true c

theorem closeBid_within {K b r c d} : (closeBid K b r c d).Within Effects.transfers := by
  unfold closeBid; effects [closeLock_within]

def CancelArgs.record (x : CancelArgs) (b : Block) (p : PolicyRec) (r : Rec) : Rec :=
  { r with status := .cancelled, updated := b.now,
           cancel := some { x.cancel with at_ := b.now, policy := p.digest } }

def CancelArgs.state (x : CancelArgs) (b : Block) (a : AccountId) (p : PolicyRec) (r : Rec)
    (c : Status) (s : State) : State :=
  { s with
    nonces := s.nonces.put a x.cancel.nonce
    orders := s.orders.put x.cancel.order (x.record b p r)
    status := some c }

def CancelOrder.exec (K : Kernel) (b : Block) (a : AccountId) (x : CancelArgs) :
    Prog State Unit := do
  let w ← view
  require (x.cancel.order != 0 && x.cancel.nonce != 0 && w.fam.op.cancelSigned a x.cancel.order x.cancel.nonce)
    .verification
  let p ← expect (active b w.fam x.digest) .policy
  let r ← expect (w.fam.order x.cancel.order) .notFound
  require (r.req.owner == a) .unauthorized
  require r.active .policy
  require (w.fam.nonceOk a x.cancel.nonce) .policy
  require (reasonOk w.authz a x.reason) .unauthorized
  let c ← expect (w.fam.live b.now) .policy
  let c' ← expect (c.cancel r.status b.now) .arithmetic
  closeBid K b r .cancelled false
  let m ← view
  let s ← expect ((x.state b a p r c' m.fam).emit b
    { event .cancelled c'.revision a with order := some x.cancel.order }) .policy
  setFam s

theorem CancelOrder.ok_iff (K b a x w w') : (CancelOrder.exec K b a x).run w = .ok ((), w') ↔
    (x.cancel.order != 0) = true ∧ (x.cancel.nonce != 0) = true ∧
    w.fam.op.cancelSigned a x.cancel.order x.cancel.nonce = true ∧
    ∃ p, active b w.fam x.digest = some p ∧
    ∃ r, w.fam.order x.cancel.order = some r ∧ r.req.owner = a ∧ r.active = true ∧
    w.fam.nonceOk a x.cancel.nonce = true ∧ reasonOk w.authz a x.reason = true ∧
    ∃ c, w.fam.live b.now = some c ∧ ∃ c', c.cancel r.status b.now = some c' ∧
    ∃ m, (closeBid K b r .cancelled false).run w = .ok ((), m) ∧
    ∃ s, (x.state b a p r c' m.fam).emit b
      { event .cancelled c'.revision a with order := some x.cancel.order } = some s ∧
      w' = { m with fam := s } := by
  isi_ok [CancelOrder.exec, exists_unit]

theorem CancelOrder.within (K b a x) : (CancelOrder.exec K b a x).Within Effects.transfers := by
  unfold CancelOrder.exec; effects [closeBid_within]

theorem CancelOrder.conserves {K b a x w w'}
    (h : (CancelOrder.exec K b a x).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (CancelOrder.within K b a x).supply_eq rfl rfl rfl h

/-- Only the owner cancels, with its own signature. -/
theorem CancelOrder.authority {K b a x w w'}
    (h : (CancelOrder.exec K b a x).run w = .ok ((), w')) :
    ∃ r, w.fam.order x.cancel.order = some r ∧ r.req.owner = a ∧
      w.fam.op.cancelSigned a x.cancel.order x.cancel.nonce = true := by
  obtain ⟨_, _, hs, p, _, r, hr, ha, _⟩ := (CancelOrder.ok_iff ..).1 h
  exact ⟨r, hr, ha, hs⟩

/-- What closing a bid changes: locks, one marker and the ledger. -/
theorem closeBid_frame {K b r c d} {w w' : World State} {u : Unit}
    (h : (closeBid K b r c d).run w = .ok (u, w')) :
    w'.fam = { w.fam with locks := w'.fam.locks, orderMarks := w'.fam.orderMarks } ∧
    w'.authz = w.authz := by
  unfold closeBid at h
  split at h
  · simp only [pure_ok_iff] at h; rw [h.2]; exact ⟨rfl, rfl⟩
  · simp only [bind_ok_iff, require_ok_iff, view_ok_iff, expect_ok_iff, closeLock_ok] at h
    obtain ⟨_, _, ⟨_, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨_, rfl⟩, rr, hrr, h⟩ := h
    split at h
    · rw [h]; exact ⟨rfl, rfl⟩
    · obtain ⟨_, l, _, rfl⟩ := h; exact ⟨rfl, rfl⟩

/-- A cancelled order is terminal and the owner's nonce moves strictly forward. -/
theorem CancelOrder.terminal {K b a x w w'}
    (h : (CancelOrder.exec K b a x).run w = .ok ((), w')) :
    (∃ r, w'.fam.orders.get x.cancel.order = some r ∧ r.status = .cancelled) ∧
    w'.fam.nonces.get a = some x.cancel.nonce ∧
    (∀ n, w.fam.nonces.get a = some n → n < x.cancel.nonce) := by
  obtain ⟨_, _, _, p, _, r, _, _, _, hn, _, c, _, c', _, m, _, s, hs, rfl⟩ :=
    (CancelOrder.ok_iff ..).1 h
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  refine ⟨⟨_, Table.get_put_same _ _ _, rfl⟩, Table.get_put_same _ _ _, fun n' hn' => ?_⟩
  simp only [State.nonceOk, hn', Bool.and_eq_true, decide_eq_true_eq] at hn
  exact hn.2

isi "iroha.instruction.v1::sorafs::CancelSorafsOrderbookOrder" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for CancelSorafsOrderbookOrder",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn read_order(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn ensure_nonce_advances(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn active_status(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn cancel_orderbook_order_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn close_native_orderbook_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn validate_orderbook_order_lock_binding("]
  model := CancelOrder.exec
  characterization := [CancelOrder.ok_iff]
  effects := [CancelOrder.within]
  authority := [CancelOrder.authority]
  conservation := [CancelOrder.conserves]
  invariant := [CancelOrder.terminal]

end Iroha.Isi.SorafsMarket.Book
