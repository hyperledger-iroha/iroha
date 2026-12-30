import Iroha.Isi.Custody.SettlementFxPricing

/-! Pair capabilities recheck exact policy, identities and scope on both validation and execution.
Native FX consumes two independent prepared plans in order under one transaction transcript. -/
namespace Iroha.Isi.Custody.Settlement.Fx.Pricing
open Iroha.Isi.Asset (Numeric.State)
open Iroha.Isi.Asset (check lookup)
open Iroha.Isi.Asset.Numeric (W Plan)

def sealed (cx : Fx.State) (a : AccountId) (spec : Price) (w : W) : Except Err Unit := do
  let p := spec.policy
  let x := spec.first
  let y := spec.second
  check (x.source.scope == x.destination.scope && y.source.scope == y.destination.scope)
  check (x.source.scope != .global && y.source.scope != .global)
  let r ← lookup (getRegistry cx) .malformed
  let current ← lookup (r.policies p.policyId)
  check (current == p)
  let reserve := escrow cx p
  check (x.source.account == a && x.destination.account == p.owner && x.source.definition == p.sourceAsset &&
    x.destination.definition == p.sourceAsset && x.source.scope == .dataspace p.sourceSpace &&
    y.source.account == reserve && y.source.definition == p.destinationAsset && y.destination.definition == p.destinationAsset &&
    y.source.scope == .dataspace p.destinationSpace && y.destination.account != reserve)
  check (Iroha.Isi.Asset.Numeric.sourceAuthority w a x.source) .unauthorized

def preparePair (cx : Fx.State) (a : AccountId) (spec : Price) : Prog Iroha.Isi.Asset.Numeric.State (Plan × Plan) := do
  Iroha.Isi.Asset.Numeric.read (sealed cx a spec)
  let x ← AssetPair.prepare spec.first
  let y ← Fx.Asset.prepare .settlementRelease cx a spec.second
  pure (x,y)

def Pair (cx : Fx.State) (a : AccountId) (spec : Price) (w : W) (ps : Plan × Plan) (v : W) : Prop :=
  sealed cx a spec w = .ok () ∧ ∃ n, AssetPair.Prepared spec.first w ps.1 n ∧
    Fx.Asset.Prepared .settlementRelease cx a spec.second n ps.2 v

theorem pair_ok (cx a s w ps v) : (preparePair cx a s).run w = .ok (ps,v) ↔ Pair cx a s w ps v := by
  cases ps
  isi_ok [preparePair,Pair,Iroha.Isi.Asset.Numeric.read_ok,AssetPair.prepare_ok,Fx.Asset.prepare_ok]
  grind

def body (ps : Plan × Plan) : Prog Iroha.Isi.Asset.Numeric.State Unit := do
  Iroha.Isi.Asset.Numeric.applyPlan ps.1 false
  Fx.Asset.consume ps.2

def applyPair (cx : Fx.State) (a : AccountId) (s : Price) : Prog Iroha.Isi.Asset.Numeric.State Unit := do
  let w ← view
  let call ← expect w.fam.callHash .notFound
  let ps ← preparePair cx a s
  Iroha.Isi.Asset.Transcript.wrap Iroha.Isi.Asset.Numeric.transcriptLens Iroha.Isi.Asset.Numeric.maintenanceLens
    a call [ps.1.toTranscript,ps.2.toTranscript] (body ps)

def Applied (cx : Fx.State) (a : AccountId) (s : Price) (w v : W) : Prop :=
  ∃ call, w.fam.callHash = some call ∧ ∃ ps n, Pair cx a s w ps n ∧
  Iroha.Isi.Asset.Transcript.Wrapped Iroha.Isi.Asset.Numeric.transcriptLens Iroha.Isi.Asset.Numeric.maintenanceLens
    a call [ps.1.toTranscript,ps.2.toTranscript] (body ps) n () v

theorem apply_ok (cx a s w v) {u : Unit} : (applyPair cx a s).run w = .ok (u,v) ↔ Applied cx a s w v := by
  cases u
  isi_ok [applyPair,Applied,pair_ok,Iroha.Isi.Asset.Transcript.wrap_ok]

theorem pair_within (cx a s) : (preparePair cx a s).Within Effects.transfers := by
  unfold preparePair
  effects [Iroha.Isi.Asset.Numeric.read_within,AssetPair.prepare_within,Fx.Asset.prepare_within Effects.transfers rfl rfl]

theorem apply_within (cx a s) : (applyPair cx a s).Within Effects.transfers := by
  have bd (ps) : (body ps).Within Effects.transfers := by
    unfold body
    effects [Iroha.Isi.Asset.Numeric.effects_apply Effects.transfers rfl rfl,Fx.Asset.consume_within Effects.transfers rfl rfl]
  unfold applyPair
  effects [pair_within,fun a h ds body => Iroha.Isi.Asset.Transcript.wrap_within Iroha.Isi.Asset.Numeric.transcriptLens
    Iroha.Isi.Asset.Numeric.maintenanceLens a h ds body Effects.transfers rfl,bd]

end Iroha.Isi.Custody.Settlement.Fx.Pricing
