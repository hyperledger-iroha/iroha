import Iroha.Isi.SorafsMarket.Book.Receipt
import Iroha.Isi.SorafsMarket.Book.SubmitFacts

/-! # SoraFS orderbook: reachable states -/

namespace Iroha.Isi.SorafsMarket.Book

/-- Tables that custody movements leave alone. -/
structure Keeps (s s' : State) : Prop where
  nonces : s'.nonces = s.nonces
  orders : s'.orders = s.orders
  receipts : s'.receipts = s.receipts
  events : s'.events = s.events
  head : s'.head = s.head

theorem Keeps.refl (s : State) : Keeps s s := ⟨rfl, rfl, rfl, rfl, rfl⟩
theorem Keeps.trans {a b c : State} (h1 : Keeps a b) (h2 : Keeps b c) : Keeps a c :=
  ⟨h2.1.trans h1.1, h2.2.trans h1.2, h2.3.trans h1.3, h2.4.trans h1.4, h2.5.trans h1.5⟩

theorem openIf_keeps {K bd o} {w w' : World State} {u : Unit}
    (h : (openIf K bd o).run w = .ok (u, w')) : Keeps w.fam w'.fam := by
  rw [(openIf_frame h).1]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem closeBid_keeps {K b r c d} {w w' : World State} {u : Unit}
    (h : (closeBid K b r c d).run w = .ok (u, w')) : Keeps w.fam w'.fam := by
  rw [(closeBid_frame h).1]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem closeLock_keeps {K b id o c} {w w' : World State} {u : Unit}
    (h : (closeLock K b id o c).run w = .ok (u, w')) : Keeps w.fam w'.fam := by
  obtain ⟨r, _, h⟩ := closeLock_ok.1 h
  split at h
  · rw [h]; cases o <;> exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  · obtain ⟨_, l, _, rfl⟩ := h; cases o <;> exact ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem payLegs_keeps {K k} : ∀ {ls} {w w' : World State} {u : Unit},
    (payLegs K k ls).run w = .ok (u, w') → Keeps w.fam w'.fam
  | [], w, w', u, h => by
    simp only [payLegs, pure_ok_iff] at h; rw [h.2]; exact Keeps.refl _
  | x :: t, w, w', u, h => by
    simp only [payLegs, bind_ok_iff, pay_ok] at h
    obtain ⟨_, _, ⟨l, _, rfl⟩, h⟩ := h
    exact payLegs_keeps (w := ⟨l, w.authz, w.fam⟩) h

theorem partition_keeps {K b f} {w w' : World State} {u : Unit}
    (h : (partition K b f).run w = .ok (u, w')) : Keeps w.fam w'.fam := by
  simp only [partition, ensureAccount, bind_ok_iff, view_ok_iff, expect_ok_iff, require_ok_iff,
    ite_ok_iff, pure_ok_iff, ledger_ok_iff, pay_ok, modifyFam_ok_iff] at h
  obtain ⟨_, _, ⟨rfl, rfl⟩, p, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, _, ⟨rfl, rfl⟩, hm⟩, _, _,
    ⟨l, _, rfl⟩, rfl⟩ := h
  rcases hm with ⟨_, _, rfl⟩ | ⟨_, l', _, rfl⟩ <;> exact ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem eachFill_keeps {K b} : ∀ {fs} {w w' : World State} {u : Unit},
    (eachFill K b fs).run w = .ok (u, w') → Keeps w.fam w'.fam
  | [], w, w', u, h => by
    simp only [eachFill, pure_ok_iff] at h; rw [h.2]; exact Keeps.refl _
  | x :: t, w, w', u, h => by
    simp only [eachFill, bind_ok_iff] at h
    obtain ⟨_, _, h1, h⟩ := h
    exact (partition_keeps h1).trans (eachFill_keeps h)

theorem eachFilled_keeps {K b} : ∀ {rs} {w w' : World State} {u : Unit},
    (eachFilled K b rs).run w = .ok (u, w') → Keeps w.fam w'.fam
  | [], w, w', u, h => by
    simp only [eachFilled, pure_ok_iff] at h; rw [h.2]; exact Keeps.refl _
  | x :: t, w, w', u, h => by
    simp only [eachFilled, bind_ok_iff] at h
    obtain ⟨_, _, h1, h⟩ := h
    exact (closeBid_keeps h1).trans (eachFilled_keeps h)

theorem eachExpired_keeps {K b} : ∀ {rs} {w w' : World State} {u : Unit},
    (eachExpired K b rs).run w = .ok (u, w') → Keeps w.fam w'.fam
  | [], w, w', u, h => by
    simp only [eachExpired, pure_ok_iff] at h; rw [h.2]; exact Keeps.refl _
  | x :: t, w, w', u, h => by
    simp only [eachExpired, bind_ok_iff] at h
    obtain ⟨_, _, h1, h⟩ := h
    exact (closeBid_keeps h1).trans (eachExpired_keeps h)

theorem eachChannel_keeps {K b o} : ∀ {cs} {w w' : World State} {u : Unit},
    (eachChannel K b o cs).run w = .ok (u, w') → Keeps w.fam w'.fam
  | [], w, w', u, h => by
    simp only [eachChannel, pure_ok_iff] at h; rw [h.2]; exact Keeps.refl _
  | x :: t, w, w', u, h => by
    simp only [eachChannel, bind_ok_iff] at h
    obtain ⟨_, _, h1, h⟩ := h
    exact (closeLock_keeps h1).trans (eachChannel_keeps h)

/-! ## The journal -/

/-- Entries are never replaced and the sequence never goes back. -/
def Journaled (s s' : State) : Prop :=
  (∀ q e, s.events.get q = some e → s'.events.get q = some e) ∧
  (∀ x, s.head = some x → ∃ y, s'.head = some y ∧ x.seq ≤ y.seq)

theorem emit_journaled {b s e s'} (h : State.emit b s e = some s') : Journaled s s' := by
  obtain ⟨n, h', rfl, _, hfree, hseq⟩ := emit_spec h
  refine ⟨fun q v hq => ?_, fun x hx => ⟨h', rfl, ?_⟩⟩
  · show Table.get (Table.put _ _ _) q = some v
    rw [Table.get_put_ne _ _ (fun e => by rw [← e] at hq; rw [hfree] at hq; cases hq)]
    exact hq
  · simp only [hx] at hseq; omega

theorem Journaled.trans {a b c : State} (h1 : Journaled a b) (h2 : Journaled b c) :
    Journaled a c :=
  ⟨fun q e h => h2.1 q e (h1.1 q e h), fun x hx => by
    obtain ⟨y, hy, l1⟩ := h1.2 x hx
    obtain ⟨z, hz, l2⟩ := h2.2 y hy
    exact ⟨z, hz, Nat.le_trans l1 l2⟩⟩

theorem emits_journaled {b} : ∀ {es : List Event} {s s' : State}, State.emits b s es = some s' →
    Journaled s s'
  | [], s, s', h => by cases h; exact ⟨fun _ _ h => h, fun x hx => ⟨x, hx, Nat.le_refl _⟩⟩
  | e :: t, s, s', h => by
    simp only [State.emits, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨s1, h1, h2⟩ := h
    exact (emit_journaled h1).trans (emits_journaled h2)

/-! ## Order tables -/

/-- Every stored order keeps its signed request, and its remainder never grows. -/
def Sized (t t' : Table Nat Rec) : Prop :=
  ∀ id r, t.get id = some r → ∃ r', t'.get id = some r' ∧ r'.req = r.req ∧
    r'.remaining ≤ r.remaining

theorem Sized.refl (t) : Sized t t := fun _ r h => ⟨r, h, rfl, Nat.le_refl _⟩

theorem Sized.trans {a b c} (h1 : Sized a b) (h2 : Sized b c) : Sized a c := by
  intro id r h
  obtain ⟨r1, h, e1, l1⟩ := h1 id r h
  obtain ⟨r2, h, e2, l2⟩ := h2 id r1 h
  exact ⟨r2, h, e2.trans e1, Nat.le_trans l2 l1⟩

theorem Sized.put {t : Table Nat Rec} {id : Nat} {v : Rec}
    (h : ∀ r, t.get id = some r → v.req = r.req ∧ v.remaining ≤ r.remaining) :
    Sized t (t.put id v) := by
  intro k r hk
  by_cases e : id = k
  · subst e; exact ⟨v, Table.get_put_same _ _ _, h r hk⟩
  · exact ⟨r, by rw [Table.get_put_ne _ _ e]; exact hk, rfl, Nat.le_refl _⟩

theorem Sized.putAll {t0 : Table Nat Rec} : ∀ {l : List Rec} {t : Table Nat Rec}, Sized t0 t →
    (∀ v ∈ l, ∃ r0, t0.get v.req.id = some r0 ∧ v.req = r0.req ∧ v.remaining ≤ r0.remaining) →
    Sized t0 (putAll t (·.req.id) l)
  | [], _, h, _ => h
  | v :: l, t, h, hl => by
    refine Sized.putAll (t := t.put v.req.id v) ?_
      (fun x hx => hl x (List.mem_cons_of_mem _ hx))
    intro k r hk
    obtain ⟨r0, h0, e0, l0⟩ := hl v List.mem_cons_self
    by_cases e : v.req.id = k
    · subst e
      rw [h0] at hk; cases hk
      exact ⟨v, Table.get_put_same _ _ _, e0, l0⟩
    · obtain ⟨r', h', e', l'⟩ := h k r hk
      exact ⟨r', by rw [Table.get_put_ne _ _ e]; exact h', e', l'⟩

theorem order_get {s : State} {id r} (h : s.order id = some r) :
    s.orders.get id = some r ∧ r.req.id = id := by
  simp only [State.order, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨r0, h0, _, hv, rfl⟩ := h
  refine ⟨h0, ?_⟩
  simp only [Rec.valid, Bool.and_eq_true, beq_iff_eq] at hv
  exact hv.1.1.1.1.1.1.1.1.1.1.1

theorem loadActive_mem {s : State} : ∀ {t l}, loadActive s t = some l → ∀ r ∈ l,
    s.orders.get r.req.id = some r
  | [], l, h, r, hr => by cases h; cases hr
  | (id, _) :: t, l, h, r, hr => by
    simp only [loadActive, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨x, hx, rest, hrest, h⟩ := h
    have ih := loadActive_mem hrest
    split at h
    · simp only [Option.bind_eq_some_iff, chk_some, Option.some.injEq] at h
      obtain ⟨_, _, rfl⟩ := h
      rcases List.mem_cons.1 hr with rfl | hr
      · have := order_get hx; rw [this.2]; exact this.1
      · exact ih r hr
    · cases h; exact ih r hr

theorem loaded_mem {s : State} {os} (h : s.loaded = some os) : ∀ r ∈ os,
    s.orders.get r.req.id = some r := by
  simp only [State.loaded, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨l, hl, _, _, rfl⟩ := h
  intro r hr
  exact loadActive_mem hl r (List.mem_mergeSort.1 hr)

end Iroha.Isi.SorafsMarket.Book
