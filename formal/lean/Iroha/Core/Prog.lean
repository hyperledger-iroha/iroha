import Iroha.Core.Events

/-!
# Instruction programs

A handler is modelled as a `Prog`: it reads the whole world, refuses with an error, replaces its
family's own tables, changes permissions, and writes the shared ledger only through the primitive
ledger events. `run` gives a program its meaning; everything proved here holds for *every* program
and therefore for every modelled instruction.
-/

namespace Iroha

/-- A permission token: its registered name and its canonical scope arguments. -/
structure Perm where
  name : String
  scope : List Nat := []
  deriving DecidableEq, Repr, Inhabited

structure RoleId where
  id : Nat
  deriving DecidableEq, Repr, Inhabited

/-- Permission state: direct grants, role membership and role contents. -/
structure Authz where
  direct : AccountId → List Perm
  roles : AccountId → List RoleId
  rolePerms : RoleId → Option (List Perm)

/-- The account holds the permission directly or through one of its roles. -/
def Authz.holds (a : Authz) (who : AccountId) (p : Perm) : Bool :=
  (a.direct who).contains p ||
    (a.roles who).any (fun r => match a.rolePerms r with
      | some ps => ps.contains p
      | none => false)

/-- The state one instruction family can see: the shared ledger, permissions and its own tables. -/
structure World (σ : Type) where
  ledger : Ledger
  authz : Authz
  fam : σ

/-- A handler body. Continuations make every read explicit. -/
inductive Prog (σ : Type) (α : Type) : Type where
  | ret (a : α)
  | fail (e : Err)
  | view (k : World σ → Prog σ α)
  | setFam (s : σ) (k : Prog σ α)
  | setAuthz (a : Authz) (k : Prog σ α)
  | ledger (e : LedgerEvent) (k : Prog σ α)

namespace Prog
variable {σ α β : Type}

def bind : Prog σ α → (α → Prog σ β) → Prog σ β
  | .ret a, f => f a
  | .fail e, _ => .fail e
  | .view k, f => .view (fun w => (k w).bind f)
  | .setFam s k, f => .setFam s (k.bind f)
  | .setAuthz a k, f => .setAuthz a (k.bind f)
  | .ledger e k, f => .ledger e (k.bind f)

instance : Monad (Prog σ) where
  pure := .ret
  bind := bind

/-- Execute on an overlay: either a complete successor or an error and nothing. -/
def run : Prog σ α → World σ → Except Err (α × World σ)
  | .ret a, w => .ok (a, w)
  | .fail e, _ => .error e
  | .view k, w => (k w).run w
  | .setFam s k, w => k.run { w with fam := s }
  | .setAuthz a k, w => k.run { w with authz := a }
  | .ledger e k, w =>
    match e.apply w.ledger with
    | .error x => .error x
    | .ok l => k.run { w with ledger := l }

/-- The ledger events a run issues, in order. -/
def trace : Prog σ α → World σ → List LedgerEvent
  | .ret _, _ => []
  | .fail _, _ => []
  | .view k, w => (k w).trace w
  | .setFam s k, w => k.trace { w with fam := s }
  | .setAuthz a k, w => k.trace { w with authz := a }
  | .ledger e k, w =>
    match e.apply w.ledger with
    | .error _ => [e]
    | .ok l => e :: k.trace { w with ledger := l }

end Prog

/-! ## Writing handlers -/
section Dsl
variable {σ α : Type}

/-- Read the world. -/
def view : Prog σ (World σ) := .view (fun w => .ret w)
/-- Refuse. -/
def fail (e : Err) : Prog σ α := .fail e
/-- Continue only when `c` holds. -/
def require (c : Bool) (e : Err) : Prog σ Unit := if c then .ret () else .fail e
/-- Unwrap a lookup, refusing when it is absent. -/
def expect (o : Option α) (e : Err) : Prog σ α :=
  match o with
  | some a => .ret a
  | none => .fail e
