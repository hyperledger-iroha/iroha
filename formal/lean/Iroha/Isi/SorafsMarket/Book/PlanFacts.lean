import Iroha.Isi.SorafsMarket.Book.Plan

/-! # SoraFS orderbook: properties of the matching plan -/

namespace Iroha.Isi.SorafsMarket.Book

theorem pick_mem {first alt} : ∀ {bs : List Rec} {x y}, pick first alt bs = some (x, y) →
    x ∈ bs ∧ (y = first ∨ alt = some y)
  | [], x, y, h => by simp [pick] at h
  | b :: bs, x, y, h => by
    unfold pick at h
    split at h
    · cases h
    · split at h
      · split at h
        · obtain ⟨h1, h2⟩ := pick_mem h
          exact ⟨List.mem_cons_of_mem _ h1, h2⟩
        · split at h
          · cases h; exact ⟨List.mem_cons_self, Or.inr rfl⟩
          · obtain ⟨h1, h2⟩ := pick_mem h
            exact ⟨List.mem_cons_of_mem _ h1, h2⟩
      · cases h; exact ⟨List.mem_cons_self, Or.inl rfl⟩

theorem bestIn_mem {os now t x y} (h : bestIn os now t = some (x, y)) : x ∈ os ∧ y ∈ os := by
  unfold bestIn at h
  simp only at h
  split at h
  · cases h
  · rename_i a rest hs
    obtain ⟨h1, h2⟩ := pick_mem h
    have hx : x ∈ side os now t .bid := List.mem_mergeSort.1 h1
    have hy : y ∈ side os now t .ask := by
      rcases h2 with rfl | h2
      · exact List.mem_mergeSort.1 (by rw [hs]; exact List.mem_cons_self)
      · have := List.mem_of_find?_eq_some h2
        exact List.mem_mergeSort.1 (by rw [hs]; exact List.mem_cons_of_mem _ this)
    exact ⟨(List.mem_filter.1 hx).1, (List.mem_filter.1 hy).1⟩

theorem best_mem {os now x y} (h : best os now = some (x, y)) : x ∈ os ∧ y ∈ os := by
  unfold best at h
  cases h1 : bestIn os now .hot with
  | some p => rw [h1] at h; cases h; exact bestIn_mem h1
  | none =>
    cases h2 : bestIn os now .warm with
    | some p => rw [h1, h2] at h; cases h; exact bestIn_mem h2
    | none => rw [h1, h2] at h; exact bestIn_mem h

theorem fillOne_spec {b s p rev bid ask st st'} (h : fillOne b s p rev bid ask st = some st') :
    ∃ t xor, matchOrders s.op bid ask b.now st.status.nextTrade rev = some t ∧
      t.escrow = some xor ∧
      st'.orders = replaceRec (replaceRec st.orders (bid.fill t.gib b.now)) (ask.fill t.gib b.now) ∧
      s.trades.get t.id = none ∧ s.channels.get t.channel = none ∧
      ∃ r, s.locks.get (s.op.orderEscrow bid.req.id) = some r ∧
        (st.reserved.get (s.op.orderEscrow bid.req.id)).getD 0 + xor ≤ r.remaining := by
  simp only [fillOne, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
    Option.isNone_iff_eq_none, decide_eq_true_eq] at h
  obtain ⟨t, ht, _, h1, _, h2, pid, _, _, _, _, _, xor, hx, fee, _, exp, _, _, _, next, hn, parent,
    hp, _, hle, c1, _, c2, _, c3, _, rfl⟩ := h
  obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hn
  exact ⟨t, xor, ht, hx, rfl, h1, h2, parent, hp, hle⟩

theorem fillOne_shrinks {b s p rev bid ask st st'} (h : fillOne b s p rev bid ask st = some st')
    (hb : bid ∈ st.orders) (ha : ask ∈ st.orders) : Shrinks st.orders st'.orders := by
  obtain ⟨t, xor, ht, _, ho, _⟩ := fillOne_spec h
  have hne : ask.req.id ≠ bid.req.id := by
    simp only [matchOrders, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Bool.and_eq_true, bne_iff_ne, ne_eq] at ht
    obtain ⟨_, _, _, _, _, ⟨hi, _⟩, _⟩ := ht
    exact fun e => hi e.symm
  rw [ho]
  refine (Shrinks.replace hb _ _).trans (Shrinks.replace ?_ _ _)
  simp only [replaceRec, List.mem_map]
  refine ⟨ask, ha, ?_⟩
  simp [Rec.fill, hne]

