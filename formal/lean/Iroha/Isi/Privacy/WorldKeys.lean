import Iroha.Isi.Privacy.WorldKeyValidation

/-! Registering and updating verifier keys maintains the circuit/version index. Registered and
Updated events are omitted from the state projection. -/
namespace Iroha.Isi.Privacy.WorldKeys
open WorldChecks

def manage : Perm := ⟨"CanManageVerifyingKeys", []⟩

def primaryChecks (v : Verifier) (id : KeyId) (r : Record) : Checks :=
  [(curve r, .malformed), ((engine id.backend).isSome, .malformed), (engine id.backend == some r.engine, .malformed)] ++
  match r.key with
  | none => []
  | some k => [(r.commitment == v.hashKey k, .verification), (k.backend == id.backend, .policy),
               (decide (k.bytes.length = r.length.toNat), .malformed)]

def materialChecks (v : Verifier) (id : KeyId) (r : Record) (s : Registry) : Checks :=
  [((s.circuits (r.circuit,r.version)).all (· == id), .alreadyExists),
   (!r.circuit.toList.all Char.isWhitespace, .malformed), (r.schema != 0, .malformed), (r.gas.isSome, .malformed)] ++
  commonChecks v id r ++ profileChecks v id r

def registerChecks (v : Verifier) (a : AccountId) (id : KeyId) (r : Record) (w : World Registry) : Checks :=
  [(w.authz.holds a manage, .unauthorized), (admitted id.backend r.circuit, .malformed),
   (r.status != .withdrawn, .malformed)] ++ primaryChecks v id r ++
   [((w.fam.keys id).isNone, .alreadyExists)] ++ materialChecks v id r w.fam

def updateChecks (v : Verifier) (a : AccountId) (id : KeyId) (r : Record) (w : World Registry) : Checks :=
  let old := (w.fam.keys id).getD default
  [(w.authz.holds a manage, .unauthorized), ((w.fam.keys id).isSome, .notFound),
   (old.status != .withdrawn, .policy), (decide (old.version < r.version), .policy),
   (r.engine == old.engine, .policy), (r.circuit == old.circuit, .policy),
   (admitted id.backend r.circuit, .malformed)] ++ primaryChecks v id r ++ materialChecks v id r w.fam

def inserted (id : KeyId) (r : Record) (s : Registry) : Registry :=
  ⟨overwrite s.keys id (some r), overwrite s.circuits (r.circuit,r.version) (some id)⟩

def replaced (id : KeyId) (r : Record) (s : Registry) : Registry :=
  let old := (s.keys id).getD default
  inserted id r {s with circuits := overwrite s.circuits (old.circuit,old.version) none}

def register (v : Verifier) (a : AccountId) (id : KeyId) (r : Record) : Prog Registry Unit :=
  applyTables (registerChecks v a id r) (inserted id r ·.fam)
def update (v : Verifier) (a : AccountId) (id : KeyId) (r : Record) : Prog Registry Unit :=
  applyTables (updateChecks v a id r) (replaced id r ·.fam)

