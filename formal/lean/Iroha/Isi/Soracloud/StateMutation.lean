import Iroha.Isi.Soracloud.ServiceEvents

/-!
# `MutateSoracloudState`

Only Taira admits an FHE upsert. Without a proof the payload has no trusted bound
and cannot feed a job. With a proof the fixture openings and statement must verify.
-/

namespace Iroha.Isi.Soracloud.StateMutation

structure Args where
  service : Nat
  binding : Nat
  key : Nat
  /-- `None` deletes; otherwise the payload length and commitment. -/
  payload : Option (Nat × Nat)
  declaredSize : Option Nat
  encryption : Encryption
  governance : Nat
  /-- Metadata claimed by the optional input-admission proof. -/
  fheBound : Option FheBound
  /-- Canonical ciphertext, length, digest and decoding checks. -/
  ciphertextOk : Bool
  /-- Taira opens every ciphertext slot against the exact signed digest list. -/
  openingsOk : Bool
  /-- The proof structure, bound capacity, signed statement and backend all verify. -/
  backendOk : Bool
  signed : AccountId → Bool
  /-- Nonblank absolute state key, canonical path and digest checks. -/
  fmtOk : Bool
  /-- `state_key.starts_with(prefix)`. -/
  prefixOk : Nat → Bool

def entryKey (e : StateEntry) : Nat × Nat × Nat := (e.service, e.binding, e.key)
def Args.entryKey (x : Args) : Nat × Nat × Nat := (x.service, x.binding, x.key)

/-- Exact byte total of one binding. -/
def total (es : List StateEntry) (service binding : Nat) : Nat :=
  ((es.filter fun e => e.service == service && e.binding == binding).map (·.bytes)).sum

/-- `binding_state_totals`: a fold of saturating additions, i.e. the minimum with the word bound. -/
def satTotal (es : List StateEntry) (service binding : Nat) : Nat :=
  min (total es service binding) maxU64

def lookup (es : List StateEntry) (k : Nat × Nat × Nat) : Option StateEntry :=
  es.find? (entryKey · == k)

def existing (es : List StateEntry) (k : Nat × Nat × Nat) : Nat :=
  ((lookup es k).map (·.bytes)).getD 0

/-- `projected_binding_state_total_bytes`. -/
def projected (s : State) (x : Args) (size : Nat) : Option Nat :=
  let t := satTotal s.svc.entries x.service x.binding
  let old := existing s.svc.entries x.entryKey
  if old ≤ t then addMax maxU64 (t - old) size else none

def newEntry (x : Args) (d : Deployment) (size commitment n : Nat) : StateEntry :=
  { service := x.service, binding := x.binding, key := x.key, version := d.version
    encryption := x.encryption, bytes := size, commitment := commitment, updated := n
    linkage := x.governance, fheBound := x.fheBound }

def erase (es : List StateEntry) (k : Nat × Nat × Nat) : List StateEntry :=
  es.filter (entryKey · != k)

/-- `SoraStateMutationOperationV1` guards and the successor rows of `apply_soracloud_state_mutation`. -/
def apply (s : State) (x : Args) (d : Deployment) (b : Binding) (n : Nat) :
    Option (List StateEntry) :=
  match x.payload with
  | some (size, commitment) => do
    let t ← projected s x size
    if b.mutability ≠ .readOnly ∧ 0 < size ∧ size ≤ b.maxItem ∧
        ¬ (b.mutability = .appendOnly ∧ 0 < existing s.svc.entries x.entryKey) ∧ t ≤ b.maxTotal
    then some (newEntry x d size commitment n :: erase s.svc.entries x.entryKey) else none
  | none =>
    if b.mutability = .readWrite then some (erase s.svc.entries x.entryKey) else none

def after (s : State) (es : List StateEntry) (e : ServiceEvent) : State :=
  { s with seq := e.seq, svc := { s.svc with entries := es, events := e :: s.svc.events } }

def proofOk (s : ServiceTables) (x : Args) : Bool :=
  match x.fheBound with
  | none => true
  | some b => s.taira && x.payload.isSome && x.encryption == .fhe &&
      b.publicKey == s.fixtureKey && b.exact && x.openingsOk && x.backendOk

