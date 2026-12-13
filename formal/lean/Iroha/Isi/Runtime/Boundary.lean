import Iroha.Isi.Runtime.Coverage

/-! RatifyRuntimeAdoptionAnchorV1 and RaiseRuntimeStartupFloorV1. `world.runtime_boundaries` is a
height-ordered table. Canonical record identities and statement signatures are parameters. -/

namespace Iroha.Isi.Runtime.Boundary

/-- `AdoptionRecordV1`; the roots, committee and selection enter the remaining identity. -/
structure Record where
  network : Nat
  height : Nat
  blockHash : Nat
  authorization : Nat
  rest : Nat
  deriving DecidableEq

structure Floor where
  network : Nat
  height : Nat
  blockHash : Nat
  committedMs : Nat
  deriving DecidableEq

structure Statement where
  validator : Nat
  payload : Nat
  deriving DecidableEq

structure Raised where
  floor : Floor
  effectiveMs : Nat
  statements : List Statement
  deriving DecidableEq

inductive Boundary
  | anchor (record : Record) (statements : List Statement)
  | floor (f : Raised)
  deriving DecidableEq

def Boundary.height : Boundary → Nat
  | .anchor r _ => r.height
  | .floor f => f.floor.height

def Boundary.inForce (now : Nat) : Boundary → Bool
  | .anchor .. => true
  | .floor f => decide (f.effectiveMs ≤ now)

structure Policy where
  recoveryWindow : Nat
  notice : Nat

structure State where
  network : Nat
  height : Nat
  nowMs : Nat
  hashes : List Nat
  committee : List Nat
  /-- `lifecycle_installed`. -/
  installed : Bool
  /-- `keyed_state::selected` on this root's executing selection. -/
  keyed : Bool
  /-- A committed and well-formed `RuntimeCheckpointPolicyV1` parameter. -/
  policy : Option Policy
  /-- Exact record from the bounded, canonical governance parameter. -/
  approval : Option Record
  boundaries : List Boundary

/-- `SignedAdoptionAttestationV1::verify_for` and `SignedStartupFloorAttestationV1::verify_for`. -/
structure Crypto where
  anchorOk : Record → Statement → Bool
  floorOk : Floor → Statement → Bool

/-- Hash of the committed block at a height. -/
def hashAt (s : State) (h : Nat) : Option Nat := if h = 0 then none else s.hashes[h - 1]?

/-- `committed_block` against the tip below the executing block. -/
def committedBlock (s : State) (h hash : Nat) : Guards :=
  [(decide (h ≠ 0 ∧ h ≤ s.height - 1), .policy), (hashAt s h == some hash, .policy)]

/-- Ordered-table insertion. -/
def insertB (b : Boundary) (l : List Boundary) : List Boundary :=
  l.filter (fun x => decide (x.height < b.height)) ++ b :: l.filter (fun x => decide (b.height < x.height))

/-! ## Anchor -/

def anchorGuards (c : Crypto) (r : Record) (ss : List Statement) (w : World State) : Guards :=
  [(w.fam.keyed, .policy), (w.fam.boundaries.isEmpty, .policy), (r.network == w.fam.network, .policy)] ++
  committedBlock w.fam r.height r.blockHash ++
  coverage w.fam.committee Statement.validator (c.anchorOk r) ss ++
  [(decide (r.authorization ≠ 0), .policy), (w.fam.approval == some r, .policy)]

def ratify (c : Crypto) (_ : AccountId) (r : Record) (ss : List Statement) : Prog State Unit :=
  update (anchorGuards c r ss)
    (fun w => { w.fam with boundaries := insertB (.anchor r ss) w.fam.boundaries })

