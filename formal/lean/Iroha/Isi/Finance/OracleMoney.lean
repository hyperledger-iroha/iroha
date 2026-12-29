import Iroha.Isi.Finance.OracleMoneyState
import Iroha.Isi.Finance.StakingMovement

/-! Checked numeric legs for rewards, penalties and dispute escrow. -/
namespace Iroha.Isi.Finance.Oracle.Money
open Iroha.Isi.Asset
def applyReward (p : Numeric.Plan) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => Numeric.current w p
  Numeric.settle p.source
  Numeric.settle p.destination
  Numeric.principal p
  Numeric.persistPlan p

theorem applyReward_within (p) : (applyReward p).Within Effects.transfers := by
  have hp : (Numeric.persistPlan p).Within Effects.transfers := by
    unfold Numeric.persistPlan
    cases p.controlAfter <;> cases p.retail <;>
      effects [Numeric.mutate_within Effects.transfers rfl, Numeric.updateControl_within Effects.transfers rfl rfl]
  unfold applyReward
  effects [hp, Numeric.read_within, Numeric.settle_within Effects.transfers rfl rfl,
    Numeric.principal_within Effects.transfers rfl rfl]

def moveLeg (c : Codec) (purpose : Purpose) (a : AccountId) (src dst : AssetKey) (q : Nat) :
    Prog Numeric.State Unit := do
  let binding ← expect (c.binding purpose) .malformed
  let w ← view
  require (w.fam.custody.bonds src.definition).isNone .policy
  let resolved ← readResult (Routing.resolve w.fam.routing w.ledger src)
  if let .bond _ := purpose then require (Numeric.sourceAuthority w a resolved) .unauthorized
  let p ← match purpose with
    | .penalty .. | .escrow .. => Staking.prepareRetained .withdrawal src dst q
    | .bond _ => Numeric.prepare a src dst q true (Numeric.existing dst.account) .payment none
    | .reward .. => Numeric.prepare a src dst q false (Numeric.existing dst.account) .payment none
  let m ← view
  require (!binding.isEmpty) .malformed
  let call ← expect (m.fam.callHash.orElse (fun _ =>
    c.directHash purpose binding a p.source p.destination p.amount)) .malformed
  let apply := match purpose with
    | .bond _ => Numeric.applyPlan p false
    | .reward .. => applyReward p
    | _ => Staking.applyRetained p
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call [p.toTranscript] apply

theorem moveLeg_within (c purpose a src dst q) : (moveLeg c purpose a src dst q).Within Effects.transfers := by
  have hp (user : Bool) := Numeric.prepare_within Effects.transfers rfl rfl a src dst q user
    (Numeric.existing dst.account) .payment none (Numeric.read_within _ _)
  cases purpose <;> unfold moveLeg <;>
    effects [hp, readResult_within, Staking.prepareRetained_within,
      Transcript.wrap_within _ _ _ _ _ _ Effects.transfers rfl,
      Numeric.effects_apply Effects.transfers rfl rfl, applyReward_within, Staking.applyRetained_within]

def economicsLeg (c : Codec) (k : WindowKey) (a : AccountId) (cls : Class) (amount : Nat) : Prog State Unit := do
  if amount = 0 then return
  let w ← view
  let e := w.fam.economics
  -- The retained purpose recomputes both endpoints from this economics configuration.
  require (amount == price e cls) .policy
  require ((w.fam.feeds k.feed).any (fun f => f.version == k.version)) .policy
  if cls == .inlier then
    (moveLeg c (.reward k.feed k.version k.slot k.request a amount) e.pool
      (key e.pool e.rewardAsset) (key a e.rewardAsset) amount).lift numLens
  else
    (moveLeg c (.penalty k.feed k.version k.slot k.request a cls amount) a
      (key a e.slashAsset) (key e.receiver e.slashAsset) amount).lift numLens
  modifyFam fun s => counted s k.feed a cls

theorem economicsLeg_within (c k a cls amount) : (economicsLeg c k a cls amount).Within Effects.transfers := by
  unfold economicsLeg
  effects [Prog.Within.lift numLens, moveLeg_within]

end Iroha.Isi.Finance.Oracle.Money
