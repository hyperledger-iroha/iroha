import Iroha.Isi.Soracloud.UploadedModel

/-!
# Model weight versions

`RegisterSoracloudModelWeight`, `PromoteSoracloudModelWeight` and `RollbackSoracloudModelWeight`.
-/

namespace Iroha.Isi.Soracloud.Model

def registryOr (s : State) (service model version n : Nat) : Registry :=
  (s.models.registries (service, model)).getD ⟨version, none, n⟩

namespace RegisterWeight
structure Args where
  service : Nat
  model : Nat
  weight : Nat
  job : Nat
  parent : Option Nat
  hashes : WeightHashes
  signed : AccountId → Bool
  fmtOk : Bool

/-- The first version has no parent; every later one names a registered parent. -/
def parentOk (s : State) (x : Args) : Bool :=
  if (versions s.models.weights x.service x.model).length = 0 then x.parent.isNone
  else match x.parent with
    | none => false
    | some p => (getWeight s.models.weights (x.service, x.model, p)).isSome

/-- The unconsumed artifact of the job with exactly these digests. -/
def artifact (s : State) (x : Args) : Option Artifact :=
  (getArtifact s.models.artifacts (x.service, x.job)).filter fun r =>
    r.model == x.model && r.consumed.isNone && r.hashes == x.hashes

def weightRow (x : Args) (d : Deployment) (n : Nat) : Weight :=
  { service := x.service, version := d.version, model := x.model, weight := x.weight
    parent := x.parent, source := .training x.job, hashes := x.hashes, registered := n
    promoted := none }

def consumedRow (r : Artifact) (x : Args) (d : Deployment) : Artifact :=
  { r with version := d.version, weight := some x.weight, consumed := some x.weight }

def registryRow (s : State) (x : Args) (d : Deployment) (n : Nat) : Registry :=
  { registryOr s x.service x.model d.version n with version := d.version, updated := n }

