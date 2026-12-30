import Iroha.Isi.Runtime.Common

/-! ContainRuntimeV1: the emergency panel restricts definitions for a bounded lease. Canonical
containment identities, endorsement signatures and the fixed wire-prefix tests are parameters. -/

namespace Iroha.Isi.Runtime.Containment

inductive Level | deprecated | closed | completionOnly | disabled deriving DecidableEq

/-- `RestrictionV1` with its starting height. -/
structure Restriction where
  level : Level
  start : Nat
  deriving DecidableEq

def rank : Level → Nat
  | .deprecated => 0
  | .closed => 1
  | .completionOnly => 2
  | .disabled => 3

inductive Kind | admissionClosed | completionOnly deriving DecidableEq
inductive Definition | interface | implementation | migration | other deriving DecidableEq

structure Binding where
  wire : Nat
  interface : Nat
  implementation : Nat

structure Panel where
  primary : List Nat
  backup : List Nat
  threshold : Nat
  minLease : Nat
  maxLease : Nat
  termUntil : Nat

structure Request where
  network : Nat
  universal : Bool
  incident : Nat
  targets : List Nat
  kind : Kind
  leaseUntil : Nat
  deriving DecidableEq

structure Endorsement where
  containment : Nat
  member : Nat
  at_ : Nat
  payload : Nat

/-- One definition a containment restricted: what it found and what it imposed. -/
structure Entry where
  definition : Nat
  previous : Option Restriction
  imposed : Restriction
  deriving DecidableEq

inductive Status
  | active | renewed (h : Nat) | expired (h : Nat) | resolved (h : Nat)
  deriving DecidableEq

structure Record where
  request : Request
  height : Nat
  ms : Nat
  contained : List Entry
  status : Status
  /-- Height of the latest review change set. -/
  review : Option Nat
  deriving DecidableEq

structure State where
  network : Nat
  height : Nat
  nowMs : Nat
  /-- Committed and well-formed `RuntimeEmergencyPanelV1`. -/
  panel : Option Panel
  active : List Nat
  bindings : List Binding
  restrictions : Nat → Option Restriction
  definitions : Nat → Option Definition
  runningMigration : Nat → Bool
  installed : Bool
  /-- `live_orderbook_count`. -/
  orderbooks : Nat
  /-- Required post-genesis hook IDs, independent of instruction bindings. The projection
  assumes the committed network, version, hash and services identify the executing and
  newest authorized verifier for each network, including a pending activation. -/
  sccpVerifiers : List Nat
  /-- Projection of `risk::preserves_obligations` on the unchanged selection and committed
  SCCP obligations. An inconsistent selection gives `none`. A valid selection with no
  required wires gives `some []`. Deriving the wire list from route and custody state is
  an input assumption of this containment model. -/
  sccpCompletions : Option (List Nat)
  records : Nat → Option Record

structure Crypto where
  id : Request → Nat
  verify : Endorsement → Bool
  /-- `protected`: governance, lifecycle and `iroha.set_parameter` wire identifiers. -/
  protectedWire : Nat → Bool
  /-- The three orderbook terminal wire identifiers. -/
  terminals : List Nat
  lifetime : Nat

/-! ## Endorsements -/

def ascending : List Nat → Bool
  | [] => true
  | [_] => true
  | a :: b :: l => decide (a < b) && ascending (b :: l)

/-- Distinct members of `panel` with a fresh valid endorsement of `id`. -/
def endorsers (c : Crypto) (panel : List Nat) (id now : Nat) (es : List Endorsement) : List Nat :=
  ((es.filter fun e => e.containment == id && decide (e.at_ ≤ now) && decide (now - e.at_ ≤ c.lifetime) &&
    panel.contains e.member && c.verify e).map Endorsement.member).eraseDups

/-- `check_endorsements`. -/
def endorsed (c : Crypto) (q : Request) (panel : List Nat) (threshold now : Nat) (es : List Endorsement) : Bool :=
  !q.targets.isEmpty && ascending q.targets && decide (threshold ≤ (endorsers c panel (c.id q) now es).length)

/-! ## Targets -/

def boundWires (s : State) (d : Nat) : Definition → List Nat
  | .interface => (s.bindings.filter (fun b => b.interface == d)).map Binding.wire
  | .implementation => (s.bindings.filter (fun b => b.implementation == d)).map Binding.wire
  | _ => []

