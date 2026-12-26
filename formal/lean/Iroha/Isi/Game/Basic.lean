import Iroha.Core.Catalog

/-! Small program combinators shared by the game, partition and Kaigi models. Guard lists keep the
handler's rejection order; `ledgers` replays an exact list of primitive ledger events. -/

namespace Iroha.Isi.Game

def u64Max : Nat := 2 ^ 64 - 1
def u32Max : Nat := 2 ^ 32 - 1

/-- Function update of a table. -/
def put {α β : Type} [DecidableEq α] (f : α → β) (k : α) (v : β) : α → β :=
  fun i => if i = k then v else f i

@[simp] theorem put_at {α β : Type} [DecidableEq α] (f : α → β) (k : α) (v : β) :
    put f k v k = v := by simp [put]
theorem put_other {α β : Type} [DecidableEq α] (f : α → β) {k i : α} (v : β) (h : i ≠ k) :
    put f k v i = f i := by simp [put, h]

/-- Ordered rejections of a handler. -/
abbrev Guards := List (Bool × Err)

def checkAll {σ : Type} : Guards → Prog σ Unit
  | [] => pure ()
  | (ok, e) :: rest => do require ok e; checkAll rest

/-- Every rejection was avoided. -/
def Passed (gs : Guards) : Prop := ∀ g ∈ gs, g.1 = true

theorem passed_nil : Passed [] := by simp [Passed]
theorem passed_cons {b : Bool} {e : Err} {gs : Guards} :
    Passed ((b, e) :: gs) ↔ b = true ∧ Passed gs := by simp [Passed]
theorem passed_append {gs hs : Guards} : Passed (gs ++ hs) ↔ Passed gs ∧ Passed hs := by
  simp only [Passed, List.mem_append]
  exact ⟨fun h => ⟨fun g m => h g (.inl m), fun g m => h g (.inr m)⟩,
    fun h g m => m.elim (h.1 g) (h.2 g)⟩

theorem checkAll_ok {σ : Type} {gs : Guards} {w w' : World σ} {u : Unit} :
    (checkAll gs).run w = .ok (u, w') ↔ Passed gs ∧ w' = w := by
  cases u
  induction gs generalizing w w' with
  | nil =>
    show (pure () : Prog σ Unit).run w = _ ↔ _
    rw [pure_ok_iff]; simp [passed_nil]
  | cons g rest ih =>
    rcases g with ⟨b, e⟩
    cases b <;> simp [checkAll, ih, passed_cons]

theorem checkAll_within {σ : Type} {c : Effects} (gs : Guards) :
    (checkAll (σ := σ) gs).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure ()
  | cons g rest ih => exact Prog.Within.bind (Prog.Within.require _ _) (fun _ => ih)

/-- Ordered ledger events. -/
def ledgers {σ : Type} : List LedgerEvent → Prog σ Unit
  | [] => pure ()
  | e :: es => do ledger e; ledgers es

theorem ledgers_ok {σ : Type} {es : List LedgerEvent} {w w' : World σ} {u : Unit} :
    (ledgers es).run w = .ok (u, w') ↔
      ∃ l, replay es w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  cases u
  induction es generalizing w with
  | nil => simp [ledgers, replay, eq_comm]
  | cons e es ih =>
    simp only [ledgers, bind_ok_iff, ledger_ok_iff, replay]
    cases h : e.apply w.ledger with
    | error x => simp
    | ok l => simp [ih]

theorem ledgers_within {σ : Type} {c : Effects} {es : List LedgerEvent}
    (h : ∀ e ∈ es, c.allows e = true) : (ledgers (σ := σ) es).Within c := by
  induction es with
  | nil => exact Prog.Within.pure ()
  | cons e es ih =>
    exact Prog.Within.bind (Prog.Within.ledger _ (h e (by simp)))
      (fun _ => ih (fun x hx => h x (by simp [hx])))

/-- Movements, account creations and family tables: what a custody handler may write. -/
def custodyEffects : Effects := { fam := true, moves := true, registers := true }

/-- A run that stays inside a conserving class leaves every definition total alone. -/
theorem conserves {σ α : Type} {p : Prog σ α} (h : p.Within custodyEffects) {w w' : World σ} {a : α}
    (hr : p.run w = .ok (a, w')) : w'.ledger.supply = w.ledger.supply :=
  h.supply_eq rfl rfl rfl hr

/-- A movement event. -/
abbrev Move := AssetKey × AssetKey × Nat
def moveEvent (m : Move) : LedgerEvent := .move m.1 m.2.1 m.2.2

theorem moveEvents_allowed {c : Effects} (hc : c.moves = true) (ms : List Move) :
    ∀ e ∈ ms.map moveEvent, c.allows e = true := by
  intro e he
  obtain ⟨m, _, rfl⟩ := List.mem_map.1 he
  exact hc

/-- Movements whose keys avoid `k` leave the balance of `k` alone. -/
theorem replay_moves_frame {ms : List Move} {l l' : Ledger} {k : AssetKey}
    (h : replay (ms.map moveEvent) l = .ok l') (hk : ∀ m ∈ ms, m.1 ≠ k ∧ m.2.1 ≠ k) :
    l'.amount k = l.amount k := by
  induction ms generalizing l with
  | nil => simp [replay] at h; rw [h]
  | cons m ms ih =>
    simp only [List.map_cons, replay, moveEvent, LedgerEvent.apply] at h
    cases hm : l.move m.1 m.2.1 m.2.2 with
    | error e => rw [hm] at h; cases h
    | ok l₁ =>
      rw [hm] at h
      rw [ih h (fun x hx => hk x (by simp [hx]))]
      obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
      rw [ham k]
      have := hk m (by simp)
      by_cases he : m.1 = m.2.1
      · simp [he]
      · simp [he, Ne.symm this.1, Ne.symm this.2]

/-- A replay of movements preserves the account table and every numeric specification. -/
theorem replay_moves_static {ms : List Move} {l l' : Ledger}
    (h : replay (ms.map moveEvent) l = .ok l') : l'.account = l.account ∧ l'.spec = l.spec := by
  induction ms generalizing l with
  | nil => simp [replay] at h; subst h; exact ⟨rfl, rfl⟩
  | cons m ms ih =>
    simp only [List.map_cons, replay, moveEvent, LedgerEvent.apply] at h
    cases hm : l.move m.1 m.2.1 m.2.2 with
    | error e => rw [hm] at h; cases h
    | ok l₁ =>
      rw [hm] at h
      obtain ⟨_, _, _, _, _, _, hs, ha, _⟩ := Ledger.move_ok hm
      have := ih h
      exact ⟨this.1.trans ha, this.2.trans hs⟩

attribute [irreducible] checkAll ledgers

end Iroha.Isi.Game
