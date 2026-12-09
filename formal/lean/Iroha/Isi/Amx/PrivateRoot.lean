import Iroha.Isi.Game.Basic

/-! Private data spaces: state, ownership resolution and `RegisterPrivateDataspace`. The SNS name
table, the static catalog and lane policy are read-only here; registration and anchor decoding,
certificates and committee identities are opaque. -/

namespace Iroha.Isi.Amx.Private
open Iroha.Isi.Game (u64Max Guards checkAll Passed passed_cons passed_nil checkAll_ok checkAll_within)

def maxRoots : Nat := 4096
def universal : Nat := 0

structure Cursor where
  height : Nat
  hash : Nat
  result : Nat
  deriving DecidableEq, Repr

/-- A decoded, internally validated registration. `id` is its complete canonical identity. -/
structure Registration where
  parent : Nat
  dataspace : Nat
  child : Nat
  inst : Nat
  genesis : Cursor
  epoch : Nat
  id : Nat
  deriving DecidableEq, Repr

/-- The intrinsic checks of `PrivateDataspaceRegistration::validate` on numbers. -/
def Registration.valid (r : Registration) : Bool :=
  r.parent != r.child && r.dataspace != universal && r.genesis.height == 1 &&
  r.genesis.hash == r.child && r.genesis.result != 0

structure Record where
  registration : Registration
  alias : Nat
  owner : AccountId
  generation : Nat
  cursor : Cursor
  deriving DecidableEq, Repr

/-- One SNS data-space name record. -/
structure Name where
  alias : Nat
  owner : AccountId
  generation : Nat
  tombstoned : Bool
  frozenUntil : Option Nat
  expires : Nat
  grace : Nat
  redemption : Nat
  dataspace : Nat
  deriving DecidableEq, Repr

/-- `effective_status` is `Active`. -/
def Name.active (n : Name) (now : Nat) : Bool :=
  !n.tombstoned && n.frozenUntil.all (fun u => decide (u ≤ now)) && decide (now < n.redemption) &&
  decide (now < n.grace) && decide (now < n.expires)

structure Retirement where
  alias : Nat
  owner : AccountId
  generation : Nat
  height : Nat
  deriving DecidableEq, Repr

structure State where
  records : List Record
  names : List Name
  /-- Static catalog: alias of a data space, and the data space of an alias. -/
  catalogAlias : Nat → Option Nat
  catalogId : Nat → Option Nat
  retired : Nat → Option Retirement
  /-- Data spaces with native lanes, staged runtime entries, and reserved lane policy. -/
  laneSpaces : List Nat
  stagedSpaces : List Nat
  reservedSpaces : List Nat
  /-- `PrivateDataspaceAdmissionPolicy`; absent is zero, zero. -/
  maxRegistered : Nat
  maxPerOwner : Nat
  policyOk : Bool
  globalRoot : Bool
  written : List Record

structure Ctx where
  network : Nat
  height : Nat
  now : Nat
  canonical : Nat → Bool
  /-- `DataSpaceId::from_hash` of the alias's name hash. -/
  hashId : Nat → Nat

/-! ## Ownership -/

def State.name (f : State) (a : Nat) : Option Name := f.names.find? fun n => n.alias == a

/-- `resolve_active_dataspace_id_by_alias`, including the unique reverse mapping. -/
def resolve (ctx : Ctx) (f : State) (a : Nat) : Option Nat :=
  let dynamic := ((f.name a).filter (·.active ctx.now)).map (·.dataspace)
  let id := match f.catalogId a, dynamic with
    | some s, some d => if s = d then some s else none
    | some s, none => some s
    | none, d => d
  id.filter fun d =>
    (f.catalogAlias d).all (· == a) &&
    f.names.all fun n => !n.active ctx.now ||
      ((n.dataspace != d || n.alias == a) &&
       (f.catalogId n.alias).all fun s => s == n.dataspace || (s != d && n.dataspace != d))

/-- `active_owner`. -/
def activeOwner (ctx : Ctx) (f : State) (a d : Nat) : Option (AccountId × Nat) :=
  if ctx.canonical a = true ∧ resolve ctx f a = some d ∧ d ≠ universal ∧ ctx.hashId a = d then
    ((f.name a).filter fun n => n.active ctx.now && n.generation != 0).map fun n =>
      (n.owner, n.generation)
  else none

def parentGuards (f : State) (l : Ledger) (who : AccountId) : Guards :=
  [(f.globalRoot, .policy), (l.account who, .notFound)]

/-! ## Registry -/

def State.record (f : State) (d : Nat) : Option Record :=
  f.records.find? fun r => r.registration.dataspace == d

def newRecord (r : Registration) (a : Nat) (o : AccountId) (g : Nat) : Record :=
  ⟨r, a, o, g, r.genesis⟩

/-- `register_authorized`: an identical registration is accepted again; any other is refused. -/
def registered (f : State) (x : Record) : Option (List Record) :=
  match f.record x.registration.dataspace with
  | some old =>
    if old.alias = x.alias ∧ old.owner = x.owner ∧ old.generation = x.generation ∧
        old.registration = x.registration then some f.records else none
  | none =>
    if f.records.length < f.maxRegistered ∧
        (f.records.filter fun r => r.owner == x.owner).length < f.maxPerOwner ∧
        (∀ r ∈ f.records, r.alias ≠ x.alias) ∧
        (∀ r ∈ f.records.head?, r.registration.parent = x.registration.parent) then
      some (f.records ++ [x])
    else none

structure RegisterArgs where
  alias : Nat
  /-- Canonical bounded decoding of the registration bytes. -/
  registration : Option Registration
  generation : Nat
  deriving DecidableEq

