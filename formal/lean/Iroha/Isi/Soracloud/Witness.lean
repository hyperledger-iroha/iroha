import Iroha.Isi.Soracloud.RestoreFindings

/-!
# Concrete triggering states

The properties in `RestoreFindings` assume a successful instruction. These states show that the
assumption is satisfiable: a deterministic service is upgraded under a published runtime row, and a
weight is registered from a completed training job.
-/

namespace Iroha.Isi.Soracloud.Witness

def alice : AccountId := ⟨1⟩

def bundle (v : Nat) : Bundle :=
  { service := 7, version := v, plane := .deterministic, runtime := .ivm, route := none, volumes := []
    bindings := [], replicas := 1, targets := [], guests := [], inrouManifest := 0
    resourcesId := 1, capabilitiesId := 1, maxUnavailable := 1
    economics := ⟨0, 1, 1, 1, 1, 1, 1⟩, canary := 0, healthWindow := 60, maxFailures := 1
    requiredConfigs := [], requiredSecrets := [], fileExports := false, training := true, inference := false, handlers := [], bundleHash := v
    serviceHash := v, containerHash := v, cpuCost := some 1, memoryCost := some 1, ephemeral := 1
    structOk := true }

def deployment : Deployment :=
  { service := 7, version := 1, serviceHash := 1, containerHash := 1, revisions := 1, process := 1
    processSeq := 1, configGen := 0, secretGen := 0, configs := [], secrets := [], fhe := []
    active := none, last := none, lease := none, volumes := [] }

def env : Env :=
  { height := 5, servicePermissionActive := true, inrouWatermarks := some false
    rawMs := 1000, txHash := some 9, validators := []
    feePolicy := none
    scopeOf := fun _ => .global, transferPlan := fun _ _ _ _ => none, drainGraceMs := 0
    maxPlaintextBytes := 0, maxChunks := 0, pins := fun _ => none, resolveAsset := fun _ => none
    placementDigest := fun _ _ _ _ => 0, incarnationHash := fun _ _ _ _ => 0 }

def runtimeRow : RuntimeState := ⟨7, 1, 0, 0, 1⟩

def job : Job :=
  { service := 7, version := 1, model := 3, id := 4, status := .completed, workers := 1, target := 1
    completed := 1, interval := 1, lastCheckpoint := some 1, checkpoints := 1, retries := 0
    maxRetries := 0, stepUnits := 1, computeBudget := 1, computeUsed := 1, storageBudget := 1
    storageUsed := 1, created := 2, updated := 3 }

def hashes : WeightHashes := ⟨1, 2, 3, 4, 5⟩

def artifact : Artifact :=
  { service := 7, version := 1, model := 3, id := 4, weight := none, source := .training 4
    hashes := hashes, registered := 4, consumed := none, chunkRoot := none }

/-- Service 7 at revision 1 with a runtime row, one completed job and its registered artifact. -/
def state : State :=
  { env := env, seq := 4
    svc :=
      { taira := false, fixtureKey := 41
        revisions := fun s v => if s = 7 ∧ v = 1 then some (bundle 1) else none
        deployments := [deployment], events := []
        runtime := fun s => if s = 7 then some runtimeRow else none
        entries := [], decryptions := fun _ _ => none, apps := fun _ => none, appEvents := []
        receipts := fun _ => none }
    inrou := ⟨[], fun _ => none, fun _ => none⟩
    hf := ⟨fun _ => none, fun _ => none, [], []⟩
    agents := ⟨fun _ => none, []⟩
    models :=
      { jobs := fun k => if k = (7, 4) then some job else none, jobEvents := []
        artifacts := [artifact], artifactEvents := [⟨4, 7, 1, 3, 4, none⟩], weights := []
        weightEvents := [], registries := fun _ => none, uploads := fun _ => none } }

def world : W :=
  { ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
    authz := ⟨fun a => if a = alice then [manage] else [], fun _ => [], fun _ => none⟩, fam := state }

def upgradeArgs : Admit.Args :=
  { bundle := bundle 2, configs := [], secrets := [], precondition := .exact true 1 1 1 1 0 0
    signed := fun _ => true, fmtOk := true }

theorem runtime_current : RuntimeCurrent state := by
  intro sv r hr
  by_cases h : sv = 7
  · subst h
    have : runtimeRow = r := Option.some.inj hr
    subst this
    exact ⟨deployment, rfl, rfl⟩
  · have : (if sv = 7 then some runtimeRow else none) = some r := hr
    rw [if_neg h] at this; cases this

def plan : Upgrade.Plan :=
  { cur := bundle 1, p := 2, n := 5, cg := 0, sg := 0, rev := 2, lease := none
    placed := Admit.addRevision state (bundle 2)
      (Admit.upgradeRow upgradeArgs deployment 5 2 0 0 2 none) }

/-- The upgrade succeeds, clears the previous runtime row and preserves currentness. -/
theorem upgrade_succeeds : ∃ w', (Upgrade.exec alice upgradeArgs).run world = .ok ((), w') ∧
    RuntimeCurrent w'.fam ∧ w'.fam.svc.runtime 7 = none := by
  have h : (Upgrade.exec alice upgradeArgs).run world = .ok ((),
      { world with fam := Admit.log plan.placed (plan.event upgradeArgs deployment env) }) := by
    refine (Upgrade.ok ..).2 ⟨⟨by decide +kernel, rfl, by decide +kernel, rfl, by decide +kernel⟩,
      deployment, rfl, plan, ⟨by decide +kernel, rfl, rfl, by decide +kernel, by decide +kernel, rfl,
        by decide +kernel, by decide +kernel, rfl, rfl, by decide +kernel, by decide +kernel,
        by decide +kernel, rfl, by decide +kernel, rfl, by decide +kernel, rfl, by decide +kernel⟩, rfl⟩
  exact ⟨_, h, RestoreFindings.upgrade_runtime_current h runtime_current⟩

def weightArgs : Model.RegisterWeight.Args :=
  { service := 7, model := 3, weight := 1, job := 4, parent := none, hashes := hashes
    signed := fun _ => true, fmtOk := true }

/-- A successful weight registration disproves equality of initial and current consumption. -/
theorem weight_succeeds : ∃ w', (Model.RegisterWeight.exec alice weightArgs).run world = .ok ((), w') ∧
    ¬ RestoreFindings.ArtifactProjection w'.fam := by
  have h : (Model.RegisterWeight.exec alice weightArgs).run world = .ok ((),
      { world with fam := Model.RegisterWeight.after state weightArgs deployment artifact 5 }) :=
    (Model.RegisterWeight.ok ..).2 ⟨by decide +kernel, rfl, rfl, 5, by decide +kernel, deployment, rfl,
      ⟨job, rfl⟩, artifact, rfl, rfl, rfl, rfl⟩
  refine ⟨_, h, RestoreFindings.weight_projection_counterexample (e := ⟨4, 7, 1, 3, 4, none⟩) h ?_
    List.mem_cons_self rfl rfl rfl⟩
  intro k r v hk
  cases hk

end Iroha.Isi.Soracloud.Witness
