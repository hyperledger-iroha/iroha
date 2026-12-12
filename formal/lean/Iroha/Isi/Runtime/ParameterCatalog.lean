import Iroha.Isi.Runtime.Common

/-! SetParameter commands that change the physical catalog: lane lifecycle, catalog transition and
data-space retirement. The compare-and-set roots, the one-transition-per-block barrier, ownership and
the retirement preconditions are modelled. The construction of the successor catalog (`planned`) and
the structural checks of a plan are pure decisions over the committed catalog and are parameters. -/

namespace Iroha.Isi.Runtime.Catalog

structure Lane where
  id : Nat
  dataspace : Nat
  restricted : Bool
  deriving DecidableEq

structure Descriptor where
  id : Nat
  alias_ : String
  deriving DecidableEq

structure Retired where
  dataspace : Nat
  alias_ : String
  owner : AccountId
  generation : Nat
  lanes : List Nat
  height : Nat
  deriving DecidableEq

structure State where
  height : Nat
  noHistory : Bool
  global : Bool
  lanes : List Lane
  dataspaces : List Descriptor
  /-- Committed roots: lane catalog, incarnations, runtime catalog. -/
  incarnations : Nat
  runtime : Option Nat
  /-- A lifecycle or catalog transition is staged in this block. -/
  staged : Bool
  touched : List Nat
  defaultLane : Nat
  defaultDataspace : Nat
  /-- Active SNS directory: identity and (owner, generation) of an alias. -/
  snsId : String → Option Nat
  snsOwner : String → Option (AccountId × Nat)
  retired : List Retired
  privateRoots : List Nat
  /-- Native lanes or lane policy still bind the data space or one of the lanes. -/
  nativeBound : Nat → List Nat → Bool
  /-- Home of an asset definition, or of an active contract instance. -/
  homes : Nat → Bool
  /-- The stored lane-lifecycle parameter. -/
  lifecycle : Option Nat

/-- The primary lane. -/
def single : Nat := 0

structure Plan where
  id : Nat
  expectedCatalog : Nat
  expectedIncarnations : Nat
  expectedRuntime : Option Nat
  retire : List Nat
  addsLane : Bool
  /-- Data spaces the additions name. -/
  named : List Nat

structure Env where
  laneRoot : List Lane → Nat
  /-- Structural, compliance, staking and preservation checks of a plan over the committed catalog. -/
  planOk : State → Plan → Bool
  planned : State → Plan → List Lane × List Descriptor × Nat × Option Nat
  /-- The SNS-derived identity and canonical form of an alias. -/
  canonical : String → Option Nat

def canSet : Perm := ⟨"CanSetParameters", []⟩
def admission (a : AccountId) (w : World State) : Guards :=
  [((w.fam.height == 1 && w.fam.noHistory) || w.authz.holds a canSet, .unauthorized)]

/-! ## Lane lifecycle -/

def lifecycleGuards (e : Env) (p : Plan) (s : State) : Guards :=
  [(!s.staged, .policy), (p.expectedCatalog == e.laneRoot s.lanes, .policy),
   (p.expectedIncarnations == s.incarnations, .policy), (p.retire.all (fun l => !s.touched.contains l), .policy),
   (e.planOk s p, .policy)]

def lifecycleAfter (e : Env) (p : Plan) (s : State) : State :=
  { s with lanes := (e.planned s p).1, incarnations := (e.planned s p).2.2.1, staged := true, lifecycle := some p.id }

def laneLifecycle (e : Env) (a : AccountId) (p : Plan) : Prog State Unit :=
  update (fun w => admission a w ++ lifecycleGuards e p w.fam) (fun w => lifecycleAfter e p w.fam)

/-! ## Catalog transition -/

def transitionGuards (e : Env) (p : Plan) (s : State) : Guards :=
  [(p.named.all (fun d => !s.privateRoots.contains d), .policy), (decide (1 < s.height), .closed),
   (decide (s.height + 1 ≤ u64Max), .arithmetic), (!s.staged, .policy), (p.addsLane, .malformed),
   (p.expectedCatalog == e.laneRoot s.lanes, .policy), (p.expectedIncarnations == s.incarnations, .policy),
   (p.expectedRuntime == s.runtime, .policy), (e.planOk s p, .policy)]

