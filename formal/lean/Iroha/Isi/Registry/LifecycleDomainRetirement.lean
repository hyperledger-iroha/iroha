import Iroha.Isi.Registry.LifecycleDomainLedger

/-! Per-definition retirement loop after domain indexes have been checked empty.
The Rust owner removes ZK state and the definition entry. Unlike the individual handler,
this loop does not clear either of the two asset-definition alias tables. Core.retire
gives the same physical balance image under the index completeness condition in
LifecycleDomainLedger.alignment. The FastPQ capture context is projected away. -/
namespace Iroha.Isi.Registry.LifecycleDomainRetirement
open LifecycleRetirement (State retireLedger retire_ok retiredLedger homeCoherent finalTables transitionCountSafe)
open Metadata (put)
open LifecycleDefinition (Binding Alias)

def tables (s : State) (d : AssetDefId) :=
  let next := finalTables s d
  {next with aliases := s.aliases, bindings := s.bindings}

def one (d : AssetDefId) : Prog State Unit := do
  let w ← view
  let noZk := {w.fam with zk := put w.fam.zk d none}
  setFam noZk
  require (homeCoherent {w with fam := noZk} d) .policy
  retireLedger d
  require (transitionCountSafe noZk d) .arithmetic
  setFam (tables noZk d)

def image (w : World State) (d : AssetDefId) : World State :=
  let noZk := {w.fam with zk := put w.fam.zk d none}
  {w with fam := tables noZk d, ledger := retiredLedger w.ledger d}

def enabled (w : World State) (d : AssetDefId) : Prop :=
  homeCoherent w d = true ∧ (w.ledger.spec d).isSome = true ∧ transitionCountSafe w.fam d = true

theorem one_ok (d) (w v : World State) {u : Unit} : (one d).run w = .ok (u,v) ↔
    enabled w d ∧ v = image w d := by
  cases u
  isi_ok [one,retire_ok,image,enabled,homeCoherent,transitionCountSafe]

def loop : List AssetDefId → Prog State Unit
  | [] => pure ()
  | d :: ds => do one d; loop ds

def admissible : World State → List AssetDefId → Prop
  | _, [] => True
  | w, d :: ds => enabled w d ∧ admissible (image w d) ds

theorem loop_ok (ds : List AssetDefId) (w v : World State) : (loop ds).run w = .ok ((),v) ↔
    admissible w ds ∧ v = ds.foldl image w := by
  induction ds generalizing w v with
  | nil => isi_ok [loop,admissible,List.foldl]
  | cons d ds ih => isi_ok [loop,admissible,List.foldl,one_ok,ih]

theorem one_within (d) : (one d).Within {fam := true,retires := true} := by
  unfold one retireLedger
  effects

theorem loop_within (ds : List AssetDefId) : (loop ds).Within {fam := true,retires := true} := by
  induction ds with
  | nil => exact Prog.Within.pure ()
  | cons d ds ih => exact Prog.Within.bind (one_within d) (fun _ => ih)

theorem alias_frame (ds : List AssetDefId) (w : World State) :
    (ds.foldl image w).fam.aliases = w.fam.aliases ∧ (ds.foldl image w).fam.bindings = w.fam.bindings := by
  induction ds generalizing w with
  | nil => exact ⟨rfl,rfl⟩
  | cons d ds ih => exact ih _

theorem deleted (ds : List AssetDefId) (w : World State) {d} (hd : d ∈ ds) :
    (ds.foldl image w).ledger.spec d = none := by
  suffices strong : ∀ (ds : List AssetDefId) (w : World State), d ∈ ds ∨ w.ledger.spec d = none →
      (ds.foldl image w).ledger.spec d = none from strong ds w (.inl hd)
  intro ds
  induction ds with
  | nil => simp
  | cons e es ih =>
    intro v included
    apply ih
    by_cases same : d = e
    · exact Or.inr (by simp [image,retiredLedger,put,same])
    · rcases included with mem | missing
      · exact Or.inl (by simpa [same] using mem)
      · exact Or.inr (by simp [image,retiredLedger,put,same,missing])

/-- A completed domain definition loop retains both pre-existing alias directions even
when their target has been deleted from the ledger. -/
theorem retained_alias {ds w v} (h : (loop ds).run w = .ok ((),v))
    {d : AssetDefId} (hd : d ∈ ds) {name : Alias} {b : Binding}
    (fwd : w.fam.aliases name = some d) (rev : w.fam.bindings d = some b) :
    v.ledger.spec d = none ∧ v.fam.aliases name = some d ∧ v.fam.bindings d = some b := by
  obtain ⟨_,rfl⟩ := (loop_ok ..).1 h
  obtain ⟨h1,h2⟩ := alias_frame ds w
  exact ⟨deleted ds w hd,h1 ▸ fwd,h2 ▸ rev⟩

/-- For any initialized lifecycle before the domain's definition loop, reference integrity
is not inductive when a selected object has a non-expiring alias. This is an algebraic
counterexample to an invariant of the deletion loop, with arbitrary untouched tables. -/
theorem alias_integrity_counterexample (base : World State) (d : AssetDefId) (b : Binding)
    (hb : b.expiry = none ∧ b.grace = none) :
    ∃ w v : World State, (loop [d]).run w = .ok ((),v) ∧
      w.ledger.spec d = some ⟨none⟩ ∧ w.fam.aliases b.alias = some d ∧
      v.ledger.spec d = none ∧ v.fam.aliases b.alias = some d ∧
      v.fam.bindings d = some b ∧ b.expiry = none ∧ b.grace = none := by
  let row : LifecycleDefinition.Details :=
    ⟨⟨d,b.alias.name,none,some b.alias,⟨none⟩,0,none,[],false,some ("payments","local")⟩,⟨0⟩,"TransparentOnly",[],none⟩
  let s := {base.fam with
    directHome := put base.fam.directHome d none
    domains := put base.fam.domains d (some ("payments","local"))
    keys := base.fam.keys.filter (·.definition != d)
    rows := put base.fam.rows d (some row)
    bindings := put base.fam.bindings d (some b)
    aliases := put base.fam.aliases b.alias (some d)}
  let w := {base with fam := s, ledger := {base.ledger with
    spec := put base.ledger.spec d (some ⟨none⟩), supply := put base.ledger.supply d 0,
    bal := fun k => if k.definition == d then none else base.ledger.bal k}}
  refine ⟨w, image w d, (loop_ok ..).2 ⟨?_,rfl⟩, ?_⟩
  · simp [admissible,enabled,w,s,row,homeCoherent,transitionCountSafe,put]
  · simp [image,tables,retiredLedger,w,s,put,hb]

end Iroha.Isi.Registry.LifecycleDomainRetirement