def shapeOk (taira : Bool) (x : Args) : Bool :=
  match x.payload with
  | some (size, _) => x.encryption.supported taira &&
      (x.encryption != .fhe || x.ciphertextOk) &&
      (match x.declaredSize with | some m => m == size | none => true)
  | none => x.declaredSize.isNone

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (serviceOp w a x.service .state) .unauthorized
  require (shapeOk w.fam.svc.taira x) .malformed
  require (x.signed a) .verification
  require (proofOk w.fam.svc x) .malformed
  let n ← expect w.fam.next .policy
  require x.fmtOk .malformed
  let d ← expect (w.fam.deployment x.service) .notFound
  let bundle ← expect (w.fam.activeBundle d) .notFound
  let b ← expect (bundle.bindings.find? (·.name == x.binding)) .notFound
  require (b.encryption == x.encryption) .policy
  require (x.prefixOk b.keyPrefix) .policy
  let es ← expect (apply w.fam x d b n) .policy
  require (d.event .stateMutation n w.fam.env.height).valid .malformed
  setFam (after w.fam es (d.event .stateMutation n w.fam.env.height))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .state = true ∧ shapeOk w.fam.svc.taira x = true ∧ x.signed a = true ∧ proofOk w.fam.svc x = true ∧
  ∃ n, w.fam.next = some n ∧ x.fmtOk = true ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ bundle, w.fam.activeBundle d = some bundle ∧
  ∃ b, bundle.bindings.find? (·.name == x.binding) = some b ∧ b.encryption = x.encryption ∧
  x.prefixOk b.keyPrefix = true ∧ ∃ es, apply w.fam x d b n = some es ∧
  (d.event .stateMutation n w.fam.env.height).valid = true ∧
  w' = { w with fam := after w.fam es (d.event .stateMutation n w.fam.env.height) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .state = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- Storage keys are unique. -/
def KeysUnique (es : List StateEntry) : Prop := (es.map entryKey).Nodup

theorem erase_unique {es : List StateEntry} (h : KeysUnique es) (k) : KeysUnique (erase es k) :=
  List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) h

theorem erase_fresh (es : List StateEntry) (k) : k ∉ (erase es k).map entryKey := by
  intro hm
  obtain ⟨e, he, hk⟩ := List.mem_map.1 hm
  have := (List.mem_filter.1 he).2
  simp [hk] at this

/-- Erasing one key removes exactly its bytes from its binding and nothing from any other. -/
theorem total_erase : ∀ {es : List StateEntry}, KeysUnique es → ∀ sv bd k,
    total (erase es (sv, bd, k)) sv bd + existing es (sv, bd, k) = total es sv bd
  | [], _, _, _, _ => rfl
  | e :: es, h, sv, bd, k => by
    have hu : KeysUnique es := (List.nodup_cons.1 h).2
    have hn : entryKey e ∉ es.map entryKey := (List.nodup_cons.1 h).1
    have ih := total_erase hu sv bd k
    by_cases hk : entryKey e = (sv, bd, k)
    · have he : erase (e :: es) (sv, bd, k) = es := by
        unfold erase
        rw [List.filter_cons_of_neg (by simp [hk])]
        refine List.filter_eq_self.2 (fun a ha => ?_)
        rw [bne_iff_ne]
        intro hc
        exact hn (List.mem_map.2 ⟨a, ha, hc.trans hk.symm⟩)
      have hex : existing (e :: es) (sv, bd, k) = e.bytes := by
        unfold existing lookup
        rw [List.find?_cons_of_pos (by simp [hk])]; rfl
      simp only [entryKey, Prod.mk.injEq] at hk
      rw [he, hex]
      unfold total
      rw [List.filter_cons_of_pos (by simp [hk.1, hk.2.1])]
      simp only [List.map_cons, List.sum_cons]; omega
    · have he : erase (e :: es) (sv, bd, k) = e :: erase es (sv, bd, k) := by
        unfold erase; rw [List.filter_cons_of_pos (by simp [hk])]
      have hex : existing (e :: es) (sv, bd, k) = existing es (sv, bd, k) := by
        unfold existing lookup
        rw [List.find?_cons_of_neg (by simp [hk])]
      rw [he, hex]
      unfold total at ih ⊢
      by_cases hb : (e.service == sv && e.binding == bd) = true
      · simp only [List.filter_cons, hb, if_true, List.map_cons, List.sum_cons]; omega
      · simp only [List.filter_cons, hb, if_false, Bool.false_eq_true]; exact ih