/-- No sequence of fills ever raises a remaining quantity or touches a signed request. -/
theorem planFills_shrinks {b s p rev} : ∀ {n st st' f}, planFills b s p rev n st = some (st', f) →
    Shrinks st.orders st'.orders
  | 0, st, st', f, h => by cases h; exact Shrinks.refl _
  | n + 1, st, st', f, h => by
    unfold planFills at h
    split at h
    · cases h; exact Shrinks.refl _
    · rename_i bid ask hb
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
      obtain ⟨st1, h1, h2⟩ := h
      obtain ⟨m1, m2⟩ := best_mem hb
      exact (fillOne_shrinks h1 m1 m2).trans (planFills_shrinks h2)

/-- **Finding.** When the best crossing pair cannot be filled, the whole plan is refused. The
matcher never excludes a pair, so one such pair blocks every other pair of the market. -/
theorem planFills_blocked_counterexample {b s p rev n st bid ask}
    (hb : best st.orders b.now = some (bid, ask))
    (hf : fillOne b s p rev bid ask st = none) : planFills b s p rev (n + 1) st = none := by
  simp [planFills, hb, hf]

/-- A pair whose trade escrow exceeds what the bid's lock still holds cannot be filled. -/
theorem fillOne_underfunded {b s p rev bid ask st t xor r}
    (ht : matchOrders s.op bid ask b.now st.status.nextTrade rev = some t)
    (hx : t.escrow = some xor) (hr : s.locks.get (s.op.orderEscrow bid.req.id) = some r)
    (hlt : r.remaining < xor) : fillOne b s p rev bid ask st = none := by
  cases h : fillOne b s p rev bid ask st with
  | none => rfl
  | some st' =>
    obtain ⟨t', xor', ht', hx', _, _, _, r', hr', hle⟩ := fillOne_spec h
    rw [ht] at ht'; cases ht'
    rw [hx] at hx'; cases hx'
    rw [hr] at hr'; cases hr'
    omega

/-- The bid's lock is computed from the fee ceilings of the policy at admission, while a trade is
charged the counterparty's own rate, which is bounded by a possibly later ceiling. -/
def lateBid (p : Nat) : Order := ⟨1, ⟨1⟩, 1, .bid, .hot, none, p, 1, 1, 0, 0, 100⟩

theorem lateBid_lock (p : Nat) (a : xor? p = some p) (z : xor? 0 = some 0) :
    bidLock (lateBid p) 0 0 = some p := by
  simp [bidLock, lateBid, xmul, xratio, xadd, a, z]

theorem percent_fee {k : Nat} (h : k ≤ 10 ^ 20) :
    xratio (100 * k * nano) 100 10000 = some (k * nano) := by
  unfold xratio
  rw [Nat.mul_div_cancel _ nano_pos, show 100 * k * 100 / 10000 = k by omega]
  exact xor?_nano h

theorem trade_escrow (p f : Nat) (a : xor? p = some p) (c : xor? (p + f) = some (p + f)) :
    (Trade.mk 9 1 2 p 1 0 f 5 1 7 1).escrow = some (p + f) := by
  simp [Trade.escrow, xmul, xadd, a, c]

/-- **Finding.** A bid of `100 k` nano-XOR admitted under fee ceilings of zero locks exactly its
price. An ask that charges a one-percent taker fee, admitted after governance raised the ceiling,
needs `k` nano-XOR more than that lock. -/
theorem fee_rotation_counterexample {k : Nat} (hk : 0 < k) (h : 101 * k ≤ 10 ^ 20) :
    bidLock (lateBid (100 * k * nano)) 0 0 = some (100 * k * nano) ∧
    xratio (100 * k * nano) 100 10000 = some (k * nano) ∧
    (Trade.mk 9 1 2 (100 * k * nano) 1 0 (k * nano) 5 1 7 1).escrow =
      some (100 * k * nano + k * nano) ∧ 100 * k * nano < 100 * k * nano + k * nano := by
  have a := xor?_nano (k := 100 * k) (by omega)
  have c := xor?_nano (k := 100 * k + k) (by omega)
  have z := xor?_nano (k := 0) (Nat.zero_le _)
  rw [Nat.zero_mul] at z
  rw [Nat.add_mul] at c
  refine ⟨lateBid_lock _ a z, percent_fee (by omega), trade_escrow _ _ a c, ?_⟩
  have := Nat.mul_pos hk nano_pos
  omega

end Iroha.Isi.SorafsMarket.Book
