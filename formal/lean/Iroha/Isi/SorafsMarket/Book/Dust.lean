import Iroha.Isi.SorafsMarket.Book.Receipt

/-! # SoraFS orderbook: custody must match to the unit, and anyone can credit custody -/

namespace Iroha.Isi.SorafsMarket.Book

/-- **Finding.** Once a custody balance differs from the recorded remainder by anything at all, the
lock cannot be read as native custody any more. -/
theorem native_dust_counterexample {s : State} {l : Ledger} {id : Nat} {o : Bool} {r : Lock}
    (hr : s.locks.get id = some r) (hd : l.amount r.key ≠ r.remaining) : s.native l id o = none := by
  cases h : s.native l id o with
  | none => rfl
  | some q =>
    simp only [State.native, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq, beq_iff_eq] at h
    obtain ⟨_, _, r', hr', _, _, _, he, rfl⟩ := h
    rw [hr] at hr'; cases hr'
    exact absurd he hd

theorem closeBid_dust {K : Kernel} {b : Block} {r : Rec} {bd : Binding} {c : Close} {d : Bool}
    {k : Lock} {w w' : World State} {u : Unit} (hb : r.bid = some bd)
    (hk : w.fam.locks.get bd.escrow = some k) (hd : w.ledger.amount k.key ≠ k.remaining) :
    (closeBid K b r c d).run w ≠ .ok (u, w') := by
  intro h
  simp only [closeBid, hb, bind_ok_iff, require_ok_iff, view_ok_iff, expect_ok_iff] at h
  obtain ⟨_, _, ⟨_, rfl⟩, _, _, ⟨rfl, rfl⟩, q, _, ⟨hq, rfl⟩, _⟩ := h
  simp only [State.bound, native_dust_counterexample hk hd, Option.bind_eq_bind,
    Option.bind_none] at hq
  cases hq

/-- The owner can no longer cancel the order. -/
theorem CancelOrder.dust_counterexample {K b a x} {w w' : World State} {r bd k}
    (hr : w.fam.order x.cancel.order = some r) (hb : r.bid = some bd)
    (hk : w.fam.locks.get bd.escrow = some k) (hd : w.ledger.amount k.key ≠ k.remaining) :
    (CancelOrder.exec K b a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, p, _, r', hr', _, _, _, _, c, _, c', _, m, hm, _⟩ := (CancelOrder.ok_iff ..).1 h
  rw [hr] at hr'; cases hr'
  exact closeBid_dust hb hk hd hm

/-- The whole market stops: no plan exists while one active bid has a surplus unit in custody. -/
theorem Match.dust_counterexample {K b a x} {w w' : World State} {os r bd k}
    (hos : w.fam.loaded = some os) (hm : r ∈ os) (hs : r.req.side = .bid) (hb : r.bid = some bd)
    (hk : w.fam.locks.get bd.escrow = some k) (hd : w.ledger.amount k.key ≠ k.remaining) :
    (Match.exec K b a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, p, _, _, y, hy, _⟩ := (Match.ok_iff ..).1 h
  simp only [MatchArgs.plan, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hy
  obtain ⟨c0, _, _, _, rev0, _, os', hos', _, _, _, hall, _⟩ := hy
  rw [hos] at hos'; cases hos'
  have := List.all_eq_true.1 hall r hm
  simp [State.backed, hs, hb, State.bound, native_dust_counterexample hk hd] at this

/-- Receipts of a channel with surplus custody are refused, so the provider is never paid. -/
theorem Receipt.dust_counterexample {K b a x} {w w' : World State} {k}
    (hk : w.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel) = some k)
    (hd : w.ledger.amount k.key ≠ k.remaining) :
    (Receipt.exec K b a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, p, _, c, _, i, _, st, _, c', _, st', _, k', hk', _, hs, _⟩ := (Receipt.ok_iff ..).1 h
  rw [hk] at hk'; cases hk'
  simp only [Lock.settles, Bool.and_eq_true, beq_iff_eq] at hs
  exact hd hs.2

/-- Any payment of a positive amount into custody creates exactly that mismatch. -/
theorem dust_reaches {K : Kernel} {p : Purpose} {k : Lock} {from_ : AssetKey} {q : Nat}
    {l l' : Ledger} (h : Paid K p from_ k.key q l l') (hs : K.Spares k.key) (hne : from_ ≠ k.key)
    (hq : 0 < q) (hb : l.amount k.key = k.remaining) : l'.amount k.key ≠ k.remaining := by
  have := h.credit hs hne
  omega

end Iroha.Isi.SorafsMarket.Book
