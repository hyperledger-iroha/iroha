//! SORA Parliament seating for Taira resets and devnets (`specs/sccp.md` §4.14.5, §4.18).
//!
//! The Parliament governs production SCCP routes. A fresh Taira network seats the Parliament
//! in genesis. This module owns:
//!
//! - the refusal rules of §4.14.5, evaluated against one `[gov]`/`[torii.faucet]` profile and a
//!   genesis citizen count ([`SeatingProfile`], [`refuse_unseated`]);
//! - `iroha taira seat-parliament`, which turns a freshly generated Kagami Taira network into a
//!   seated one: it copies the canonical seating keys of `configs/soranexus/taira/config.toml`
//!   into every validator config, commits Taira's voting and runtime notice windows in the
//!   genesis parameters, points `gov.citizenship_escrow_account` at a fresh escrow
//!   account whose key it discards (core moves citizenship bonds itself), generates the citizen
//!   keys as owner-only runtime secrets, and appends the escrow and each citizen's account, bond
//!   plus fee float, and `RegisterCitizen` to the unsigned genesis manifest in batches that
//!   fit the bootstrap quantity limit. On request it also founds the network with referenda that
//!   citizens create (`--citizen-referenda`), seats a court for marketplace escrow disputes
//!   (`--escrow-court-public-key`), and names the governor of one FHE check policy
//!   (`--fhe-governor-public-key`). Re-signing the manifest stays with `kagami genesis sign`;
//! - the genesis citizen census that `iroha taira public-reset prepare-public-inputs` uses to
//!   refuse an unseated network ([`require_seated_localnet`]).
//!
//! Citizens act in Parliament attempts through `iroha gov parliament` (invitation responses,
//! endorsements and absences) with their generated client configurations; this module never
//! signs for a citizen.

use std::{
    collections::BTreeSet,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr as _, eyre};
use iroha::{
    data_model::{
        NetworkId,
        account::{Account, AccountId, address::ChainDiscriminantGuard},
        asset::{AssetDefinition, AssetDefinitionId, AssetId, NewAssetDefinition},
        isi::{
            Grant, GrantBox, InstructionBox, Mint, Register, governance::RegisterCitizen,
            register::RegisterBox, sccp::InitializeSccpV1,
        },
        parameter::{
            CustomParameter, Parameter, Parameters, ParliamentBallotParametersV1,
            ParliamentLifecycleParametersV1, RuntimeUpgradePolicyV1, sccp_operator,
        },
        permission::Permission,
        sccp::params::SccpParametersV1,
        soracloud::{
            SORACLOUD_FHE_GOVERNANCE_PERMISSION_SCOPE_VERSION_V1,
            SoracloudFheGovernancePermissionScopeV1,
        },
    },
    executor_data_model::permission::{
        escrow::CanResolveEscrowDispute, governance::CanManageParliament,
        sccp::CanProposeSccpRouteGovernance,
    },
};
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
use iroha_deploy::genesis::outbound::{OutboundSeat, require_seats};
use iroha_primitives::{json::Json, numeric::Quantity};
use norito::json::{self, JsonDeserialize, JsonSerialize, Map, Value};
use zeroize::Zeroizing;

use crate::{Run, RunContext};

/// Canonical Taira product profile; its `[gov]` and `[torii.faucet]` seating keys are the
/// recommended profile of `specs/sccp.md` §4.14.5.
pub const CANONICAL_TAIRA_PROFILE: &str =
    include_str!("../../../configs/soranexus/taira/config.toml");
/// Default number of genesis citizens `C`.
pub const DEFAULT_GENESIS_CITIZENS: u32 = 16;
/// Default XOR fee float minted to every genesis citizen on top of its bond.
pub const DEFAULT_FEE_FLOAT_XOR: &str = "1000";
/// The Soracloud service whose FHE policy the genesis governor of a seated network administers.
pub const FHE_CHECK_SERVICE: &str = "taira_fhe_check";
/// The FHE policy of [`FHE_CHECK_SERVICE`] that the genesis governor administers.
pub const FHE_CHECK_POLICY: &str = "taira_bfv_exact_lift";
/// Upper bound on genesis citizens rendered by one seating run.
const MAX_GENESIS_CITIZENS: u32 = 256;
/// A citizen's mint and bond transfer share one execution entry. Keep the
/// complete registration together under the policy in effect at height one.
pub(crate) const CITIZENS_PER_TRANSACTION: usize =
    iroha_data_model::parameter::FastpqSourcePolicyV1::bootstrap()
        .intrinsic
        .max_deltas as usize
        / 2;
/// Directory, relative to the generated network, holding the citizen runtime secrets.
pub const CITIZEN_DIRECTORY: &str = "runtime/taira-parliament-citizens";
/// Public citizen manifest written next to the citizen keys.
pub const CITIZEN_MANIFEST_FILE: &str = "citizens.json";
const CITIZEN_MANIFEST_SCHEMA_V1: &str = "iroha.taira.parliament-citizens.v1";
const SEAT_REPORT_SCHEMA_V1: &str = "iroha.taira.parliament-seating.v1";
/// The citizenship bond must be at least this many faucet claims (§4.14.5 item 1).
pub const BOND_FAUCET_CLAIMS: u32 = 40;
/// A Policy Jury of at most this many seats never needs a Confirmation Jury (§4.14.5 item 2).
const MARGIN_FREE_POLICY_JURY_SEATS: u64 = 20;
/// Citizens a Confirmation Jury needs outside the Policy Jury.
const CONFIRMATION_JURY_OUTSIDE_POLICY_JURY: u64 = 3;
/// Canonical Taira chain identifier.
const TAIRA_CHAIN_ID: &str = "fc56984b-2be7-431d-840e-21514d1883f0";
/// Canonical Taira account-address discriminant.
const TAIRA_CHAIN_DISCRIMINANT: u16 = 369;
/// Network identity file that every generated config reads and re-signing replaces.
const GENESIS_EXPECTED_HASH_FILE: &str = "genesis.expected_hash";
/// Kagami owns checked replacement of the pre-seating identity, publishing it last.
fn resign_instructions(prior: NetworkId) -> String {
    format!(
        "re-sign genesis in the network directory with `kagami genesis sign genesis.json --private-key-file genesis.private_key --config peer0.toml --out-file genesis.signed.nrt --bound-manifest-out genesis.json --nexus-context-output nexus-amx-context.v1.bin --expected-hash-out genesis.expected_hash --replace-expected-hash '{prior}'`; if interrupted, retry with this same prior identity; a stale-prior refusal requires verifying the signed block, bound manifest, Nexus AMX context, and published identity before proceeding"
    )
}

fn read_prior_network_identity(path: &Path) -> Result<NetworkId> {
    let bytes = read_bounded(path, "pre-seating genesis network identity")?;
    let text = std::str::from_utf8(&bytes).wrap_err("pre-seating network identity is not UTF-8")?;
    text.strip_suffix('\n')
        .ok_or_else(|| eyre!("pre-seating network identity must be one canonical line"))?
        .parse()
        .wrap_err("pre-seating network identity must be one canonical NetworkId")
}
/// Upper bound for one configuration or manifest read.
const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Every Parliament body a Taira proposal kind can require before the Policy Jury, with its
/// `iroha_config` default size.
const PUBLIC_BODIES: [(&str, usize); 8] = {
    use iroha_config::parameters::defaults::governance as d;
    [
        ("rules_committee_size", d::PARLIAMENT_RULES_COMMITTEE_SIZE),
        ("agenda_council_size", d::PARLIAMENT_AGENDA_COUNCIL_SIZE),
        ("interest_panel_size", d::PARLIAMENT_INTEREST_PANEL_SIZE),
        ("review_panel_size", d::PARLIAMENT_REVIEW_PANEL_SIZE),
        (
            "coordination_council_size",
            d::PARLIAMENT_COORDINATION_COUNCIL_SIZE,
        ),
        ("mpc_committee_size", d::PARLIAMENT_MPC_COMMITTEE_SIZE),
        ("fma_committee_size", d::PARLIAMENT_FMA_COMMITTEE_SIZE),
        (
            "oversight_committee_size",
            d::PARLIAMENT_OVERSIGHT_COMMITTEE_SIZE,
        ),
    ]
};

/// `[gov]` keys copied verbatim from the canonical profile into every seated validator config.
pub const GOV_SEATING_KEYS: [&str; 16] = [
    "citizenship_asset_id",
    "citizenship_bond_amount",
    "min_enactment_delay",
    "parliament_alternate_size",
    "parliament_invitation_phase_blocks",
    "parliament_public_finding_phase_blocks",
    "rules_committee_size",
    "agenda_council_size",
    "interest_panel_size",
    "review_panel_size",
    "coordination_council_size",
    "mpc_committee_size",
    "fma_committee_size",
    "oversight_committee_size",
    "policy_jury_size",
    "confirmation_jury_size",
];

/// `[gov]` keys that a seating with citizen referenda copies from the canonical profile as well.
/// They decide who may vote, with which asset, for how long and what counts as a decision.
pub const REFERENDUM_SEATING_KEYS: [&str; 5] = [
    "plain_voting_enabled",
    "voting_asset_id",
    "min_bond_amount",
    "window_span",
    "min_turnout",
];
/// The `[gov]` account that holds every citizenship bond.
const CITIZENSHIP_ESCROW_KEY: &str = "citizenship_escrow_account";
/// The `[gov]` account that holds the stake of every public ballot.
const BALLOT_ESCROW_KEY: &str = "bond_escrow_account";
/// The `[gov]` account that receives the slashed part of a ballot's stake.
const SLASH_RECEIVER_KEY: &str = "slash_receiver_account";

/// `[torii.faucet]` keys copied from the canonical profile when a validator enables a faucet.
pub const FAUCET_SEATING_KEYS: [&str; 4] = [
    "pow_max_anchor_age_blocks",
    "pow_adaptive_lookback_blocks",
    "pow_adaptive_claims_per_extra_bit",
    "pow_adaptive_max_extra_bits",
];

/// Repository configs that ship private keys beside their public keys. Every account controlled
/// by a public key named in them is public: it can never custody citizenship bonds.
const PUBLISHED_KEY_SOURCES: [&str; 5] = [
    include_str!("../../../defaults/client.toml"),
    include_str!("../../../defaults/kagami/iroha3-dev/peer0.toml"),
    include_str!("../../../defaults/kagami/iroha3-dev/peer1.toml"),
    include_str!("../../../defaults/kagami/iroha3-dev/peer2.toml"),
    include_str!("../../../defaults/kagami/iroha3-dev/peer3.toml"),
];
/// Public keys of the `iroha_test_samples` key pairs, whose private keys ship in the repository
/// (a unit test keeps this list equal to the samples).
const PUBLISHED_SAMPLE_PUBLIC_KEYS: [&str; 6] = [
    "ed01207233BFC89DCBD68C19FDE6CE6158225298EC1131B6A130D1AEB454C1AB5183C0",
    "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03",
    "ed012004FF5B81046DDCCF19E2E451C45DFB6F53759D4EB30FA2EFA807284D1CC33016",
    "ed0120E9F632D3034BAB6BB26D92AC8FD93EF878D9C5E69E01B61B4C47101884EE2F99",
    "ed01204164BF554923ECE1FD412D241036D863A6AE430476C898248B8237D77534CFC4",
    "ed0120EEF765223920C4D7D7ED4E204DCBDF3DAFE37F53B11F155D78206F24BC232646",
];

