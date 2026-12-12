import Iroha.Core.Prog

/-!
# Transactions and blocks

A transaction executes its instructions in order on one overlay and is committed only when all of
them succeed (`StateTransaction::apply`). A block applies its transactions in order. Families are
combined by `Prog.lift`, so the theorems below cover transactions that mix instructions of every
family.
-/

namespace Iroha
variable {σ Γ α : Type}

/-! ## Embedding a family into the complete state -/

/-- How one family's tables sit inside the complete family state. -/
structure Lens (Γ σ : Type) where
  get : Γ → σ
  put : Γ → σ → Γ
  get_put : ∀ g s, get (put g s) = s
  put_put : ∀ g s t, put (put g s) t = put g t
  put_get : ∀ g, put g (get g) = g

/-- Run a family program against the complete state. -/
def Prog.lift (L : Lens Γ σ) : Prog σ α → Prog Γ α
  | .ret a => .ret a
  | .fail e => .fail e
  | .view k => .view (fun w => (k ⟨w.ledger, w.authz, L.get w.fam⟩).lift L)
  | .setFam s k => .view (fun w => .setFam (L.put w.fam s) (k.lift L))
  | .setAuthz a k => .setAuthz a (k.lift L)
  | .ledger e k => .ledger e (k.lift L)

/-- Lifting changes nothing except where the family's tables live: every other family is framed. -/
theorem Prog.run_lift (L : Lens Γ σ) (p : Prog σ α) (w : World Γ) :
    (p.lift L).run w = match p.run ⟨w.ledger, w.authz, L.get w.fam⟩ with
      | .error e => .error e
      | .ok (a, w') => .ok (a, ⟨w'.ledger, w'.authz, L.put w.fam w'.fam⟩) := by
  induction p generalizing w with
  | ret a => simp [lift, run, L.put_get]
  | fail e => rfl
  | view k ih => simpa [lift, run] using ih _ w
  | setFam s k ih => simp only [lift, run, ih, L.get_put, L.put_put]
  | setAuthz a k ih => simp only [lift, run, ih]
  | ledger e k ih =>
    simp only [lift, run]
    cases e.apply w.ledger with
    | error x => rfl
    | ok l => exact ih ⟨l, w.authz, w.fam⟩

theorem Prog.Within.lift {c : Effects} (L : Lens Γ σ) {p : Prog σ α} (h : p.Within c) :
    (p.lift L).Within c := by
  induction p with
  | ret a => trivial
  | fail e => trivial
  | view k ih => exact fun w => ih _ (h _)
  | setFam s k ih => exact fun _ => ⟨h.1, ih h.2⟩
  | setAuthz a k ih => exact ⟨h.1, ih h.2⟩
  | ledger e k ih => exact ⟨h.1, ih h.2⟩

/-! ## Atomicity -/

/-- A transaction is a list of instructions. -/
abbrev Tx (Γ : Type) := List (Prog Γ Unit)

/-- Execute every instruction on one overlay. -/
def Tx.exec (tx : Tx Γ) (w : World Γ) : Except Err (Unit × World Γ) := (seq tx).run w

/-- Commit the overlay, or drop it. -/
def Tx.apply (tx : Tx Γ) (w : World Γ) : World Γ :=
  match tx.exec w with
  | .ok (_, w') => w'
  | .error _ => w

/-- Execute a block: every transaction commits or leaves no trace. -/
def Block.apply : List (Tx Γ) → World Γ → World Γ
  | [], w => w
  | tx :: txs, w => Block.apply txs (tx.apply w)

/-- All or nothing: a rejected transaction changes nothing. -/
theorem Tx.atomic (tx : Tx Γ) (w : World Γ) {e : Err} (h : tx.exec w = .error e) :
    tx.apply w = w := by
  unfold Tx.apply; rw [h]

/-- A committed transaction is exactly its complete execution. -/
theorem Tx.commit (tx : Tx Γ) {w w' : World Γ} (h : tx.exec w = .ok ((), w')) :
    tx.apply w = w' := by
  unfold Tx.apply; rw [h]