def transitionAfter (e : Env) (p : Plan) (s : State) : State :=
  { s with lanes := (e.planned s p).1, dataspaces := (e.planned s p).2.1, incarnations := (e.planned s p).2.2.1,
           runtime := (e.planned s p).2.2.2, staged := true }

def catalogTransition (e : Env) (a : AccountId) (p : Plan) : Prog State Unit :=
  update (fun w => admission a w ++ transitionGuards e p w.fam) (fun w => transitionAfter e p w.fam)

/-! ## Retirement -/

structure Request where
  dataspace : Nat
  alias_ : String
  owner : AccountId
  generation : Nat
  lanes : List Nat
  wellFormed : Bool

def lanesOf (s : State) (d : Nat) : List Nat := (s.lanes.filter (fun l => l.dataspace == d)).map Lane.id

def retireGuards (e : Env) (a : AccountId) (q : Request) (s : State) : Guards :=
  [(q.wellFormed, .malformed), (decide (1 < s.height), .closed), (s.global, .policy), (!s.staged, .policy),
   (a == q.owner, .unauthorized), (s.dataspaces.any (fun d => d.id == q.dataspace), .notFound),
   ((s.dataspaces.find? (fun d => d.id == q.dataspace)).all (fun d => d.alias_ == q.alias_), .policy),
   (q.dataspace != s.defaultDataspace, .policy), (e.canonical q.alias_ == some q.dataspace, .policy),
   (s.snsId q.alias_ == some q.dataspace, .policy), (s.snsOwner q.alias_ == some (q.owner, q.generation), .unauthorized),
   (!s.retired.any (fun r => r.dataspace == q.dataspace), .alreadyExists), (!s.privateRoots.contains q.dataspace, .policy),
   (lanesOf s q.dataspace == q.lanes, .policy),
   (!(lanesOf s q.dataspace).isEmpty && (s.lanes.filter (fun l => l.dataspace == q.dataspace)).all Lane.restricted, .policy),
   (q.lanes.all (fun l => l != single && l != s.defaultLane && !s.touched.contains l), .policy),
   (!s.nativeBound q.dataspace q.lanes, .policy), (!s.homes q.dataspace, .policy)]

def retireAfter (q : Request) (s : State) : State :=
  { s with retired := s.retired ++ [⟨q.dataspace, q.alias_, q.owner, q.generation, q.lanes, s.height⟩] }

/-- No executor permission applies: the handler requires the exact active owner. -/
def retireDataspace (e : Env) (a : AccountId) (q : Request) : Prog State Unit :=
  update (fun w => retireGuards e a q w.fam) (fun w => retireAfter q w.fam)

/-! ## Theorems -/

theorem laneLifecycle_ok (e a p) (w w' : World State) : (laneLifecycle e a p).run w = .ok ((), w') ↔
    (∀ g ∈ admission a w, g.1 = true) ∧ (∀ g ∈ lifecycleGuards e p w.fam, g.1 = true) ∧
      w' = { w with fam := lifecycleAfter e p w.fam } := by
  rw [laneLifecycle, update_ok]; simp only [List.forall_mem_append, and_assoc]
theorem catalogTransition_ok (e a p) (w w' : World State) : (catalogTransition e a p).run w = .ok ((), w') ↔
    (∀ g ∈ admission a w, g.1 = true) ∧ (∀ g ∈ transitionGuards e p w.fam, g.1 = true) ∧
      w' = { w with fam := transitionAfter e p w.fam } := by
  rw [catalogTransition, update_ok]; simp only [List.forall_mem_append, and_assoc]
theorem retireDataspace_ok (e a q) (w w' : World State) : (retireDataspace e a q).run w = .ok ((), w') ↔
    (∀ g ∈ retireGuards e a q w.fam, g.1 = true) ∧ w' = { w with fam := retireAfter q w.fam } := by
  rw [retireDataspace, update_ok]
theorem laneLifecycle_within (e a p) : (laneLifecycle e a p).Within Effects.tables := update_within _ _
theorem catalogTransition_within (e a p) : (catalogTransition e a p).Within Effects.tables := update_within _ _
theorem retireDataspace_within (e a q) : (retireDataspace e a q).Within Effects.tables := update_within _ _