/// Faucet reach of one profile: what an anonymous claimant can collect and how fast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaucetReach {
    amount: Quantity,
    difficulty_bits: u64,
    max_anchor_age_blocks: u64,
    lookback_blocks: u64,
    claims_per_extra_bit: u64,
    max_extra_bits: u64,
}

impl FaucetReach {
    /// Scrypt evaluations of one proof at `bits` leading zero bits, saturating.
    fn evaluations_at(bits: u64) -> u128 {
        u32::try_from(bits)
            .ok()
            .and_then(|bits| 1_u128.checked_shl(bits))
            .unwrap_or(u128::MAX)
    }

    /// Scrypt evaluations `claims` faucet claims cost at the base difficulty alone.
    pub(crate) fn flat_evaluations(&self, claims: u64) -> u128 {
        Self::evaluations_at(self.difficulty_bits).saturating_mul(u128::from(claims))
    }

    /// The fewest scrypt evaluations `claims` faucet claims cost with adaptive difficulty.
    ///
    /// Torii counts the claims committed in the `pow_adaptive_lookback_blocks` blocks that end
    /// at the claimant-chosen anchor, and accepts anchors up to `pow_max_anchor_age_blocks`
    /// blocks old. The cheapest burst on an otherwise idle chain submits one claim per block and
    /// pins each claim to the oldest accepted anchor, so claim `j` counts only the
    /// `min(j - age, lookback)` earlier claims that are older than the anchor age.
    pub(crate) fn burst_evaluations(&self, claims: u64) -> u128 {
        (0..claims).fold(0_u128, |total, claim| {
            let counted = claim
                .saturating_sub(self.max_anchor_age_blocks)
                .min(self.lookback_blocks);
            let extra = counted
                .checked_div(self.claims_per_extra_bit)
                .unwrap_or(0)
                .min(self.max_extra_bits);
            total.saturating_add(Self::evaluations_at(
                self.difficulty_bits.saturating_add(extra),
            ))
        })
    }
}

/// The consensus `[gov]` and `[torii.faucet]` values that decide whether the Parliament can sit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatingProfile {
    public_bodies: Vec<(&'static str, u64)>,
    coordination_explicit: bool,
    policy_jury_size: u64,
    confirmation_jury_size: u64,
    citizenship_bond: Quantity,
    citizenship_asset_id: String,
    /// Explicit `gov.citizenship_escrow_account` literal; `None` falls back to the published
    /// default governance account.
    citizenship_escrow_account: Option<String>,
    /// Whether anyone can cast a public ballot. This value and the next three matter only to a
    /// network whose genesis selects citizen referenda.
    plain_voting_enabled: bool,
    /// Asset of ballot stakes.
    voting_asset_id: String,
    /// Explicit `gov.bond_escrow_account` literal, with the same default.
    ballot_escrow_account: Option<String>,
    /// Explicit `gov.slash_receiver_account` literal, with the same default.
    slash_receiver_account: Option<String>,
    faucet: Option<FaucetReach>,
}

/// One §4.14.5 requirement with its verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatingRequirement {
    /// Stable requirement name.
    pub(crate) name: &'static str,
    /// Whether the requirement holds.
    pub(crate) ok: bool,
    /// Bounded single-line explanation.
    pub(crate) detail: String,
}

fn table_u64(table: Option<&toml::Table>, key: &str, default: u64) -> Result<u64> {
    match table.and_then(|table| table.get(key)) {
        None => Ok(default),
        Some(toml::Value::Integer(value)) => {
            u64::try_from(*value).map_err(|_| eyre!("`{key}` must be a non-negative integer"))
        }
        Some(_) => Err(eyre!("`{key}` must be an integer")),
    }
}

fn table_quantity(table: Option<&toml::Table>, key: &str, default: Quantity) -> Result<Quantity> {
    match table.and_then(|table| table.get(key)) {
        None => Ok(default),
        Some(toml::Value::String(value)) => value
            .parse::<Quantity>()
            .map_err(|_| eyre!("`{key}` must be a canonical non-negative decimal")),
        Some(toml::Value::Integer(value)) => u64::try_from(*value)
            .map(Quantity::from)
            .map_err(|_| eyre!("`{key}` must be non-negative")),
        Some(_) => Err(eyre!("`{key}` must be a decimal string")),
    }
}

fn table_string(table: Option<&toml::Table>, key: &str) -> Result<Option<String>> {
    match table.and_then(|table| table.get(key)) {
        None => Ok(None),
        Some(toml::Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(eyre!("`{key}` must be a string")),
    }
}

fn sub_table<'a>(table: Option<&'a toml::Table>, key: &str) -> Result<Option<&'a toml::Table>> {
    match table.and_then(|table| table.get(key)) {
        None => Ok(None),
        Some(toml::Value::Table(inner)) => Ok(Some(inner)),
        Some(_) => Err(eyre!("`{key}` must be a table")),
    }
}

impl SeatingProfile {
    /// Read the seating profile from the `[gov]` and `[torii.faucet]` tables of one validator
    /// configuration; absent keys take their `iroha_config` defaults.
    ///
    /// # Errors
    /// Returns an error for a malformed seating value.
    pub(crate) fn from_config(config: &toml::Table) -> Result<Self> {
        use iroha_config::parameters::defaults::{governance as d, torii::faucet as f};
        let gov = sub_table(Some(config), "gov")?;
        let torii = sub_table(Some(config), "torii")?;
        let faucet_table = sub_table(torii, "faucet")?;
        let mut public_bodies = Vec::with_capacity(PUBLIC_BODIES.len());
        for (key, default) in PUBLIC_BODIES {
            public_bodies.push((key, table_u64(gov, key, default as u64)?));
        }
        let faucet_enabled = match faucet_table.and_then(|table| table.get("enabled")) {
            None => faucet_table.is_some(),
            Some(toml::Value::Boolean(enabled)) => *enabled,
            Some(_) => return Err(eyre!("`torii.faucet.enabled` must be a boolean")),
        };
        let faucet = if faucet_enabled {
            let amount = table_quantity(faucet_table, "amount", Quantity::from(0_u32))?;
            if amount.is_zero() {
                return Err(eyre!("an enabled faucet must pay a positive `amount`"));
            }
            Some(FaucetReach {
                amount,
                difficulty_bits: table_u64(
                    faucet_table,
                    "pow_difficulty_bits",
                    u64::from(f::POW_DIFFICULTY_BITS),
                )?,
                max_anchor_age_blocks: table_u64(
                    faucet_table,
                    "pow_max_anchor_age_blocks",
                    f::POW_MAX_ANCHOR_AGE_BLOCKS.get(),
                )?,
                lookback_blocks: table_u64(
                    faucet_table,
                    "pow_adaptive_lookback_blocks",
                    f::POW_ADAPTIVE_LOOKBACK_BLOCKS,
                )?,
                claims_per_extra_bit: table_u64(
                    faucet_table,
                    "pow_adaptive_claims_per_extra_bit",
                    f::POW_ADAPTIVE_CLAIMS_PER_EXTRA_BIT,
                )?,
                max_extra_bits: table_u64(
                    faucet_table,
                    "pow_adaptive_max_extra_bits",
                    u64::from(f::POW_ADAPTIVE_MAX_EXTRA_BITS),
                )?,
            })
        } else {
            None
        };
        let plain_voting_enabled = match gov.and_then(|gov| gov.get("plain_voting_enabled")) {
            None => d::PLAIN_VOTING_ENABLED,
            Some(toml::Value::Boolean(enabled)) => *enabled,
            Some(_) => return Err(eyre!("`plain_voting_enabled` must be a boolean")),
        };
        Ok(Self {
            public_bodies,
            coordination_explicit: gov
                .is_some_and(|gov| gov.contains_key("coordination_council_size")),
            policy_jury_size: table_u64(
                gov,
                "policy_jury_size",
                d::PARLIAMENT_POLICY_JURY_SIZE as u64,
            )?,
            confirmation_jury_size: table_u64(
                gov,
                "confirmation_jury_size",
                d::PARLIAMENT_CONFIRMATION_JURY_SIZE as u64,
            )?,
            citizenship_bond: table_quantity(
                gov,
                "citizenship_bond_amount",
                d::citizenship_bond_amount(),
            )?,
            citizenship_asset_id: table_string(gov, "citizenship_asset_id")?
                .unwrap_or_else(d::citizenship_asset_id),
            citizenship_escrow_account: table_string(gov, CITIZENSHIP_ESCROW_KEY)?,
            plain_voting_enabled,
            voting_asset_id: table_string(gov, "voting_asset_id")?
                .unwrap_or_else(d::voting_asset_id),
            ballot_escrow_account: table_string(gov, BALLOT_ESCROW_KEY)?,
            slash_receiver_account: table_string(gov, SLASH_RECEIVER_KEY)?,
            faucet,
        })
    }

    /// Read the seating profile of one TOML document.
    ///
    /// # Errors
    /// Returns an error for invalid TOML or a malformed seating value.
    pub(crate) fn from_toml(text: &str) -> Result<Self> {
        let config: toml::Table = toml::from_str(text).wrap_err("configuration is not TOML")?;
        Self::from_config(&config)
    }

    /// The compiled canonical Taira profile.
    ///
    /// # Errors
    /// Returns an error only if the checked-in profile is malformed.
    pub(crate) fn canonical() -> Result<Self> {
        Self::from_toml(CANONICAL_TAIRA_PROFILE)
    }

    /// Exact configured citizenship bond.
    pub(crate) fn citizenship_bond(&self) -> &Quantity {
        &self.citizenship_bond
    }

    /// The largest body a proposal can require: every public body and the Policy Jury.
    pub(crate) fn largest_required_body(&self) -> (&'static str, u64) {
        self.public_bodies
            .iter()
            .copied()
            .chain(std::iter::once(("policy_jury_size", self.policy_jury_size)))
            .fold(("policy_jury_size", 0), |largest, body| {
                if body.1 > largest.1 { body } else { largest }
            })
    }

    /// The smallest genesis citizen count this profile can seat.
    pub(crate) fn minimum_citizens(&self) -> u64 {
        let largest = self.largest_required_body().1;
        if self.policy_jury_size > MARGIN_FREE_POLICY_JURY_SEATS {
            largest.max(
                self.policy_jury_size
                    .saturating_add(CONFIRMATION_JURY_OUTSIDE_POLICY_JURY),
            )
        } else {
            largest
        }
    }

