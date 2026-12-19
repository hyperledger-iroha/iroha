import Iroha.Isi.Finance.OracleTypes

/-! The primary binding table and its secondary UAID index. Event fields and telemetry do not
affect acceptance. The revoke payload's reason and pepper occur only in its emitted event. -/

namespace Iroha.Isi.Finance.Oracle

def bindingPerm : Perm := ⟨"CanManageTwitterBindings", []⟩

def matchesHistory (s : State) (feed : String) (b : Binding) : Bool :=
  let v : Value := ⟨(b.digest.val % 2^127 : Nat), 0⟩
  ((s.history feed).getD []).reverse.any fun row =>
    row.version == b.version && row.slot == b.slot && row.request == b.request &&
    match row.outcome with | .success actual _ => actual == v | .error _ => false

/-- Validation in the order following provider membership. Subtracting timestamps as natural
numbers implements the two Rust saturating subtractions. -/
def bindingGuards (s : State) (feed : String) (f : Feed) (b : Binding) : Bool :=
  let cfg := s.bindingConfig
  let ttl := b.expires.toNat - b.observed.toNat
  (b.version == f.version) && (b.pepper == cfg.pepper) && (b.observed < b.expires) &&
  (ttl ≤ cfg.maxTTL.toNat) && (cfg.minTTL.toNat ≤ ttl) && (s.now < b.expires) &&
  matchesHistory s feed b &&
  (s.bindings b.digest).all (fun prev =>
    cfg.spacing.toNat ≤ b.observed.toNat - prev.binding.observed.toNat || prev.binding.expires ≤ s.now)

def setBinding (s : State) (a : AccountId) (feed : String) (b : Binding) : State :=
  let ids := appendUnique ((s.byUaid b.uaid).getD []) b.digest
  { s with bindings := put s.bindings b.digest (some ⟨feed, a, b, s.now⟩)
           byUaid := put s.byUaid b.uaid (some ids) }

def RecordBinding.exec (a : AccountId) (feed : String) (b : Binding) : Prog State Unit := do
  requirePerm a bindingPerm
  let w ← view
  require (feed == w.fam.bindingConfig.feed) .policy
  let f ← expect (w.fam.feeds feed) .notFound
  require (f.providers.contains a) .unauthorized
  require (bindingGuards w.fam feed f b) .policy
  setFam (setBinding w.fam a feed b)

