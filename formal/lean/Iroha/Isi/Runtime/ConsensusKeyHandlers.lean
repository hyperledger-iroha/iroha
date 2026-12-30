import Iroha.Isi.Runtime.ConsensusKeys

/-! RegisterConsensusKey, RotateConsensusKey and DisableConsensusKey. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

/-! ## Register -/

def registerGuards (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) (w : World State) : Guards :=
  [(w.authz.holds a manage, .unauthorized), (r.id == id, .malformed),
   ((w.fam.keys id).isNone, .alreadyExists)] ++
  validity c w.fam (scheduled w.fam r) none (w.fam.height == 1)

def register (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) : Prog State Unit :=
  update (registerGuards c a id r) (fun w => upsert w.fam (scheduled w.fam r))

def RegisterOk (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) (w : World State) : Prop :=
  w.authz.holds a manage = true ∧ r.id = id ∧ w.fam.keys id = none ∧
  ∀ g ∈ validity c w.fam (scheduled w.fam r) none (w.fam.height == 1), g.1 = true

theorem register_ok (c a id r) (w w' : World State) :
    (register c a id r).run w = .ok ((), w') ↔
      RegisterOk c a id r w ∧ w' = { w with fam := upsert w.fam (scheduled w.fam r) } := by
  simp only [register, update_ok, registerGuards, List.forall_mem_append, List.forall_mem_cons,
    List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq, Option.isNone_iff_eq_none,
    RegisterOk, and_assoc]

theorem register_within (c a id r) : (register c a id r).Within Effects.tables := update_within _ _

theorem register_authority {c a id r} {w w' : World State}
    (h : (register c a id r).run w = .ok ((), w')) : w.authz.holds a manage = true :=
  ((register_ok ..).1 h).1.1

/-- Possession was proved, and activation respects the lead except for genesis itself. -/
theorem register_window {c a id r} {w w' : World State}
    (h : (register c a id r).run w = .ok ((), w')) :
    w.fam.height ≤ r.activation ∧
      (satAdd w.fam.height w.fam.lead ≤ r.activation ∨ (w.fam.height = 1 ∧ r.activation = 1)) ∧
      (∀ e, r.expiry = some e → r.activation < e) ∧ popOk c r = true := by
  obtain ⟨a1, a2, a3, a4⟩ := validity_window ((register_ok ..).1 h).1.2.2.2
  refine ⟨a1, ?_, a3, a4⟩
  rcases a2 with q | ⟨q, q'⟩
  · exact Or.inl q
  · have hh : w.fam.height = 1 := by simpa using q
    exact Or.inr ⟨hh, by simpa [scheduled, hh] using q'⟩

/-! ## Rotate -/

def previous (s : State) (r : Key) : Option Key := r.replaces.bind s.keys

/-- The replaced record after `enforce_rotation_overlap` and the status change. -/
def retired (s : State) (r prev : Key) : Key :=
  { prev with
    status := .retiring
    expiry := some (prev.expiry.getD (satAdd r.activation s.overlap)) }

def rotateGuards (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) (w : World State) : Guards :=
  let s := w.fam
  [(w.authz.holds a manage, .unauthorized), (r.id == id, .malformed),
   ((previous s r).isSome, .notFound),
   ((previous s r).all (fun p => !bound s p.pub), .policy)] ++
  validity c s r r.replaces false ++
  [((previous s r).all (fun p => r.id.role == p.id.role), .policy),
   ((previous s r).all (fun p => p.status != .disabled), .policy),
   ((previous s r).all (fun p => p.expiry.all (fun e => decide (r.activation ≤ satAdd e s.overlap))), .policy),
   ((s.keys id).isNone, .alreadyExists)]

def rotateAfter (s : State) (r : Key) : State :=
  match r.replaces, previous s r with
  | some p, some prev =>
    upsert { s with keys := put s.keys p (some (retired s r prev)) } (scheduled s r)
  | _, _ => s

def rotate (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) : Prog State Unit :=
  update (rotateGuards c a id r) (fun w => rotateAfter w.fam r)

/-- Every condition of a rotation that replaces `prev`, stored under `p`. -/
structure RotateOk (c : Crypto) (a : AccountId) (id : KeyId) (r : Key) (p : KeyId) (prev : Key)
    (w : World State) : Prop where
  holds : w.authz.holds a manage = true
  named : r.id = id
  replaced : r.replaces = some p
  found : w.fam.keys p = some prev
  unbound : bound w.fam prev.pub = false
  valid : ∀ g ∈ validity c w.fam r r.replaces false, g.1 = true
  role : r.id.role = prev.id.role
  enabled : prev.status ≠ .disabled
  window : ∀ e, prev.expiry = some e → r.activation ≤ satAdd e w.fam.overlap
  fresh : w.fam.keys id = none

theorem rotate_ok (c a id r) (w w' : World State) :
    (rotate c a id r).run w = .ok ((), w') ↔
      ∃ p prev, RotateOk c a id r p prev w ∧
        w' = { w with fam := upsert { w.fam with keys := put w.fam.keys p (some (retired w.fam r prev)) }
                                (scheduled w.fam r) } := by
  rw [rotate, update_ok]
  simp only [rotateGuards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, and_true, beq_iff_eq, Option.isNone_iff_eq_none, and_assoc]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, rfl⟩
    cases hr : r.replaces with
    | none => simp [previous, hr] at h3
    | some p =>
      cases hk : w.fam.keys p with
      | none => simp [previous, hr, hk] at h3
      | some prev =>
        have hp : previous w.fam r = some prev := by simp [previous, hr, hk]
        rw [hp] at h4 h6 h7 h8
        refine ⟨p, prev, ⟨h1, h2, hr, hk, ?_, h5, ?_, ?_, ?_, h9⟩, ?_⟩
        · simpa using h4
        · simpa using h6
        · simpa using h7
        · intro e he; simpa [he] using h8
        · simp [rotateAfter, hr, hp]
  · rintro ⟨p, prev, ok, rfl⟩
    have hp : previous w.fam r = some prev := by simp [previous, ok.replaced, ok.found]
    refine ⟨ok.holds, ok.named, by simp [hp], by simp [hp, ok.unbound], ok.valid,
      by simp [hp, ok.role], by simp [hp, ok.enabled], ?_, ok.fresh, ?_⟩
    · rw [hp]
      cases he : prev.expiry with
      | none => simp [he]
      | some e => simp [he, ok.window e he]
    · simp [rotateAfter, hp, ok.replaced]

theorem rotate_within (c a id r) : (rotate c a id r).Within Effects.tables := update_within _ _

theorem rotate_authority {c a id r} {w w' : World State}
    (h : (rotate c a id r).run w = .ok ((), w')) : w.authz.holds a manage = true := by
  obtain ⟨_, _, ok, _⟩ := (rotate_ok ..).1 h; exact ok.holds

/-- A rotation never uses the genesis fast path: the replacement waits out the whole lead, proves
possession, keeps the role, and starts no later than the overlap after the old key's expiry. -/
theorem rotate_window {c a id r} {w w' : World State}
    (h : (rotate c a id r).run w = .ok ((), w')) :
    satAdd w.fam.height w.fam.lead ≤ r.activation ∧ popOk c r = true ∧
      ∃ p prev, r.replaces = some p ∧ w.fam.keys p = some prev ∧ prev.status ≠ .disabled ∧
        r.id.role = prev.id.role ∧
        (∀ e, prev.expiry = some e → r.activation ≤ satAdd e w.fam.overlap) := by
  obtain ⟨p, prev, ok, _⟩ := (rotate_ok ..).1 h
  obtain ⟨_, l, _, pop⟩ := validity_window ok.valid
  refine ⟨?_, pop, p, prev, ok.replaced, ok.found, ok.enabled, ok.role, ok.window⟩
  simpa using l

/-- The replaced key always leaves with an expiry. Without an earlier one it is exactly the
overlap after the replacement's activation. -/
theorem rotate_retires {c a id r} {w w' : World State}
    (h : (rotate c a id r).run w = .ok ((), w')) :
    ∃ p prev, r.replaces = some p ∧ w.fam.keys p = some prev ∧
      w'.fam.keys p = some (retired w.fam r prev) ∧
      w'.fam.keys id = some (scheduled w.fam r) := by
  obtain ⟨p, prev, ok, rfl⟩ := (rotate_ok ..).1 h
  have hn : p ≠ r.id := by
    intro e; have := ok.fresh; rw [← ok.named, ← e, ok.found] at this; cases this
  refine ⟨p, prev, ok.replaced, ok.found, ?_, ?_⟩
  · have hn' : p ≠ (scheduled w.fam r).id := hn
    simp only [upsert_keys_ne hn', put_self]
  · rw [← ok.named]
    exact upsert_keys_self _ (scheduled w.fam r)

/-! ## Disable -/

def disabledRow (s : State) (k : Key) : Key :=
  { k with status := .disabled, expiry := some (k.expiry.getD s.height) }

def disableGuards (a : AccountId) (id : KeyId) (w : World State) : Guards :=
  [(w.authz.holds a manage, .unauthorized), ((w.fam.keys id).isSome, .notFound),
   ((w.fam.keys id).all (fun k => !bound w.fam k.pub), .policy)]

def disableAfter (s : State) (id : KeyId) : State :=
  match s.keys id with
  | some k => { s with keys := put s.keys id (some (disabledRow s k))
                       byPk := if (ids s k.pub).contains id then s.byPk
                               else put s.byPk k.pub (some (ids s k.pub ++ [id])) }
  | none => s

def disable (a : AccountId) (id : KeyId) : Prog State Unit :=
  update (disableGuards a id) (fun w => disableAfter w.fam id)

theorem disable_ok (a id) (w w' : World State) :
    (disable a id).run w = .ok ((), w') ↔
      w.authz.holds a manage = true ∧
      (∃ k, w.fam.keys id = some k ∧ bound w.fam k.pub = false) ∧
      w' = { w with fam := disableAfter w.fam id } := by
  rw [disable, update_ok]
  simp only [disableGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, and_assoc]
  cases h : w.fam.keys id with
  | none => simp
  | some k => simp

theorem disable_within (a id) : (disable a id).Within Effects.tables := update_within _ _

theorem disable_authority {a id} {w w' : World State}
    (h : (disable a id).run w = .ok ((), w')) : w.authz.holds a manage = true :=
  ((disable_ok ..).1 h).1

/-- A disabled record is not live at any height, whatever the grace windows. -/
theorem disable_kills {a id} {w w' : World State} (h : (disable a id).run w = .ok ((), w')) :
    ∃ k, w'.fam.keys id = some k ∧ k.status = .disabled ∧ ∀ height grace, live k height grace = false := by
  obtain ⟨_, ⟨k, hk, _⟩, rfl⟩ := (disable_ok ..).1 h
  exact ⟨disabledRow w.fam k, by simp [disableAfter, hk], rfl, by intros; simp [live, disabledRow]⟩

end Iroha.Isi.Runtime.ConsensusKeys