/-- An accepted upsert keeps the binding inside its total limit and keys unique; a delete only
shrinks the binding. -/
theorem bounded {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hu : KeysUnique w.fam.svc.entries) (hb : total w.fam.svc.entries x.service x.binding ≤ maxU64) :
    KeysUnique w'.fam.svc.entries ∧ w'.fam.seq = w.fam.seq + 1 ∧
    ∃ b : Binding, b.name = x.binding ∧ b.mutability ≠ .readOnly ∧
      (total w'.fam.svc.entries x.service x.binding ≤ b.maxTotal ∨
       total w'.fam.svc.entries x.service x.binding ≤ total w.fam.svc.entries x.service x.binding) := by
  obtain ⟨_, _, _, _, n, hn, _, d, _, bundle, _, b, hf, _, _, es, hap, _, rfl⟩ := (ok ..).1 h
  have hname : b.name = x.binding := by simpa using List.find?_some hf
  have hte := total_erase hu x.service x.binding x.key
  unfold apply at hap
  split at hap
  · rename_i size commitment hp
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hap
    obtain ⟨t, ht, hap⟩ := hap
    split at hap
    · rename_i hg
      cases hap
      refine ⟨?_, (State.next_eq hn).2, b, hname, hg.1, Or.inl ?_⟩
      · exact List.nodup_cons.2 ⟨erase_fresh _ _, erase_unique hu _⟩
      · refine Nat.le_trans (Nat.le_of_eq ?_) hg.2.2.2.2
        unfold projected at ht
        dsimp only at ht
        split at ht
        · have ht := (addMax_eq_some.1 ht).2
          rw [show satTotal w.fam.svc.entries x.service x.binding =
            total w.fam.svc.entries x.service x.binding from Nat.min_eq_left hb] at ht
          show total (_ :: erase _ _) _ _ = t
          have hc : total (newEntry x d size commitment n :: erase w.fam.svc.entries x.entryKey)
              x.service x.binding = size + total (erase w.fam.svc.entries x.entryKey)
              x.service x.binding := by
            unfold total
            rw [List.filter_cons_of_pos (by simp [newEntry])]
            simp [newEntry]
          rw [hc]
          change total (erase _ (x.service, x.binding, x.key)) _ _ +
            existing _ (x.service, x.binding, x.key) = _ at hte
          change t = _ - existing _ (x.service, x.binding, x.key) + size at ht
          show size + total (erase _ (x.service, x.binding, x.key)) _ _ = t
          omega
        · cases ht
    · cases hap
  · split at hap
    · rename_i hg
      cases hap
      refine ⟨erase_unique hu _, (State.next_eq hn).2, b, hname, by rw [hg]; decide, Or.inr ?_⟩
      change total (erase _ (x.service, x.binding, x.key)) _ _ ≤ _
      omega
    · cases hap

/-- Production refuses FHE upserts and all input proofs, including proofs on deletes. -/
theorem no_fhe {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hp : w.fam.svc.taira = false) :
    x.fheBound = none ∧ (x.payload.isSome = true → x.encryption ≠ .fhe) := by
  obtain ⟨_, hs, _, hv, _⟩ := (ok ..).1 h
  constructor
  · cases hb : x.fheBound with
    | none => rfl
    | some _ => simp [proofOk, hb, hp] at hv
  · intro hsome hf
    unfold shapeOk at hs
    split at hs
    · simp [hf, Encryption.supported, hp] at hs
    · rename_i e; rw [e] at hsome; cases hsome

/-- A supplied proof requires a ciphertext upsert, the fixture key and exact openings
as well as independent backend verification of the bound statement. -/
theorem proof_checked {a x} {w w' : W} {b : FheBound}
    (h : (exec a x).run w = .ok ((), w')) (hb : x.fheBound = some b) :
    w.fam.svc.taira = true ∧ x.payload.isSome = true ∧ x.encryption = .fhe ∧
      b.publicKey = w.fam.svc.fixtureKey ∧ b.exact = true ∧ x.openingsOk = true ∧
      x.backendOk = true := by
  have hv := ((ok ..).1 h).2.2.2.1
  simpa only [proofOk, hb, Bool.and_eq_true, beq_iff_eq, and_assoc] using hv

isi "soracloud::MutateSoracloudState" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::MutateSoracloudState {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn apply_soracloud_state_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_soracloud_fhe_input_admission_proof(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_state_mutation_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn projected_binding_state_total_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn binding_state_totals(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_service_state_entry(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_taira_fhe_input_openings(",
    "crates/iroha_data_model/src/soracloud.rs::pub fn require_fhe_support(",
    "crates/iroha_data_model/src/lib.rs::pub fn is_taira_testnet(",
    "crates/iroha_data_model/src/soracloud/schema.rs::impl SoraStateEncryptionV1 {"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [bounded]
  property := [no_fhe, proof_checked]

end Iroha.Isi.Soracloud.StateMutation
