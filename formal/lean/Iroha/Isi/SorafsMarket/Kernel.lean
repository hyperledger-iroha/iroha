import Iroha.Isi.SorafsMarket.Common

/-!
# The shared checked movement kernel, as seen by the SoraFS market

Every value movement of this family goes through `PreparedNumericAssetMovement::prepare(..).apply`.
The kernel's own tables (routing, transfer controls, usage, transcripts) belong to the asset
family. This family sees: a refusal, the maintenance charges it settles before the principal, and
the exact principal movement. `charges` are real movements of the model, so no value is created;
the custody theorems state explicitly that no charge debits the custody balance, which Rust
enforces by `ensure_not_sorafs_reserve_custody_source` and the retail-wallet registry.
-/

namespace Iroha.Isi.SorafsMarket

/-- Typed authorization of a movement. -/
inductive Purpose where
  /-- `NumericAssetMovementAuthorization::transaction_user`. -/
  | user (authority : AccountId)
  /-- `RetainedNumericAssetMovementPurpose::SorafsReserve`. -/
  | reserve (authority : AccountId)
  /-- Moderation challenge bond funding, refund and slash. -/
  | challengeBond (authority : AccountId)
  | challengeRefund (authority : AccountId)
  | challengeSlash (authority : AccountId)
  /-- Native escrow funding, partition, release or refund of one lock. -/
  | escrow (id : Nat)
  deriving DecidableEq, Repr

structure Kernel where
  /-- The kernel admits the movement in this ledger. -/
  admits : Purpose → Ledger → AssetKey → AssetKey → Nat → Bool
  /-- Maintenance settlements applied before the principal. -/
  charges : Ledger → AssetKey → AssetKey → Nat → List (AssetKey × AssetKey × Nat)

/-- No settlement debits `k`. -/
def Kernel.Spares (K : Kernel) (k : AssetKey) : Prop :=
  ∀ l s t q, ∀ c ∈ K.charges l s t q, c.1 ≠ k

def Kernel.events (K : Kernel) (l : Ledger) (s t : AssetKey) (q : Nat) : List LedgerEvent :=
  (K.charges l s t q).map (fun c => .move c.1 c.2.1 c.2.2) ++ [.move s t q]

theorem exists_unit {P : Unit → Prop} : (∃ u, P u) ↔ P () :=
  ⟨fun ⟨_, h⟩ => h, fun h => ⟨(), h⟩⟩

variable {σ : Type}

def emitAll : List LedgerEvent → Prog σ Unit
  | [] => pure ()
  | e :: es => do ledger e; emitAll es

