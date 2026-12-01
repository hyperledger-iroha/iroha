import Iroha.Isi.Runtime.ObligationTypes

/-! RegisterRuntimeObligationV1 and CompleteRuntimeObligationV1. The obligation identity is the hash
of its owner, so the table is keyed by the owner. -/

namespace Iroha.Isi.Runtime.Obligation

/-- One committed instruction: its wire identifier if it has one, whether this release kept it
opaque, whether it is one of the lifecycle's own, and its envelope identity. -/
structure Instr where
  wire : Option Nat
  isOpaque : Bool
  lifecycle : Bool
  envelope : Nat

structure Request where
  contract : Option Nat
  kind : Kind
  expiresMs : Nat
  effects : List Instr

def maxLifetime : Nat := 30 * 24 * 60 * 60 * 1000

def usable (i : Instr) : Bool := i.wire.isSome && !i.isOpaque && !i.lifecycle

def distinct : List Nat → Bool
  | [] => true
  | x :: xs => !xs.contains x && distinct xs

/-- `terminal_effects`. -/
def effectGuards (is : List Instr) : Guards :=
  [(!is.isEmpty && decide (is.length ≤ 16), .malformed), (is.all usable, .malformed),
   (distinct (is.map Instr.envelope), .malformed)]

def insertEffect (x : Effect) (l : List Effect) : List Effect :=
  l.filter (fun y => decide (y.envelope < x.envelope)) ++ x :: l.filter (fun y => decide (x.envelope < y.envelope))

def committed (is : List Instr) : List Effect :=
  is.foldl (fun acc i => insertEffect ⟨i.envelope, i.wire.getD 0, false⟩ acc) []

def insertNat (x : Nat) (l : List Nat) : List Nat :=
  l.filter (fun y => decide (y < x)) ++ x :: l.filter (fun y => decide (x < y))

def wiresOf (is : List Instr) : List Nat := is.foldl (fun acc i => insertNat (i.wire.getD 0) acc) []

/-- `check_registration`. -/
def registrationGuards (k : Kind) (expires now : Nat) : Guards :=
  [(k == .escrow || k == .pendingConsent || k == .scheduledTrigger, .closed),
   (decide (now < expires) && decide (expires - now ≤ maxLifetime), .policy)]

/-- `fetch_contract_lifecycle_binding` succeeds with a binding. -/
def fetched (w : World State) (ct : Nat) : Bool :=
  (w.fam.lifecycles ct).any fun l => l.valid && w.ledger.account l.subject &&
    l.activeHash == w.fam.instances ct

/-- `contract_owner`: the controlling account of the contract. -/
def controller (w : World State) (ct : Nat) : Option AccountId :=
  if fetched w ct then (w.fam.lifecycles ct).bind Lifecycle.owner else none

def ownerGuards (a : AccountId) (w : World State) : Option Nat → Guards
  | none => []
  | some ct => [(fetched w ct, .notFound), ((controller w ct).isSome, .policy),
      (controller w ct == some a, .unauthorized)]

def ownerOf (a : AccountId) (w : World State) : Option Nat → AccountId
  | none => a
  | some ct => ((w.fam.lifecycles ct).map Lifecycle.subject).getD a

/-- `ensure_new_capture`: no named host profile of the capture is restricted. -/
def profilesOpen (e : Env) (s : Selection) (c : Capture) (height : Nat) : Bool :=
  c.hostProfiles.all fun d => !e.named d || !blocking s d height

def registerGuards (e : Env) (a : AccountId) (q : Request) (w : World State) : Guards :=
  let s := w.fam
  registrationGuards q.kind q.expiresMs s.nowMs ++ effectGuards q.effects ++ ownerGuards a w q.contract ++
  captureGuards e s.defs s.executing (wiresOf q.effects) s.height ++
  [(profilesOpen e s.executing (captureOf e s.defs s.executing (wiresOf q.effects)) s.height, .policy)]

def recordOf (e : Env) (owner : AccountId) (q : Request) (s : State) : Record :=
  ⟨owner, q.contract, q.kind, s.height, q.expiresMs,
   captureOf e s.defs s.executing (wiresOf q.effects), committed q.effects⟩

def registerAfter (e : Env) (a : AccountId) (q : Request) (w : World State) : State :=
  let owner := ownerOf a w q.contract
  { w.fam with records := put w.fam.records owner (some (recordOf e owner q w.fam)) }

def register (e : Env) (a : AccountId) (q : Request) : Prog State Unit :=
  update (registerGuards e a q) (registerAfter e a q)

structure RegisterOk (e : Env) (a : AccountId) (q : Request) (w : World State) : Prop where
  kind : ∀ g ∈ registrationGuards q.kind q.expiresMs w.fam.nowMs, g.1 = true
  effects : ∀ g ∈ effectGuards q.effects, g.1 = true
  owner : ∀ g ∈ ownerGuards a w q.contract, g.1 = true
  capture : ∀ g ∈ captureGuards e w.fam.defs w.fam.executing (wiresOf q.effects) w.fam.height, g.1 = true
  profiles : profilesOpen e w.fam.executing
    (captureOf e w.fam.defs w.fam.executing (wiresOf q.effects)) w.fam.height = true