    /// Evaluate every §4.14.5 requirement. `citizens` is the eligible genesis citizen count;
    /// without it the citizen-count requirement is not reported.
    pub(crate) fn requirements(&self, citizens: Option<u64>) -> Vec<SeatingRequirement> {
        let minimum_hidden = u64::from(
            iroha::data_model::governance::types::MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1,
        );
        let mut requirements = Vec::with_capacity(8);
        if let Some(citizens) = citizens {
            let (body, size) = self.largest_required_body();
            requirements.push(SeatingRequirement {
                name: "citizens_cover_bodies",
                ok: citizens >= size,
                detail: format!("{citizens} eligible citizens; largest body {body}={size}"),
            });
        }
        let margin_free = self.policy_jury_size <= MARGIN_FREE_POLICY_JURY_SEATS;
        let confirmation_ok = margin_free
            || citizens.is_some_and(|citizens| {
                self.policy_jury_size
                    .saturating_add(CONFIRMATION_JURY_OUTSIDE_POLICY_JURY)
                    <= citizens
            });
        requirements.push(SeatingRequirement {
            name: "policy_jury_confirmation_margin",
            ok: confirmation_ok,
            detail: if margin_free {
                format!(
                    "policy_jury_size={} <= {MARGIN_FREE_POLICY_JURY_SEATS} never needs a Confirmation Jury",
                    self.policy_jury_size
                )
            } else {
                format!(
                    "policy_jury_size={} > {MARGIN_FREE_POLICY_JURY_SEATS} requires policy_jury_size <= C - {CONFIRMATION_JURY_OUTSIDE_POLICY_JURY}",
                    self.policy_jury_size
                )
            },
        });
        requirements.push(SeatingRequirement {
            name: "hidden_ballot_anonymity",
            ok: self.policy_jury_size >= minimum_hidden
                && self.confirmation_jury_size >= minimum_hidden,
            detail: format!(
                "policy_jury_size={} confirmation_jury_size={} (floor {minimum_hidden})",
                self.policy_jury_size, self.confirmation_jury_size
            ),
        });
        requirements.push(SeatingRequirement {
            name: "coordination_council_explicit",
            ok: self.coordination_explicit,
            detail: "coordination_council_size must be set explicitly (its default is 150)"
                .to_owned(),
        });
        let (bond_ok, bond_detail) = self.bond_beyond_faucet_reach(None);
        requirements.push(SeatingRequirement {
            name: "bond_beyond_faucet_reach",
            ok: bond_ok,
            detail: bond_detail,
        });
        requirements.push(self.faucet.as_ref().map_or_else(|| SeatingRequirement {
                name: "adaptive_faucet_difficulty",
                ok: true,
                detail: "faucet disabled".to_owned(),
            }, |faucet| SeatingRequirement {
                name: "adaptive_faucet_difficulty",
                ok: faucet.lookback_blocks > 0
                    && faucet.claims_per_extra_bit > 0
                    && faucet.max_extra_bits > 0,
                detail: format!(
                    "pow_adaptive_lookback_blocks={} pow_adaptive_claims_per_extra_bit={} pow_adaptive_max_extra_bits={}",
                    faucet.lookback_blocks, faucet.claims_per_extra_bit, faucet.max_extra_bits
                ),
            }));
        requirements.push(self.faucet.as_ref().map_or_else(|| SeatingRequirement {
                name: "faucet_anchor_age_below_lookback",
                ok: true,
                detail: "faucet disabled".to_owned(),
            }, |faucet| {
                let claims = u64::from(BOND_FAUCET_CLAIMS);
                let burst = faucet.burst_evaluations(claims);
                let flat = faucet.flat_evaluations(claims);
                let adaptive = faucet.lookback_blocks > 0
                    && faucet.claims_per_extra_bit > 0
                    && faucet.max_extra_bits > 0;
                SeatingRequirement {
                    name: "faucet_anchor_age_below_lookback",
                    // With adaptive difficulty off only `adaptive_faucet_difficulty` fails.
                    ok: !adaptive
                        || (faucet.max_anchor_age_blocks < faucet.lookback_blocks && burst > flat),
                    detail: format!(
                        "pow_max_anchor_age_blocks={} pow_adaptive_lookback_blocks={}; the cheapest {claims}-claim burst costs {burst} scrypt evaluations ({flat} without adaptive difficulty)",
                        faucet.max_anchor_age_blocks, faucet.lookback_blocks
                    ),
                }
            }));
        requirements
    }

    /// Whether `gov.citizenship_escrow_account` names an account nobody can sign for.
    ///
    /// The escrow holds every citizen's bond. An escrow controlled by a key published in this
    /// repository (the default governance account among them) lets anyone drain the bonds and
    /// register fully bonded Sybil citizens for free, so a seated network uses a fresh escrow
    /// whose key was discarded; core moves citizenship bonds without the escrow's signature.
    pub(crate) fn citizenship_escrow_requirement(&self) -> SeatingRequirement {
        custodial_requirement(
            "citizenship_escrow_is_custodial",
            CITIZENSHIP_ESCROW_KEY,
            "citizenship escrow",
            self.citizenship_escrow_account.as_deref(),
        )
    }

    /// What the voters of citizen referenda need from the profile.
    ///
    /// Every ballot moves its stake to the ballot escrow, and a slash moves a part of it on to
    /// the slash receiver. As with the citizenship escrow, nobody may hold a key of either
    /// account, and core moves the stakes without their signatures.
    fn referendum_requirements(&self) -> [SeatingRequirement; 3] {
        [
            SeatingRequirement {
                name: "plain_voting_enabled",
                ok: self.plain_voting_enabled,
                detail: format!("plain_voting_enabled={}", self.plain_voting_enabled),
            },
            custodial_requirement(
                "ballot_escrow_is_custodial",
                BALLOT_ESCROW_KEY,
                "ballot escrow",
                self.ballot_escrow_account.as_deref(),
            ),
            custodial_requirement(
                "slash_receiver_is_custodial",
                SLASH_RECEIVER_KEY,
                "slash receiver",
                self.slash_receiver_account.as_deref(),
            ),
        ]
    }

    /// The parsed citizenship escrow account, when it is set and canonical.
    fn citizenship_escrow(&self) -> Option<AccountId> {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
        parse_account(self.citizenship_escrow_account.as_deref()?, "escrow").ok()
    }

    /// Whether the bond is at least [`BOND_FAUCET_CLAIMS`] claims of `live_amount`, or of the
    /// profile's own faucet amount when no live amount is given.
    pub(crate) fn bond_beyond_faucet_reach(
        &self,
        live_amount: Option<&Quantity>,
    ) -> (bool, String) {
        let Some(amount) =
            live_amount.or_else(|| self.faucet.as_ref().map(|faucet| &faucet.amount))
        else {
            return (true, "faucet disabled".to_owned());
        };
        let reach = amount.try_mul_decimal(Quantity::from(BOND_FAUCET_CLAIMS).as_numeric());
        reach.map_or_else(|_| (
                false,
                format!("faucet amount {amount} overflows the reach check"),
            ), |reach| (
                self.citizenship_bond >= reach,
                format!(
                    "citizenship_bond_amount={} against {BOND_FAUCET_CLAIMS} faucet claims of {amount} = {reach}",
                    self.citizenship_bond
                ),
            ))
    }
}

/// Whether the `[gov]` account `key` names an account that no published key controls.
fn custodial_requirement(
    name: &'static str,
    key: &str,
    role: &str,
    literal: Option<&str>,
) -> SeatingRequirement {
    let Some(literal) = literal else {
        return SeatingRequirement {
            name,
            ok: false,
            detail: format!(
                "gov.{key} is unset and its default names a key published in this repository"
            ),
        };
    };
    let parsed = {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
        parse_account(literal, &format!("gov.{key}"))
    };
    match parsed {
        Err(error) => SeatingRequirement {
            name,
            ok: false,
            detail: format!("{error}"),
        },
        Ok(account) if published_accounts().contains(&account) => SeatingRequirement {
            name,
            ok: false,
            detail: format!(
                "{role} {literal} is controlled by a key published in this repository, so anyone can drain the bonds"
            ),
        },
        Ok(_) => SeatingRequirement {
            name,
            ok: true,
            detail: format!("{role} {literal} is not controlled by a published key"),
        },
    }
}

fn collect_published_keys(
    value: &toml::Value,
    name: Option<&str>,
    accounts: &mut BTreeSet<AccountId>,
) {
    match value {
        toml::Value::String(text) if name.is_some_and(|name| name.ends_with("public_key")) => {
            if let Ok(key) = text.parse::<iroha_crypto::PublicKey>() {
                accounts.insert(AccountId::new(key));
            }
        }
        toml::Value::Table(table) => {
            for (key, value) in table {
                collect_published_keys(value, Some(key), accounts);
            }
        }
        toml::Value::Array(items) => {
            for item in items {
                collect_published_keys(item, name, accounts);
            }
        }
        _ => {}
    }
}

/// Every account controlled by a key whose private half ships in this repository: the default
/// governance accounts, the `iroha_test_samples` accounts and every public key named in
/// [`PUBLISHED_KEY_SOURCES`].
pub fn published_accounts() -> BTreeSet<AccountId> {
    use iroha_config::parameters::defaults::governance as d;
    let mut accounts = BTreeSet::from([
        d::citizenship_escrow_account_id(),
        d::bond_escrow_account_id(),
        d::slash_receiver_account_id(),
    ]);
    for key in PUBLISHED_SAMPLE_PUBLIC_KEYS {
        if let Ok(key) = key.parse::<iroha_crypto::PublicKey>() {
            accounts.insert(AccountId::new(key));
        }
    }
    for source in PUBLISHED_KEY_SOURCES {
        if let Ok(table) = toml::from_str::<toml::Table>(source) {
            collect_published_keys(&toml::Value::Table(table), None, &mut accounts);
        }
    }
    accounts
}

/// An account that nobody can sign for: its key is dropped here and never written.
fn keyless_account(role: &str) -> Result<AccountId> {
    Ok(AccountId::new(
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(|_| eyre!("{role} key generation failed"))?
            .public_key()
            .clone(),
    ))
}

/// Point `gov.citizenship_escrow_account` of one validator configuration at `escrow`.
///
/// # Errors
/// Returns an error when the configuration has a non-table `[gov]`.
pub fn set_citizenship_escrow(config: &mut toml::Table, escrow: &AccountId) -> Result<()> {
    set_governance_account(config, CITIZENSHIP_ESCROW_KEY, escrow)
}

fn set_governance_account(config: &mut toml::Table, key: &str, account: &AccountId) -> Result<()> {
    let literal = {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
        account.to_string()
    };
    validator_gov(config)?.insert(key.to_owned(), toml::Value::String(literal));
    Ok(())
}

/// Refuse a network whose profile and citizen count cannot seat the Parliament.
///
/// # Errors
/// Lists every failed §4.14.5 requirement, including a citizenship escrow controlled by a
/// published key.
pub fn refuse_unseated(profile: &SeatingProfile, citizens: u64) -> Result<()> {
    let failed = profile
        .requirements(Some(citizens))
        .into_iter()
        .chain(std::iter::once(profile.citizenship_escrow_requirement()))
        .filter(|requirement| !requirement.ok)
        .map(|requirement| format!("{}: {}", requirement.name, requirement.detail))
        .collect::<Vec<_>>();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(eyre!(
            "refusing a Taira network that cannot seat the SORA Parliament (specs/sccp.md §4.14.5): {}",
            failed.join("; ")
        ))
    }
}

