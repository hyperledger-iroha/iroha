import Iroha.Isi.Nexus.FeeAllocation

/-! Capacity of spend leases, and the missing bound on their lifetime. -/

namespace Iroha.Isi.Nexus.Fee

theorem put_new {κ α : Type} [DecidableEq κ] {t : Table κ α} {k : κ} {v : α}
    (h : Table.get t k = none) : Table.put t k v = t ++ [(k, v)] := by
  induction t with
  | nil => rfl
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = k
    · simp [Table.get, hx] at h
    · simp only [Table.get, hx, if_false] at h
      simp [Table.put, hx, ih h]

theorem lockedRows_append {s : State} {p d} {e : (ProgramId × AssetDefId × Nat) × Alloc} :
    ∀ {t : Table (ProgramId × AssetDefId × Nat) Alloc} {acc},
      lockedRows s p d (t ++ [e]) acc = (lockedRows s p d t acc).bind (lockedRows s p d [e] ·)
  | [], acc => rfl
  | (k, r) :: t, acc => by
    simp only [List.cons_append]
    unfold lockedRows
    split
    · exact lockedRows_append
    · split
      · rfl
      · split
        · rfl
        · exact lockedRows_append

theorem lockedRows_congr {s s' : State} {p d} (hh : s'.height = s.height)
    (he : s'.executed = s.executed) (hs : s'.settled = s.settled) :
    ∀ {t : Table (ProgramId × AssetDefId × Nat) Alloc} {acc},
      lockedRows s' p d t acc = lockedRows s p d t acc
  | [], acc => rfl
  | (k, r) :: t, acc => by
    unfold lockedRows
    rw [hh, he, hs]
    split
    · exact lockedRows_congr hh he hs
    · split
      · rfl
      · split
        · rfl
        · exact lockedRows_congr hh he hs

/-- A new lease fits: afterwards the live leases of the vault are still covered by its balance. -/
theorem Register.capacity {C a m w w'} (h : (Register.exec C a m).run w = .ok ((), w'))
    (hr : representable m.amount = true) (he : w.fam.executed m.lease = 0)
    (hs : w.fam.settled m.lease = 0) : w' = w ∨
    ∃ lk, w'.fam.locked m.program m.asset = some lk ∧ lk ≤ w'.fam.balance m.program m.asset := by
  obtain ⟨p, v, e, b, hc, hres⟩ := (ok_iff ..).1 h
  unfold Result at hres
  split at hres
  · exact Or.inl hres.2
  · rename_i hn
    obtain ⟨_, lk, hlk, rq, hrq, hle, r, _, _, _, rfl⟩ := hres
    refine Or.inr ⟨rq, ?_, ?_⟩
    · have hx : w.fam.height ≤ m.expires := by simpa using hc.2.2.2.2.1.nth 2 rfl
      show lockedRows (stored w.fam (candidate C w.fam m b) r) m.program m.asset
        (w.fam.allocs.put (candidate C w.fam m b).key _) 0 = some rq
      rw [lockedRows_congr (s' := stored w.fam (candidate C w.fam m b) r) (s := w.fam) rfl rfl rfl,
        put_new hn, lockedRows_append]
      unfold State.locked at hlk
      rw [hlk]
      have hsub : checkedSub m.amount 0 = some m.amount := by
        rw [checkedSub_eq_some]; simp [hr]
      have hnx : ¬ m.expires < w.fam.height := by omega
      simp [lockedRows, candidate, he, hs, hsub, hrq, hnx]
    · have hv := hc.2.2.2.1
      simp [State.balance, stored, hv, hle]

/-- A lease identifier names one allocation: any stored row with the same lease is the same
allocation up to the verifier digests. -/
theorem Register.lease_unique {C a m w w'} (h : (Register.exec C a m).run w = .ok ((), w')) :
    ∃ b, ∀ e ∈ w.fam.allocs, e.2.lease = m.lease → e.2.same (candidate C w.fam m b) = true := by
  obtain ⟨p, v, e, b, hc, _⟩ := (ok_iff ..).1 h
  refine ⟨b, fun x hx hl => ?_⟩
  have := List.all_eq_true.1 hc.2.2.2.2.2.2.2.2.2 x hx
  simp only [Alloc.compatible, Bool.or_eq_true] at this
  rcases this with c | c
  · exact c
  · simp [candidate, hl] at c

