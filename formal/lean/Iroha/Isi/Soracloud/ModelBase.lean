import Iroha.Isi.Soracloud.Training

/-! # Model artifacts, weights and registries: tables -/

namespace Iroha.Isi.Soracloud.Model

def artifactKey (r : Artifact) : Nat × Nat := (r.service, r.id)
def weightKey (r : Weight) : Nat × Nat × Nat := (r.service, r.model, r.weight)

def getArtifact (l : List Artifact) (k : Nat × Nat) : Option Artifact := l.find? (artifactKey · == k)
def putArtifact (l : List Artifact) (r : Artifact) : List Artifact :=
  r :: l.filter (artifactKey · != artifactKey r)
def getWeight (l : List Weight) (k : Nat × Nat × Nat) : Option Weight := l.find? (weightKey · == k)
def putWeight (l : List Weight) (r : Weight) : List Weight :=
  r :: l.filter (weightKey · != weightKey r)

theorem getArtifact_put (l : List Artifact) (r : Artifact) (k : Nat × Nat) :
    getArtifact (putArtifact l r) k = if artifactKey r = k then some r else getArtifact l k := by
  unfold getArtifact putArtifact
  by_cases h : artifactKey r = k
  · rw [List.find?_cons_of_pos (by simp [h]), if_pos h]
  · rw [List.find?_cons_of_neg (by simpa using h), if_neg h, List.find?_filter]
    refine congrArg (List.find? · l) (funext fun x => ?_)
    by_cases hx : artifactKey x = k <;> simp [hx, Ne.symm h]

theorem getWeight_put (l : List Weight) (r : Weight) (k : Nat × Nat × Nat) :
    getWeight (putWeight l r) k = if weightKey r = k then some r else getWeight l k := by
  unfold getWeight putWeight
  by_cases h : weightKey r = k
  · rw [List.find?_cons_of_pos (by simp [h]), if_pos h]
  · rw [List.find?_cons_of_neg (by simpa using h), if_neg h, List.find?_filter]
    refine congrArg (List.find? · l) (funext fun x => ?_)
    by_cases hx : weightKey x = k <;> simp [hx, Ne.symm h]

theorem getWeight_key {l : List Weight} {k} {r : Weight} (h : getWeight l k = some r) :
    weightKey r = k := by simpa using List.find?_some h
theorem getArtifact_key {l : List Artifact} {k} {r : Artifact} (h : getArtifact l k = some r) :
    artifactKey r = k := by simpa using List.find?_some h

/-- Every registry's current version is a registered weight, stored under the registry's own key. -/
def CurrentExists (m : ModelTables) : Prop :=
  ∀ k r v, m.registries k = some r → r.current = some v → (getWeight m.weights (k.1, k.2, v)).isSome

theorem putWeight_isSome (l : List Weight) (r : Weight) (k) (h : (getWeight l k).isSome = true) :
    (getWeight (putWeight l r) k).isSome = true := by
  rw [getWeight_put]; split
  · rfl
  · exact h

/-- Number of versions registered for one model. -/
def versions (l : List Weight) (service model : Nat) : List Weight :=
  l.filter fun r => r.service == service && r.model == model

/-- The completed training job of this model. -/
def completedJob (s : State) (service job model : Nat) : Option Job :=
  (s.models.jobs (service, job)).filter fun j => j.model == model && j.status == .completed

namespace RegisterArtifact
structure Args where
  service : Nat
  model : Nat
  job : Nat
  hashes : WeightHashes
  signed : AccountId → Bool
  fmtOk : Bool

def row (x : Args) (d : Deployment) (n : Nat) : Artifact :=
  { service := x.service, version := d.version, model := x.model, id := x.job, weight := none
    source := .training x.job, hashes := x.hashes, registered := n, consumed := none
    chunkRoot := none }

def ev (x : Args) (d : Deployment) (n : Nat) : ArtifactEvent :=
  ⟨n, x.service, d.version, x.model, x.job, none⟩

def after (s : State) (x : Args) (d : Deployment) (n : Nat) : State :=
  { s with
    seq := n
    models := { s.models with
      artifacts := putArtifact s.models.artifacts (row x d n)
      artifactEvents := ev x d n :: s.models.artifactEvents } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (Training.trainingBundle w.fam x.service) .policy
  let _ ← expect (completedJob w.fam x.service x.job x.model) .policy
  expectNone (getArtifact w.fam.models.artifacts (x.service, x.job)) .alreadyExists
  setFam (after w.fam x d n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, Training.trainingBundle w.fam x.service = some d ∧
    (∃ j, completedJob w.fam x.service x.job x.model = some j) ∧
    getArtifact w.fam.models.artifacts (x.service, x.job) = none ∧
    w' = { w with fam := after w.fam x d n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- One artifact per completed job; weights and registries are untouched. -/
theorem registers {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    getArtifact w.fam.models.artifacts (x.service, x.job) = none ∧
      (∃ r, getArtifact w'.fam.models.artifacts (x.service, x.job) = some r ∧ r.consumed = none ∧
        r.hashes = x.hashes) ∧ w'.fam.seq = w.fam.seq + 1 ∧
      w'.fam.models.weights = w.fam.models.weights ∧
      w'.fam.models.registries = w.fam.models.registries := by
  obtain ⟨_, _, _, n, hn, d, _, _, hf, rfl⟩ := (ok ..).1 h
  exact ⟨hf, ⟨row x d n, (getArtifact_put _ _ _).trans (if_pos rfl), rfl, rfl⟩, (State.next_eq hn).2,
    rfl, rfl⟩

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e1 : y.service = x.service) (e2 : y.job = x.job) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, ⟨r, hr, _⟩, _⟩ := registers h
  have := (registers h2).1
  rw [e1, e2, hr] at this; cases this
end RegisterArtifact

end Iroha.Isi.Soracloud.Model