/// Parliament-relevant content of one genesis manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenesisCitizenCensus {
    /// Distinct citizens registered with at least the configured bond.
    pub(crate) eligible: BTreeSet<AccountId>,
    /// Citizen registrations below the configured bond.
    pub(crate) underbonded: usize,
    /// Genesis grants of `CanManageParliament`.
    pub(crate) parliament_manager_grants: usize,
    /// Accounts registered by the manifest.
    pub(crate) registered_accounts: BTreeSet<AccountId>,
    /// Asset definitions registered by the manifest.
    pub(crate) registered_asset_definitions: BTreeSet<AssetDefinitionId>,
}

fn registered_account(instruction: &InstructionBox) -> Option<AccountId> {
    match instruction.as_any().downcast_ref::<RegisterBox>() {
        Some(RegisterBox::Account(register)) => Some(register.object.id.clone()),
        _ => instruction
            .as_any()
            .downcast_ref::<Register<Account>>()
            .map(|register| register.object.id.clone()),
    }
}

fn registered_asset_definition(instruction: &InstructionBox) -> Option<&NewAssetDefinition> {
    match instruction.as_any().downcast_ref::<RegisterBox>() {
        Some(RegisterBox::AssetDefinition(register)) => Some(&register.object),
        _ => instruction
            .as_any()
            .downcast_ref::<Register<AssetDefinition>>()
            .map(|register| &register.object),
    }
}

fn grants_parliament_manager(instruction: &InstructionBox) -> bool {
    let name = iroha::data_model::permission::Permission::from(CanManageParliament);
    let matches = |grant: &Grant<iroha::data_model::permission::Permission, Account>| {
        grant.object.name() == name.name()
    };
    match instruction.as_any().downcast_ref::<GrantBox>() {
        Some(GrantBox::Permission(grant)) => matches(grant),
        Some(GrantBox::RolePermission(grant)) => grant.object.name() == name.name(),
        _ => instruction
            .as_any()
            .downcast_ref::<Grant<iroha::data_model::permission::Permission, Account>>()
            .is_some_and(matches),
    }
}

/// Take the Parliament census of one genesis instruction stream against `bond`.
pub fn genesis_citizen_census<'a>(
    instructions: impl IntoIterator<Item = &'a InstructionBox> + 'a,
    bond: &Quantity,
) -> GenesisCitizenCensus {
    let mut census = GenesisCitizenCensus::default();
    for instruction in instructions {
        if let Some(citizen) = instruction.as_any().downcast_ref::<RegisterCitizen>() {
            if citizen.amount >= *bond {
                census.eligible.insert(citizen.owner.clone());
            } else {
                census.underbonded += 1;
            }
        }
        if grants_parliament_manager(instruction) {
            census.parliament_manager_grants += 1;
        }
        if let Some(account) = registered_account(instruction) {
            census.registered_accounts.insert(account);
        }
        if let Some(definition) = registered_asset_definition(instruction) {
            census
                .registered_asset_definitions
                .insert(definition.id.clone());
        }
    }
    census
}

/// Refuse a genesis that does not seat the Parliament under `profile`.
///
/// # Errors
/// Returns every failed requirement, including a `CanManageParliament` grant.
pub fn require_seated_genesis<'a>(
    profile: &SeatingProfile,
    instructions: impl IntoIterator<Item = &'a InstructionBox> + 'a,
) -> Result<GenesisCitizenCensus> {
    let census = genesis_citizen_census(instructions, &profile.citizenship_bond);
    if census.parliament_manager_grants != 0 {
        return Err(eyre!(
            "refusing a Taira genesis that grants CanManageParliament: SCCP attempts need no clerk (specs/sccp.md §4.14.5 item 3)"
        ));
    }
    let citizens = u64::try_from(census.eligible.len()).unwrap_or(u64::MAX);
    refuse_unseated(profile, citizens)?;
    if let Some(escrow) = profile.citizenship_escrow()
        && !census.registered_accounts.contains(&escrow)
    {
        return Err(eyre!(
            "refusing a Taira genesis that does not register the citizenship escrow {escrow}"
        ));
    }
    Ok(census)
}

/// Whether a genesis with these parameters founds citizen referenda, alone or with SCCP.
fn founds_citizen_referenda(parameters: &Parameters) -> Result<bool> {
    for (operator, testnets) in [(false, false), (true, false), (true, true)] {
        let needs = FoundingNeeds {
            testnets,
            referenda: true,
            ..FoundingNeeds::default()
        };
        if let Some(selection) = founding_selection(operator, needs)?
            && parameters.custom().contains_key(selection.id())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Refuse a genesis that founds citizen referenda under a profile their voters cannot use.
///
/// The three accounts and the voting asset have to be right in genesis. Citizens cannot repair
/// them, and a creation would fail or a stake would be lost while reads still offer the action.
/// Other networks keep their profile as it is.
///
/// # Errors
/// Lists every failed requirement.
fn require_referendum_founding(
    profile: &SeatingProfile,
    manifest: &iroha_genesis::RawGenesisTransaction,
) -> Result<()> {
    if !founds_citizen_referenda(&manifest.effective_parameters()?)? {
        return Ok(());
    }
    let mut failed = profile
        .referendum_requirements()
        .into_iter()
        .filter(|requirement| !requirement.ok)
        .map(|requirement| format!("{}: {}", requirement.name, requirement.detail))
        .collect::<Vec<_>>();
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let registered = manifest
        .instructions()
        .filter_map(registered_account)
        .collect::<BTreeSet<_>>();
    for (role, literal) in [
        ("ballot escrow", &profile.ballot_escrow_account),
        ("slash receiver", &profile.slash_receiver_account),
    ] {
        // An unset or malformed literal has already failed above.
        if let Some(literal) = literal
            && let Ok(account) = parse_account(literal, role)
            && !registered.contains(&account)
        {
            failed.push(format!("genesis does not register the {role} {literal}"));
        }
    }
    let voting_asset = &profile.voting_asset_id;
    let scale = AssetDefinitionId::parse_address_literal(voting_asset)
        .ok()
        .and_then(|asset| {
            manifest
                .instructions()
                .filter_map(registered_asset_definition)
                .find(|definition| definition.id == asset)
        })
        .map(|definition| definition.spec.scale());
    match scale {
        None => failed.push(format!(
            "genesis does not register the voting asset {voting_asset}"
        )),
        Some(None) => failed.push(format!(
            "the voting asset {voting_asset} has no fixed decimal scale, so no referendum can be created"
        )),
        Some(Some(_)) => {}
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(eyre!(
            "refusing a Taira network whose citizens cannot use the referenda that its genesis selects (`iroha taira seat-parliament --citizen-referenda` prepares them): {}",
            failed.join("; ")
        ))
    }
}

fn read_bounded(path: &Path, label: &str) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("cannot inspect {label} `{}`", path.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_INPUT_BYTES {
        return Err(eyre!(
            "{label} `{}` must be a bounded regular file",
            path.display()
        ));
    }
    fs::read(path).wrap_err_with(|| format!("cannot read {label} `{}`", path.display()))
}

/// Validator configurations `peer<N>.toml` of one generated network, in index order.
fn peer_configs(localnet_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut peers = Vec::new();
    for index in 0_u32.. {
        let path = localnet_dir.join(format!("peer{index}.toml"));
        if !path.try_exists()? {
            break;
        }
        peers.push(path);
    }
    if peers.is_empty() {
        return Err(eyre!(
            "generated network `{}` contains no peer<N>.toml validator configs",
            localnet_dir.display()
        ));
    }
    Ok(peers)
}

/// The validator of `config` with the folder of its outbound SCCP key, if it votes with
/// ML-DSA-65 and so has such a key beside its consensus key.
fn outbound_seat(path: &Path, config: &toml::Table) -> Result<Option<OutboundSeat>> {
    let Some(validator) = config.get("public_key").and_then(toml::Value::as_str) else {
        return Ok(None);
    };
    let validator: iroha_crypto::PublicKey = validator
        .parse()
        .wrap_err_with(|| format!("consensus key of validator config `{}`", path.display()))?;
    if validator.try_algorithm() != Ok(Algorithm::MlDsa) {
        return Ok(None);
    }
    let folder = config
        .get("sumeragi")
        .and_then(|sumeragi| sumeragi.get("sccp_outbound_dir"))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            eyre!(
                "validator config `{}` names no sumeragi.sccp_outbound_dir",
                path.display()
            )
        })?;
    // The node resolves a relative folder from the place of its config file, too.
    let folder = path.parent().unwrap_or_else(|| Path::new("")).join(folder);
    Ok(Some(OutboundSeat { validator, folder }))
}

/// Refuse a genesis whose SCCP seats differ from the folders of the `validators` configs.
fn require_outbound_seats(
    manifest: &iroha_genesis::RawGenesisTransaction,
    seats: &[OutboundSeat],
    validators: usize,
) -> Result<()> {
    if seats.is_empty() {
        return Ok(());
    }
    if seats.len() != validators {
        return Err(eyre!(
            "only {} of {validators} validators vote with ML-DSA-65",
            seats.len()
        ));
    }
    require_seats(manifest, seats)
}

/// One shared seating profile of every validator config in a generated network.
///
/// # Errors
/// Returns an error when a config is unreadable or two validators disagree.
pub fn localnet_seating_profile(localnet_dir: &Path) -> Result<SeatingProfile> {
    let mut shared: Option<SeatingProfile> = None;
    for path in peer_configs(localnet_dir)? {
        let text = String::from_utf8(read_bounded(&path, "validator config")?)
            .map_err(|_| eyre!("validator config `{}` is not UTF-8", path.display()))?;
        let profile = SeatingProfile::from_toml(&text)
            .wrap_err_with(|| format!("invalid seating profile in `{}`", path.display()))?;
        match &shared {
            None => shared = Some(profile),
            Some(expected) if *expected == profile => {}
            Some(_) => {
                return Err(eyre!(
                    "validator `{}` does not share the network's consensus [gov] seating profile",
                    path.display()
                ));
            }
        }
    }
    shared.ok_or_else(|| eyre!("generated network has no validator config"))
}

/// Refuse a generated network whose validators and genesis do not seat the Parliament.
///
/// # Errors
/// Returns an error when a validator config is unreadable or any requirement fails.
pub fn require_seated_localnet(
    localnet_dir: &Path,
    manifest: &iroha_genesis::RawGenesisTransaction,
) -> Result<GenesisCitizenCensus> {
    let profile = localnet_seating_profile(localnet_dir)?;
    let census = require_seated_genesis(&profile, manifest.instructions())?;
    require_referendum_founding(&profile, manifest)?;
    Ok(census)
}

/// Copy `keys` of the canonical profile's table `name` into the same table of a validator.
fn copy_canonical_keys(
    target: &mut toml::Table,
    canonical: &toml::Table,
    name: &str,
    keys: &[&str],
) -> Result<()> {
    for key in keys {
        let value = canonical
            .get(*key)
            .ok_or_else(|| eyre!("canonical profile [{name}] lacks `{key}`"))?;
        target.insert((*key).to_owned(), value.clone());
    }
    Ok(())
}

