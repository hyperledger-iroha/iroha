import Iroha.Isi.Soracloud.ModelBase
import Iroha.Isi.Soracloud.HfBase

/-!
# Uploaded models

`RegisterSoracloudUploadedModelBundle` charges the declared storage price once and stores the bundle;
`FinalizeSoracloudUploadedModelBundle` projects it into one weight and one artifact.
-/

namespace Iroha.Isi.Soracloud.Uploaded
open Model

/-- The active revision of a service that admits uploaded models. -/
def uploadDeployment (s : State) (service : Nat) : Option Deployment :=
  (s.deployment service).filter fun d =>
    match s.activeBundle d with
    | some b => b.training || b.inference
    | none => false

/-- `require_active_sorafs_uploaded_model_pin`. -/
def pinOk (s : State) (u : Upload) : Bool :=
  match s.env.pins u.manifest with
  | none => false
  | some p => p.approved && p.digest == u.manifest && p.contentLength == u.ciphertext

/-- `SoraUploadedModelBundleV1::validate` and the committed quotas. -/
def sizesOk (s : State) (u : Upload) : Bool :=
  decide (0 < u.chunks ∧ 0 < u.plaintext ∧ 0 < u.ciphertext) &&
  decide (u.plaintext ≤ s.env.maxPlaintextBytes) && decide (u.chunks ≤ s.env.maxChunks)

def uploadKey (u : Upload) : Nat × Nat × Nat := (u.service, u.model, u.weight)

/-- `transfer_uploaded_model_amount`. -/
def charge (a : AccountId) (q : Nat) : Prog State Unit :=
  if q = 0 then pure () else do
    let w ← view
    let fp ← expect w.fam.env.feePolicy .policy
    Hf.pay a fp.1 q fp.2