/-- `check_target`. -/
def targetOk (c : Crypto) (s : State) (kind : Kind) (d : Nat) : Bool :=
  s.active.contains d && match s.definitions d with
    | some .interface => !(boundWires s d .interface).any c.protectedWire
    | some .implementation => !(boundWires s d .implementation).any c.protectedWire
    | some .migration => s.installed && kind == .admissionClosed && s.runningMigration d
    | _ => false

def imposed (s : State) : Kind → Restriction
  | .admissionClosed => ⟨.closed, satAdd s.height 1⟩
  | .completionOnly => ⟨.completionOnly, satAdd s.height 1⟩

/-- `already_restricted`. -/
def already (previous : Option Restriction) (r : Restriction) : Bool :=
  previous.any fun p => decide (rank r.level ≤ rank p.level) && decide (p.start ≤ r.start)

/-- The definitions a fresh containment newly restricts. -/
def fresh (s : State) (q : Request) : List Entry :=
  (q.targets.filter fun d => !already (s.restrictions d) (imposed s q.kind)).map fun d =>
    ⟨d, s.restrictions d, imposed s q.kind⟩

def restrict (t : Nat → Option Restriction) (es : List Entry) : Nat → Option Restriction := fun d =>
  match es.find? (fun e => e.definition == d) with
  | some e => some e.imposed
  | none => t d

/-- `orderbook_admission_gap` on the new restrictions. -/
def gap (c : Crypto) (s : State) (t : Nat → Option Restriction) : Bool :=
  c.terminals.any fun wire => match s.bindings.find? (fun b => b.wire == wire) with
    | none => true
    | some b => [b.interface, b.implementation].any fun d =>
        (t d).any fun r => r.level == .closed || r.level == .completionOnly

/-- Verifier selection requires an active hook with no restriction of any kind. -/
def verifiersAvailable (s : State) (t : Nat → Option Restriction) : Bool :=
  s.sccpVerifiers.all fun d => s.active.contains d && (t d).isNone

/-- Both endpoints of every required SCCP binding must be active. Obligations have no
fixed completion height, so even a scheduled restriction must permit completion. -/
def sccpAvailable (s : State) (t : Nat → Option Restriction) : Bool :=
  s.sccpCompletions.any fun wires => wires.all fun wire =>
    (s.bindings.find? (fun b => b.wire == wire)).any fun b =>
      [b.interface, b.implementation].all fun d =>
        s.active.contains d && (t d).all fun r => r.level == .deprecated

/-! ## Handler -/

/-- The active containment of the incident, over the finite enumeration `index` of the table. -/
def renewing (s : State) (index : List Nat) (incident : Nat) : Option (Nat × Record) :=
  index.findSome? fun i => match s.records i with
    | some r => if r.status = .active ∧ r.request.incident = incident then some (i, r) else none
    | none => none

def renewalOpens (r : Record) : Nat := satAdd r.ms ((r.request.leaseUntil - r.ms) / 2)

/-- Entries the renewed containment still holds. -/
def held (s : State) (r : Record) : List Entry :=
  r.contained.filter fun e => s.restrictions e.definition == some e.imposed

def commonGuards (c : Crypto) (q : Request) (es : List Endorsement) (s : State) : Guards :=
  [(s.panel.isSome, .policy), (q.network == s.network, .policy), (q.universal, .closed),
   (s.panel.all (fun p => decide (s.nowMs < p.termUntil)), .policy),
   (s.panel.all (fun p => decide (satAdd s.nowMs p.minLease ≤ q.leaseUntil) &&
      decide (q.leaseUntil ≤ satAdd s.nowMs p.maxLease)), .policy),
   (s.panel.all (fun p => endorsed c q p.primary p.threshold s.nowMs es ||
      endorsed c q p.backup p.threshold s.nowMs es), .unauthorized),
   ((s.records (c.id q)).isNone, .alreadyExists)]

def renewGuards (q : Request) (r : Record) (s : State) : Guards :=
  [(r.request.targets == q.targets && r.request.kind == q.kind, .policy),
   (decide (renewalOpens r ≤ s.nowMs), .policy),
   (r.review.any (fun h => decide (r.height ≤ h)), .policy), (!(held s r).isEmpty, .policy)]