/// The `[gov]` table of one validator configuration, created when it is absent.
fn validator_gov(config: &mut toml::Table) -> Result<&mut toml::Table> {
    config
        .entry("gov")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| eyre!("validator [gov] must be a table"))
}

/// The `[gov]` keys of the accounts that hold the stakes of public ballots, with their accounts.
pub type BallotCustody = [(&'static str, AccountId); 2];

/// Give one validator configuration the canonical voting rules and this ballot custody, for a
/// network that is founded with citizen referenda. The generated defaults name accounts with
/// published keys and allow windows of 100 blocks only.
///
/// # Errors
/// Returns an error when the configuration has a non-table `[gov]`.
pub fn apply_referendum_profile(
    config: &mut toml::Table,
    canonical: &toml::Table,
    custody: &BallotCustody,
) -> Result<()> {
    let canonical_gov = sub_table(Some(canonical), "gov")?
        .ok_or_else(|| eyre!("canonical profile has no [gov] table"))?;
    copy_canonical_keys(
        validator_gov(config)?,
        canonical_gov,
        "gov",
        &REFERENDUM_SEATING_KEYS,
    )?;
    for (key, account) in custody {
        set_governance_account(config, key, account)?;
    }
    Ok(())
}

/// Copy the canonical seating keys into one validator configuration.
///
/// # Errors
/// Returns an error when the configuration has a non-table `[gov]` or `[torii.faucet]`.
pub fn apply_seating_keys(config: &mut toml::Table, canonical: &toml::Table) -> Result<()> {
    let canonical_gov = sub_table(Some(canonical), "gov")?
        .ok_or_else(|| eyre!("canonical profile has no [gov] table"))?;
    let canonical_faucet = sub_table(sub_table(Some(canonical), "torii")?, "faucet")?
        .ok_or_else(|| eyre!("canonical profile has no [torii.faucet] table"))?;
    copy_canonical_keys(
        validator_gov(config)?,
        canonical_gov,
        "gov",
        &GOV_SEATING_KEYS,
    )?;
    let faucet = match config.get_mut("torii") {
        Some(toml::Value::Table(torii)) => match torii.get_mut("faucet") {
            Some(toml::Value::Table(faucet)) => Some(faucet),
            Some(_) => return Err(eyre!("validator [torii.faucet] must be a table")),
            None => None,
        },
        Some(_) => return Err(eyre!("validator [torii] must be a table")),
        None => None,
    };
    if let Some(faucet) = faucet {
        copy_canonical_keys(
            faucet,
            canonical_faucet,
            "torii.faucet",
            &FAUCET_SEATING_KEYS,
        )?;
    }
    Ok(())
}

/// A deterministic citizenship escrow outside every published key, for fixtures of seated
/// networks (a real seating run generates a fresh one and discards its key).
#[cfg(test)]
pub fn fixture_citizenship_escrow() -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![0xE5; 32], Algorithm::Ed25519)
            .expect("fixture escrow key")
            .public_key()
            .clone(),
    )
}

/// A minimal validator configuration holding exactly the canonical seating keys, the
/// [`fixture_citizenship_escrow`] and an enabled faucet with the canonical amount, for fixtures
/// of seated networks.
#[cfg(test)]
pub fn canonical_seating_config_toml() -> String {
    let canonical: toml::Table =
        toml::from_str(CANONICAL_TAIRA_PROFILE).expect("canonical Taira profile");
    let canonical_faucet = canonical["torii"]["faucet"]
        .as_table()
        .expect("canonical faucet table");
    let mut faucet = toml::Table::new();
    faucet.insert("enabled".into(), toml::Value::Boolean(true));
    faucet.insert("amount".into(), canonical_faucet["amount"].clone());
    let mut torii = toml::Table::new();
    torii.insert("faucet".into(), toml::Value::Table(faucet));
    let mut config = toml::Table::new();
    config.insert("torii".into(), toml::Value::Table(torii));
    apply_seating_keys(&mut config, &canonical).expect("canonical seating keys");
    set_citizenship_escrow(&mut config, &fixture_citizenship_escrow()).expect("fixture escrow");
    toml::to_string(&config).expect("render seating fixture")
}

/// Deterministic ballot custody outside every published key, for fixtures of networks that are
/// founded with citizen referenda.
#[cfg(test)]
pub fn fixture_ballot_custody() -> BallotCustody {
    [(BALLOT_ESCROW_KEY, 0xE6), (SLASH_RECEIVER_KEY, 0xE7)].map(|(key, seed)| {
        let pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key");
        (key, AccountId::new(pair.public_key().clone()))
    })
}

/// [`canonical_seating_config_toml`] of a network that is founded with citizen referenda.
#[cfg(test)]
pub fn referendum_seating_config_toml() -> String {
    let canonical: toml::Table =
        toml::from_str(CANONICAL_TAIRA_PROFILE).expect("canonical Taira profile");
    let mut config: toml::Table =
        toml::from_str(&canonical_seating_config_toml()).expect("seating fixture");
    apply_referendum_profile(&mut config, &canonical, &fixture_ballot_custody())
        .expect("fixture referendum profile");
    toml::to_string(&config).expect("render referendum fixture")
}

/// The genesis instructions that seat `citizens`.
///
/// Each citizen gets `Register<Account>`, a mint of `bond + fee_float` of the citizenship asset
/// and `RegisterCitizen { owner, amount: bond }`. The citizenship escrow is registered first when
/// genesis does not register it, and `sccp_proposer`, when given, receives the genesis-only
/// `CanProposeSccpRouteGovernance` grant. Nobody receives `CanManageParliament`.
///
/// # Errors
/// Returns an error when the fee float overflows the bond.
pub fn citizen_genesis_instructions(
    citizens: &[AccountId],
    asset: &AssetDefinitionId,
    bond: &Quantity,
    fee_float: &Quantity,
    escrow: Option<&AccountId>,
    sccp_proposer: Option<&AccountId>,
) -> Result<Vec<InstructionBox>> {
    let funded = bond
        .try_add(fee_float)
        .map_err(|_| eyre!("citizenship bond plus fee float overflows"))?;
    let mut instructions: Vec<InstructionBox> = Vec::with_capacity(citizens.len() * 3 + 2);
    if let Some(escrow) = escrow {
        instructions.push(Register::account(Account::new(escrow.clone())).into());
    }
    for citizen in citizens {
        instructions.push(Register::account(Account::new(citizen.clone())).into());
        instructions.push(
            Mint::asset_quantity(funded.clone(), AssetId::new(asset.clone(), citizen.clone()))
                .into(),
        );
        instructions.push(
            RegisterCitizen {
                owner: citizen.clone(),
                amount: bond.clone(),
            }
            .into(),
        );
    }
    if let Some(proposer) = sccp_proposer {
        instructions.push(
            Grant::account_permission(CanProposeSccpRouteGovernance, proposer.clone()).into(),
        );
    }
    Ok(instructions)
}

/// Governance of one FHE policy of one Soracloud service, the only FHE scope that seating grants.
///
/// The permission names an exact service and policy, so its holder can govern no other FHE
/// material. TAIRA accepts only the public BFV test keys whatever the holder registers.
pub fn fhe_governance_permission() -> Permission {
    Permission::new(
        "CanGovernSoracloudFhe".into(),
        Json::new(SoracloudFheGovernancePermissionScopeV1 {
            schema_version: SORACLOUD_FHE_GOVERNANCE_PERMISSION_SCOPE_VERSION_V1,
            service_name: FHE_CHECK_SERVICE.parse().expect("constant service name"),
            policy_name: FHE_CHECK_POLICY.parse().expect("constant policy name"),
        }),
    )
}

/// The genesis instructions that register the ballot custody of citizen referenda, and register
/// and appoint the first member of the escrow court and the governor of the FHE check policy.
/// `known` tells which accounts genesis already registers. One account may hold both offices. The
/// instructions move no value, so they fit beside a full batch of citizens.
pub fn civic_genesis_instructions(
    custody: Option<&BallotCustody>,
    court: Option<&AccountId>,
    fhe_governor: Option<&AccountId>,
    known: impl Fn(&AccountId) -> bool,
) -> Vec<InstructionBox> {
    let accounts = custody.into_iter().flatten().map(|(_, account)| account);
    let mut registered = BTreeSet::new();
    let mut instructions: Vec<InstructionBox> = accounts
        .chain(court)
        .chain(fhe_governor)
        .filter(|account| !known(account) && registered.insert(*account))
        .map(|account| Register::account(Account::new(account.clone())).into())
        .collect();
    if let Some(court) = court {
        instructions.push(Grant::account_permission(CanResolveEscrowDispute, court.clone()).into());
    }
    if let Some(governor) = fhe_governor {
        instructions
            .push(Grant::account_permission(fhe_governance_permission(), governor.clone()).into());
    }
    instructions
}

/// The genesis instruction that creates SCCP with the Taira genesis values under `reset_nonce`
/// (`specs/sccp.md` §4.1, §4.18). It installs the parameters and nonce, creates the route
/// escrows selected by the signed foundation and initializes an empty registry.
/// Native Sumeragi consensus certificates authenticate SCCP finality.
///
/// # Errors
/// Returns an error for a zero reset nonce.
pub fn sccp_genesis_instruction(reset_nonce: [u8; 32]) -> Result<InstructionBox> {
    if reset_nonce == [0; 32] {
        return Err(eyre!("the SCCP reset nonce must be nonzero"));
    }
    Ok(InitializeSccpV1 {
        parameters: SccpParametersV1::taira_genesis(),
        reset_nonce,
    }
    .into())
}

/// Who can take part in the application polls of a new network.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplicationPolls {
    /// Every account, whatever keys the validators vote with.
    Standard,
    /// Only accounts with an ML-DSA-65 key, on a network whose validators all vote with
    /// ML-DSA-65. Genesis refuses it for any other network.
    #[value(name = "ml-dsa-65")]
    MlDsa65,
}

/// The optional features that a network has from its first block.
#[derive(Clone, Copy, Debug, Default)]
struct FoundingNeeds {
    /// The later SCCP testnet routes.
    testnets: bool,
    /// Citizen referenda.
    referenda: bool,
    /// Private payments, account signing keys and signed vault deposits.
    payments: bool,
    /// Application polls.
    polls: Option<ApplicationPolls>,
    /// The paid SCCP token registration.
    tokens: bool,
}