/-- Require an absent lookup. -/
def expectNone (o : Option α) (e : Err) : Prog σ Unit :=
  match o with
  | some _ => .fail e
  | none => .ret ()
/-- Replace the family's tables. -/
def setFam (s : σ) : Prog σ Unit := .setFam s (.ret ())
/-- Update the family's tables. -/
def modifyFam (f : σ → σ) : Prog σ Unit := .view (fun w => .setFam (f w.fam) (.ret ()))
/-- Replace the permission state. -/
def setAuthz (a : Authz) : Prog σ Unit := .setAuthz a (.ret ())
/-- Write the shared ledger. -/
def ledger (e : LedgerEvent) : Prog σ Unit := .ledger e (.ret ())
/-- Exact movement. -/
def move (src dst : AssetKey) (q : Nat) : Prog σ Unit := ledger (.move src dst q)
/-- Issue units. -/
def mint (dst : AssetKey) (q : Nat) : Prog σ Unit := ledger (.mint dst q)
/-- Destroy units. -/
def burn (src : AssetKey) (q : Nat) : Prog σ Unit := ledger (.burn src q)
/-- Require that `who` holds `p`. -/
def requirePerm (who : AccountId) (p : Perm) : Prog σ Unit :=
  .view (fun w => require (w.authz.holds who p) .unauthorized)
/-- Run a list of programs in order. -/
def seq : List (Prog σ Unit) → Prog σ Unit
  | [] => .ret ()
  | p :: ps => p.bind (fun _ => seq ps)

end Dsl

/-! ## Execution equations (`isi` simp set) -/
section Equations
variable {σ α β : Type}

@[simp] theorem run_pure (a : α) (w : World σ) : (pure a : Prog σ α).run w = .ok (a, w) := rfl
@[simp] theorem run_ret (a : α) (w : World σ) : (Prog.ret a : Prog σ α).run w = .ok (a, w) := rfl