def freshGuards (c : Crypto) (q : Request) (s : State) : Guards :=
  [(q.targets.all (targetOk c s q.kind), .policy), (!(fresh s q).isEmpty, .policy),
   (s.orderbooks == 0 || !gap c s (restrict s.restrictions (fresh s q)), .policy),
   (verifiersAvailable s (restrict s.restrictions (fresh s q)), .policy),
   (sccpAvailable s (restrict s.restrictions (fresh s q)), .policy)]

def guards (c : Crypto) (index : List Nat) (q : Request) (es : List Endorsement) (s : State) : Guards :=
  commonGuards c q es s ++ match renewing s index q.incident with
    | some (_, r) => renewGuards q r s
    | none => freshGuards c q s

/-- The committed tables after a renewal of `r`, stored under `i`. -/
def renewAfter (c : Crypto) (q : Request) (i : Nat) (r : Record) (s : State) : State :=
  { s with records := put (put s.records i (some { r with status := .renewed s.height })) (c.id q)
             (some ⟨q, s.height, s.nowMs, held s r, .active, r.review⟩) }

/-- The committed tables after a fresh containment. -/
def freshAfter (c : Crypto) (q : Request) (s : State) : State :=
  { s with
    restrictions := restrict s.restrictions (fresh s q)
    records := put s.records (c.id q) (some ⟨q, s.height, s.nowMs, fresh s q, .active, none⟩) }

def after (c : Crypto) (index : List Nat) (q : Request) (s : State) : State :=
  match renewing s index q.incident with
  | some (i, r) => renewAfter c q i r s
  | none => freshAfter c q s

def contain (c : Crypto) (index : List Nat) (_ : AccountId) (q : Request) (es : List Endorsement) :
    Prog State Unit :=
  update (fun w => guards c index q es w.fam) (fun w => after c index q w.fam)

/-- The conditions shared by a fresh containment and a renewal. -/
structure Common (c : Crypto) (q : Request) (es : List Endorsement) (p : Panel) (s : State) : Prop where
  panel : s.panel = some p
  network : q.network = s.network
  universal : q.universal = true
  term : s.nowMs < p.termUntil
  lease : satAdd s.nowMs p.minLease ≤ q.leaseUntil ∧ q.leaseUntil ≤ satAdd s.nowMs p.maxLease
  endorsed : endorsed c q p.primary p.threshold s.nowMs es = true ∨
    endorsed c q p.backup p.threshold s.nowMs es = true
  new : s.records (c.id q) = none

theorem commonGuards_ok {c q es} {s : State} :
    (∀ g ∈ commonGuards c q es s, g.1 = true) ↔ ∃ p, Common c q es p s := by
  simp only [commonGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, beq_iff_eq, Option.isNone_iff_eq_none]
  cases h : s.panel with
  | none =>
    simp only [Option.isSome_none, Bool.false_eq_true, false_and, false_iff, not_exists]
    intro p ok; have := ok.panel; rw [h] at this; cases this
  | some p =>
    simp only [Option.isSome_some, Option.all_some, decide_eq_true_eq, Bool.and_eq_true,
      Bool.or_eq_true, true_and]
    constructor
    · rintro ⟨h1, h2, h3, h4, h5, h6⟩; exact ⟨p, h, h1, h2, h3, h4, h5, h6⟩
    · rintro ⟨p', ok⟩
      have e : p' = p := by have := ok.panel; rw [h] at this; cases this; rfl
      subst e
      exact ⟨ok.network, ok.universal, ok.term, ok.lease, ok.endorsed, ok.new⟩

theorem contain_ok (c index who q es) (w w' : World State) :
    (contain c index who q es).run w = .ok ((), w') ↔
      (∃ p, Common c q es p w.fam) ∧
      (match renewing w.fam index q.incident with
       | some (i, r) => (∀ g ∈ renewGuards q r w.fam, g.1 = true) ∧
           w' = { w with fam := renewAfter c q i r w.fam }
       | none => (∀ g ∈ freshGuards c q w.fam, g.1 = true) ∧
           w' = { w with fam := freshAfter c q w.fam }) := by
  rw [contain, update_ok]
  simp only [guards, after, List.forall_mem_append, commonGuards_ok, and_assoc]
  cases renewing w.fam index q.incident with
  | none => exact Iff.rfl
  | some x => exact Iff.rfl

theorem contain_within (c index who q es) : (contain c index who q es).Within Effects.tables :=
  update_within _ _

end Iroha.Isi.Runtime.Containment