/// The founding runtime selection of a network with or without an SCCP operator and with the
/// features that it needs. A genesis can sign only one recipe, so every combination has its own.
///
/// # Errors
/// Refuses the later testnet routes without an operator, who alone could register them, and
/// private payments, polls or the token registration in a combination that this release does not
/// publish.
fn founding_selection(operator: bool, needs: FoundingNeeds) -> Result<Option<CustomParameter>> {
    use iroha_core::runtime::catalog;
    let FoundingNeeds {
        testnets,
        referenda,
        payments,
        polls,
        tokens,
    } = needs;
    if tokens && polls.is_none() {
        return Err(eyre!(
            "--sccp-token-registration needs --application-polls, because this release publishes no other recipe with the token registration"
        ));
    }
    if let Some(polls) = polls {
        if !operator || !testnets || !payments || referenda {
            return Err(eyre!(
                "--application-polls needs an SCCP operator, --sccp-testnets and --private-payments and excludes --citizen-referenda"
            ));
        }
        return Ok(Some(match (polls, tokens) {
            (ApplicationPolls::Standard, false) => {
                catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1()?
            }
            (ApplicationPolls::Standard, true) => {
                catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()?
            }
            (ApplicationPolls::MlDsa65, true) => {
                catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()?
            }
            (ApplicationPolls::MlDsa65, false) => {
                return Err(eyre!(
                    "--application-polls=ml-dsa-65 needs --sccp-token-registration, because this release publishes no other recipe with these polls"
                ));
            }
        }));
    }
    Ok(match (operator, testnets, referenda, payments) {
        (false, true, _, _) => {
            return Err(eyre!(
                "--sccp-testnets needs an SCCP operator (--sccp-operator-public-key)"
            ));
        }
        (_, false, _, true) | (_, _, true, true) => {
            return Err(eyre!(
                "--private-payments needs --sccp-testnets and excludes --citizen-referenda, because this release publishes no private-payments recipe with citizen referenda"
            ));
        }
        (true, true, false, true) => {
            Some(catalog::sccp_testnets_private_payments_genesis_parameter_v1()?)
        }
        (false, false, false, false) => None,
        (false, false, true, false) => Some(catalog::citizen_referenda_genesis_parameter_v1()?),
        (true, false, false, false) => Some(catalog::sccp_genesis_parameter_v1()?),
        (true, false, true, false) => Some(catalog::sccp_citizen_referenda_genesis_parameter_v1()?),
        (true, true, false, false) => Some(catalog::sccp_testnets_genesis_parameter_v1()?),
        (true, true, true, false) => {
            Some(catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1()?)
        }
    })
}

/// Check all reserved recipe names, including child and unknown markers. Keep
/// catalog ownership in Core so each new recipe is covered automatically.
fn other_founding_recipe<'a>(
    parameters: &'a Parameters,
    selected: &CustomParameter,
) -> Option<&'a CustomParameter> {
    parameters.custom().values().find(|parameter| {
        parameter.id() != selected.id()
            && iroha_core::runtime::catalog::has_foundation_form(parameter.id())
    })
}

/// Kagami generates a generic Nexus network. Apply the Taira voting and ordinary runtime
/// notices here, where the actual genesis cadence is known, before the manifest is re-signed.
fn parliament_parameters(cadence_ms: u64) -> Result<[CustomParameter; 3]> {
    use iroha_data_model::parameter::parliament_ballot::ParliamentBallotParameterErrorV1::InsufficientCapacity;

    let mut ballot: ParliamentBallotParametersV1 = json::from_str(include_str!(
        "../../../configs/soranexus/taira/parliament_ballot_v1.json"
    ))?;
    if let Err(InsufficientCapacity { .. }) = ballot.validate(cadence_ms) {
        // The public one-second budget cannot fit four concurrent attempts at the
        // template's four-second cadence. Use its larger per-block reservations.
        let template: Value = json::from_str(include_str!(
            "../../../configs/soranexus/taira/genesis.template.json"
        ))?;
        let payload = template
            .pointer("/transactions/0/parameters/custom/parliament_ballot_v1/payload")
            .ok_or_else(|| eyre!("Taira genesis template lacks its ballot budget"))?;
        ballot = json::value::from_value(payload.clone())?;
        // Slower devnets (five seconds by default) can run fewer attempts at once.
        // Keep the full voting window and refuse a cadence that cannot fit one attempt.
        while ballot.max_nonterminal_attempts
            > ParliamentBallotParametersV1::MIN_NONTERMINAL_ATTEMPTS
            && matches!(
                ballot.validate(cadence_ms),
                Err(InsufficientCapacity { .. })
            )
        {
            ballot.max_nonterminal_attempts -= 1;
        }
    }
    ballot.validate(cadence_ms)?;
    let lifecycle: ParliamentLifecycleParametersV1 = json::from_str(include_str!(
        "../../../configs/soranexus/taira/parliament_lifecycle_v1.json"
    ))?;
    let runtime: RuntimeUpgradePolicyV1 = json::from_str(include_str!(
        "../../../configs/soranexus/taira/runtime_upgrade_policy_v1.json"
    ))?;
    Ok([
        ballot.to_custom_parameter()?,
        lifecycle.to_custom_parameter()?,
        runtime.to_custom_parameter()?,
    ])
}

/// Install Parliament timing even when neither an operator nor citizen referenda are
/// requested. The manifest normalizer emits their signed `SetParameter` instructions
/// alongside any requested founding runtime selection.
///
/// The operator cannot select a runtime itself. Without the founding selection, a network
/// whose citizens cannot yet vote could never activate a route it registered.
fn seat_genesis_parameters(
    manifest: &iroha_genesis::RawGenesisTransaction,
    document: &mut Value,
    requested: Option<AccountId>,
    needs: FoundingNeeds,
) -> Result<Option<AccountId>> {
    let mut parameters = manifest.effective_parameters()?;
    let current = parameters
        .custom()
        .get(sccp_operator::parameter_id())
        .map(sccp_operator::account_id)
        .transpose()?;
    if let (Some(current), Some(requested)) = (&current, &requested)
        && current != requested
    {
        return Err(eyre!("genesis already selects a different SCCP operator"));
    }
    let operator = current.or(requested);
    let selection = founding_selection(operator.is_some(), needs)?;
    if let Some(selected) = &selection
        && let Some(other) = other_founding_recipe(&parameters, selected)
    {
        return Err(eyre!(
            "genesis already selects {}, but this seating needs {} and a genesis can sign only one founding recipe; generate the network again without it",
            other.id(),
            selected.id()
        ));
    }
    // A distinct signed value sets admission work only when a new poll opens
    // enrollment. It never changes Parliament's parameter wire format.
    let poll_stamp = if needs.polls.is_some() {
        let bits: u8 = json::from_str(include_str!(
            "../../../configs/soranexus/taira/application_poll_stamp_v1.json"
        ))?;
        if !(20..=22).contains(&bits) {
            return Err(eyre!("invalid application poll stamp difficulty"));
        }
        Some(CustomParameter::new(
            "application_poll_stamp_v1".parse()?,
            iroha_primitives::json::Json::try_new(bits)?,
        ))
    } else {
        None
    };
    let mut changed = false;
    for parameter in operator
        .as_ref()
        .map(sccp_operator::custom_parameter)
        .transpose()?
        .into_iter()
        .chain(selection)
        .chain(poll_stamp)
        .chain(parliament_parameters(
            parameters.sumeragi().block_cadence_ms().get(),
        )?)
    {
        match parameters.custom().get(parameter.id()) {
            Some(current) if current == &parameter => {}
            Some(_) => {
                return Err(eyre!(
                    "genesis already sets a different value for {}",
                    parameter.id()
                ));
            }
            None => {
                parameters.set_parameter(Parameter::Custom(parameter));
                changed = true;
            }
        }
    }
    if changed {
        let slot = document
            .get_mut("transactions")
            .and_then(Value::as_array_mut)
            .and_then(|transactions| {
                transactions
                    .iter_mut()
                    .find_map(|tx| tx.get_mut("parameters").filter(|v| !v.is_null()))
            })
            .ok_or_else(|| eyre!("generated Taira genesis lacks structured chain parameters"))?;
        *slot = json::to_value(&parameters)?;
    }
    Ok(operator)
}

/// Draw a fresh SCCP reset nonce from the OS CSPRNG, so every reset has a new identity (§4.18).
///
/// # Errors
/// Returns an error when the OS CSPRNG fails.
pub fn fresh_sccp_reset_nonce() -> Result<[u8; 32]> {
    use rand::rand_core::TryRng as _;
    let mut nonce = [0_u8; 32];
    rand::rngs::SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|error| eyre!("OS CSPRNG failed: {error}"))?;
    Ok(nonce)
}

/// Append one instruction-only transaction to a raw genesis manifest JSON document.
///
/// # Errors
/// Returns an error when the document has no transaction array.
pub fn append_genesis_transaction(
    manifest: &mut Value,
    instructions: &[InstructionBox],
) -> Result<()> {
    let transactions = manifest
        .as_object_mut()
        .and_then(|object| object.get_mut("transactions"))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| eyre!("genesis manifest has no transaction array"))?;
    let mut transaction = Map::new();
    transaction.insert(
        "instructions".into(),
        iroha_genesis::genesis_instructions_json::instructions_to_value(instructions),
    );
    transaction.insert("ivm_triggers".into(), Value::Array(Vec::new()));
    transaction.insert("topology".into(), Value::Array(Vec::new()));
    transactions.push(Value::Object(transaction));
    Ok(())
}

/// Render a citizen's client configuration from the network's generated client config.
///
/// The account signs with `private_key_file` (the citizen's owner-only key file next to the
/// rendered config), never with an inline key, and the network identity always comes from
/// `network_id_file`, the absolute path of the `genesis.expected_hash` that re-signing the
/// seated genesis rewrites; an inline template `network_id` would be stale after re-signing.
///
/// # Errors
/// Returns an error when the template has no `[account]` table.
pub fn citizen_client_config(
    template: &toml::Table,
    public_key: &iroha_crypto::PublicKey,
    private_key_file: &str,
    network_id_file: &Path,
) -> Result<String> {
    let mut config = template.clone();
    config.remove("network_id");
    config.insert(
        "network_id_file".into(),
        toml::Value::String(network_id_file.display().to_string()),
    );
    let account = config
        .get_mut("account")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| eyre!("client config template has no [account] table"))?;
    account.remove("private_key");
    account.insert(
        "public_key".into(),
        toml::Value::String(public_key.to_string()),
    );
    account.insert(
        "private_key_file".into(),
        toml::Value::String(private_key_file.to_owned()),
    );
    toml::to_string(&config).wrap_err("cannot render citizen client config")
}

/// One genesis citizen in the public manifest.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct CitizenEntryV1 {
    /// Zero-based citizen index.
    pub(crate) index: u32,
    /// Canonical citizen account.
    pub(crate) account_id: String,
    /// Citizen public key.
    pub(crate) public_key: String,
    /// Owner-only private-key file, relative to the citizen directory.
    pub(crate) private_key_file: String,
    /// Owner-only client configuration, relative to the citizen directory.
    pub(crate) client_config_file: Option<String>,
}

/// Public manifest of one seating run; holds no secret.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct CitizenManifestV1 {
    /// Exact schema.
    pub(crate) schema: String,
    /// Chain identifier of the seated network.
    pub(crate) chain: String,
    /// Citizenship bond asset.
    pub(crate) citizenship_asset_id: String,
    /// Bond registered for every citizen.
    pub(crate) citizenship_bond_amount: String,
    /// Fresh citizenship escrow whose key was discarded; every validator config names it.
    pub(crate) citizenship_escrow_account: String,
    /// Fee float minted to every citizen on top of its bond.
    pub(crate) fee_float: String,
    /// Holder of the genesis `CanProposeSccpRouteGovernance` grant, if any.
    pub(crate) sccp_proposer: Option<String>,
    /// Account selected by the genesis custom parameter `sccp_test_network_operator`, if any.
    pub(crate) sccp_operator: Option<String>,
    /// The genesis citizens in index order.
    pub(crate) citizens: Vec<CitizenEntryV1>,
}

