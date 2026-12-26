import Iroha.Isi.Kaigi.Leave

/-! `RecordKaigiUsage` and `SetKaigiRelayManifest`. -/

namespace Iroha.Isi.Kaigi

/-! ## Usage -/

structure UsageArgs where
  id : CallId
  duration : Nat
  gas : Nat
  commitment : Option Nat
  proof : Option ProofBytes
  deriving DecidableEq

def usedRecord (r : Record) (a : UsageArgs) : Record :=
  { r with
    duration := r.duration + a.duration
    gas := r.gas + a.gas
    segments := r.segments + 1
    usage := if r.isPrivate then r.usage ++ a.commitment.toList else r.usage }

def usagePrivacy (ctx : Ctx) (f : State) (r : Record) (a : UsageArgs) : Bool :=
  if r.isPrivate then
    match a.commitment, r.hostCommitment, a.proof with
    | some c, some h, some p => decide (r.usage.length < maxUsage) && !r.usage.contains c &&
        verifierOk ctx f.usageVerifier f.proofs p &&
        ctx.pure_.verifyUsage p r.id r.host r.root r.segments a.duration a.gas h c
    | _, _, _ => false
  else a.commitment.isNone && a.proof.isNone

def chargeUsage (f : State) (a : UsageArgs) : State :=
  { f with proofs := f.proofs ++ a.proof.elim [] fun p => [p.length] }

def usageBody (ctx : Ctx) (who : AccountId) (a : UsageArgs) : Body := fun f l r =>
  if sharesFresh f.lineage l who r.host = some true ∧ r.ended = false ∧
      r.duration + a.duration ≤ u64Max ∧ r.gas + a.gas ≤ u64Max ∧ r.segments + 1 ≤ u32Max ∧
      usagePrivacy ctx f r a = true ∧ r.duration + a.duration ≤ ctx.now - r.createdAt ∧
      r.gas + a.gas = ((r.duration + a.duration) * r.rate + 59999) / 60000 then
    some ⟨some (usedRecord r a), false, fun f => if r.isPrivate then chargeUsage f a else f⟩
  else none

def recordUsage (ctx : Ctx) (who : AccountId) (a : UsageArgs) : Prog State Unit := do
  require (a.duration != 0) .malformed
  edit ctx a.id who false (usageBody ctx who a)