theorem RecordBinding.ok_iff (a feed b w w') :
    (RecordBinding.exec a feed b).run w = .ok ((), w') ↔ w.authz.holds a bindingPerm ∧
    feed = w.fam.bindingConfig.feed ∧ ∃ f, w.fam.feeds feed = some f ∧ f.providers.contains a ∧
    bindingGuards w.fam feed f b ∧ w' = {w with fam := setBinding w.fam a feed b} := by
  isi_ok [RecordBinding.exec]

theorem RecordBinding.within (a feed b) : (RecordBinding.exec a feed b).Within Effects.tables := by
  unfold RecordBinding.exec; effects

theorem RecordBinding.authority {a feed b w w'} (h : (RecordBinding.exec a feed b).run w = .ok ((), w')) :
    w.authz.holds a bindingPerm ∧ ∃ f, w.fam.feeds feed = some f ∧ a ∈ f.providers := by
  obtain ⟨hp, _, f, hf, ha, _⟩ := (ok_iff ..).1 h
  exact ⟨hp, f, hf, by simpa using ha⟩

def eraseBinding (s : State) (digest : Digest) (r : BindingRecord) : State :=
  let byUaid := match s.byUaid r.binding.uaid with
    | none => s.byUaid
    | some ds =>
      let ds' := ds.filter (· != digest)
      put s.byUaid r.binding.uaid (if ds'.isEmpty then none else some ds')
  { s with bindings := put s.bindings digest none, byUaid }

def RevokeBinding.exec (a : AccountId) (digest : Digest) : Prog State Unit := do
  requirePerm a bindingPerm
  let w ← view
  let f ← expect (w.fam.feeds w.fam.bindingConfig.feed) .notFound
  require (f.providers.contains a) .unauthorized
  let r ← expect (w.fam.bindings digest) .notFound
  setFam (eraseBinding w.fam digest r)

theorem RevokeBinding.ok_iff (a digest w w') :
    (RevokeBinding.exec a digest).run w = .ok ((), w') ↔ w.authz.holds a bindingPerm ∧
    ∃ f, w.fam.feeds w.fam.bindingConfig.feed = some f ∧ f.providers.contains a ∧
    ∃ r, w.fam.bindings digest = some r ∧ w' = {w with fam := eraseBinding w.fam digest r} := by
  isi_ok [RevokeBinding.exec]

theorem RevokeBinding.authority {a d w w'} (h : (RevokeBinding.exec a d).run w = .ok ((), w')) :
    w.authz.holds a bindingPerm ∧ ∃ f, w.fam.feeds w.fam.bindingConfig.feed = some f ∧ a ∈ f.providers := by
  obtain ⟨hp, f, hf, ha, _⟩ := (ok_iff ..).1 h
  exact ⟨hp, f, hf, by simpa using ha⟩
theorem RevokeBinding.within (a digest) : (RevokeBinding.exec a digest).Within Effects.tables := by
  unfold RevokeBinding.exec; effects

theorem RevokeBinding.no_repeat {a d w w'} (h : (RevokeBinding.exec a d).run w = .ok ((), w'))
    (a' : AccountId) (w'' : World State) : (RevokeBinding.exec a' d).run w' ≠ .ok ((), w'') := by
  obtain ⟨_, _, _, _, r, _, rfl⟩ := (ok_iff ..).1 h
  intro h'
  obtain ⟨_, _, _, _, r', hr, _⟩ := (ok_iff ..).1 h'
  simp [eraseBinding] at hr

/-- Each UAID's vector stays duplicate-free across any sequence of binding instructions. -/
def IndexUnique (s : State) : Prop := ∀ u, ((s.byUaid u).getD []).Nodup

theorem RecordBinding.index_unique {a feed b w w'} (h : (RecordBinding.exec a feed b).run w = .ok ((), w'))
    (hu : IndexUnique w.fam) : IndexUnique w'.fam := by
  obtain ⟨_, _, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  intro u
  by_cases he : u = b.uaid
  · subst u; simpa [setBinding] using appendUnique_nodup b.digest (hu b.uaid)
  · simpa [setBinding, put, he] using hu u

theorem RevokeBinding.index_unique {a d w w'} (h : (RevokeBinding.exec a d).run w = .ok ((), w'))
    (hu : IndexUnique w.fam) : IndexUnique w'.fam := by
  obtain ⟨_, _, _, _, r, _, rfl⟩ := (ok_iff ..).1 h
  intro u
  cases hrow : w.fam.byUaid r.binding.uaid with
  | none => simpa [eraseBinding, hrow] using hu u
  | some ds =>
    by_cases he : u = r.binding.uaid
    · subst u
      have hn := hu r.binding.uaid
      simp [hrow] at hn
      simp only [eraseBinding, hrow, put_self]
      split
      · simp
      · exact hn.filter _
    · simpa [eraseBinding, hrow, put, he] using hu u