/// Seat the SORA Parliament in a freshly generated Kagami Taira network.
#[derive(clap::Args, Debug)]
pub struct SeatParliament {
    /// Freshly generated, not yet deployed Kagami Taira network (owner-only directory).
    #[arg(long, value_name = "DIR")]
    pub localnet_dir: PathBuf,
    /// Number of genesis citizens `C`.
    #[arg(long, default_value_t = DEFAULT_GENESIS_CITIZENS, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_GENESIS_CITIZENS)))]
    pub citizens: u32,
    /// XOR fee float minted to every citizen on top of its bond.
    #[arg(long, default_value = DEFAULT_FEE_FLOAT_XOR)]
    pub fee_float: Quantity,
    /// Grant the genesis-only `CanProposeSccpRouteGovernance` to the registered account of this
    /// public key (the reset operator's proposing account). Off unless given.
    #[arg(long, value_name = "PUBLIC_KEY", value_parser = parse_public_key)]
    pub sccp_proposer_public_key: Option<iroha_crypto::PublicKey>,
    /// Test networks only: set the genesis custom parameter `sccp_test_network_operator` to the
    /// account of this public key, whose `iroha sccp governance propose` is then enacted at once
    /// without the Parliament (`specs/sccp.md` §4.14.8). Genesis registers the account, unfunded,
    /// if it does not exist yet. The generated manifest's operator selection is preserved when
    /// omitted. New networks have no operator by default.
    #[arg(long, value_name = "PUBLIC_KEY", value_parser = parse_public_key)]
    pub sccp_operator_public_key: Option<iroha_crypto::PublicKey>,
    /// Found the network with the later SCCP testnet routes, Solana testnet and Ethereum
    /// Sepolia: their light-client verifiers and the escrows of the routes, which no later change
    /// can add (`specs/sccp.md` §2.3). Needs an SCCP operator. Off unless given.
    #[arg(long)]
    pub sccp_testnets: bool,
    /// Found the network with private payments (Ironwood), account signing keys and signed vault
    /// deposits: a contract can read the transfer that its caller signed together with the call,
    /// once. No later change adds private payments to a network with an SCCP operator, and the
    /// other two would need a governed runtime change set. A holder of `CanEnactGovernance`
    /// creates each payment pool after the founding. Needs `--sccp-testnets` and excludes
    /// `--citizen-referenda`. Off unless given.
    #[arg(long)]
    pub private_payments: bool,
    /// Enable native, non-binding anonymous application ballots from genesis.
    /// Requires private payments and the later testnet bridges. Leaves
    /// Parliament attempts and citizen referenda unselected. Without a value every
    /// account can vote. `--application-polls=ml-dsa-65` is for a network whose
    /// validators all vote with ML-DSA-65: only accounts with such a key can vote.
    /// It needs `--sccp-token-registration`.
    #[arg(long, value_enum, num_args = 0..=1, require_equals = true, default_missing_value = "standard", requires_all = ["sccp_testnets", "private_payments"], conflicts_with = "citizen_referenda")]
    pub application_polls: Option<ApplicationPolls>,
    /// Let any account register a token with SCCP from the first block, for ten XOR and the
    /// transaction fee (`specs/sccp.md` §2.3.1). A registration names an asset and adds no
    /// destination. Needs `--application-polls`. Without it the network would need a governed runtime
    /// change set. Off unless given.
    #[arg(long, requires = "application_polls")]
    pub sccp_token_registration: bool,
    /// Found the network with public referenda that its citizens create and vote in. Selects the
    /// founding recipe with citizen referenda (with SCCP too when the network has an SCCP
    /// operator), copies the canonical voting rules into every validator config, and points
    /// `gov.bond_escrow_account` and `gov.slash_receiver_account` at fresh accounts whose keys
    /// are discarded. Off unless given.
    #[arg(long)]
    pub citizen_referenda: bool,
    /// Grant `CanResolveEscrowDispute` to the account of this public key, which then rules on
    /// disputed marketplace escrows. Only a holder can grant the permission to others, so a
    /// network founded without one has no court. Genesis registers the account, unfunded, if it
    /// does not exist yet. Off unless given.
    #[arg(long, value_name = "PUBLIC_KEY", value_parser = parse_public_key)]
    pub escrow_court_public_key: Option<iroha_crypto::PublicKey>,
    /// Grant `CanGovernSoracloudFhe` to the account of this public key for exactly the service
    /// `taira_fhe_check` and the policy `taira_bfv_exact_lift`. Its holder registers, rotates and
    /// revokes that policy once the service is deployed. Only a holder can grant the permission to
    /// others, so a network founded without one can never run an FHE job. Genesis registers the
    /// account, unfunded, if it does not exist yet. Off unless given.
    #[arg(long, value_name = "PUBLIC_KEY", value_parser = parse_public_key)]
    pub fhe_governor_public_key: Option<iroha_crypto::PublicKey>,
    /// Fresh owner-only directory for the citizen keys; defaults to
    /// `<localnet-dir>/runtime/taira-parliament-citizens`.
    #[arg(long, value_name = "DIR")]
    pub citizen_dir: Option<PathBuf>,
}