theorem laneLifecycle_authority {e a p} {w w' : World State} (h : (laneLifecycle e a p).run w = .ok ((), w')) :
    (w.fam.height = 1 ∧ w.fam.noHistory = true) ∨ w.authz.holds a canSet = true := by
  have := ((laneLifecycle_ok ..).1 h).1 _ (List.mem_singleton.2 rfl)
  simpa using this
theorem catalogTransition_authority {e a p} {w w' : World State}
    (h : (catalogTransition e a p).run w = .ok ((), w')) : w.authz.holds a canSet = true := by
  obtain ⟨g1, g2, _⟩ := (catalogTransition_ok ..).1 h
  have ha := g1 _ (List.mem_singleton.2 rfl)
  have hh := g2 (decide (1 < w.fam.height), .closed) (by simp [transitionGuards])
  simp only [decide_eq_true_eq] at hh
  simp only [Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at ha
  rcases ha with ⟨q, _⟩ | q
  · omega
  · exact q
/-- Only the exact active SNS owner and ownership generation of the data space retires it. -/
theorem retireDataspace_authority {e a q} {w w' : World State} (h : (retireDataspace e a q).run w = .ok ((), w')) :
    a = q.owner ∧ w.fam.snsOwner q.alias_ = some (a, q.generation) := by
  obtain ⟨g, _⟩ := (retireDataspace_ok ..).1 h
  have h1 : a = q.owner := by simpa using g (a == q.owner, .unauthorized) (by simp [retireGuards])
  have h2 := g (w.fam.snsOwner q.alias_ == some (q.owner, q.generation), .unauthorized) (by simp [retireGuards])
  exact ⟨h1, by rw [h1]; simpa using h2⟩

/-- One catalog change per block, against exactly the roots the plan named. -/
theorem laneLifecycle_once {e a p} {w w' : World State} (h : (laneLifecycle e a p).run w = .ok ((), w'))
    (b : AccountId) (q : Plan) (w2 : World State) : (laneLifecycle e b q).run w' ≠ .ok ((), w2) ∧
      (catalogTransition e b q).run w' ≠ .ok ((), w2) := by
  obtain ⟨_, _, rfl⟩ := (laneLifecycle_ok ..).1 h
  constructor <;> intro h2
  · have := ((laneLifecycle_ok ..).1 h2).2.1 (false, .policy) (by simp [lifecycleGuards, lifecycleAfter]); cases this
  · have := ((catalogTransition_ok ..).1 h2).2.1 (false, .policy) (by simp [transitionGuards, lifecycleAfter]); cases this
theorem catalogTransition_once {e a p} {w w' : World State} (h : (catalogTransition e a p).run w = .ok ((), w'))
    (b : AccountId) (q : Plan) (w2 : World State) : (catalogTransition e b q).run w' ≠ .ok ((), w2) ∧
      (laneLifecycle e b q).run w' ≠ .ok ((), w2) := by
  obtain ⟨_, _, rfl⟩ := (catalogTransition_ok ..).1 h
  constructor <;> intro h2
  · have := ((catalogTransition_ok ..).1 h2).2.1 (false, .policy) (by simp [transitionGuards, transitionAfter]); cases this
  · have := ((laneLifecycle_ok ..).1 h2).2.1 (false, .policy) (by simp [lifecycleGuards, transitionAfter]); cases this
theorem laneLifecycle_roots {e a p} {w w' : World State} (h : (laneLifecycle e a p).run w = .ok ((), w')) :
    p.expectedCatalog = e.laneRoot w.fam.lanes ∧ p.expectedIncarnations = w.fam.incarnations ∧ w'.fam.staged = true := by
  obtain ⟨_, g, rfl⟩ := (laneLifecycle_ok ..).1 h
  simp only [lifecycleGuards, List.forall_mem_cons, beq_iff_eq] at g
  exact ⟨g.2.1, g.2.2.1, rfl⟩