/-- On an accepted reassignment the old UAID's index is retained. -/
theorem RecordBinding.old_index_counterexample {a feed b w w'} (h : (RecordBinding.exec a feed b).run w = .ok ((), w'))
    (old : Digest) (different : old ≠ b.uaid) (indexed : b.digest ∈ (w.fam.byUaid old).getD []) :
    b.digest ∈ (w'.fam.byUaid old).getD [] ∧
    ∃ r, w'.fam.bindings b.digest = some r ∧ r.binding.uaid ≠ old := by
  obtain ⟨_, _, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨by simpa [setBinding, put, different] using indexed,
    ⟨⟨feed, a, b, w.fam.now⟩, by simp [setBinding], Ne.symm different⟩⟩

/-- Model witness with two different UAIDs, the same digest and two valid writes.
The input world supplies the untouched ledger and tables. -/
theorem RecordBinding.reassignment_counterexample (base : World State) (other : Feed) :
    ∃ (w w₁ w₂ : World State) (a : AccountId) (first second : Binding),
      first.uaid ≠ second.uaid ∧ first.digest = second.digest ∧
      (RecordBinding.exec a "binding" first).run w = .ok ((), w₁) ∧
      (RecordBinding.exec a "binding" second).run w₁ = .ok ((), w₂) ∧
      first.digest ∈ (w₂.fam.byUaid first.uaid).getD [] ∧
      (w₂.fam.bindings first.digest).map (fun r => r.binding.uaid) = some second.uaid := by
  let a : AccountId := ⟨1⟩
  let f : Feed := {other with id := "binding", providers := [a], version := 1}
  let b : Binding := ⟨"p", 1, 1, .following, none, none, 20, 10, 1, 1, 1⟩
  let b' : Binding := {b with uaid := 2, observed := 11}
  let r : History := ⟨"binding", 1, 1, 1, .success ⟨1,0⟩ [], 10, []⟩
  let s : State := {base.fam with
    now := 12, bindingConfig := ⟨"binding","p",1,20,1⟩
    feeds := put (fun _ => none) "binding" (some f)
    history := put (fun _ => none) "binding" (some [r])
    bindings := fun _ => none, byUaid := fun _ => none}
  let w : World State := {base with fam := s, authz := {base.authz with direct := fun _ => [bindingPerm]}}
  let w₁ := {w with fam := setBinding s a "binding" b}
  let w₂ := {w₁ with fam := setBinding w₁.fam a "binding" b'}
  refine ⟨w,w₁,w₂,a,b,b',by decide,rfl, (ok_iff ..).2 ?_, (ok_iff ..).2 ?_, ?_, ?_⟩
  · exact ⟨by rfl,rfl,f,by simp [w,s],by rfl,by rfl,rfl⟩
  · exact ⟨by rfl,rfl,f,by simp [w₁,s,setBinding],by rfl,by rfl,rfl⟩
  · exact List.mem_cons_self
  · rfl

inductive BindingStep : World State → World State → Prop
  | record {a f b w w'} (h : (RecordBinding.exec a f b).run w = .ok ((), w')) : BindingStep w w'
  | revoke {a d w w'} (h : (RevokeBinding.exec a d).run w = .ok ((), w')) : BindingStep w w'

inductive BindingReach (init : World State) : World State → Prop
  | start : BindingReach init init
  | step {w w'} : BindingReach init w → BindingStep w w' → BindingReach init w'

theorem BindingReach.unique {init w} (h : BindingReach init w) (hu : IndexUnique init.fam) :
    IndexUnique w.fam := by
  induction h with
  | start => exact hu
  | step _ step ih =>
    cases step with
    | record h => exact RecordBinding.index_unique h ih
    | revoke h => exact RevokeBinding.index_unique h ih

isi "iroha.instruction.v1::oracle::RecordTwitterBinding" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for RecordTwitterBinding",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn expected_twitter_feed_id(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_binding_ttl(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_binding_matches_history(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn observation_value(&self)",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn from_hash(hash:",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn from_keyed_hash(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_expired(&self,",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn binding_digest("]
  model := RecordBinding.exec
  characterization := [RecordBinding.ok_iff]
  effects := [RecordBinding.within]
  authority := [RecordBinding.authority]
  invariant := [RecordBinding.index_unique]
  property := [RecordBinding.old_index_counterexample, RecordBinding.reassignment_counterexample]

isi "iroha.instruction.v1::oracle::RevokeTwitterBinding" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for RevokeTwitterBinding",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn expected_twitter_feed_id(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed("]
  model := RevokeBinding.exec
  characterization := [RevokeBinding.ok_iff]
  effects := [RevokeBinding.within]
  authority := [RevokeBinding.authority]
  invariant := [RevokeBinding.index_unique, RevokeBinding.no_repeat]

end Iroha.Isi.Finance.Oracle
