import Iroha.Isi.Registry.MetadataCommon

/-! A balance invariant for mixed registry instructions, including those that create accounts
or retire a definition. The list witnessing a finite ledger can grow during execution. Every
positive balance is covered, so the equality in Backed counts the entire supply. No hypothesis
about the keys a future transaction will touch is needed. -/

namespace Iroha.Isi.Registry.Backing

def Supported (l : Ledger) (ks : List AssetKey) := ∀ k, k ∉ ks → l.amount k = 0

structure Witness (l : Ledger) (keys : List AssetKey) : Prop where
  unique : keys.Nodup
  covers : Supported l keys
  backed : l.Backed keys

def Solvent (l : Ledger) := ∃ ks, Witness l ks

def extend (ks : List AssetKey) : List AssetKey → List AssetKey
  | [] => ks
  | x :: xs => extend (if x ∈ ks then ks else x :: ks) xs

theorem extend_mem (ks xs : List AssetKey) (k : AssetKey) :
    k ∈ extend ks xs ↔ k ∈ ks ∨ k ∈ xs := by
  induction xs generalizing ks with
  | nil => simp [extend]
  | cons x xs ih =>
    rw [extend, ih]
    by_cases hx : x ∈ ks <;> simp [hx] <;> grind

theorem extend_witness {l ks} (h : Witness l ks) (xs : List AssetKey) :
    Witness l (extend ks xs) := by
  induction xs generalizing ks with
  | nil => exact h
  | cons x xs ih =>
    unfold extend
    by_cases hx : x ∈ ks
    · simp [hx]; exact ih h
    · rw [if_neg hx]
      apply ih
      refine ⟨List.nodup_cons.mpr ⟨hx,h.unique⟩, fun j hj => h.covers j ?_, ⟨?_, h.backed.absent⟩⟩
      · exact fun mem => hj (List.mem_cons_of_mem _ mem)
      · intro d
        simp [Ledger.total,h.covers x hx,h.backed.total_eq]

private theorem untouched {e l l'} (ok : LedgerEvent.apply l e = .ok l')
    {k : AssetKey} (outside : k ∉ e.touched) (zero : l.amount k = 0) : l'.amount k = 0 := by
  cases hr : e.retires k.definition with
  | false => rw [apply_frame ok outside hr, zero]
  | true =>
    cases e <;> simp [LedgerEvent.retires] at hr
    case retire d =>
      simp only [LedgerEvent.apply] at ok
      split at ok; · cases ok
      cases ok; simp [Ledger.amount, hr]

theorem event_solvent {e : LedgerEvent} {l l'} (h : e.apply l = .ok l') (safe : Solvent l) :
    Solvent l' := by
  obtain ⟨ks,base⟩ := safe
  let keys := extend ks e.touched
  have ext := extend_witness base e.touched
  refine ⟨keys, ext.unique, ?_, apply_backed h ext.unique (fun k hk => (extend_mem ..).2 (Or.inr hk)) ext.backed⟩
  intro k outside
  have miss : k ∉ ks ∧ k ∉ e.touched := by simpa [keys, extend_mem] using outside
  exact untouched h miss.2 (base.covers k miss.1)

theorem run_solvent {p : Prog σ α} {x w w'} (h : p.run w = .ok (x,w')) (safe : Solvent w.ledger) :
    Solvent w'.ledger := by
  have replaySafe {es : List LedgerEvent} {l l' : Ledger} (h : replay es l = .ok l')
      (s : Solvent l) : Solvent l' := by
    induction es generalizing l with
    | nil => cases h; exact s
    | cons e es ih =>
      obtain ⟨m,hm,ht⟩ := replay_cons_ok h
      exact ih ht (event_solvent hm s)
  exact replaySafe (run_replay h) safe

/-- Includes all mixtures of modeled registry operations and transaction rollback. -/
inductive Step : World σ → World σ → Prop where
  | transaction (w : World σ) (tx : Tx σ) : Step w (Tx.apply tx w)

theorem reachable {w w' : World σ} (h : Metadata.Reach Step w w')
    (safe : Solvent w.ledger) : Solvent w'.ledger := by
  induction h with
  | refl => exact safe
  | next _ step ih =>
    cases step with
    | transaction tx =>
      unfold Tx.apply
      rename_i before _
      cases he : tx.exec before with
      | error _ => exact ih
      | ok v => exact run_solvent he ih

end Iroha.Isi.Registry.Backing