theorem catalogTransition_roots {e a p} {w w' : World State} (h : (catalogTransition e a p).run w = .ok ((), w')) :
    p.expectedCatalog = e.laneRoot w.fam.lanes ∧ p.expectedIncarnations = w.fam.incarnations ∧
      p.expectedRuntime = w.fam.runtime ∧ w'.fam.staged = true := by
  obtain ⟨_, g, rfl⟩ := (catalogTransition_ok ..).1 h
  simp only [transitionGuards, List.forall_mem_cons, beq_iff_eq] at g
  exact ⟨g.2.2.2.2.2.1, g.2.2.2.2.2.2.1, g.2.2.2.2.2.2.2.1, rfl⟩

inductive Step (e : Env) : World State → World State → Prop
  | lifecycle {w w' a p} : (laneLifecycle e a p).run w = .ok ((), w') → Step e w w'
  | transition {w w' a p} : (catalogTransition e a p).run w = .ok ((), w') → Step e w w'
  | retire {w w' a q} : (retireDataspace e a q).run w = .ok ((), w') → Step e w w'
  /-- Later blocks and other families keep the retirement record. -/
  | other {w : World State} {t} : t.retired = w.fam.retired → Step e w { w with fam := t }

/-- Retirements are permanent and one per data space. -/
def Unique (s : State) : Prop := (s.retired.map Retired.dataspace).Nodup

theorem retire_unique {e a q} {w w' : World State} (u : Unique w.fam)
    (h : (retireDataspace e a q).run w = .ok ((), w')) : Unique w'.fam := by
  obtain ⟨g, rfl⟩ := (retireDataspace_ok ..).1 h
  have n := g (!w.fam.retired.any (fun r => r.dataspace == q.dataspace), .alreadyExists) (by simp [retireGuards])
  simp only [Bool.not_eq_true', List.any_eq_false, beq_iff_eq] at n
  show ((w.fam.retired ++ _).map Retired.dataspace).Nodup
  rw [List.map_append, List.nodup_append]
  refine ⟨u, by simp, ?_⟩
  intro x hx y hy
  obtain ⟨r, hr, rfl⟩ := List.mem_map.1 hx
  simp only [List.map_cons, List.map_nil, List.mem_singleton] at hy
  rw [hy]; exact n r hr

theorem step_unique {e : Env} {w w' : World State} (u : Unique w.fam) (st : Step e w w') : Unique w'.fam := by
  cases st with
  | lifecycle h => obtain ⟨_, _, rfl⟩ := (laneLifecycle_ok ..).1 h; exact u
  | transition h => obtain ⟨_, _, rfl⟩ := (catalogTransition_ok ..).1 h; exact u
  | retire h => exact retire_unique u h
  | other h => unfold Unique at *; show (List.map _ _).Nodup; rw [h]; exact u

theorem reach_unique {e : Env} {w w' : World State} (h : Reach (Step e) w w') (u : Unique w.fam) : Unique w'.fam :=
  h.invariant (P := fun w => Unique w.fam) step_unique u

isi "iroha.set_parameter" / "Custom.LaneLifecycle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state.rs::pub(crate) fn stage_consensus_lane_lifecycle("]
  model := laneLifecycle
  characterization := [laneLifecycle_ok]
  effects := [laneLifecycle_within]
  authority := [laneLifecycle_authority]
  invariant := [laneLifecycle_once, laneLifecycle_roots]

isi "iroha.set_parameter" / "Custom.NexusCatalogTransition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/runtime_catalog.rs::pub(crate) fn stage_consensus_catalog_transition(",
    "crates/iroha_core/src/state/runtime_catalog.rs::fn prepare_consensus_catalog_transition("]
  model := catalogTransition
  characterization := [catalogTransition_ok]
  effects := [catalogTransition_within]
  authority := [catalogTransition_authority]
  invariant := [catalogTransition_once, catalogTransition_roots]

isi "iroha.set_parameter" / "Custom.DataSpaceRetirement" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/dataspace_retirement.rs::pub(crate) fn execute_reserved_parameter(",
    "crates/iroha_core/src/state/dataspace_retirement.rs::fn prepare_dataspace_retirement("]
  model := retireDataspace
  characterization := [retireDataspace_ok]
  effects := [retireDataspace_within]
  authority := [retireDataspace_authority]
  invariant := [retire_unique]

end Iroha.Isi.Runtime.Catalog