theorem ratify_ok (c a r ss) (w w' : World State) :
    (ratify c a r ss).run w = .ok ((), w') ↔
      w.fam.keyed = true ∧ w.fam.boundaries = [] ∧ r.network = w.fam.network ∧
      (r.height ≠ 0 ∧ r.height ≤ w.fam.height - 1) ∧ hashAt w.fam r.height = some r.blockHash ∧
      (∀ g ∈ coverage w.fam.committee Statement.validator (c.anchorOk r) ss, g.1 = true) ∧
      r.authorization ≠ 0 ∧ w.fam.approval = some r ∧
      w' = { w with fam := { w.fam with boundaries := [.anchor r ss] } } := by
  simp only [ratify, update_ok, anchorGuards, committedBlock, List.forall_mem_append,
    List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq,
    decide_eq_true_eq, List.isEmpty_iff, and_assoc]
  constructor
  · rintro ⟨hk, h1, h2, h3, h4, h5, h6, ha, hp, rfl⟩
    exact ⟨hk, h1, h2, h3, h4, h5, h6, ha, hp, by simp [h1, insertB]⟩
  · rintro ⟨hk, h1, h2, h3, h4, h5, h6, ha, hp, rfl⟩
    exact ⟨hk, h1, h2, h3, h4, h5, h6, ha, hp, by simp [h1, insertB]⟩

theorem ratify_within (c a r ss) : (ratify c a r ss).Within Effects.tables := update_within _ _

/-- Unanimous attestations cannot substitute for governance approval. -/
theorem ratify_approved {c a r ss} {w w' : World State}
    (h : (ratify c a r ss).run w = .ok ((), w')) :
    r.authorization ≠ 0 ∧ w.fam.approval = some r := by
  obtain ⟨_, _, _, _, _, _, ha, hp, _⟩ := (ratify_ok ..).1 h
  exact ⟨ha, hp⟩

/-- Every current committee member signed this exact record. -/
theorem ratify_authority {c a r ss} {w w' : World State}
    (h : (ratify c a r ss).run w = .ok ((), w')) :
    committeeSize w.fam.committee.length = true ∧ w.fam.committee.Nodup ∧
      (ss.map Statement.validator).Nodup ∧
      ∀ m ∈ w.fam.committee, ∃ s ∈ ss, s.validator = m ∧ c.anchorOk r s = true := by
  have := coverage_full ((ratify_ok ..).1 h).2.2.2.2.2.1
  exact ⟨this.1, this.2.1, this.2.2.1, this.2.2.2.1⟩

/-- Anyone may relay it: the submitting account does not matter. -/
theorem ratify_permissionless (c : Crypto) (a b : AccountId) (r ss) (w : World State) :
    (ratify c a r ss).run w = (ratify c b r ss).run w := rfl

/-- One-shot: no anchor is ratified twice. -/
theorem ratify_once {c a r ss} {w w' : World State} (h : (ratify c a r ss).run w = .ok ((), w'))
    (b r' ss') : (ratify c b r' ss').run w' = .error .policy := by
  obtain ⟨hk, _, _, _, _, _, _, _, rfl⟩ := (ratify_ok ..).1 h
  simp [ratify, update, anchorGuards, enforce, hk]

/-! ## Floor -/

def asFloor : Boundary → Option Raised
  | .floor f => some f
  | .anchor .. => none

/-- `latest_floor`. -/
def latest (s : State) : Option Raised :=
  if s.installed then (s.boundaries.filterMap asFloor).getLast? else none

/-- `committed_policy`. -/
def policyOf (s : State) : Option Policy := if s.installed then s.policy else none

/-- `committed_anchor`. -/
def anchorOf (s : State) : Option Record :=
  if s.installed then
    match s.boundaries.head? with
    | some (.anchor r _) => some r
    | _ => none
  else none

/-- The policy's effective time of a floor raised now. -/
def effective (s : State) : Nat := s.nowMs + ((policyOf s).map Policy.notice).getD 0

def raiseGuards (c : Crypto) (f : Floor) (ss : List Statement) (w : World State) : Guards :=
  let s := w.fam
  [(s.keyed, .policy), ((policyOf s).isSome, .policy), ((latest s).all (fun l => decide (l.effectiveMs ≤ s.nowMs)), .policy),
   (f.network == s.network, .policy)] ++ committedBlock s f.height f.blockHash ++
  [((latest s).all (fun l => decide (l.floor.height < f.height)) &&
     (anchorOf s).all (fun r => decide (r.height < f.height)), .policy),
   (decide (effective s ≤ u64Max), .arithmetic),
   ((policyOf s).all (fun p => decide (f.committedMs ≤ effective s) &&
     decide (p.recoveryWindow ≤ effective s - f.committedMs)), .policy)] ++
  coverage s.committee Statement.validator (c.floorOk f) ss

/-- Floors below the latest one leave the table. -/
def superseded (s : State) (b : Boundary) : Bool :=
  (latest s).any fun l => match b with
    | .floor f => decide (f.floor.height < l.floor.height)
    | .anchor .. => false

def raiseAfter (f : Floor) (ss : List Statement) (s : State) : State :=
  { s with boundaries := insertB (.floor ⟨f, effective s, ss⟩)
             (s.boundaries.filter (fun b => !superseded s b)) }

def raise (c : Crypto) (_ : AccountId) (f : Floor) (ss : List Statement) : Prog State Unit :=
  update (raiseGuards c f ss) (fun w => raiseAfter f ss w.fam)

/-- Every condition of a raise. -/
structure RaiseOk (c : Crypto) (f : Floor) (ss : List Statement) (p : Policy) (w : World State) :
    Prop where
  keyed : w.fam.keyed = true
  policy : policyOf w.fam = some p
  elapsed : ∀ l, latest w.fam = some l → l.effectiveMs ≤ w.fam.nowMs
  network : f.network = w.fam.network
  committed : f.height ≠ 0 ∧ f.height ≤ w.fam.height - 1
  block : hashAt w.fam f.height = some f.blockHash
  above : (∀ l, latest w.fam = some l → l.floor.height < f.height) ∧
    (∀ r, anchorOf w.fam = some r → r.height < f.height)
  representable : w.fam.nowMs + p.notice ≤ u64Max
  recoverable : f.committedMs ≤ w.fam.nowMs + p.notice ∧
    p.recoveryWindow ≤ w.fam.nowMs + p.notice - f.committedMs
  covered : ∀ g ∈ coverage w.fam.committee Statement.validator (c.floorOk f) ss, g.1 = true

theorem raise_ok (c a f ss) (w w' : World State) :
    (raise c a f ss).run w = .ok ((), w') ↔
      (∃ p, RaiseOk c f ss p w) ∧ w' = { w with fam := raiseAfter f ss w.fam } := by
  rw [raise, update_ok]
  simp only [raiseGuards, committedBlock, List.forall_mem_append,
    List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq,
    decide_eq_true_eq, Bool.and_eq_true, Option.all_eq_true, and_assoc]
  cases hp : policyOf w.fam with
  | none =>
    simp only [Option.isSome_none, Bool.false_eq_true, false_and, and_false, false_iff, not_and]
    rintro ⟨p, ok⟩; rw [ok.policy] at hp; cases hp
  | some p =>
    have he : effective w.fam = w.fam.nowMs + p.notice := by simp [effective, hp]
    rw [he]
    constructor
    · rintro ⟨hk, _, h2, h3, h4, h4', h5, h6, h7, h8, h9, h10, rfl⟩
      exact ⟨⟨p, hk, hp, h2, h3, ⟨h4, h4'⟩, h5, ⟨h6, h7⟩, h8, h9 p rfl, h10⟩, rfl⟩
    · rintro ⟨⟨q, ok⟩, rfl⟩
      have : q = p := by have := ok.policy; rw [hp] at this; cases this; rfl
      subst this
      exact ⟨ok.keyed, rfl, ok.elapsed, ok.network, ok.committed.1, ok.committed.2, ok.block, ok.above.1, ok.above.2,
        ok.representable, (fun x hx => by cases hx; exact ok.recoverable), ok.covered, rfl⟩

theorem raise_within (c a f ss) : (raise c a f ss).Within Effects.tables := update_within _ _

theorem raise_authority {c a f ss} {w w' : World State}
    (h : (raise c a f ss).run w = .ok ((), w')) :
    committeeSize w.fam.committee.length = true ∧ w.fam.committee.Nodup ∧
      (ss.map Statement.validator).Nodup ∧
      ∀ m ∈ w.fam.committee, ∃ s ∈ ss, s.validator = m ∧ c.floorOk f s = true := by
  obtain ⟨⟨_, ok⟩, _⟩ := (raise_ok ..).1 h
  have := coverage_full ok.covered
  exact ⟨this.1, this.2.1, this.2.2.1, this.2.2.2.1⟩

theorem raise_permissionless (c : Crypto) (a b : AccountId) (f ss) (w : World State) :
    (raise c a f ss).run w = (raise c b f ss).run w := rfl

end Iroha.Isi.Runtime.Boundary