theorem run_bind' (p : Prog σ α) (f : α → Prog σ β) (w : World σ) :
    (p.bind f).run w = match p.run w with
      | .error e => .error e
      | .ok (a, w') => (f a).run w' := by
  induction p generalizing w with
  | ret a => rfl
  | fail e => rfl
  | view k ih => simpa [Prog.bind, Prog.run] using ih w w
  | setFam s k ih => simpa [Prog.bind, Prog.run] using ih _
  | setAuthz a k ih => simpa [Prog.bind, Prog.run] using ih _
  | ledger e k ih =>
    simp only [Prog.bind, Prog.run]
    cases e.apply w.ledger with
    | error x => rfl
    | ok l => simpa using ih _

@[simp] theorem run_bind (p : Prog σ α) (f : α → Prog σ β) (w : World σ) :
    (p >>= f).run w = match p.run w with
      | .error e => .error e
      | .ok (a, w') => (f a).run w' := run_bind' p f w

@[simp] theorem run_view (w : World σ) : (view : Prog σ (World σ)).run w = .ok (w, w) := rfl
@[simp] theorem run_fail (e : Err) (w : World σ) : (fail e : Prog σ α).run w = .error e := rfl
@[simp] theorem run_require (c : Bool) (e : Err) (w : World σ) :
    (require c e : Prog σ Unit).run w = if c then .ok ((), w) else .error e := by
  unfold require; split <;> rfl
@[simp] theorem run_expect (o : Option α) (e : Err) (w : World σ) :
    (expect o e : Prog σ α).run w = match o with
      | some a => .ok (a, w)
      | none => .error e := by
  unfold expect; split <;> rfl
@[simp] theorem run_expectNone (o : Option α) (e : Err) (w : World σ) :
    (expectNone o e : Prog σ Unit).run w = match o with
      | some _ => .error e
      | none => .ok ((), w) := by
  unfold expectNone; split <;> rfl
@[simp] theorem run_setFam (s : σ) (w : World σ) :
    (setFam s).run w = .ok ((), { w with fam := s }) := rfl
@[simp] theorem run_modifyFam (f : σ → σ) (w : World σ) :
    (modifyFam f).run w = .ok ((), { w with fam := f w.fam }) := rfl
@[simp] theorem run_setAuthz (a : Authz) (w : World σ) :
    (setAuthz a).run w = .ok ((), { w with authz := a }) := rfl
@[simp] theorem run_ledger (e : LedgerEvent) (w : World σ) :
    (ledger e).run w = match e.apply w.ledger with
      | .error x => .error x
      | .ok l => .ok ((), { w with ledger := l }) := by
  simp only [ledger, Prog.run]
@[simp] theorem run_requirePerm (who : AccountId) (p : Perm) (w : World σ) :
    (requirePerm who p).run w = if w.authz.holds who p then .ok ((), w) else .error .unauthorized :=
  run_require _ _ _
@[simp] theorem run_ite (c : Prop) [Decidable c] (p q : Prog σ α) (w : World σ) :
    (if c then p else q).run w = if c then p.run w else q.run w := by split <;> rfl

/-- A `match` on an `Except` succeeds exactly when both parts do. -/
theorem bind_ok_iff {p : Prog σ α} {f : α → Prog σ β} {w w' : World σ} {b : β} :
    (p >>= f).run w = .ok (b, w') ↔ ∃ a m, p.run w = .ok (a, m) ∧ (f a).run m = .ok (b, w') := by
  rw [run_bind]
  cases h : p.run w with
  | error e => simp
  | ok r =>
    obtain ⟨a, m⟩ := r
    constructor
    · intro hf; exact ⟨a, m, rfl, hf⟩
    · rintro ⟨a', m', he, hf⟩
      cases he; exact hf

theorem require_ok_iff {c : Bool} {e : Err} {w w' : World σ} {u : Unit} :
    (require c e : Prog σ Unit).run w = .ok (u, w') ↔ c = true ∧ w' = w := by
  rw [run_require]; by_cases h : c <;> simp [h, eq_comm]

theorem expect_ok_iff {o : Option α} {e : Err} {w w' : World σ} {a : α} :
    (expect o e : Prog σ α).run w = .ok (a, w') ↔ o = some a ∧ w' = w := by
  rw [run_expect]; cases o <;> simp [eq_comm]

theorem expectNone_ok_iff {o : Option α} {e : Err} {w w' : World σ} {u : Unit} :
    (expectNone o e : Prog σ Unit).run w = .ok (u, w') ↔ o = none ∧ w' = w := by
  rw [run_expectNone]; cases o <;> simp [eq_comm]

theorem requirePerm_ok_iff {who : AccountId} {p : Perm} {w w' : World σ} {u : Unit} :
    (requirePerm who p : Prog σ Unit).run w = .ok (u, w') ↔
      w.authz.holds who p = true ∧ w' = w := by
  rw [run_requirePerm]; by_cases h : w.authz.holds who p <;> simp [h, eq_comm]

theorem ledger_ok_iff {e : LedgerEvent} {w w' : World σ} {u : Unit} :
    (ledger e : Prog σ Unit).run w = .ok (u, w') ↔
      ∃ l, e.apply w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  rw [run_ledger]; cases e.apply w.ledger <;> simp [eq_comm]

theorem pure_ok_iff {a b : α} {w w' : World σ} :
    (pure a : Prog σ α).run w = .ok (b, w') ↔ b = a ∧ w' = w := by
  rw [run_pure]; simp [eq_comm]

theorem view_ok_iff {w w' v : World σ} :
    (view : Prog σ (World σ)).run w = .ok (v, w') ↔ v = w ∧ w' = w := by
  rw [run_view]; simp [eq_comm]

theorem fail_ok_iff {e : Err} {b : α} {w w' : World σ} :
    (fail e : Prog σ α).run w = .ok (b, w') ↔ False := by
  rw [run_fail]; simp

theorem setFam_ok_iff {s : σ} {w w' : World σ} {u : Unit} :
    (setFam s).run w = .ok (u, w') ↔ w' = { w with fam := s } := by
  rw [run_setFam]; simp [eq_comm]

theorem modifyFam_ok_iff {f : σ → σ} {w w' : World σ} {u : Unit} :
    (modifyFam f).run w = .ok (u, w') ↔ w' = { w with fam := f w.fam } := by
  rw [run_modifyFam]; simp [eq_comm]

theorem setAuthz_ok_iff {a : Authz} {w w' : World σ} {u : Unit} :
    (setAuthz a : Prog σ Unit).run w = .ok (u, w') ↔ w' = { w with authz := a } := by
  rw [run_setAuthz]; simp [eq_comm]

theorem move_ok_iff {s t : AssetKey} {q : Nat} {w w' : World σ} {u : Unit} :
    (move s t q : Prog σ Unit).run w = .ok (u, w') ↔
      ∃ l, w.ledger.move s t q = .ok l ∧ w' = { w with ledger := l } := ledger_ok_iff

theorem mint_ok_iff {t : AssetKey} {q : Nat} {w w' : World σ} {u : Unit} :
    (mint t q : Prog σ Unit).run w = .ok (u, w') ↔
      ∃ l, w.ledger.mint t q = .ok l ∧ w' = { w with ledger := l } := ledger_ok_iff

theorem burn_ok_iff {s : AssetKey} {q : Nat} {w w' : World σ} {u : Unit} :
    (burn s q : Prog σ Unit).run w = .ok (u, w') ↔
      ∃ l, w.ledger.burn s q = .ok l ∧ w' = { w with ledger := l } := ledger_ok_iff

theorem ite_ok_iff {c : Prop} [Decidable c] {p q : Prog σ α} {w w' : World σ} {b : α} :
    (if c then p else q).run w = .ok (b, w') ↔
      (c ∧ p.run w = .ok (b, w')) ∨ (¬ c ∧ q.run w = .ok (b, w')) := by
  by_cases h : c <;> simp [h]

end Equations

/-- Rewrite `(exec …).run w = .ok (a, w')` into its guards and its exact successor state. Unfold the
handler by listing it: `isi_ok [Foo.exec, Foo.helper]`. -/
syntax "isi_ok" (" [" Lean.Parser.Tactic.simpLemma,* "]")? : tactic

macro_rules
  | `(tactic| isi_ok) => `(tactic| isi_ok [])
  | `(tactic| isi_ok [$ts,*]) => `(tactic|
    simp only [$ts,*, bind_ok_iff, require_ok_iff, expect_ok_iff, expectNone_ok_iff,
      requirePerm_ok_iff, pure_ok_iff, view_ok_iff, fail_ok_iff, setFam_ok_iff, modifyFam_ok_iff,
      setAuthz_ok_iff, move_ok_iff, mint_ok_iff, burn_ok_iff, ledger_ok_iff,
      exists_and_left, exists_and_right, exists_eq_left, exists_eq_right, exists_eq_left',
      and_assoc, and_true, true_and, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true',
      beq_iff_eq, decide_eq_true_eq, exists_const, exists_eq, false_and, and_false, exists_false])

/-! ## A run's whole ledger effect is the replay of its trace -/
section Trace
variable {σ α : Type}

theorem run_replay {p : Prog σ α} {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) :
    replay (p.trace w) w.ledger = .ok w'.ledger := by
  induction p generalizing w with
  | ret a' => simp only [Prog.run, Except.ok.injEq, Prod.mk.injEq] at h; rw [← h.2]; rfl
  | fail e => cases h
  | view k ih => exact ih w h
  | setFam s k ih => exact ih (w := { w with fam := s }) h
  | setAuthz a' k ih => exact ih (w := { w with authz := a' }) h
  | ledger e k ih =>
    simp only [Prog.run] at h
    simp only [Prog.trace]
    cases he : e.apply w.ledger with
    | error x => rw [he] at h; cases h
    | ok l =>
      rw [he] at h
      simp only [replay, he]
      exact ih (w := { w with ledger := l }) h

/-- Backing is preserved by every instruction, whatever it does. -/
theorem run_backed {p : Prog σ α} {w w' : World σ} {a : α} (h : p.run w = .ok (a, w'))
    {ks : List AssetKey} (hn : ks.Nodup) (hk : ∀ k ∈ touchedKeys (p.trace w), k ∈ ks)
    (hb : w.ledger.Backed ks) : w'.ledger.Backed ks :=
  replay_backed (run_replay h) hn hk hb

/-- Supply changes by exactly the issued minus the destroyed units of the trace. -/
theorem run_supply {p : Prog σ α} {w w' : World σ} {a : α} (h : p.run w = .ok (a, w'))
    (d : AssetDefId) (hr : ∀ e ∈ p.trace w, e.retires d = false) :
    w'.ledger.supply d + burnedBy d (p.trace w) =
      w.ledger.supply d + mintedBy d (p.trace w) :=
  replay_supply (run_replay h) d hr

end Trace

/-! ## Effect classes

`p.Within c` says that no path of `p` uses an operation outside the class `c`. It is proved once
per instruction, mostly by the `effects` tactic, and gives every frame theorem below for free. -/

/-- What a program is allowed to write. -/
structure Effects where
  /-- Family tables. -/
  fam : Bool := false
  /-- Permission state. -/
  authz : Bool := false
  /-- Movements and relocations. -/
  moves : Bool := false
  /-- Issuance. -/
  mints : Bool := false
  /-- Destruction. -/
  burns : Bool := false
  /-- Account creation and removal, definition registration. -/
  registers : Bool := false
  /-- Definition removal. -/
  retires : Bool := false
  deriving DecidableEq, Repr

namespace Effects
/-- The event's class is allowed. -/
def allows (c : Effects) : LedgerEvent → Bool
  | .move .. | .relocate .. => c.moves
  | .mint .. => c.mints
  | .burn .. => c.burns
  | .account .. | .define .. => c.registers
  | .retire .. => c.retires

/-- Read-only. -/
def none : Effects := {}
/-- Family tables only: no value, permission or registration effect. -/
def tables : Effects := { fam := true }
/-- Family tables and value movements. -/
def transfers : Effects := { fam := true, moves := true }
end Effects

namespace Prog
variable {σ α β : Type}

/-- Every path stays inside the class. -/
def Within (c : Effects) : Prog σ α → Prop
  | .ret _ => True
  | .fail _ => True
  | .view k => ∀ w, (k w).Within c
  | .setFam _ k => c.fam = true ∧ k.Within c
  | .setAuthz _ k => c.authz = true ∧ k.Within c
  | .ledger e k => c.allows e = true ∧ k.Within c

theorem Within.bind {c : Effects} {p : Prog σ α} {f : α → Prog σ β}
    (hp : p.Within c) (hf : ∀ a, (f a).Within c) : (p >>= f).Within c := by
  show (p.bind f).Within c
  induction p with
  | ret a => exact hf a
  | fail e => trivial
  | view k ih => exact fun w => ih w (hp w)
  | setFam s k ih => exact ⟨hp.1, ih hp.2⟩
  | setAuthz a k ih => exact ⟨hp.1, ih hp.2⟩
  | ledger e k ih => exact ⟨hp.1, ih hp.2⟩

theorem Within.pure {c : Effects} (a : α) : (Pure.pure a : Prog σ α).Within c := trivial
theorem Within.ret {c : Effects} (a : α) : (Prog.ret a : Prog σ α).Within c := trivial
theorem Within.fail {c : Effects} (e : Err) : (Iroha.fail e : Prog σ α).Within c := trivial
theorem Within.fail' {c : Effects} (e : Err) : (Prog.fail e : Prog σ α).Within c := trivial
theorem Within.view {c : Effects} : (Iroha.view : Prog σ (World σ)).Within c := fun _ => trivial
theorem Within.require {c : Effects} (b : Bool) (e : Err) :
    (Iroha.require b e : Prog σ Unit).Within c := by unfold Iroha.require; split <;> trivial
theorem Within.expect {c : Effects} (o : Option α) (e : Err) :
    (Iroha.expect o e : Prog σ α).Within c := by unfold Iroha.expect; split <;> trivial
theorem Within.expectNone {c : Effects} (o : Option α) (e : Err) :
    (Iroha.expectNone o e : Prog σ Unit).Within c := by unfold Iroha.expectNone; split <;> trivial
theorem Within.requirePerm {c : Effects} (who : AccountId) (p : Perm) :
    (Iroha.requirePerm who p : Prog σ Unit).Within c := fun _ => Within.require _ _
theorem Within.setFam {c : Effects} (h : c.fam = true) (s : σ) :
    (Iroha.setFam s).Within c := ⟨h, trivial⟩
theorem Within.modifyFam {c : Effects} (h : c.fam = true) (f : σ → σ) :
    (Iroha.modifyFam f).Within c := fun _ => ⟨h, trivial⟩
theorem Within.setAuthz {c : Effects} (h : c.authz = true) (a : Authz) :
    (Iroha.setAuthz a : Prog σ Unit).Within c := ⟨h, trivial⟩
theorem Within.ledger {c : Effects} (e : LedgerEvent) (h : c.allows e = true) :
    (Iroha.ledger e : Prog σ Unit).Within c := ⟨h, trivial⟩
theorem Within.move {c : Effects} (s t : AssetKey) (q : Nat) (h : c.moves = true) :
    (Iroha.move s t q : Prog σ Unit).Within c := ⟨h, trivial⟩
theorem Within.mint {c : Effects} (t : AssetKey) (q : Nat) (h : c.mints = true) :
    (Iroha.mint t q : Prog σ Unit).Within c := ⟨h, trivial⟩
theorem Within.burn {c : Effects} (s : AssetKey) (q : Nat) (h : c.burns = true) :
    (Iroha.burn s q : Prog σ Unit).Within c := ⟨h, trivial⟩
theorem Within.seq {c : Effects} : ∀ {ps : List (Prog σ Unit)}, (∀ p ∈ ps, p.Within c) →
    (Iroha.seq ps).Within c
  | [], _ => trivial
  | _ :: _, h => Within.bind (h _ List.mem_cons_self)
      (fun _ => Within.seq (fun q hq => h q (List.mem_cons_of_mem _ hq)))

/-- Effects only grow. -/
theorem Within.mono {c c' : Effects} (hf : c.fam = true → c'.fam = true)
    (ha : c.authz = true → c'.authz = true) (he : ∀ e, c.allows e = true → c'.allows e = true)
    {p : Prog σ α} (h : p.Within c) : p.Within c' := by
  induction p with
  | ret a => trivial
  | fail e => trivial
  | view k ih => exact fun w => ih w (h w)
  | setFam s k ih => exact ⟨hf h.1, ih h.2⟩
  | setAuthz a k ih => exact ⟨ha h.1, ih h.2⟩
  | ledger e k ih => exact ⟨he e h.1, ih h.2⟩

theorem Within.trace_allows {c : Effects} {p : Prog σ α} (hp : p.Within c) (w : World σ) :
    ∀ e ∈ p.trace w, c.allows e = true := by
  induction p generalizing w with
  | ret a => intro e he; cases he
  | fail x => intro e he; cases he
  | view k ih => exact ih w (hp w) w
  | setFam s k ih => exact ih hp.2 _
  | setAuthz a k ih => exact ih hp.2 _
  | ledger e k ih =>
    intro e' he'
    simp only [Prog.trace] at he'
    cases ha : e.apply w.ledger with
    | error x => rw [ha] at he'; rw [List.mem_singleton.1 he']; exact hp.1
    | ok l =>
      rw [ha] at he'
      rcases List.mem_cons.1 he' with rfl | h
      · exact hp.1
      · exact ih hp.2 _ _ h

/-- No authority change: a program outside the `authz` class cannot escalate anyone's rights. -/
theorem Within.authz_eq {c : Effects} {p : Prog σ α} (hp : p.Within c) (hc : c.authz = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) : w'.authz = w.authz := by
  induction p generalizing w with
  | ret a' => cases h; rfl
  | fail e => cases h
  | view k ih => exact ih w (hp w) h
  | setFam s k ih => exact ih hp.2 (w := { w with fam := s }) h
  | setAuthz a' k ih => rw [hp.1] at hc; cases hc
  | ledger e k ih =>
    simp only [Prog.run] at h
    cases he : e.apply w.ledger with
    | error x => rw [he] at h; cases h
    | ok l => rw [he] at h; exact ih hp.2 (w := { w with ledger := l }) h

/-- No family change outside the `fam` class. -/
theorem Within.fam_eq {c : Effects} {p : Prog σ α} (hp : p.Within c) (hc : c.fam = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) : w'.fam = w.fam := by
  induction p generalizing w with
  | ret a' => cases h; rfl
  | fail e => cases h
  | view k ih => exact ih w (hp w) h
  | setFam s k ih => rw [hp.1] at hc; cases hc
  | setAuthz a' k ih => exact ih hp.2 (w := { w with authz := a' }) h
  | ledger e k ih =>
    simp only [Prog.run] at h
    cases he : e.apply w.ledger with
    | error x => rw [he] at h; cases h
    | ok l => rw [he] at h; exact ih hp.2 (w := { w with ledger := l }) h

/-- Conservation: a program that neither issues, destroys nor retires leaves every total alone. -/
theorem Within.supply_eq {c : Effects} {p : Prog σ α} (hp : p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) : w'.ledger.supply = w.ledger.supply := by
  refine replay_conserves_supply (run_replay h) (fun e he => ?_)
  have := hp.trace_allows w e he
  cases e <;> simp_all [Effects.allows, LedgerEvent.conserving]

/-- Conservation, stated on balances: over any complete key set, the sum of every definition's
balances is unchanged by a program that only moves value. -/
theorem Within.total_eq {c : Effects} {p : Prog σ α} (hp : p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) {ks : List AssetKey} (hn : ks.Nodup)
    (hk : ∀ k ∈ touchedKeys (p.trace w), k ∈ ks) (hbk : w.ledger.Backed ks) (d : AssetDefId) :
    w'.ledger.total d ks = w.ledger.total d ks := by
  rw [(run_backed h hn hk hbk).total_eq, hbk.total_eq, hp.supply_eq hm hb hr h]

/-- A program with no value effect at all leaves balances and totals untouched. -/
theorem Within.ledger_eq {c : Effects} {p : Prog σ α} (hp : p.Within c)
    (hv : c.moves = false) (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a, w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply := by
  refine replay_inert (run_replay h) (fun e he => ?_)
  have := hp.trace_allows w e he
  cases e <;> simp_all [Effects.allows, LedgerEvent.inert]

end Prog

/-- Prove `p.Within c` by following the handler's structure. Pass extra lemmas for helpers that
have their own `Within` theorem: `effects [helper_within]`. -/
syntax "effects" (" [" term,* "]")? : tactic

macro_rules
  | `(tactic| effects) => `(tactic| effects [])
  | `(tactic| effects [$ts,*]) => `(tactic|
    repeat (first
      $[| exact $ts]*
      $[| apply $ts]*
      | exact Prog.Within.pure _
      | exact Prog.Within.ret _
      | exact Prog.Within.fail _
      | exact Prog.Within.fail' _
      | exact Prog.Within.view
      | exact Prog.Within.require _ _
      | exact Prog.Within.expect _ _
      | exact Prog.Within.expectNone _ _
      | exact Prog.Within.requirePerm _ _
      | exact Prog.Within.setFam rfl _
      | exact Prog.Within.modifyFam rfl _
      | exact Prog.Within.setAuthz rfl _
      | exact Prog.Within.move _ _ _ rfl
      | exact Prog.Within.mint _ _ rfl
      | exact Prog.Within.burn _ _ rfl
      | exact Prog.Within.ledger _ rfl
      | refine Prog.Within.bind ?_ ?_
      | intro _
      | split))

end Iroha