theorem emitAll_ok {es : List LedgerEvent} {w w' : World σ} {u : Unit} :
    (emitAll es).run w = .ok (u, w') ↔
      ∃ l, replay es w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  induction es generalizing w with
  | nil => simp [emitAll, replay, eq_comm]
  | cons e es ih =>
    simp only [emitAll, bind_ok_iff, ledger_ok_iff, ih, replay]
    constructor
    · rintro ⟨_, m, ⟨l, he, rfl⟩, l', hr, rfl⟩
      exact ⟨l', by rw [he]; exact hr, rfl⟩
    · rintro ⟨l', hr, rfl⟩
      cases he : e.apply w.ledger with
      | error x => rw [he] at hr; cases hr
      | ok l => rw [he] at hr; exact ⟨(), _, ⟨l, rfl, rfl⟩, l', hr, rfl⟩

theorem emitAll_within {c : Effects} {es : List LedgerEvent}
    (h : ∀ e ∈ es, c.allows e = true) : (emitAll es : Prog σ Unit).Within c := by
  induction es with
  | nil => exact Prog.Within.pure _
  | cons e es ih =>
    exact Prog.Within.bind (Prog.Within.ledger _ (h e List.mem_cons_self))
      (fun _ => ih (fun x hx => h x (List.mem_cons_of_mem _ hx)))

/-- One checked movement. -/
def pay (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) : Prog σ Unit := do
  let w ← view
  require (K.admits p w.ledger s t q) .policy
  emitAll (K.events w.ledger s t q)

/-- The exact effect of one checked movement on the ledger. -/
def Paid (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) (l l' : Ledger) : Prop :=
  K.admits p l s t q = true ∧ replay (K.events l s t q) l = .ok l'

theorem pay_ok {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {w w' : World σ} {u : Unit} :
    (pay K p s t q).run w = .ok (u, w') ↔
      ∃ l, Paid K p s t q w.ledger l ∧ w' = { w with ledger := l } := by
  simp only [pay, bind_ok_iff, view_ok_iff, require_ok_iff, emitAll_ok, Paid]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨ha, rfl⟩, l, hr, rfl⟩
    exact ⟨l, ⟨ha, hr⟩, rfl⟩
  · rintro ⟨l, ⟨ha, hr⟩, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨ha, rfl⟩, l, hr, rfl⟩

theorem pay_within {c : Effects} (hc : c.moves = true) (K : Kernel) (p : Purpose) (s t : AssetKey)
    (q : Nat) : (pay K p s t q : Prog σ Unit).Within c := by
  refine Prog.Within.bind Prog.Within.view (fun w => Prog.Within.bind (Prog.Within.require _ _)
    (fun _ => emitAll_within (fun e he => ?_)))
  simp only [Kernel.events, List.mem_append, List.mem_map, List.mem_singleton] at he
  rcases he with ⟨_, _, rfl⟩ | rfl <;> exact hc

/-! ## Balance effect -/

/-- Movements that never debit `k` cannot lower its balance. -/
theorem replay_moves_ge {k : AssetKey} :
    ∀ {cs : List (AssetKey × AssetKey × Nat)} {l l' : Ledger}, (∀ c ∈ cs, c.1 ≠ k) →
      replay (cs.map (fun c => LedgerEvent.move c.1 c.2.1 c.2.2)) l = .ok l' →
      l.amount k ≤ l'.amount k
  | [], l, l', _, h => by cases h; exact Nat.le_refl _
  | c :: cs, l, l', hc, h => by
    obtain ⟨m, hm, hr⟩ := replay_cons_ok h
    refine Nat.le_trans ?_ (replay_moves_ge (fun x hx => hc x (List.mem_cons_of_mem _ hx)) hr)
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
    have hne : ¬ k = c.1 := fun e => hc c List.mem_cons_self e.symm
    have e := ham k
    by_cases h2 : c.1 = c.2.1
    · simp [h2] at e; omega
    · by_cases h3 : k = c.2.1
      · rw [if_neg h2, if_neg hne, if_pos h3, ← h3] at e; omega
      · rw [if_neg h2, if_neg hne, if_neg h3] at e; omega

theorem Paid.split {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {l l' : Ledger}
    (h : Paid K p s t q l l') : ∃ m,
      replay ((K.charges l s t q).map (fun c => LedgerEvent.move c.1 c.2.1 c.2.2)) l = .ok m ∧
      m.move s t q = .ok l' := by
  have h2 := h.2
  unfold Kernel.events at h2
  rw [replay_append] at h2
  cases hm : replay ((K.charges l s t q).map (fun c => LedgerEvent.move c.1 c.2.1 c.2.2)) l with
  | error e => rw [hm] at h2; cases h2
  | ok m =>
    rw [hm] at h2
    obtain ⟨n, hn, hr⟩ := replay_cons_ok h2
    cases hr
    exact ⟨m, rfl, hn⟩

/-- Receiving a payment raises the receiver's balance by at least the principal. -/
theorem Paid.credit {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {l l' : Ledger}
    (h : Paid K p s t q l l') (hs : K.Spares t) (hne : s ≠ t) :
    l.amount t + q ≤ l'.amount t := by
  obtain ⟨m, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hs l s t q) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have : ¬ t = s := fun e => hne e.symm
  have e := ham t
  simp [hne, this] at e
  omega

/-- Paying out lowers the payer's balance by at most the principal. -/
theorem Paid.debit {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {l l' : Ledger}
    (h : Paid K p s t q l l') (hs : K.Spares s) (hne : s ≠ t) :
    l.amount s ≤ l'.amount s + q := by
  obtain ⟨m, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hs l s t q) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have e := ham s
  simp [hne] at e
  omega

/-- Even when payer and receiver coincide, the payer loses at most the principal. -/
theorem Paid.debit' {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {l l' : Ledger}
    (h : Paid K p s t q l l') (hs : K.Spares s) : l.amount s ≤ l'.amount s + q := by
  by_cases hne : s = t
  · obtain ⟨m, hm, hv⟩ := h.split
    have h1 := replay_moves_ge (hs l s t q) hm
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
    have e := ham s
    simp [hne] at e
    rw [hne] at h1 ⊢
    omega
  · exact h.debit hs hne

/-- A payment between two other balances cannot lower a spared balance. -/
theorem Paid.other {K : Kernel} {p : Purpose} {s t k : AssetKey} {q : Nat} {l l' : Ledger}
    (h : Paid K p s t q l l') (hk : K.Spares k) (hs : s ≠ k) : l.amount k ≤ l'.amount k := by
  obtain ⟨m, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hk l s t q) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have hne : ¬ k = s := fun e => hs e.symm
  have e := ham k
  by_cases h2 : s = t
  · simp [h2] at e; omega
  · by_cases h3 : k = t
    · rw [if_neg h2, if_neg hne, if_pos h3, ← h3] at e; omega
    · rw [if_neg h2, if_neg hne, if_neg h3] at e; omega

end Iroha.Isi.SorafsMarket