theorem recordUsage_ok {ctx : Ctx} {who : AccountId} {a : UsageArgs} {w w' : World State} {u : Unit} :
    (recordUsage ctx who a).run w = .ok (u, w') ↔
      a.duration ≠ 0 ∧ ∃ r s e, Edited ctx a.id who false (usageBody ctx who a) w w' r s e := by
  simp only [recordUsage, bind_ok_iff, require_ok_iff, edit_ok, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨h1, rfl⟩, h2⟩; exact ⟨h1, h2⟩
  · rintro ⟨h1, h2⟩; exact ⟨(), w, ⟨h1, rfl⟩, h2⟩

theorem recordUsage_within (ctx : Ctx) (who : AccountId) (a : UsageArgs) :
    (recordUsage ctx who a).Within Effects.tables :=
  .bind (.require _ _) fun _ => edit_within ..

/-- Only the host's active lineage records usage, for an active call; totals are exact sums and a
private usage commitment is recorded once. -/
theorem recordUsage_authority {ctx : Ctx} {who : AccountId} {a : UsageArgs} {w w' : World State}
    (h : (recordUsage ctx who a).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam a.id = some r ∧ r.ended = false ∧
      sharesFresh w.fam.lineage w.ledger who r.host = some true ∧
      w'.fam.calls r.id = some (usedRecord r a) ∧ r.duration + a.duration ≤ u64Max ∧
      (r.isPrivate = true → ∃ c, a.commitment = some c ∧ c ∉ r.usage) := by
  obtain ⟨_, r, s, e, h⟩ := recordUsage_ok.1 h
  have ha := h.action
  unfold usageBody at ha
  split at ha
  · rename_i hc
    cases ha
    refine ⟨r, h.record, hc.2.1, hc.1, ?_, hc.2.2.1, fun hp => ?_⟩
    · rcases h.result with ⟨h0, _⟩ | ⟨r', h0, _, rfl⟩
      · cases h0
      · cases h0; simp [withRecord, usedRecord]
    · have hv := hc.2.2.2.2.2.1
      unfold usagePrivacy at hv
      rw [if_pos hp] at hv
      split at hv
      · rename_i c _ _ hcm _ _
        simp only [Bool.and_eq_true, Bool.not_eq_true'] at hv
        exact ⟨c, hcm, by simpa using hv.1.1.2⟩
      · cases hv
  · cases ha

/-- A host cannot report future time. Rounding is applied to the elapsed
duration, independent of the segment split. -/
theorem usage_price {ctx : Ctx} {who : AccountId} {a : UsageArgs} {w w' : World State}
    (h : (recordUsage ctx who a).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam a.id = some r ∧ r.duration + a.duration ≤ ctx.now - r.createdAt ∧
      r.gas + a.gas = ((r.duration + a.duration) * r.rate + 59999) / 60000 := by
  obtain ⟨_, r, _, _, h⟩ := recordUsage_ok.1 h
  have hv := h.action
  unfold usageBody at hv
  split at hv
  · rename_i hp
    exact ⟨r, h.record, hp.2.2.2.2.2.2⟩
  · cases hv

isi "iroha.instruction.v1::kaigi::RecordKaigiUsage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for RecordKaigiUsage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn checked_usage_totals",
    "crates/iroha_data_model/src/kaigi.rs::pub fn cumulative_usage_gas",
    "crates/iroha_data_model/src/kaigi.rs::pub fn kaigi_cumulative_gas_v1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_usage_commitment"]
  model := recordUsage
  characterization := [recordUsage_ok]
  effects := [recordUsage_within]
  authority := [recordUsage_authority]
  invariant := [usage_price]

/-! ## Relay manifest -/

def manifestBody (ctx : Ctx) (who : AccountId) (m : Option Manifest) : Body := fun f l r =>
  if sharesFresh f.lineage l who r.host = some true ∧ r.ended = false ∧
      m.all (fun x => x.valid ctx.pure_ && manifestLive ctx f l x && decide (x.expiry ≤ callExpiry r)) = true then
    some ⟨if r.manifest = m then none else some { r with manifest := m }, false, id⟩
  else none

def setManifest (ctx : Ctx) (who : AccountId) (id : CallId) (m : Option Manifest) :
    Prog State Unit :=
  edit ctx id who false (manifestBody ctx who m)

theorem setManifest_ok {ctx : Ctx} {who : AccountId} {id : CallId} {m : Option Manifest}
    {w w' : World State} {u : Unit} :
    (setManifest ctx who id m).run w = .ok (u, w') ↔
      ∃ r s e, Edited ctx id who false (manifestBody ctx who m) w w' r s e := edit_ok

theorem setManifest_within (ctx : Ctx) (who : AccountId) (id : CallId) (m : Option Manifest) :
    (setManifest ctx who id m).Within Effects.tables := edit_within ..

/-- Only the host's active lineage changes the route of an active call, and a new route names only
live, allowed, registered relays with their current keys and an expiry in the future. -/
theorem setManifest_authority {ctx : Ctx} {who : AccountId} {id : CallId} {m : Option Manifest}
    {w w' : World State} (h : (setManifest ctx who id m).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam id = some r ∧ r.ended = false ∧
      sharesFresh w.fam.lineage w.ledger who r.host = some true ∧
      ∀ x, m = some x → (x.valid ctx.pure_ = true ∧ manifestLive ctx w.fam w.ledger x = true) ∧
        x.expiry ≤ callExpiry r := by
  obtain ⟨r, s, e, h⟩ := setManifest_ok.1 h
  have ha := h.action
  unfold manifestBody at ha
  split at ha
  · rename_i hc
    refine ⟨r, h.record, hc.2.1, hc.1, fun x hx => ?_⟩
    have := hc.2.2
    rw [hx] at this
    simpa using this
  · cases ha

theorem setManifest_expiry {ctx : Ctx} {f : State} {l : Ledger} {m : Manifest}
    (h : manifestLive ctx f l m = true) : ctx.now < m.expiry := by
  simp only [manifestLive, Bool.and_eq_true, decide_eq_true_eq] at h
  exact h.1.1.1.1

isi "iroha.instruction.v1::kaigi::SetKaigiRelayManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for SetKaigiRelayManifest",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_manifest_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_route_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn validate_relay_manifest"]
  model := setManifest
  characterization := [setManifest_ok]
  effects := [setManifest_within]
  authority := [setManifest_authority]

end Iroha.Isi.Kaigi