def after (s : State) (x : Args) (d : Deployment) (r : Artifact) (n : Nat) : State :=
  { s with
    seq := n
    models := { s.models with
      weights := putWeight s.models.weights (weightRow x d n)
      registries := upd s.models.registries (x.service, x.model) (some (registryRow s x d n))
      artifacts := putArtifact s.models.artifacts (consumedRow r x d)
      weightEvents := ⟨n, .register, x.service, x.model, x.weight, (registryRow s x d n).current⟩ ::
        s.models.weightEvents } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (Training.trainingBundle w.fam x.service) .policy
  let _ ← expect (completedJob w.fam x.service x.job x.model) .policy
  let r ← expect (artifact w.fam x) .policy
  expectNone (getWeight w.fam.models.weights (x.service, x.model, x.weight)) .alreadyExists
  require (parentOk w.fam x) .policy
  setFam (after w.fam x d r n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, Training.trainingBundle w.fam x.service = some d ∧
    (∃ j, completedJob w.fam x.service x.job x.model = some j) ∧
    ∃ r, artifact w.fam x = some r ∧
    getWeight w.fam.models.weights (x.service, x.model, x.weight) = none ∧
    parentOk w.fam x = true ∧ w' = { w with fam := after w.fam x d r n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- A version is registered once from an artifact that is consumed once; the current version and
every registered weight stay as they were. -/
theorem registers {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) :
    CurrentExists w'.fam.models ∧ w'.fam.seq = w.fam.seq + 1 ∧
    (∃ r, artifact w.fam x = some r ∧ r.consumed = none) ∧
    (∃ r', getArtifact w'.fam.models.artifacts (x.service, x.job) = some r' ∧
      r'.consumed = some x.weight) ∧
    ∀ k v, getWeight w.fam.models.weights k = some v → getWeight w'.fam.models.weights k = some v := by
  obtain ⟨_, _, _, n, hn, d, _, _, r, hr, hf, _, rfl⟩ := (ok ..).1 h
  have hr' := Option.filter_eq_some_iff.1 hr
  simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at hr'
  have hkey := getArtifact_key hr'.1
  refine ⟨fun k q v hq hv => ?_, (State.next_eq hn).2, ⟨r, hr, hr'.2.1.2⟩,
    ⟨consumedRow r x d, (getArtifact_put _ _ _).trans (if_pos hkey), rfl⟩, fun k v hv => ?_⟩
  · refine putWeight_isSome _ _ _ ?_
    by_cases e : k = (x.service, x.model)
    · subst e
      have : registryRow w.fam x d n = q := Option.some.inj ((upd_same _ _ _).symm.trans hq)
      subst this
      have hv : (registryOr w.fam x.service x.model d.version n).current = some v := hv
      unfold registryOr at hv
      cases hreg : w.fam.models.registries (x.service, x.model) with
      | none => rw [hreg] at hv; cases hv
      | some g => rw [hreg] at hv; exact hc _ g v hreg hv
    · exact hc k q v ((upd_other _ _ e).symm.trans hq) hv
  · refine (getWeight_put _ _ _).trans ?_
    rw [if_neg]
    · exact hv
    · intro e
      have : (x.service, x.model, x.weight) = k := e
      rw [this, hv] at hf; cases hf

/-- The consumed artifact cannot back a second version. -/
theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) (e1 : y.service = x.service) (e2 : y.job = x.job) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, ⟨r', hr', hcons⟩, _⟩ := registers h hc
  obtain ⟨_, _, _, _, _, _, _, _, r, hr, _⟩ := (ok ..).1 h2
  have hr := Option.filter_eq_some_iff.1 hr
  rw [e1, e2, hr'] at hr
  have e := Option.some.inj hr.1
  simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at hr
  rw [← e, hcons] at hr
  cases hr.2.1.2
end RegisterWeight

/-- Selection checks the active revision. Only uploaded weights are available
to an inference-only service, and their pin must still be approved. -/
def selectionAllowed (s : State) (d : Deployment) (v : Weight) : Bool :=
  match s.activeBundle d with
  | none => false
  | some b =>
    match v.source with
    | .training _ => b.training
    | .upload id => (b.training || b.inference) &&
        (s.models.uploads (v.service, id, v.weight)).any (Uploaded.pinOk s)

namespace Promote
structure Args where
  service : Nat
  model : Nat
  weight : Nat
  gate : Bool
  signed : AccountId → Bool
  fmtOk : Bool

def after (s : State) (x : Args) (d : Deployment) (g : Registry) (v : Weight) (n : Nat) : State :=
  { s with
    seq := n
    models := { s.models with
      weights := putWeight s.models.weights { v with version := d.version, promoted := some n }
      registries := upd s.models.registries (x.service, x.model)
        (some { g with version := d.version, current := some x.weight, updated := n })
      weightEvents := ⟨n, .promote, x.service, x.model, x.weight, some x.weight⟩ ::
        s.models.weightEvents } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  require x.gate .policy
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .policy
  let g ← expect (w.fam.models.registries (x.service, x.model)) .notFound
  require (g.current != some x.weight) .policy
  let v ← expect (getWeight w.fam.models.weights (x.service, x.model, x.weight)) .notFound
  require (selectionAllowed w.fam d v) .policy
  setFam (after w.fam x d g v n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧ x.gate = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, w.fam.deployment x.service = some d ∧
    ∃ g, w.fam.models.registries (x.service, x.model) = some g ∧ (g.current != some x.weight) = true ∧
    ∃ v, getWeight w.fam.models.weights (x.service, x.model, x.weight) = some v ∧
    selectionAllowed w.fam d v = true ∧ w' = { w with fam := after w.fam x d g v n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true ∧ x.gate = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1, ((ok ..).1 h).2.2.2.1⟩

/-- A promotion names a registered weight that was not current and stamps it. -/
theorem promotes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) :
    CurrentExists w'.fam.models ∧ w'.fam.seq = w.fam.seq + 1 ∧
    (∃ g, w'.fam.models.registries (x.service, x.model) = some g ∧ g.current = some x.weight) ∧
    ∃ v, getWeight w'.fam.models.weights (x.service, x.model, x.weight) = some v ∧
      v.promoted = some w'.fam.seq := by
  obtain ⟨_, _, _, _, n, hn, d, _, g, hg, _, v, hv, _, rfl⟩ := (ok ..).1 h
  have hk := getWeight_key hv
  have hput : getWeight (putWeight w.fam.models.weights
      { v with version := d.version, promoted := some n }) (x.service, x.model, x.weight) =
      some { v with version := d.version, promoted := some n } :=
    (getWeight_put _ _ _).trans (if_pos hk)
  refine ⟨fun k q u hq hu => ?_, (State.next_eq hn).2, ⟨_, upd_same _ _ _, rfl⟩, _, hput, rfl⟩
  by_cases e : k = (x.service, x.model)
  · subst e
    have hq := Option.some.inj ((upd_same _ _ _).symm.trans hq)
    subst hq
    have hu : x.weight = u := Option.some.inj hu
    subst hu
    exact Option.isSome_of_eq_some hput
  · exact putWeight_isSome _ _ _ (hc k q u ((upd_other _ _ e).symm.trans hq) hu)
end Promote

namespace Rollback
structure Args where
  service : Nat
  model : Nat
  target : Nat
  reasonBytes : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def after (s : State) (x : Args) (d : Deployment) (g : Registry) (n : Nat) : State :=
  { s with
    seq := n
    models := { s.models with
      registries := upd s.models.registries (x.service, x.model)
        (some { g with version := d.version, current := some x.target, updated := n })
      weightEvents := ⟨n, .rollback, x.service, x.model, x.target, some x.target⟩ ::
        s.models.weightEvents } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (x.reasonBytes ≤ 512)) .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .policy
  let g ← expect (w.fam.models.registries (x.service, x.model)) .notFound
  require (g.current != some x.target) .policy
  let v ← expect (getWeight w.fam.models.weights (x.service, x.model, x.target)) .notFound
  require v.promoted.isSome .policy
  require (selectionAllowed w.fam d v) .policy
  setFam (after w.fam x d g n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.reasonBytes ≤ 512 ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, w.fam.deployment x.service = some d ∧
    ∃ g, w.fam.models.registries (x.service, x.model) = some g ∧ (g.current != some x.target) = true ∧
    ∃ v, getWeight w.fam.models.weights (x.service, x.model, x.target) = some v ∧
    v.promoted.isSome = true ∧ selectionAllowed w.fam d v = true ∧
    w' = { w with fam := after w.fam x d g n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.1⟩

theorem rolls_back {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) :
    CurrentExists w'.fam.models ∧ w'.fam.seq = w.fam.seq + 1 ∧
    w'.fam.models.weights = w.fam.models.weights ∧
    ∃ g, w'.fam.models.registries (x.service, x.model) = some g ∧ g.current = some x.target := by
  obtain ⟨_, _, _, _, n, hn, d, _, g, hg, _, v, hv, _, _, rfl⟩ := (ok ..).1 h
  refine ⟨fun k q u hq hu => ?_, (State.next_eq hn).2, rfl, _, upd_same _ _ _, rfl⟩
  by_cases e : k = (x.service, x.model)
  · subst e
    have hq := Option.some.inj ((upd_same _ _ _).symm.trans hq)
    subst hq
    have hu : x.target = u := Option.some.inj hu
    subst hu
    exact Option.isSome_of_eq_some hv
  · exact hc k q u ((upd_other _ _ e).symm.trans hq) hu

/-- Rollback restores a previously approved target. The promotion stamp is
preserved, including on a later rollback after a fresh promotion. -/
theorem prior_promotion {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ v n, getWeight w.fam.models.weights (x.service, x.model, x.target) = some v ∧
      v.promoted = some n ∧
      getWeight w'.fam.models.weights (x.service, x.model, x.target) = some v := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, v, hv, hp, _, rfl⟩ := (ok ..).1 h
  obtain ⟨n, hn⟩ := Option.isSome_iff_exists.mp hp
  exact ⟨v, n, hv, hn, hv⟩

/-- Registration cannot serve as an implicit promotion. -/
theorem rejects_unpromoted {a x} {w w' : W} {v : Weight}
    (hv : getWeight w.fam.models.weights (x.service, x.model, x.target) = some v)
    (hp : v.promoted = none) : (exec a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨u, n, hu, promoted, _⟩ := prior_promotion h
  have := Option.some.inj (hu.symm.trans hv)
  subst u
  rw [hp] at promoted
  cases promoted
end Rollback

end Iroha.Isi.Soracloud.Model