theorem register_ok (e a q) (w w' : World State) :
    (register e a q).run w = .ok ((), w') ↔
      RegisterOk e a q w ∧ w' = { w with fam := registerAfter e a q w } := by
  rw [register, update_ok]
  simp only [registerGuards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, and_true, and_assoc]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, rfl⟩; exact ⟨⟨h1, h2, h3, h4, h5⟩, rfl⟩
  · rintro ⟨k, rfl⟩; exact ⟨k.kind, k.effects, k.owner, k.capture, k.profiles, rfl⟩

theorem register_within (e a q) : (register e a q).Within Effects.tables := update_within _ _

/-- The owner is the caller itself, or the subject of a contract whose lifecycle the caller controls. -/
theorem register_authority {e a q} {w w' : World State}
    (h : (register e a q).run w = .ok ((), w')) :
    match q.contract with
    | none => ownerOf a w q.contract = a
    | some ct => controller w ct = some a ∧
        ∃ l, w.fam.lifecycles ct = some l ∧ ownerOf a w q.contract = l.subject := by
  have o := ((register_ok ..).1 h).1.owner
  cases hc : q.contract with
  | none => rfl
  | some ct =>
    rw [hc] at o
    simp only [ownerGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
      and_true, beq_iff_eq] at o
    refine ⟨o.2.2, ?_⟩
    cases hl : w.fam.lifecycles ct with
    | none => simp [fetched, hl] at o
    | some l => exact ⟨l, rfl, by simp [ownerOf, hl]⟩

/-- A registration expires within the bound, commits at most sixteen usable instructions and starts
with every effect still to perform. -/
theorem register_bounds {e a q} {w w' : World State}
    (h : (register e a q).run w = .ok ((), w')) :
    w.fam.nowMs < q.expiresMs ∧ q.expiresMs ≤ w.fam.nowMs + maxLifetime ∧ q.effects ≠ [] ∧
      q.effects.length ≤ 16 ∧ ∀ i ∈ q.effects, usable i = true := by
  have k := ((register_ok ..).1 h).1
  have k1 := k.kind
  have k2 := k.effects
  simp only [registrationGuards, effectGuards, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true',
    List.isEmpty_eq_false_iff, List.all_eq_true] at k1 k2
  refine ⟨k1.2.1, by omega, k2.1.1, k2.1.2, k2.2.1⟩

theorem register_unperformed {e a q} {w w' : World State}
    (h : (register e a q).run w = .ok ((), w')) :
    ∃ r, w'.fam.records (ownerOf a w q.contract) = some r ∧ r.owner = ownerOf a w q.contract ∧
      r.effects = committed q.effects := by
  obtain ⟨_, rfl⟩ := (register_ok ..).1 h
  exact ⟨recordOf e (ownerOf a w q.contract) q w.fam, put_self _ _ _, rfl, rfl⟩

/-! ## Complete -/

def entitled (a : AccountId) (w : World State) (r : Record) : Bool :=
  r.owner == a || !live r w.fam.nowMs || r.contract.any (fun ct => controller w ct == some a)

def complete (a owner : AccountId) : Prog State Unit :=
  update (fun w => [((w.fam.records owner).isSome, .notFound),
      ((w.fam.records owner).all (entitled a w), .unauthorized)])
    (fun w => { w.fam with records := put w.fam.records owner none })

theorem complete_ok (a owner) (w w' : World State) :
    (complete a owner).run w = .ok ((), w') ↔
      ∃ r, w.fam.records owner = some r ∧ entitled a w r = true ∧
        w' = { w with fam := { w.fam with records := put w.fam.records owner none } } := by
  rw [complete, update_ok]
  simp only [List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true]
  cases w.fam.records owner with
  | none => simp
  | some r => simp

theorem complete_within (a owner) : (complete a owner).Within Effects.tables := update_within _ _

/-- Only the owner or the contract's current controller ends a live obligation. -/
theorem complete_authority {a owner} {w w' : World State}
    (h : (complete a owner).run w = .ok ((), w')) :
    ∃ r, w.fam.records owner = some r ∧ (r.owner = a ∨ live r w.fam.nowMs = false ∨
      ∃ ct, r.contract = some ct ∧ controller w ct = some a) := by
  obtain ⟨r, hr, e, _⟩ := (complete_ok ..).1 h
  refine ⟨r, hr, ?_⟩
  simp only [entitled, Bool.or_eq_true, beq_iff_eq, Bool.not_eq_true'] at e
  rcases e with (e | e) | e
  · exact Or.inl e
  · exact Or.inr (Or.inl e)
  · cases hc : r.contract with
    | none => simp [hc] at e
    | some ct => exact Or.inr (Or.inr ⟨ct, rfl, by simpa [hc] using e⟩)

/-- Completed once: the record is gone, so a second completion is refused for everyone. -/
theorem complete_once {a owner} {w w' : World State} (h : (complete a owner).run w = .ok ((), w'))
    (b : AccountId) : (complete b owner).run w' = .error .notFound := by
  obtain ⟨r, _, _, rfl⟩ := (complete_ok ..).1 h
  simp [complete, update, enforce]

end Iroha.Isi.Runtime.Obligation