def collisionGuards (f : State) (d : Nat) : Guards :=
  [ ((f.retired d).isSome || (f.catalogAlias d).isNone, .alreadyExists),
    (!f.laneSpaces.contains d, .alreadyExists),
    ((f.retired d).isSome || !f.stagedSpaces.contains d, .alreadyExists),
    (!f.reservedSpaces.contains d, .alreadyExists) ]

def registerGuards (ctx : Ctx) (f : State) (who : AccountId) (a : RegisterArgs) (r : Registration) :
    Guards :=
  [(r.valid, .malformed), (r.parent == ctx.network, .policy)] ++ collisionGuards f r.dataspace ++
  [ (activeOwner ctx f a.alias r.dataspace == some (who, a.generation), .unauthorized),
    ((f.retired r.dataspace).all (fun t => t.alias == a.alias && t.owner == who &&
      t.generation == a.generation && decide (t.height < ctx.height)), .policy),
    (f.policyOk, .policy) ]

def register (ctx : Ctx) (who : AccountId) (a : RegisterArgs) : Prog State Unit := do
  let w ← view
  checkAll (parentGuards w.fam w.ledger who)
  let r ← expect a.registration .malformed
  checkAll (registerGuards ctx w.fam who a r)
  let rs ← expect (registered w.fam (newRecord r a.alias who a.generation)) .policy
  let x ← expect (rs.find? fun y => y.registration.dataspace == r.dataspace) .notFound
  setFam { w.fam with records := rs, written := w.fam.written ++ [x] }

theorem register_ok {ctx : Ctx} {who : AccountId} {a : RegisterArgs} {w w' : World State} {u : Unit} :
    (register ctx who a).run w = .ok (u, w') ↔
      Passed (parentGuards w.fam w.ledger who) ∧ ∃ r rs x, a.registration = some r ∧
        Passed (registerGuards ctx w.fam who a r) ∧
        registered w.fam (newRecord r a.alias who a.generation) = some rs ∧
        (rs.find? fun y => y.registration.dataspace == r.dataspace) = some x ∧
        w' = { w with fam := { w.fam with records := rs, written := w.fam.written ++ [x] } } := by
  simp only [register, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, r, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, rs, _, ⟨h4, rfl⟩,
      x, _, ⟨h5, rfl⟩, rfl⟩
    exact ⟨h1, r, rs, x, h2, h3, h4, h5, rfl⟩
  · rintro ⟨h1, r, rs, x, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, r, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, rs, w, ⟨h4, rfl⟩,
      x, w, ⟨h5, rfl⟩, rfl⟩

theorem register_within (ctx : Ctx) (who : AccountId) (a : RegisterArgs) :
    (register ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .bind (.expect _ _) fun _ =>
      .setFam rfl _

/-- The submitter is the active owner of the alias lease, in the expected ownership generation. -/
theorem register_authority {ctx : Ctx} {who : AccountId} {a : RegisterArgs} {w w' : World State}
    (h : (register ctx who a).run w = .ok ((), w')) :
    ∃ r n, a.registration = some r ∧ w.fam.name a.alias = some n ∧ n.active ctx.now = true ∧
      n.owner = who ∧ n.generation = a.generation ∧ n.generation ≠ 0 ∧ r.parent = ctx.network := by
  obtain ⟨_, r, rs, x, hr, hg, _⟩ := register_ok.1 h
  simp only [registerGuards, collisionGuards, List.cons_append, List.nil_append, passed_cons,
    beq_iff_eq] at hg
  obtain ⟨_, hp, _, _, _, _, ho, _⟩ := hg
  unfold activeOwner at ho
  split at ho
  · simp only [Option.map_eq_some_iff, Option.filter_eq_some_iff, Bool.and_eq_true, bne_iff_ne,
      Prod.mk.injEq] at ho
    obtain ⟨n, ⟨hn, ha, hgz⟩, h1, h2⟩ := ho
    exact ⟨r, n, hr, hn, ha, h1, h2, hgz, hp⟩
  · cases ho

/-- Registered roots are immutable and the registry stays inside the governed quotas. -/
theorem registered_keeps {f : State} {x : Record} {rs : List Record} (h : registered f x = some rs) :
    (∀ r ∈ f.records, r ∈ rs) ∧ (rs = f.records ∨
      (rs = f.records ++ [x] ∧ f.record x.registration.dataspace = none ∧
        f.records.length < f.maxRegistered ∧ ∀ r ∈ f.records, r.alias ≠ x.alias)) := by
  unfold registered at h
  split at h
  · split at h
    · cases h; exact ⟨fun _ h => h, .inl rfl⟩
    · cases h
  · rename_i hn
    split at h
    · rename_i hc
      cases h
      exact ⟨fun _ h => List.mem_append_left _ h, .inr ⟨rfl, hn, hc.1, hc.2.2.1⟩⟩
    · cases h

theorem register_immutable {ctx : Ctx} {who : AccountId} {a : RegisterArgs} {w w' : World State}
    (h : (register ctx who a).run w = .ok ((), w')) : ∀ r ∈ w.fam.records, r ∈ w'.fam.records := by
  obtain ⟨_, r, rs, x, _, _, hr, _, rfl⟩ := register_ok.1 h
  exact (registered_keeps hr).1

isi "iroha.private_dataspace.register.v1" where
  rust := ["crates/iroha_core/src/sumeragi/private_dataspace.rs::impl Execute for RegisterPrivateDataspace",
    "crates/iroha_core/src/sumeragi/private_dataspace.rs::fn active_owner",
    "crates/iroha_data_model/src/private_dataspace/registry.rs::pub fn register_authorized",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias",
    "crates/iroha_core/src/sns.rs::pub fn effective_status"]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority]
  invariant := [register_immutable]

end Iroha.Isi.Amx.Private