def Charged (a : AccountId) (q : Nat) (w w' : W) : Prop :=
  if q = 0 then w' = w else ∃ fp, w.fam.env.feePolicy = some fp ∧ Hf.Paid a fp.1 q fp.2 w w'

theorem charge_ok (a q) (w w' : W) {u : Unit} :
    (charge a q).run w = .ok (u, w') ↔ Charged a q w w' := by
  unfold charge Charged
  split
  · isi_ok [pure_ok_iff]
  · isi_ok [Hf.pay_ok]

theorem charge_within (a q) : (charge a q).Within Effects.transfers := by
  unfold charge; effects [Hf.pay_within]

theorem Charged.frame {a q} {w w' : W} (h : Charged a q w w') : w'.fam = w.fam := by
  unfold Charged at h
  split at h
  · rw [h]
  · obtain ⟨_, _, hp⟩ := h; exact hp.frame.1

def store (s : State) (u : Upload) : State :=
  { s with models := { s.models with uploads := upd s.models.uploads (uploadKey u) (some u) } }

namespace Register
structure Args where
  bundle : Upload
  signed : AccountId → Bool
  fmtOk : Bool

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  let w ← view
  require (x.fmtOk && sizesOk w.fam x.bundle) .malformed
  let _ ← expect (uploadDeployment w.fam x.bundle.service) .policy
  expectNone (w.fam.models.uploads (uploadKey x.bundle)) .alreadyExists
  require (pinOk w.fam x.bundle) .policy
  charge a x.bundle.price
  modifyFam (store · x.bundle)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.signed a = true ∧ x.fmtOk = true ∧
    sizesOk w.fam x.bundle = true ∧ (∃ d, uploadDeployment w.fam x.bundle.service = some d) ∧
    w.fam.models.uploads (uploadKey x.bundle) = none ∧ pinOk w.fam x.bundle = true ∧
    ∃ v, Charged a x.bundle.price w v ∧ w' = { v with fam := store v.fam x.bundle } := by
  isi_ok [exec, charge_ok]
theorem within (a x) : (exec a x).Within Effects.transfers := by
  unfold exec; effects [charge_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- The authority pays exactly the bundle's declared storage price to the fee sink and no total
changes. -/
theorem conservation {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply ∧
      ∃ v, Charged a x.bundle.price w v ∧ w'.ledger = v.ledger := by
  refine ⟨(within a x).supply_eq rfl rfl rfl h, ?_⟩
  obtain ⟨_, _, _, _, _, _, _, v, hv, rfl⟩ := (ok ..).1 h
  exact ⟨v, hv, rfl⟩

/-- One registration per service, model and weight version, on an approved pin of exactly the
ciphertext length. -/
theorem registers {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.models.uploads (uploadKey x.bundle) = none ∧
      w'.fam.models.uploads (uploadKey x.bundle) = some x.bundle ∧ w'.fam.seq = w.fam.seq ∧
      ∃ p, w.fam.env.pins x.bundle.manifest = some p ∧ p.approved = true ∧
        p.contentLength = x.bundle.ciphertext := by
  obtain ⟨_, _, _, _, _, hf, hp, v, hv, rfl⟩ := (ok ..).1 h
  have hfam := hv.frame
  refine ⟨hf, upd_same _ _ _, by show v.fam.seq = _; rw [hfam], ?_⟩
  unfold pinOk at hp
  split at hp
  · cases hp
  · rename_i p hpin
    simp only [Bool.and_eq_true, beq_iff_eq] at hp
    exact ⟨p, hpin, hp.1.1, hp.2⟩

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e : uploadKey y.bundle = uploadKey x.bundle) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  have h1 := (registers h).2.1
  have := (registers h2).1
  rw [e, h1] at this; cases this

/-- FINDING. The storage price is the registrant's own declaration: a price of zero is accepted and
nothing is paid. -/
theorem free_storage_counterexample {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hz : x.bundle.price = 0) : w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, _, _, _, v, hv, rfl⟩ := (ok ..).1 h
  unfold Charged at hv
  rw [if_pos hz] at hv
  rw [hv]
end Register

namespace Finalize
structure Args where
  service : Nat
  model : Nat
  upload : Nat
  artifact : Nat
  weight : Nat
  root : Nat
  hashes : WeightHashes
  signed : AccountId → Bool
  fmtOk : Bool

/-- Some projection of this upload already exists. -/
def projected (s : State) (x : Args) : Bool :=
  s.models.weights.any (fun v => v.service == x.service && v.weight == x.weight &&
    v.source == .upload x.upload) ||
  s.models.artifacts.any (fun r => r.service == x.service &&
    (r.weight == some x.weight || r.consumed == some x.weight) && r.source == .upload x.upload)

/-- The most recently registered version (ties by version). -/
def latest (l : List Weight) : Option Weight :=
  l.foldl (fun acc v => match acc with
    | none => some v
    | some b => if b.registered < v.registered ∨
        (b.registered = v.registered ∧ b.weight ≤ v.weight) then some v else some b) none

def parent (s : State) (x : Args) (g : Registry) : Option Nat :=
  match versions s.models.weights x.service x.model with
  | [] => none
  | l => match g.current with
    | some c => some c
    | none => (latest l).map (·.weight)

def weightRow (s : State) (x : Args) (d : Deployment) (g : Registry) (n : Nat) : Weight :=
  { service := x.service, version := d.version, model := x.model, weight := x.weight
    parent := parent s x g, source := .upload x.upload, hashes := x.hashes, registered := n
    promoted := none }

def artifactRow (x : Args) (d : Deployment) (u : Upload) (n : Nat) : Artifact :=
  { service := x.service, version := d.version, model := x.model, id := x.artifact
    weight := some x.weight, source := .upload x.upload, hashes := x.hashes, registered := n
    consumed := some x.weight, chunkRoot := some u.chunkRoot }

def registryRow (s : State) (x : Args) (d : Deployment) (n : Nat) : Registry :=
  { (s.models.registries (x.service, x.model)).getD ⟨d.version, none, n⟩ with
    version := d.version, updated := n }

def after (s : State) (x : Args) (d : Deployment) (u : Upload) (n m : Nat) : State :=
  { s with
    seq := m
    models := { s.models with
      weights := putWeight s.models.weights (weightRow s x d
        ((s.models.registries (x.service, x.model)).getD ⟨d.version, none, n⟩) n)
      registries := upd s.models.registries (x.service, x.model) (some (registryRow s x d n))
      artifacts := putArtifact s.models.artifacts (artifactRow x d u m)
      weightEvents := ⟨n, .register, x.service, x.model, x.weight, (registryRow s x d n).current⟩ ::
        s.models.weightEvents
      artifactEvents := ⟨m, x.service, d.version, x.model, x.artifact, some x.weight⟩ ::
        s.models.artifactEvents } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let m ← expect (addMax maxU64 n 1) .policy
  let d ← expect (uploadDeployment w.fam x.service) .policy
  let u ← expect (w.fam.models.uploads (x.service, x.upload, x.weight)) .notFound
  require (u.root == x.root) .policy
  require (pinOk w.fam u) .policy
  require (!projected w.fam x) .alreadyExists
  expectNone (getArtifact w.fam.models.artifacts (x.service, x.artifact)) .alreadyExists
  require (!(versions w.fam.models.weights x.service x.model).any (·.weight == x.weight))
    .alreadyExists
  setFam (after w.fam x d u n m)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ m, addMax maxU64 n 1 = some m ∧
    ∃ d, uploadDeployment w.fam x.service = some d ∧
    ∃ u, w.fam.models.uploads (x.service, x.upload, x.weight) = some u ∧ u.root = x.root ∧
    pinOk w.fam u = true ∧ projected w.fam x = false ∧
    getArtifact w.fam.models.artifacts (x.service, x.artifact) = none ∧
    (versions w.fam.models.weights x.service x.model).any (·.weight == x.weight) = false ∧
    w' = { w with fam := after w.fam x d u n m } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- Two consecutive sequences are consumed and the registry's current version exists. -/
theorem finalizes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) :
    CurrentExists w'.fam.models ∧ w'.fam.seq = w.fam.seq + 2 ∧ projected w.fam x = false ∧
      projected w'.fam x = true := by
  obtain ⟨_, _, _, n, hn, m, hm, d, _, u, _, _, _, hp, _, _, rfl⟩ := (ok ..).1 h
  have hm := (addMax_eq_some.1 hm).2
  have hn := (State.next_eq hn).2
  refine ⟨fun k q v hq hv => ?_, ?_, hp, ?_⟩
  · refine putWeight_isSome _ _ _ ?_
    by_cases e : k = (x.service, x.model)
    · subst e
      have : registryRow w.fam x d n = q := Option.some.inj ((upd_same _ _ _).symm.trans hq)
      subst this
      unfold registryRow at hv
      cases hreg : w.fam.models.registries (x.service, x.model) with
      | none => rw [hreg] at hv; cases hv
      | some g => rw [hreg] at hv; exact hc _ g v hreg hv
    · exact hc k q v ((upd_other _ _ e).symm.trans hq) hv
  · show m = _; omega
  · show (List.any (putWeight _ _) _ || _) = true
    rw [Bool.or_eq_true]
    refine Or.inl ?_
    unfold putWeight
    rw [List.any_cons, Bool.or_eq_true]
    exact Or.inl (by simp [weightRow])

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : CurrentExists w.fam.models) (e1 : y.service = x.service) (e2 : y.upload = x.upload)
    (e3 : y.weight = x.weight) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  have h1 := (finalizes h hc).2.2.2
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, hp, _⟩ := (ok ..).1 h2
  have : projected w'.fam y = projected w'.fam x := by unfold projected; rw [e1, e2, e3]
  rw [this, h1] at hp; cases hp

/-- Finalization keeps the current version, including an empty initial
selection. The candidate remains unpromoted. -/
theorem keeps_selection {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ g v, w'.fam.models.registries (x.service, x.model) = some g ∧
      g.current = (w.fam.models.registries (x.service, x.model)).bind Registry.current ∧
      getWeight w'.fam.models.weights (x.service, x.model, x.weight) = some v ∧ v.promoted = none := by
  obtain ⟨_, _, _, n, _, m, _, d, _, u, _, _, _, _, _, _, rfl⟩ := (ok ..).1 h
  refine ⟨_, _, upd_same _ _ _, ?_, (getWeight_put _ _ _).trans (if_pos rfl), rfl⟩
  unfold registryRow
  cases w.fam.models.registries (x.service, x.model) <;> rfl
end Finalize

end Iroha.Isi.Soracloud.Uploaded