/-- One live lease per program, revision, asset and source data space. -/
theorem Register.route_exclusive {C a m w w'} (h : (Register.exec C a m).run w = .ok ((), w')) :
    ∃ b, ∀ e ∈ w.fam.allocs, e.2.program = m.program → e.2.revision = m.revision →
      e.2.asset = m.asset → e.2.source = m.source → w.fam.height ≤ e.2.expires →
      e.2.same (candidate C w.fam m b) = true := by
  obtain ⟨p, v, e, b, hc, _⟩ := (ok_iff ..).1 h
  refine ⟨b, fun x hx h1 h2 h3 h4 h5 => ?_⟩
  have := List.all_eq_true.1 hc.2.2.2.2.2.2.2.2.2 x hx
  simp only [Alloc.compatible, Bool.or_eq_true] at this
  rcases this with c | c
  · exact c
  · simp [candidate, h1, h2, h3, h4, h5] at c

/-- A refused verification leaves no row: a stored lease was verified against this claim. -/
theorem Register.verified {C a m w w'} (h : (Register.exec C a m).run w = .ok ((), w'))
    (hne : w' ≠ w) : ∃ e r, C.decode m.payload = some e ∧ C.verify e m.expirySlot = some r ∧
      r.slot = m.sourceHeight ∧ r.txSet = C.claimDigest m.toClaim := by
  obtain ⟨p, v, e, b, hc, hres⟩ := (ok_iff ..).1 h
  unfold Result at hres
  split at hres
  · exact absurd hres.2 hne
  · obtain ⟨_, _, _, _, _, _, r, hv, h1, h2, _⟩ := hres
    exact ⟨e, r, hc.2.2.2.2.2.1, hv, h1, h2⟩

/-! ## Finding: a lease may never expire -/

/-- Admission has no upper bound on a lease's lifetime: whenever some expiry is accepted, the
largest representable height is accepted too. -/
theorem Register.unbounded_expiry_counterexample {C s m v} (h : (Register.claimGuards C s m v).hold)
    (hh : s.height ≤ u64Max) : (Register.claimGuards C s
      { m with expires := u64Max, expirySlot := some u64Max } v).hold := by
  intro g hg
  simp only [Register.claimGuards, List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
  · exact h.nth 0 rfl
  · exact h.nth 1 rfl
  · simpa using hh
  · exact h.nth 3 rfl
  · exact h.nth 4 rfl
  · exact h.nth 5 rfl
  · exact h.nth 6 rfl
  · simpa using hh
  · simp

/-- Such a lease over the whole vault makes every withdrawal fail at every height. No instruction
removes a lease and no production path records usage, so the sponsor cannot recover the balance. -/
theorem Withdraw.locked_forever_counterexample {K a p d q} {w w' : W} {k r}
    (ha : w.fam.allocs = [(k, r)]) (hp : r.program = p) (hd : r.asset = d)
    (he : r.expires = u64Max) (hh : w.fam.height ≤ u64Max) (hr : representable r.amount = true)
    (hx : w.fam.executed r.lease = 0) (hs : w.fam.settled r.lease = 0)
    (hv : w.fam.vaults.get (p, d) = some r.amount) :
    (Withdraw.exec K a p d q).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨hg, _, _, _, v, hv', rem, hs', lk, hl, hle, _⟩ := (Withdraw.ok_iff ..).1 h
  have hq : q ≠ 0 := by simpa using hg.nth 1 rfl
  rw [hv] at hv'
  cases hv'
  obtain ⟨hql, _, rfl⟩ := checkedSub_eq_some.1 hs'
  have hsub : checkedSub r.amount 0 = some r.amount := by rw [checkedSub_eq_some]; simp [hr]
  have hadd : checkedAdd 0 r.amount = some r.amount := by rw [checkedAdd_eq_some]; simp [hr]
  have hnx : ¬ u64Max < w.fam.height := by omega
  simp [State.locked, ha, lockedRows, hp, hd, he, hnx, hx, hs, hsub, hadd] at hl
  omega

/-- The same lease blocks every later revision of the program. -/
theorem Activate.blocked_forever_counterexample {s : State} {p n q k r} (ha : s.allocs = [(k, r)])
    (hp : r.program = p) (hn : r.revision < n) (he : r.expires = u64Max) (hh : s.height ≤ u64Max) :
    s.safeHeight p n q = none := by
  have h1 : ¬ n ≤ r.revision := by omega
  have h2 : ¬ u64Max < s.height := by omega
  simp [State.safeHeight, drain, ha, hp, h1, h2, he]

end Iroha.Isi.Nexus.Fee
