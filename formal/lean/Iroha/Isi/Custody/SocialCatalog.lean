import Iroha.Isi.Custody.SocialBlock
import Iroha.Isi.Custody.SocialInvariant

/-! These entries use the shared numeric model on its aligned maintenance and prepared-balance
domain. Consensus-visible social events are omitted. Full encoded transcripts and the persistent
bonus, escrow, cap and budget tables participate in the successor. -/
namespace Iroha.Isi.Custody.Social.Block

theorem send_bonus {enc ctx a k q w v d} (h : (send enc ctx a k q).run w = .ok ((),v))
    (hb : w.fam.localTables.paidBonus d = some true) : v.fam.localTables.paidBonus d = some true :=
  Full.bonus_step (Step.sending h).toFull hb

theorem claim_bonus {enc ctx a k w v d} (h : (claim enc ctx a k).run w = .ok ((),v))
    (hb : w.fam.localTables.paidBonus d = some true) : v.fam.localTables.paidBonus d = some true :=
  Full.bonus_step (Step.claiming h).toFull hb

theorem cancel_removed {enc ctx a k w v} (h : (cancel enc ctx a k).run w = .ok ((),v)) :
    v.fam.localTables.escrows k.digest = none := by obtain ⟨_,_,_,hm⟩ := cancel_authority h; exact hm

isi "iroha.instruction.v1::social::SendToTwitter" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/social.rs::impl Execute for SendToTwitter",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn promo_context(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn ensure_not_denied(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn select_account_for_uaid(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn maybe_pay_bonus(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn consume_budget(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn consume_campaign_budget(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_social_send_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_social_reward_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity("]
  model := send
  characterization := [send_ok]
  effects := [send_within]
  authority := [send_source]
  conservation := [send_conserves]
  invariant := [send_bonus]

isi "iroha.instruction.v1::social::ClaimTwitterFollowReward" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/social.rs::impl Execute for ClaimTwitterFollowReward",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn promo_context(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn ensure_not_denied(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn select_account_for_uaid(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn enforce_daily_cap(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn enforce_binding_cap(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn consume_budget(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn consume_campaign_budget(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn release_escrow_if_present(",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn maybe_pay_bonus(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_social_reward_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_social_escrow_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity("]
  model := claim
  characterization := [claim_ok]
  effects := [claim_within]
  authority := [claim_permissionless]
  conservation := [claim_conserves]
  invariant := [claim_bonus]

isi "iroha.instruction.v1::social::CancelTwitterEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/social.rs::impl Execute for CancelTwitterEscrow",
    "crates/iroha_core/src/smartcontracts/isi/social.rs::fn ensure_not_halted(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_social_escrow_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity("]
  model := cancel
  characterization := [cancel_ok]
  effects := [cancel_within]
  authority := [cancel_authority]
  conservation := [cancel_conserves]
  invariant := [cancel_removed]

end Iroha.Isi.Custody.Social.Block
