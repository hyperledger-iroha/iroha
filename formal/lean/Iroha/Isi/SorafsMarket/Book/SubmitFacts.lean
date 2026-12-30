import Iroha.Isi.SorafsMarket.Book.Submit

/-! # SoraFS orderbook: what an admission guarantees -/

namespace Iroha.Isi.SorafsMarket.Book

/-- Effect of opening the custody of a bid. -/
theorem openIf_frame {K bd o} {w w' : World State} {u : Unit}
    (h : (openIf K bd o).run w = .ok (u, w')) :
    w'.fam = { w.fam with locks := w'.fam.locks, orderMarks := w'.fam.orderMarks } ∧
    w'.authz = w.authz := by
  unfold openIf at h
  split at h
  · simp only [pure_ok_iff] at h; rw [h.2]; exact ⟨rfl, rfl⟩
  · simp only [openLock, ensureAccount, bind_ok_iff, view_ok_iff, require_ok_iff, expectNone_ok_iff,
      expect_ok_iff, pay_ok, modifyFam_ok_iff, ite_ok_iff, pure_ok_iff, ledger_ok_iff] at h
    obtain ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, _,
      ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, m, ⟨_, _, ⟨rfl, rfl⟩, hm⟩, _, _, ⟨l, _, rfl⟩, rfl⟩ := h
    rcases hm with ⟨_, _, rfl⟩ | ⟨_, l', _, rfl⟩ <;> exact ⟨rfl, rfl⟩

/-- Opening locks exactly the required amount under the order's own escrow. -/
theorem openIf_lock {K bd o} {w w' : World State} {u : Unit}
    (h : (openIf K (some bd) o).run w = .ok (u, w')) :
    w.fam.locks.get bd.escrow = none ∧ w'.fam.orderMarks = bd.escrow :: w.fam.orderMarks ∧
    w'.fam.locks.get bd.escrow = some (newLock bd o.owner (w.fam.op.custody bd.escrow bd.asset)
      (o.expiry * 1000)) := by
  simp only [openIf, openLock, ensureAccount, bind_ok_iff, view_ok_iff, require_ok_iff,
    expectNone_ok_iff, expect_ok_iff, pay_ok, modifyFam_ok_iff, ite_ok_iff, pure_ok_iff,
    ledger_ok_iff] at h
  obtain ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨hn, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, _,
    ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, m, ⟨_, _, ⟨rfl, rfl⟩, hm⟩, _, _, ⟨l, _, rfl⟩, rfl⟩ := h
  rcases hm with ⟨_, _, rfl⟩ | ⟨_, l', _, rfl⟩ <;>
    exact ⟨hn, rfl, by simp⟩

/-- An order identifier is admitted once, the nonce strictly advances, and the admission sequence is
the next one. -/
theorem Submit.once {K b a x w w'} (h : (Submit.exec K b a x).run w = .ok ((), w')) :
    w.fam.orders.get x.order.id = none ∧
    (∃ r, w'.fam.orders.get x.order.id = some r ∧ r.status = .open_ ∧ r.req = x.order ∧
      r.remaining = x.order.qty) ∧
    w'.fam.nonces.get a = some x.order.nonce ∧
    (∀ n, w.fam.nonces.get a = some n → n < x.order.nonce) := by
  obtain ⟨_, _, p, _, had, ha, _, bd, _, hn, hno, c, _, c', _, _, m, hm, s, hs, rfl⟩ :=
    (Submit.ok_iff ..).1 h
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  subst ha
  refine ⟨hn, ⟨_, Table.get_put_same _ _ _, rfl, rfl, ?_⟩, Table.get_put_same _ _ _,
    fun n' hn' => ?_⟩
  · simp only [admitted, Bool.and_eq_true, beq_iff_eq] at had
    exact had.1.1.1.1.1.1.2
  · simp only [State.nonceOk, hn', Bool.and_eq_true, decide_eq_true_eq] at hno
    exact hno.2

/-- A bid is funded with exactly the governed requirement before it is admitted. -/
theorem Submit.funded {K b a x w w'} (h : (Submit.exec K b a x).run w = .ok ((), w'))
    (hside : x.order.side = .bid) : ∃ p q, active b w.fam x.digest = some p ∧
      bidLock x.order p.policy.maxMaker p.policy.maxTaker = some q ∧
      ∃ r, w'.fam.locks.get (w.fam.op.orderEscrow x.order.id) = some r ∧ r.amount = q ∧
        r.remaining = q ∧ r.seller = a := by
  obtain ⟨_, _, p, hp, _, ha, _, bd, hbd, _, _, c, _, c', _, _, m, hm, s, hs, rfl⟩ :=
    (Submit.ok_iff ..).1 h
  simp only [State.newBinding, hside, Option.bind_eq_bind, Option.bind_eq_some_iff,
    Option.some.injEq] at hbd
  obtain ⟨_, _, q, hq, rfl⟩ := hbd
  obtain ⟨_, _, hl⟩ := openIf_lock hm
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  exact ⟨p, q, hp, hq, _, hl, rfl, rfl, ha⟩

isi "iroha.instruction.v1::sorafs::SetSorafsOrderbookPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for SetSorafsOrderbookPolicy",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn emit_orderbook_event(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn read_status(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn read_policy(",
    "crates/iroha_data_model/src/sorafs/orderbook.rs::impl OrderbookAdmissionPolicyV1 {"]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision]

isi "iroha.instruction.v1::sorafs::SubmitSorafsOrderbookOrder" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for SubmitSorafsOrderbookOrder",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn validate_order_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn active_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn canonical_owner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn ensure_payload_signer(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn provider_advert_is_eligible(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn open_orderbook_order_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_open_asset_lock(",
    "crates/sorafs_manifest/src/orderbook.rs::pub fn bid_order_escrow_requirement_v1(",
    "crates/sorafs_manifest/src/orderbook.rs::impl OrderRequestV1 {"]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.authority]
  conservation := [Submit.conserves, Submit.funded]
  invariant := [Submit.once]

end Iroha.Isi.SorafsMarket.Book