#[cfg(unix)]
fn require_owner_only_directory(path: &Path, label: &str) -> Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let metadata = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("cannot inspect {label} `{}`", path.display()))?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(eyre!(
            "{label} `{}` must be an owner-only directory",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn require_owner_only_directory(_path: &Path, _label: &str) -> Result<()> {
    Err(eyre!("Parliament seating requires Unix owner-only custody"))
}

#[cfg(unix)]
fn create_owner_only_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .wrap_err_with(|| {
            format!(
                "citizen directory `{}` must not exist before seating",
                path.display()
            )
        })
}

#[cfg(not(unix))]
fn create_owner_only_directory(_path: &Path) -> Result<()> {
    Err(eyre!("Parliament seating requires Unix owner-only custody"))
}

#[cfg(unix)]
fn write_new_owner_only(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .wrap_err_with(|| format!("cannot create fresh owner-only `{}`", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn write_new_owner_only(_path: &Path, _bytes: &[u8]) -> Result<()> {
    Err(eyre!("Parliament seating requires Unix owner-only custody"))
}

/// Atomically replace an owner-only file in its directory.
#[cfg(unix)]
fn replace_owner_only(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let parent = path
        .parent()
        .ok_or_else(|| eyre!("`{}` has no parent directory", path.display()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|error| eyre!("cannot replace `{}`: {}", path.display(), error.error))?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn replace_owner_only(_path: &Path, _bytes: &[u8]) -> Result<()> {
    Err(eyre!("Parliament seating requires Unix owner-only custody"))
}

fn parse_public_key(value: &str) -> Result<iroha_crypto::PublicKey, String> {
    let key = value
        .parse::<iroha_crypto::PublicKey>()
        .map_err(|_| "must be a canonical public key".to_owned())?;
    if key.to_string() != value {
        return Err(format!("must use canonical form `{key}`"));
    }
    Ok(key)
}

fn parse_account(literal: &str, label: &str) -> Result<AccountId> {
    let account = AccountId::parse_encoded(literal)
        .map_err(|error| eyre!("{label} is not a canonical account: {error}"))?;
    if account.to_string() != literal {
        return Err(eyre!("{label} must use canonical form `{account}`"));
    }
    Ok(account)
}

impl SeatParliament {
    const fn founding_needs(&self) -> FoundingNeeds {
        FoundingNeeds {
            testnets: self.sccp_testnets,
            referenda: self.citizen_referenda,
            payments: self.private_payments,
            polls: self.application_polls,
            tokens: self.sccp_token_registration,
        }
    }

    /// Seat the Parliament and write the JSON report to `writer`.
    ///
    /// # Errors
    /// Refuses a network that is already seated, whose genesis lacks the citizenship asset, or
    /// whose seated profile fails any §4.14.5 requirement.
    pub fn run_with_writer(&self, writer: &mut impl std::io::Write) -> Result<()> {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
        require_owner_only_directory(&self.localnet_dir, "generated network")?;
        let citizen_dir = self
            .citizen_dir
            .clone()
            .unwrap_or_else(|| self.localnet_dir.join(CITIZEN_DIRECTORY));
        let genesis_path = self.localnet_dir.join("genesis.json");
        let genesis_bytes = read_bounded(&genesis_path, "genesis manifest")?;
        let manifest: iroha_genesis::RawGenesisTransaction = json::from_slice(&genesis_bytes)
            .wrap_err("generated genesis.json is not a raw genesis manifest")?;
        if manifest.chain_id().to_string() != TAIRA_CHAIN_ID {
            return Err(eyre!("generated network is not the canonical Taira chain"));
        }
        if manifest
            .instructions()
            .any(|instruction| instruction.as_any().is::<RegisterCitizen>())
        {
            return Err(eyre!(
                "generated genesis already registers citizens; regenerate the network before seating"
            ));
        }
        let canonical: toml::Table =
            toml::from_str(CANONICAL_TAIRA_PROFILE).wrap_err("canonical Taira profile")?;
        // A fresh citizenship escrow whose key is dropped here, never written: core moves
        // citizenship bonds into and out of it without the escrow's signature, so no one can
        // drain them. Kagami's default escrow is the published sample governance key.
        let escrow = keyless_account("citizenship escrow")?;
        // Ballot stakes need the same protection once citizens can vote.
        let ballot_custody = self
            .citizen_referenda
            .then(|| -> Result<BallotCustody> {
                Ok([
                    (BALLOT_ESCROW_KEY, keyless_account("ballot escrow")?),
                    (SLASH_RECEIVER_KEY, keyless_account("slash receiver")?),
                ])
            })
            .transpose()?;
        let mut rendered = Vec::new();
        let mut outbound_seats = Vec::new();
        let mut profile: Option<SeatingProfile> = None;
        for path in peer_configs(&self.localnet_dir)? {
            let text = String::from_utf8(read_bounded(&path, "validator config")?)
                .map_err(|_| eyre!("validator config `{}` is not UTF-8", path.display()))?;
            let mut config: toml::Table = toml::from_str(&text)
                .wrap_err_with(|| format!("validator config `{}`", path.display()))?;
            apply_seating_keys(&mut config, &canonical)?;
            set_citizenship_escrow(&mut config, &escrow)?;
            if let Some(custody) = &ballot_custody {
                apply_referendum_profile(&mut config, &canonical, custody)?;
            }
            let seated = SeatingProfile::from_config(&config)?;
            if profile.as_ref().is_some_and(|shared| *shared != seated) {
                return Err(eyre!(
                    "validator `{}` does not share the network's faucet policy",
                    path.display()
                ));
            }
            profile = Some(seated);
            outbound_seats.extend(outbound_seat(&path, &config)?);
            rendered.push((path, toml::to_string(&config)?));
        }
        let profile = profile.ok_or_else(|| eyre!("generated network has no validator config"))?;
        refuse_unseated(&profile, u64::from(self.citizens))?;
        let census = genesis_citizen_census(manifest.instructions(), profile.citizenship_bond());
        if census.parliament_manager_grants != 0 {
            return Err(eyre!(
                "generated genesis grants CanManageParliament; SCCP attempts need no clerk"
            ));
        }
        let asset = AssetDefinitionId::parse_address_literal(&profile.citizenship_asset_id)
            .map_err(|_| eyre!("citizenship asset is not a canonical asset definition"))?;
        if !census.registered_asset_definitions.contains(&asset) {
            return Err(eyre!(
                "generated genesis does not register the citizenship asset {asset}"
            ));
        }
        if census.registered_accounts.contains(&escrow) {
            return Err(eyre!(
                "the generated citizenship escrow collides with a genesis account"
            ));
        }
        let sccp_proposer = self
            .sccp_proposer_public_key
            .as_ref()
            .map(|key| AccountId::new(key.clone()));
        if let Some(proposer) = &sccp_proposer
            && !census.registered_accounts.contains(proposer)
        {
            return Err(eyre!(
                "SCCP proposer {proposer} is not registered by the generated genesis"
            ));
        }
        let escrow_court = self
            .escrow_court_public_key
            .as_ref()
            .map(|key| AccountId::new(key.clone()));
        if let Some(court) = &escrow_court
            && published_accounts().contains(court)
        {
            return Err(eyre!(
                "escrow court {court} is controlled by a key published in this repository, so anyone could rule on disputes"
            ));
        }
        let fhe_governor = self
            .fhe_governor_public_key
            .as_ref()
            .map(|key| AccountId::new(key.clone()));
        if let Some(governor) = &fhe_governor
            && published_accounts().contains(governor)
        {
            return Err(eyre!(
                "FHE governor {governor} is controlled by a key published in this repository, so anyone could replace or revoke the FHE policy"
            ));
        }
        let mut document: Value = json::from_slice(&genesis_bytes)?;
        let sccp_operator = seat_genesis_parameters(
            &manifest,
            &mut document,
            self.sccp_operator_public_key
                .as_ref()
                .map(|key| AccountId::new(key.clone())),
            self.founding_needs(),
        )?;
        let new_operator = sccp_operator
            .as_ref()
            .filter(|operator| !census.registered_accounts.contains(*operator));
        if let Some(operator) = new_operator
            && self.sccp_operator_public_key.is_none()
        {
            return Err(eyre!(
                "SCCP operator {operator} is not registered by the generated genesis"
            ));
        }
        let keys = (0..self.citizens)
            .map(|_| {
                KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
                    .map_err(|_| eyre!("citizen key generation failed"))
            })
            .collect::<Result<Vec<_>>>()?;
        let accounts = keys
            .iter()
            .map(|key| AccountId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        if accounts.iter().any(|account| {
            census.registered_accounts.contains(account)
                || *account == escrow
                || Some(account) == sccp_operator.as_ref()
                || Some(account) == escrow_court.as_ref()
                || Some(account) == fhe_governor.as_ref()
        }) {
            return Err(eyre!("a generated citizen collides with a genesis account"));
        }
        let batches = accounts.chunks(CITIZENS_PER_TRANSACTION);
        let batch_count = batches.len();
        for (index, batch) in batches.enumerate() {
            let mut instructions = citizen_genesis_instructions(
                batch,
                &asset,
                profile.citizenship_bond(),
                &self.fee_float,
                (index == 0).then_some(&escrow),
                sccp_proposer.as_ref().filter(|_| index + 1 == batch_count),
            )?;
            // Only its owner holds the operator's key, so nothing else in genesis creates the
            // account. The bootstrap proof limits leave no room to fund it here as well.
            if index == 0
                && let Some(operator) = new_operator
            {
                instructions.push(Register::account(Account::new(operator.clone())).into());
            }
            if index == 0 {
                instructions.extend(civic_genesis_instructions(
                    ballot_custody.as_ref(),
                    escrow_court.as_ref(),
                    fhe_governor.as_ref(),
                    |account| {
                        census.registered_accounts.contains(account)
                            || new_operator == Some(account)
                    },
                ));
            }
            append_genesis_transaction(&mut document, &instructions)?;
        }
        if !manifest
            .instructions()
            .any(|instruction| instruction.as_any().is::<InitializeSccpV1>())
        {
            append_genesis_transaction(
                &mut document,
                &[sccp_genesis_instruction(fresh_sccp_reset_nonce()?)?],
            )?;
        }
        let mut genesis_json = json::to_json_pretty(&document)?;
        genesis_json.push('\n');
        let reparsed: iroha_genesis::RawGenesisTransaction = json::from_str(&genesis_json)
            .wrap_err("seated genesis manifest does not round-trip")?;
        require_seated_genesis(&profile, reparsed.instructions())?;
        require_referendum_founding(&profile, &reparsed)?;
        // Count the actual signing inputs, including generated metadata and SCCP,
        // before publishing any citizen keys or replacing the original files.
        // The next step signs this genesis, so its SCCP seats must fit the folders by now.
        require_outbound_seats(&reparsed, &outbound_seats, rendered.len())?;
        reparsed
            .parse()
            .wrap_err("validate seated genesis batches")?;

        let client_template = match fs::symlink_metadata(self.localnet_dir.join("client.toml")) {
            Ok(_) => Some(
                toml::from_str::<toml::Table>(
                    &String::from_utf8(read_bounded(
                        &self.localnet_dir.join("client.toml"),
                        "client config",
                    )?)
                    .map_err(|_| eyre!("generated client config is not UTF-8"))?,
                )
                .wrap_err("generated client config is not TOML")?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        // Re-signing the seated genesis rewrites this file with the new network identity.
        let network_id_file = fs::canonicalize(&self.localnet_dir)
            .wrap_err("cannot resolve the generated network directory")?
            .join(GENESIS_EXPECTED_HASH_FILE);
        // Capture the exact prior trust root before the first seating output write. The signer
        // subsequently checks its file custody, held inode, and bytes before any publication.
        let prior_network_id = read_prior_network_identity(&network_id_file)?;
        if let Some(parent) = citizen_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        create_owner_only_directory(&citizen_dir)?;
        let mut entries = Vec::with_capacity(keys.len());
        for (index, (key, account)) in keys.iter().zip(&accounts).enumerate() {
            let index = u32::try_from(index).expect("bounded citizen count");
            let private_key_file = format!("citizen-{index:02}.private_key");
            let encoded = Zeroizing::new(
                ExposedPrivateKey(key.private_key().clone())
                    .try_to_multihash_string()
                    .map_err(|_| eyre!("cannot encode citizen private key"))?,
            );
            let mut line = Zeroizing::new(encoded.as_bytes().to_vec());
            line.push(b'\n');
            write_new_owner_only(&citizen_dir.join(&private_key_file), &line)?;
            let client_config_file = match &client_template {
                Some(template) => {
                    let name = format!("citizen-{index:02}.client.toml");
                    let rendered = citizen_client_config(
                        template,
                        key.public_key(),
                        &private_key_file,
                        &network_id_file,
                    )?;
                    write_new_owner_only(&citizen_dir.join(&name), rendered.as_bytes())?;
                    Some(name)
                }
                None => None,
            };
            entries.push(CitizenEntryV1 {
                index,
                account_id: account.to_string(),
                public_key: key.public_key().to_string(),
                private_key_file,
                client_config_file,
            });
        }
        let escrow_literal = escrow.to_string();
        let citizen_manifest = CitizenManifestV1 {
            schema: CITIZEN_MANIFEST_SCHEMA_V1.to_owned(),
            chain: TAIRA_CHAIN_ID.to_owned(),
            citizenship_asset_id: asset.to_string(),
            citizenship_bond_amount: profile.citizenship_bond().to_string(),
            citizenship_escrow_account: escrow_literal.clone(),
            fee_float: self.fee_float.to_string(),
            sccp_proposer: sccp_proposer.as_ref().map(ToString::to_string),
            sccp_operator: sccp_operator.as_ref().map(ToString::to_string),
            citizens: entries,
        };
        let mut manifest_bytes = json::to_json_pretty(&citizen_manifest)?.into_bytes();
        manifest_bytes.push(b'\n');
        write_new_owner_only(&citizen_dir.join(CITIZEN_MANIFEST_FILE), &manifest_bytes)?;
        for (path, text) in &rendered {
            replace_owner_only(path, text.as_bytes())?;
        }
        replace_owner_only(&genesis_path, genesis_json.as_bytes())?;

        let mut report = Map::new();
        report.insert("schema".into(), Value::from(SEAT_REPORT_SCHEMA_V1));
        report.insert("citizens".into(), Value::from(u64::from(self.citizens)));
        report.insert(
            "citizenship_bond_amount".into(),
            Value::from(profile.citizenship_bond().to_string()),
        );
        report.insert("fee_float".into(), Value::from(self.fee_float.to_string()));
        report.insert(
            "citizen_dir".into(),
            Value::from(citizen_dir.display().to_string()),
        );
        report.insert(
            "citizenship_escrow_account".into(),
            Value::from(escrow_literal),
        );
        report.insert(
            "sccp_proposer".into(),
            sccp_proposer.map_or(Value::Null, |proposer| Value::from(proposer.to_string())),
        );
        let has_operator = sccp_operator.is_some();
        report.insert(
            "sccp_operator".into(),
            sccp_operator.map_or(Value::Null, |operator| Value::from(operator.to_string())),
        );
        // Facts of the optional features. The citizen manifest keeps its fixed fields.
        if let Some(custody) = &ballot_custody {
            for (key, account) in custody {
                report.insert((*key).into(), Value::from(account.to_string()));
            }
        }
        if (ballot_custody.is_some() || self.sccp_testnets)
            && let Some(selection) = founding_selection(has_operator, self.founding_needs())?
        {
            report.insert(
                "founding_recipe".into(),
                Value::from(selection.id().to_string()),
            );
        }
        if let Some(court) = &escrow_court {
            report.insert("escrow_court".into(), Value::from(court.to_string()));
        }
        if let Some(governor) = &fhe_governor {
            report.insert("fhe_governor".into(), Value::from(governor.to_string()));
            report.insert("fhe_service".into(), Value::from(FHE_CHECK_SERVICE));
            report.insert("fhe_policy".into(), Value::from(FHE_CHECK_POLICY));
        }
        report.insert(
            "previous_network_id".into(),
            Value::from(prior_network_id.to_string()),
        );
        report.insert(
            "next".into(),
            Value::from(resign_instructions(prior_network_id)),
        );
        writeln!(writer, "{}", json::to_json(&Value::Object(report))?)?;
        Ok(())
    }
}

impl Run for SeatParliament {
    fn run<C: RunContext>(self, _context: &mut C) -> Result<()> {
        self.run_with_writer(&mut std::io::stdout().lock())
    }
}

#[cfg(test)]
#[path = "taira_parliament_seating_tests.rs"]
mod tests;