/-- If any instruction fails, no instruction of the transaction has an effect. -/
theorem Tx.fail_anywhere {pre post : Tx Γ} {p : Prog Γ Unit} {w m : World Γ} {e : Err}
    (hpre : Tx.exec pre w = .ok ((), m)) (hp : p.run m = .error e) :
    Tx.apply (pre ++ p :: post) w = w := by
  refine Tx.atomic _ w (e := e) ?_
  induction pre generalizing w with
  | nil =>
    cases hpre
    show ((p.bind fun _ => seq post)).run _ = _
    rw [run_bind', hp]
  | cons q qs ih =>
    show (q.bind fun _ => seq (qs ++ p :: post)).run w = _
    have hq : (q.bind fun _ => seq qs).run w = .ok ((), m) := hpre
    rw [run_bind'] at hq ⊢
    cases hqr : q.run w with
    | error x => rw [hqr] at hq; cases hq
    | ok r =>
      obtain ⟨u, w₁⟩ := r
      rw [hqr] at hq
      exact ih hq

/-! ## Solvency of whole transactions and blocks -/

/-- Over the complete key set, a transaction of any instructions preserves backing. -/
theorem Tx.backed (tx : Tx Γ) {w : World Γ} {ks : List AssetKey} (hn : ks.Nodup)
    (hk : ∀ k ∈ touchedKeys ((seq tx).trace w), k ∈ ks) (hb : w.ledger.Backed ks) :
    (tx.apply w).ledger.Backed ks := by
  unfold Tx.apply
  cases h : tx.exec w with
  | error e => exact hb
  | ok r =>
    obtain ⟨u, w'⟩ := r
    exact run_backed h hn hk hb

/-- Every ledger key any transaction of the block touches. -/
def Block.touched : List (Tx Γ) → World Γ → List AssetKey
  | [], _ => []
  | tx :: txs, w => touchedKeys ((seq tx).trace w) ++ Block.touched txs (tx.apply w)

/-- A block of arbitrary transactions preserves backing: totals always equal balances. -/
theorem Block.backed (txs : List (Tx Γ)) {w : World Γ} {ks : List AssetKey} (hn : ks.Nodup)
    (hk : ∀ k ∈ Block.touched txs w, k ∈ ks) (hb : w.ledger.Backed ks) :
    (Block.apply txs w).ledger.Backed ks := by
  induction txs generalizing w with
  | nil => exact hb
  | cons tx txs ih =>
    simp only [Block.touched, List.mem_append] at hk
    exact ih (fun k h => hk k (Or.inr h)) (Tx.backed tx hn (fun k h => hk k (Or.inl h)) hb)

/-- A transaction whose instructions all stay inside a value-conserving class leaves every
definition total unchanged. -/
theorem Tx.conserves {c : Effects} (tx : Tx Γ) (hc : ∀ p ∈ tx, p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false) (w : World Γ) :
    (tx.apply w).ledger.supply = w.ledger.supply := by
  unfold Tx.apply
  cases h : tx.exec w with
  | error e => rfl
  | ok r =>
    obtain ⟨u, w'⟩ := r
    exact (Prog.Within.seq hc).supply_eq hm hb hr h

/-- A transaction whose instructions never touch permissions cannot escalate anyone's rights. -/
theorem Tx.no_escalation {c : Effects} (tx : Tx Γ) (hc : ∀ p ∈ tx, p.Within c)
    (ha : c.authz = false) (w : World Γ) : (tx.apply w).authz = w.authz := by
  unfold Tx.apply
  cases h : tx.exec w with
  | error e => rfl
  | ok r =>
    obtain ⟨u, w'⟩ := r
    exact (Prog.Within.seq hc).authz_eq ha h

end Iroha
