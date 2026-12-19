import Iroha.Isi.Asset.UidState

/-! UID policy installation and exact contract reader grants. Policy reductions only
affect subsequent admission: neither holdings nor accumulated activity are rewritten. -/

namespace Iroha.Isi.Asset.Uid

namespace SetPolicy

def member (w : World State) (p : Policy) (a : AccountId) : Except Err Unit := do
  ensure (w.ledger.account a) .notFound
  ensure (← institution w.fam.institutions p.definition a).isNone
  ensure (← institution w.fam.systems p.definition a).isNone
  ensure (!w.fam.escrows.any (fun e => e.custody == a))
  match ← binding w.fam p.definition a with
  | some b => ensure (b.uid == p.uid)
  | none => ensure (w.fam.encBinding ⟨p.definition, a, p.uid⟩) .malformed

def after (s : State) (p : Policy) : State := { s with
  policies := put s.policies (p.definition, p.uid) (.stored p)
  bindings := fun k =>
    if k.1 = p.definition ∧ k.2 ∈ p.members ∧ s.bindings k = .absent then
      .stored ⟨p.definition, k.2, p.uid⟩
    else s.bindings k }

def precision (sp : NumericSpec) (p : Policy) : Bool :=
  [p.holding, p.spend, p.outgoing].all (fun q => q.all sp.admits)

def exec (a : AccountId) (p : Policy) : Prog State Unit := do
  require p.shape .policy
  let w ← view
  let sp ← expect (w.ledger.spec p.definition) .notFound
  require (w.fam.owner p.definition == a) .unauthorized
  require (w.fam.global p.definition) .policy
  require (precision sp p) .spec
  let old ← liftCheck (policy w.fam p.definition p.uid)
  require (nextRevision (old.map Policy.revision) p.revision) .policy
  require (old.all (fun v => v.members.all p.members.contains)) .policy
  require (old.all (fun v => v.calendar == p.calendar)) .policy
  liftCheck (p.members.forM (member w p))
  require (w.fam.encPolicy p) .malformed
  setFam (after w.fam p)

theorem exec_ok_iff (a : AccountId) (p : Policy) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ p.shape ∧ ∃ sp,
      w.ledger.spec p.definition = some sp ∧ w.fam.owner p.definition = a ∧
      w.fam.global p.definition ∧ precision sp p ∧ ∃ old,
      policy w.fam p.definition p.uid = .ok old ∧ nextRevision (old.map Policy.revision) p.revision ∧
      old.all (fun v => v.members.all p.members.contains) ∧
      old.all (fun v => v.calendar == p.calendar) ∧ p.members.forM (member w p) = .ok () ∧
      w.fam.encPolicy p ∧ w' = { w with fam := after w.fam p } := by
  have hu (v : Except Err Unit) : (∃ u, v = .ok u) ↔ v = .ok () := by
    cases v <;> simp
  isi_ok [exec, liftCheck_ok, hu]

theorem exec_within (a : AccountId) (p : Policy) : (exec a p).Within Effects.tables := by
  unfold exec; effects [liftCheck_within]

theorem authority {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    w.fam.owner p.definition = a := by
  obtain ⟨_, _, _, ha, _⟩ := (exec_ok_iff _ _ _ _).1 h
  exact ha

theorem revision_and_membership {a p old w w'}
    (previous : policy w.fam p.definition p.uid = .ok (some old))
    (h : (exec a p).run w = .ok ((), w')) :
    p.revision.toNat = old.revision.toNat + 1 ∧
    (∀ x ∈ old.members, x ∈ p.members) ∧ old.calendar = p.calendar := by
  obtain ⟨_, _, _, _, _, _, o, ho, hn, hm, hc, _⟩ := (exec_ok_iff _ _ _ _).1 h
  rw [previous] at ho
  cases ho
  refine ⟨?_, ?_, ?_⟩
  · simpa [nextRevision] using (beq_iff_eq.1 hn).symm
  · simpa using hm
  · simpa using hc

isi "iroha.asset.uid.policy.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_uid.rs::impl Execute for SetAssetUidPolicyV1",
    "crates/iroha_data_model/src/asset/uid.rs::pub fn validate_shape(",
    "crates/iroha_data_model/src/asset/uid.rs::fn validate_uid_shape(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn policy(",
    "crates/iroha_core/src/state/asset_uid.rs::fn validate_binding(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::fn system_with_owner(",
    "crates/iroha_core/src/state/asset_fi.rs::fn fi_with_owner("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authority]
  invariant := [revision_and_membership]

end SetPolicy

namespace SetReader

def after (s : State) (r : Reader) := { s with
  readers := put s.readers (r.definition, s.subject r.controller) (.stored r) }

def exec (a : AccountId) (r : Reader) : Prog State Unit := do
  checkOwner r.definition a
  let w ← view
  let who := w.fam.subject r.controller
  require (w.ledger.account who) .notFound
  require (!r.enabled || (w.fam.contractInstances r.controller &&
    w.fam.contractSubjects who == some r.controller)) .policy
  let old ← liftCheck (reader w.fam r.definition r.controller)
  require (nextRevision (old.map Reader.revision) r.revision) .policy
  require (w.fam.encReader r) .malformed
  setFam (after w.fam r)

theorem exec_ok_iff (a : AccountId) (r : Reader) (w w' : World State) :
    (exec a r).run w = .ok ((), w') ↔
      (w.ledger.spec r.definition).isSome ∧ w.fam.owner r.definition = a ∧ w.fam.global r.definition ∧
      w.ledger.account (w.fam.subject r.controller) ∧
      (r.enabled = false ∨ w.fam.contractInstances r.controller ∧
        w.fam.contractSubjects (w.fam.subject r.controller) = some r.controller) ∧
      ∃ old, reader w.fam r.definition r.controller = .ok old ∧
        nextRevision (old.map Reader.revision) r.revision ∧ w.fam.encReader r ∧
        w' = { w with fam := after w.fam r } := by
  isi_ok [exec, checkOwner_ok, liftCheck_ok]

theorem exec_within (a : AccountId) (r : Reader) : (exec a r).Within Effects.tables := by
  unfold exec; effects [checkOwner_within, liftCheck_within]

theorem authority {a r w w'} (h : (exec a r).run w = .ok ((), w')) :
    w.fam.owner r.definition = a := ((exec_ok_iff _ _ _ _).1 h).2.1

theorem exact_instance {a r w w'} (h : (exec a r).run w = .ok ((), w')) (e : r.enabled = true) :
    w.fam.contractInstances r.controller ∧
    w.fam.contractSubjects (w.fam.subject r.controller) = some r.controller := by
  simpa [e] using ((exec_ok_iff _ _ _ _).1 h).2.2.2.2.1

isi "iroha.asset.uid.policy.reader.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_uid_reader.rs::impl Execute for SetAssetUidPolicyReaderV1",
    "crates/iroha_core/src/state/asset_uid_reader.rs::pub fn reader("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authority]
  invariant := [exact_instance]

end SetReader
end Iroha.Isi.Asset.Uid
