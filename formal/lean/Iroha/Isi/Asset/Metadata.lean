import Iroha.Isi.Asset.Checked

/-! Numeric asset metadata is a separate map keyed by the **exact** physical asset identifier.
The existing asset lookup tests presence even when the quantity is zero. The value is the JSON
encoding already carried by the decoded instruction. MetadataInserted/Removed are emitted events.
The public entry first applies the initial executor permission check. Both inner native bodies
read only the value size, the physical asset and the metadata row. -/

namespace Iroha.Isi.Asset.Metadata

abbrev Row := List (String × String)

structure State where
  blockHeight : Nat
  storedBlockCount : Nat
  owner : AssetDefId → Option AccountId
  rows : AssetKey → Option Row
  /-- Outcome of decoding the optional u64 custom parameter. Both missing and malformed use default. -/
  limit : Option UInt64
  /-- Platform usize size used by enforce_json_size on this node. -/
  usizeMax : Nat := 2^64 - 1

/-- The initial executor recognizes height one only before any block hashes have been committed. -/
def State.genesis (s : State) := s.blockHeight == 1 && s.storedBlockCount == 0

def maxBytes (s : State) := (s.limit.map (fun n => min s.usizeMax n.toNat)).getD 1048576
def erase (row : Row) (k : String) := row.filter (fun pair => pair.1 != k)
def write (s : State) (a : AssetKey) (r : Option Row) :=
  {s with rows := fun x => if x = a then r else s.rows x}

def insert (s : State) (a : AssetKey) (k v : String) :=
  write s a (some ((k,v) :: erase ((s.rows a).getD []) k))

def remove (s : State) (a : AssetKey) (k : String) :=
  let r := erase ((s.rows a).getD []) k
  write s a (if r.isEmpty then none else some r)

def Set.native (_authority : AccountId) (a : AssetKey) (k v : String) : Prog State Unit := do
  let w ← view
  require (v.utf8ByteSize ≤ maxBytes w.fam) .policy
  require (w.ledger.bal a).isSome .notFound
  setFam (insert w.fam a k v)