theorem register_ok (v a id r) (w w' : World Registry) :
    (register v a id r).run w = .ok ((), w') ↔ Pass (registerChecks v a id r w) ∧
    w' = {w with fam := inserted id r w.fam} := tables_ok _ _ _ _
theorem update_ok (v a id r) (w w' : World Registry) :
    (update v a id r).run w = .ok ((), w') ↔ Pass (updateChecks v a id r w) ∧
    w' = {w with fam := replaced id r w.fam} := tables_ok _ _ _ _
theorem register_auth (v a id r) (w w' : World Registry) (h : (register v a id r).run w = .ok ((),w')) :
    w.authz.holds a manage := ((register_ok _ _ _ _ _ _).mp h).1 (w.authz.holds a manage, .unauthorized) (by simp [registerChecks])
theorem update_auth (v a id r) (w w' : World Registry) (h : (update v a id r).run w = .ok ((),w')) :
    w.authz.holds a manage := ((update_ok _ _ _ _ _ _).mp h).1 (w.authz.holds a manage, .unauthorized) (by simp [updateChecks])
theorem register_effects (v a id r) : (register v a id r).Within Effects.tables := tables_within _ _
theorem update_effects (v a id r) : (update v a id r).Within Effects.tables := tables_within _ _

theorem update_version (v a id r) (w w' : World Registry) (old : Record)
    (found : w.fam.keys id = some old) (h : (update v a id r).run w = .ok ((),w')) :
    old.version < r.version ∧ w'.fam.keys id = some r := by
  obtain ⟨cs,rfl⟩ := (update_ok _ _ _ _ _ _).mp h
  exact ⟨of_decide_eq_true (cs (decide (old.version < r.version),.policy) (by simp [updateChecks,found])),
    by simp [replaced,inserted,overwrite]⟩

inductive Reachable (initial : World Registry) : World Registry → Prop
  | start : Reachable initial initial
  | add {s t} (prior : Reachable initial s) (v a id r) (h : (register v a id r).run s = .ok ((),t)) : Reachable initial t
  | change {s t} (prior : Reachable initial s) (v a id r) (h : (update v a id r).run s = .ok ((),t)) : Reachable initial t

theorem version_reachable {s t} (h : Reachable s t) (id old) (found : s.fam.keys id = some old) :
    ∃ current, t.fam.keys id = some current ∧ old.version ≤ current.version := by
  induction h with
  | start => exact ⟨old,found,by simp⟩
  | @add s' t' prior v a k r h ih =>
    obtain ⟨cur, hc, le⟩ := ih
    obtain ⟨checks,rfl⟩ := (register_ok _ _ _ _ _ _).mp h
    have absent := checks ((s'.fam.keys k).isNone,.alreadyExists) (by simp [registerChecks])
    have ne : id ≠ k := by intro eq; subst k; simp [hc] at absent
    exact ⟨cur,by simpa [inserted,overwrite,ne] using hc,le⟩
  | @change s' t' prior v a k r h ih =>
    obtain ⟨cur, hc, le⟩ := ih
    by_cases eq : id = k
    · subst k
      obtain ⟨lt,afterKey⟩ := update_version _ _ _ _ _ _ _ hc h
      exact ⟨r,afterKey,UInt32.le_trans le (UInt32.le_of_lt lt)⟩
    · obtain ⟨_,rfl⟩ := (update_ok _ _ _ _ _ _).mp h
      exact ⟨cur,by simpa [replaced,inserted,overwrite,eq] using hc,le⟩

isi "iroha.instruction.v1::verifying_keys::RegisterVerifyingKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for verifying_keys::RegisterVerifyingKey {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn can_manage_verifying_keys(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_open_verify_circuit_id_is_admitted_v1(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_production_verifying_key_backend_id(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_records(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_payload(",
    "crates/iroha_core_zk/src/lib.rs::pub fn validate_and_prepare_verifying_key_record_v1(",
    "crates/iroha_core_zk/src/lib.rs::fn validate_verifying_key_record_metadata_v1(",
    "crates/iroha_core_zk/src/stark.rs::pub fn validate_stark_fri_canonical_verifying_key_payload("]
  model := register
  characterization := [register_ok]
  authority := [register_auth]
  effects := [register_effects]

isi "iroha.instruction.v1::verifying_keys::UpdateVerifyingKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for verifying_keys::UpdateVerifyingKey {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn can_manage_verifying_keys(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_open_verify_circuit_id_is_admitted_v1(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_production_verifying_key_backend_id(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_records(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_soracloud_fhe_stark_verifying_key_payload(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_verifying_key_update(",
    "crates/iroha_core_zk/src/lib.rs::pub fn validate_and_prepare_verifying_key_record_v1(",
    "crates/iroha_core_zk/src/lib.rs::fn validate_verifying_key_record_metadata_v1(",
    "crates/iroha_core_zk/src/stark.rs::pub fn validate_stark_fri_canonical_verifying_key_payload("]
  model := update
  characterization := [update_ok]
  authority := [update_auth]
  effects := [update_effects]
  invariant := [update_version]

end Iroha.Isi.Privacy.WorldKeys