theorem Set.native_ok_iff (actor a k v) (w w' : World State) :
    (Set.native actor a k v).run w = .ok ((), w') ↔
      v.utf8ByteSize ≤ maxBytes w.fam ∧ (w.ledger.bal a).isSome ∧
      w' = {w with fam := insert w.fam a k v} := by isi_ok [Set.native]

theorem Set.native_within (actor a k v) : (Set.native actor a k v).Within Effects.tables := by
  unfold Set.native
  effects

theorem Set.native_permissionless (actor a k v) (w : World State)
    (hsize : v.utf8ByteSize ≤ maxBytes w.fam) (present : (w.ledger.bal a).isSome) :
    ∃ w', (Set.native actor a k v).run w = .ok ((), w') :=
  ⟨_, (Set.native_ok_iff ..).2 ⟨hsize, present, rfl⟩⟩

def Remove.native (_authority : AccountId) (a : AssetKey) (k : String) : Prog State Unit := do
  let w ← view
  require (w.ledger.bal a).isSome .notFound
  let row ← expect (w.fam.rows a) .notFound
  require (row.any (fun pair => pair.1 == k)) .notFound
  setFam (remove w.fam a k)

theorem Remove.native_ok_iff (actor a k) (w w' : World State) :
    (Remove.native actor a k).run w = .ok ((), w') ↔
      (w.ledger.bal a).isSome ∧ (∃ row, w.fam.rows a = some row ∧
        row.any (fun pair => pair.1 == k)) ∧ w' = {w with fam := remove w.fam a k} := by
  isi_ok [Remove.native]
  grind

theorem Remove.native_within (actor a k) : (Remove.native actor a k).Within Effects.tables := by
  unfold Remove.native
  effects

theorem Remove.native_permissionless (actor a k) (w : World State) (present : (w.ledger.bal a).isSome)
    (found : ∃ row, w.fam.rows a = some row ∧ row.any (fun pair => pair.1 == k)) :
    ∃ w', (Remove.native actor a k).run w = .ok ((), w') :=
  ⟨_, (Remove.native_ok_iff ..).2 ⟨present, found, rfl⟩⟩

/-- Once a key is removed it cannot be removed again until a successful insertion. -/
theorem Remove.native_no_replay (actor a k w w') (h : (Remove.native actor a k).run w = .ok ((),w')) :
    ¬ ∃ w'', (Remove.native actor a k).run w' = .ok ((),w'') := by
  obtain ⟨_, _, rfl⟩ := (Remove.native_ok_iff ..).1 h
  rintro ⟨w'', hs⟩
  obtain ⟨_, ⟨row, hr, hk⟩, _⟩ := (Remove.native_ok_iff ..).1 hs
  simp [remove, write] at hr
  rw [← hr.2] at hk
  rcases List.any_eq_true.mp hk with ⟨p, hp, he⟩
  have := (List.mem_filter.mp hp).2
  simp_all

/-- Exact key scopes distinguish global and data-space partitions, including space zero. -/
def exactToken (a : AssetKey) : Perm :=
  ⟨"CanModifyAssetMetadata",[a.account.id,a.definition.id] ++
    (match a.scope with | .global => [] | .dataspace s => [s.id])⟩

def definitionToken (d : AssetDefId) : Perm := ⟨"CanModifyAssetMetadataWithDefinition",[d.id]⟩

def authorize (w : World State) (actor : AccountId) (a : AssetKey) : Except Err Unit := do
  if w.fam.genesis || a.account == actor then return
  let owner ← lookup (w.fam.owner a.definition)
  if owner == actor then return
  check (w.ledger.account actor) .notFound
  check (w.authz.holds actor (exactToken a) || w.authz.holds actor (definitionToken a.definition)) .unauthorized

def publicEntry (actor : AccountId) (a : AssetKey) (body : Prog State Unit) : Prog State Unit := do
  let w ← view
  let _ ← readResult (authorize w actor a)
  body

theorem public_ok (actor a body w v) : (publicEntry actor a body).run w = .ok ((),v) ↔
    authorize w actor a = .ok () ∧ body.run w = .ok ((),v) := by
  isi_ok [publicEntry,readResult_ok]
  grind

theorem public_within (actor a body c) (h : body.Within c) : (publicEntry actor a body).Within c := by
  unfold publicEntry
  effects [readResult_within,h]

/-- Every delegated grant requires an existing signer account and an exact token. -/
theorem authority_cases (w : World State) (actor a) (h : authorize w actor a = .ok ()) :
    w.fam.genesis ∨ a.account = actor ∨ w.fam.owner a.definition = some actor ∨
    (w.ledger.account actor ∧ (w.authz.holds actor (exactToken a) ∨
      w.authz.holds actor (definitionToken a.definition))) := by
  by_cases hg : w.fam.genesis
  · exact Or.inl hg
  by_cases ha : a.account = actor
  · exact Or.inr (Or.inl ha)
  cases ho : w.fam.owner a.definition with
  | none => simp [authorize,hg,ha,ho,lookup,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
  | some o =>
    by_cases eq : o = actor
    · exact Or.inr (Or.inr (Or.inl (by simp [eq])))
    right; right; right
    cases ht : w.ledger.account actor <;>
      simp_all [authorize,lookup,check,Bind.bind,Except.bind,Pure.pure,Except.pure]
    cases hx : w.authz.holds actor (exactToken a) <;> simp_all

def Set.exec (actor a k v) := publicEntry actor a (Set.native actor a k v)
def Remove.exec (actor a k) := publicEntry actor a (Remove.native actor a k)

theorem Set.ok_iff (actor a k v w w') : (Set.exec actor a k v).run w = .ok ((),w') ↔
    authorize w actor a = .ok () ∧ v.utf8ByteSize ≤ maxBytes w.fam ∧
    (w.ledger.bal a).isSome ∧ w' = {w with fam := insert w.fam a k v} := by
  rw [Set.exec,public_ok,Set.native_ok_iff]

theorem Remove.ok_iff (actor a k w w') : (Remove.exec actor a k).run w = .ok ((),w') ↔
    authorize w actor a = .ok () ∧ (w.ledger.bal a).isSome ∧
    (∃ row, w.fam.rows a = some row ∧ row.any (fun p => p.1 == k)) ∧
    w' = {w with fam := remove w.fam a k} := by
  rw [Remove.exec,public_ok,Remove.native_ok_iff]

theorem Set.within (actor a k v) : (Set.exec actor a k v).Within Effects.tables :=
  public_within _ _ _ _ (Set.native_within actor a k v)
theorem Remove.within (actor a k) : (Remove.exec actor a k).Within Effects.tables :=
  public_within _ _ _ _ (Remove.native_within actor a k)

theorem Set.authority (actor a k v w w') (h : (Set.exec actor a k v).run w = .ok ((),w')) :
    w.fam.genesis ∨ a.account = actor ∨ w.fam.owner a.definition = some actor ∨
    (w.ledger.account actor ∧ (w.authz.holds actor (exactToken a) ∨
      w.authz.holds actor (definitionToken a.definition))) :=
  authority_cases w actor a ((Set.ok_iff ..).1 h).1
theorem Remove.authority (actor a k w w') (h : (Remove.exec actor a k).run w = .ok ((),w')) :
    w.fam.genesis ∨ a.account = actor ∨ w.fam.owner a.definition = some actor ∨
    (w.ledger.account actor ∧ (w.authz.holds actor (exactToken a) ∨
      w.authz.holds actor (definitionToken a.definition))) :=
  authority_cases w actor a ((Remove.ok_iff ..).1 h).1

theorem Remove.no_replay (actor a k w w') (h : (Remove.exec actor a k).run w = .ok ((),w')) :
    ¬ ∃ v, (Remove.exec actor a k).run w' = .ok ((),v) := by
  rintro ⟨v,hs⟩
  exact Remove.native_no_replay _ _ _ _ _ ((public_ok ..).1 h).2 ⟨v,((public_ok ..).1 hs).2⟩

isi "iroha.instruction.v1::transparent::SetAssetKeyValue" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for SetAssetKeyValue",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/state.rs::pub fn asset_metadata_mut_or_default(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_asset_metadata_initial(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context("]
  model := Set.exec
  characterization := [Set.ok_iff]
  effects := [Set.within]
  authority := [Set.authority]

isi "iroha.instruction.v1::transparent::RemoveAssetKeyValue" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for RemoveAssetKeyValue",
    "crates/iroha_core/src/state.rs::pub fn remove_asset_metadata_key(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_asset_metadata_initial(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context("]
  model := Remove.exec
  characterization := [Remove.ok_iff]
  effects := [Remove.within]
  authority := [Remove.authority]
  invariant := [Remove.no_replay]

end Iroha.Isi.Asset.Metadata
