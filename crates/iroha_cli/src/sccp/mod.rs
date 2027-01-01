//! `iroha sccp`: SCCP v1 reads, outbound transfers and proofs (`specs/sccp.md` §6, §7.1, §8).
//!
//! Reads come from one Taira peer's public API and are untrusted: proof bundles are verified by
//! the destination (and by the wallet flows) before use. `send` records an outbound transfer
//! from the configured account after checking the route (§7.1 steps 1–2), then finds the
//! committed record by the revision's nonce (the `message_id` depends on the nonce and deadline
//! assigned at execution) and prints it. `status` shows the status union of any message id and
//! `recent` the newest records.
//!
//! `register-token --asset <ID>` registers a global-balance asset definition for 10 XOR
//! from the signer, in addition to the transaction fee. Use
//! `--emit-instructions` to inspect the unsigned instruction. `token --asset <ID>` reads its
//! registration. The separate `routes` command shows which deployments are active.
//!
//! `finalize`, `committee-sync` and `deploy` act on every destination: the Solidity deployments
//! (Ethereum and BSC over JSON-RPC, signed with an owner-only secp256k1 key file) and the TON
//! minter (over ADNL liteservers, sent from the user's `v5r1` wallet with an owner-only Ed25519
//! key file). They read the deployment's committee state, verify Taira's bundle or rotation chain
//! locally and submit the destination call. `deploy` additionally requires an independently
//! selected signed genesis, verifier key/hash and manifest, plus `--at-height`, a complete
//! `--world-snapshot` and its independently selected `--world-schema-hash`. Contiguous native
//! certificates authenticate that cut; exact World preimages authenticate the deployment pin.
//! `export-cut` saves such a cut from a peer for an account with `CanReadCertifiedOriginals`.
//! This does not bypass Parliament registration or the separately enforced launch gates.
//!
//! `claim`, `light-client advance` and `light-client bootstrap build` build Ethereum, BSC and TON light-client evidence
//! from the source chain's public RPC (for Ethereum also a beacon light-client API, for TON ADNL
//! liteservers) through the shared
//! `iroha_sccp_rpc::builders::SourceChainBuilder` entry points. `claim` lets the builder pick the
//! proof's anchor from Taira's light client (§4.13.5), verifies the evidence locally against it
//! and submits any `Backfill` advances the anchor needs first. `--self-claim` retains one
//! recipient transaction with optional bare registration and bounded, locally verified
//! catch-up/backfill prerequisites; paid relayers submit backfills separately.
//! `light-client advance` steps a light client that is far behind; run it until it has caught up.
//!
//! Native validator keys follow the consensus key lifecycle; SCCP has no separate bridge keys.

mod administration;
mod deployment;
mod evidence;
mod evm;
mod fast_pause;
mod finalization;
mod flows;
mod governance;
mod light_client;
mod monitor;
mod native_receipt;
mod origin;
mod recipient_claim;
mod reconcile;
mod record;
mod recovery;
mod solana;
mod ton;
mod ton_history;
mod ton_state;
mod transfers;
mod world_cut;

use eyre::{Result, WrapErr as _, eyre};
use iroha::{
    blocking::Client as BlockingClient,
    client::sccp::{SccpDirection, SccpFinalityAt, SccpProofHeightV1},
    data_model::{
        asset::AssetDefinitionId,
        bridge::SccpNetworkV1,
        isi::{
            InstructionBox,
            sccp::{RecordSccpMessage, RegisterSccpTokenV1},
        },
        parameter::Parameters,
        prelude::FindParameters,
        sccp::{
            light_client::{SccpLcCheckpointV1, SccpLcConsensusSetV1, SccpLightClientV1},
            params::SCCP_DEFAULT_INCLUSION_MARGIN_MS_V1,
            registry::SccpRouteActivationV1,
        },
    },
};
use iroha_primitives::numeric::Numeric;
use iroha_sccp::light_client::profile::SccpLcProfileCatalogV1;
use iroha_sccp_rpc::builders::{
    BuildError, LightClientReplayV1, SourceChainBuilder, SourceEventRefV1, SourceEvidenceV1,
    TairaLightClientView,
};
use iroha_sccp_wallet::journal::SccpEvidenceItemV1;

use crate::{Run, RunContext};

/// Original anchor lookup selector.
#[derive(clap::Args, Debug)]
pub struct AnchorArgs {
    /// Nonzero committed Taira height; the open chunk needs no witness path.
    pub height: std::num::NonZeroU64,
}

/// `iroha sccp` subcommands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Show the Taira identity, SCCP parameters and native finality metadata.
    Info,
    /// List the routes with their revisions, escrows and liabilities.
    Routes,
    /// Register an existing asset definition with SCCP for 10 XOR plus the transaction fee.
    ///
    /// Any account may register a token with global balances. The signer pays the 10 XOR
    /// even when a sponsor pays the transaction fee. Check `iroha sccp token --asset <ID>`
    /// first. Bridge activation is separate. Check active deployments with `iroha sccp routes`.
    /// Use `iroha --emit-instructions sccp register-token --asset <ID>` to inspect the instruction
    /// or `iroha --fee-payer authority sccp register-token --asset <ID>` to submit it.
    RegisterToken(TokenArgs),
    /// Show who registered an asset with SCCP and at which block.
    Token(TokenArgs),
    /// Inspect holds, prove a forged mint or prepare a rotation proof or voluntary contribution.
    #[command(subcommand)]
    Reconcile(reconcile::Command),
    /// Inspect standing pause panels, retained rounds and current eligibility availability.
    #[command(subcommand)]
    FastPause(fast_pause::Command),
    /// Build, submit and inspect original-root forgery evidence.
    #[command(subcommand)]
    Evidence(evidence::Command),
    /// Compare bounded pinned destination observations and build original-root evidence.
    Monitor(monitor::Args),
    /// Record an outbound transfer from the configured account and print its record.
    Send(SendArgs),
    /// Burn destination tokens for a canonical Taira recipient.
    Burn(transfers::BurnArgs),
    /// Retry an admitted inbound settlement.
    Settle(transfers::SettleArgs),
    /// Permanently void an expired or frozen outbound message.
    Void(transfers::VoidArgs),
    /// Prove a destination void or retry its Taira refund.
    Refund(transfers::RefundArgs),
    /// Fund an existing TON recovery operation without replaying the original transfer.
    TonRetry(recovery::Args),
    /// Show the status of one message id (outbound, inbound or unknown).
    Status(MessageArgs),
    /// List the newest outbound or inbound records.
    Recent(RecentArgs),
    /// Fetch the native certificate proof bundle of one outbound message.
    Proof(ProofArgs),
    /// Show a committee generation (the current one by default).
    Committee(CommitteeArgs),
    /// Fetch an original native finality certificate at a height or the durable tip.
    Finality(FinalityArgs),
    /// Fetch the catch-up rotation chain from a generation.
    Rotations(RotationsArgs),
    /// Save the current certified World cut that the authenticated commands take as input.
    ExportCut(world_cut::Args),
    /// Apply a certified destination control.
    #[command(subcommand)]
    Control(administration::ControlCommand),
    /// Verify a registered deployment against the independently authenticated route.
    #[command(subcommand)]
    Deployment(administration::DeploymentCommand),
    /// Mint a certified outbound message on its EVM or TON destination.
    Finalize(FinalizeArgs),
    /// Advance an EVM or TON committee by at most sixteen generations; rerun after confirmation.
    CommitteeSync(CommitteeSyncArgs),
    /// SCCP proposals to the SORA Parliament.
    #[command(subcommand)]
    Governance(governance::Command),
    /// Deploy an EVM or TON destination pinned to a Taira generation and print its
    /// `RegisterRoute`.
    Deploy(DeployArgs),
    /// Prove an Ethereum or BSC (`transferToTaira`) or TON (`sccp_burn_to_taira`) burn on
    /// Taira and settle it, submitting the `Backfill` advances an aged burn needs first.
    Claim(ClaimArgs),
    /// Advance Taira's Ethereum, BSC or TON light client toward the latest finality, one
    /// bounded step per run.
    #[command(subcommand)]
    LightClient(light_client::Command),
    /// Build the Parliament `ActivateLightClientProfile` action of a profile version compiled
    /// into this release.
    LcProfile(LcProfileArgs),
}

/// The same canonical asset ID identifies both a registration and its public record.
#[derive(clap::Args, Debug)]
pub struct TokenArgs {
    /// Base58 asset definition ID on Taira. Symbols and aliases are invalid.
    #[arg(long, value_name = "ID")]
    asset: AssetDefinitionId,
}

impl TokenArgs {
    fn registration(self) -> InstructionBox {
        InstructionBox::from(RegisterSccpTokenV1 {
            asset_definition: self.asset,
        })
    }
}

/// Arguments of `iroha sccp claim`.
#[derive(clap::Args, Debug)]
pub struct ClaimArgs {
    /// Durable transfer identity and exact-byte recovery choice.
    #[command(flatten)]
    flow: flows::FlowArgs,
    /// Original authority and complete certified World snapshot for the source route.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Source network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `solana-mainnet`).
    #[arg(long)]
    pub network: String,
    /// Burn transaction: EVM `transferToTaira` tx hash, or TON `<lt>:<hash>` of the minter
    /// transaction that emitted `sccp_transfer_to_taira`. Solana: the address of the burn's
    /// record, which `burn` prints.
    #[arg(long)]
    pub tx_hash: String,
    /// Position of the burn's `SccpTransferToTaira` log among the logs of an EVM transaction
    /// that has more than one.
    #[arg(long)]
    pub log_index: Option<u32>,
    /// Comma-separated source endpoints (EVM) or liteservers (TON); omit for the configured list.
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Comma-separated Beacon API endpoints (Ethereum); omit for the configured list.
    #[arg(long)]
    pub beacon_url: Option<String>,
    /// Submit one recipient-owned exempt bundle, including all proof prerequisites.
    #[arg(long)]
    pub self_claim: bool,
    /// Include bare registration of the configured recipient before its first claim.
    #[arg(long, requires = "self_claim")]
    pub register_self: bool,
    /// Maximum catch-up and backfill instructions in one self-claim; larger catch-up needs a keeper.
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u16).range(1..=64))]
    pub max_advances: u16,
}

/// Arguments of `iroha sccp light-client advance`.
#[derive(clap::Args, Debug)]
pub struct LcAdvanceArgs {
    /// Source network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `solana-mainnet`).
    #[arg(long)]
    pub network: String,
    /// Comma-separated source endpoints (EVM) or liteservers (TON); omit for the configured list.
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Comma-separated Beacon API endpoints (Ethereum); omit for the configured list.
    #[arg(long)]
    pub beacon_url: Option<String>,
}

/// Arguments of `iroha sccp light-client bootstrap build`.
#[derive(clap::Args, Debug)]
pub struct LcBootstrapArgs {
    /// Source network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `solana-mainnet`).
    #[arg(long)]
    pub network: String,
    /// Comma-separated source endpoints (EVM) or liteservers (TON); omit for the configured list.
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Comma-separated Beacon API endpoints (Ethereum); omit for the configured list.
    #[arg(long)]
    pub beacon_url: Option<String>,
    /// Re-initialize a frozen or aged light client instead of installing a first one.
    #[arg(long)]
    pub reinitialize: bool,
}

/// Arguments of `iroha sccp lc-profile`.
#[derive(clap::Args, Debug)]
pub struct LcProfileArgs {
    /// Source network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `solana-mainnet`).
    #[arg(long)]
    pub network: String,
    /// Compiled profile version to activate (default: the newest compiled version).
    #[arg(long)]
    pub version: Option<u32>,
}

/// Arguments of `iroha sccp deploy`.
#[derive(clap::Args, Debug)]
pub struct DeployArgs {
    /// Durable deployment identity and exact original-byte recovery policy.
    #[command(flatten)]
    flow: flows::FlowArgs,
    /// Original authority and complete certified World snapshot for the deployment pin.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Destination network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `solana-mainnet`).
    #[arg(long)]
    pub network: String,
    /// Route revision the deployment serves (the route's next revision).
    #[arg(long)]
    pub revision: u32,
    /// Supply cap in the route's asset.
    #[arg(long)]
    pub max_supply: String,
    /// Taira committee generation to pin; the current one when absent.
    #[arg(long)]
    pub generation: Option<u64>,
    /// EVM: creation bytecode from `scripts/contract_artifact_corridor.py build` (hex text); it
    /// must match the locked artifact.
    #[arg(long)]
    pub creation_bytecode: Option<std::path::PathBuf>,
    /// TON: the Acton build directory holding `SccpTairaXorMinter.json`,
    /// `SccpTairaXorWallet.json` and `SccpConsumedBucket.json`.
    #[arg(long)]
    pub ton_build_dir: Option<std::path::PathBuf>,
    /// Solana: address of the final program that serves the route.
    #[arg(long)]
    pub solana_program: Option<String>,
    /// Solana: your own build of `contracts/solana/sccp`. The program must run exactly this code.
    #[arg(long)]
    pub solana_program_file: Option<std::path::PathBuf>,
    /// JSON-RPC endpoint (EVM), or comma-separated `<ip>:<port>:<base64 key>` liteservers (TON;
    /// empty for the compiled list).
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Owner-only key file of the deploying account (secp256k1; TON: the Ed25519 seed of the
    /// wallet).
    #[arg(long)]
    pub key_file: std::path::PathBuf,
    /// TON: the raw `0:<hex>` address of the deployed `v5r1` wallet the key file controls. It
    /// funds the minter with `MINTER_FLOOR` at the selected network's current `ConfigParam 18`
    /// storage prices plus 25% and initialization headroom.
    #[arg(long)]
    pub ton_wallet: Option<String>,
}

/// Locked `SccpTairaXor` artifacts (`scripts/contract_tooling/artifact-lock.json`).
const ARTIFACT_LOCK: &str = include_str!("../../../../scripts/contract_tooling/artifact-lock.json");

/// The locked keccak-256 of the `SccpTairaXor` creation bytecode (the lock's `evm` target).
fn locked_creation_keccak() -> Result<[u8; 32]> {
    let lock: norito::json::Value =
        norito::json::from_str(ARTIFACT_LOCK).map_err(|error| eyre!("artifact lock: {error}"))?;
    let text = lock
        .get("targets")
        .and_then(|targets| targets.get("evm"))
        .and_then(|evm| evm.get("contracts"))
        .and_then(|contracts| contracts.get("contracts/evm/sccp/SccpTairaXor.sol:SccpTairaXor"))
        .and_then(|contract| contract.get("creation_bytecode_keccak256_hex"))
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre!("the artifact lock has no SccpTairaXor creation hash"))?;
    parse_word(text)
}

/// Read creation bytecode hex text and check it against the lock.
fn locked_creation_bytecode(path: &std::path::Path) -> Result<Vec<u8>> {
    let text =
        std::fs::read_to_string(path).wrap_err_with(|| format!("read {}", path.display()))?;
    let text = text.trim();
    let bytecode = hex::decode(text.strip_prefix("0x").unwrap_or(text))
        .wrap_err("creation bytecode is not hex")?;
    if iroha_sccp::v1::hashes::keccak256(&[&bytecode]) != locked_creation_keccak()? {
        return Err(eyre!(
            "the creation bytecode differs from the locked SccpTairaXor artifact"
        ));
    }
    Ok(bytecode)
}

/// Arguments of `iroha sccp finalize`.
#[derive(clap::Args, Debug)]
pub struct FinalizeArgs {
    /// Durable transfer identity and exact-byte recovery choice.
    #[command(flatten)]
    flow: flows::FlowArgs,
    /// Original authority and complete certified World snapshot for the destination route.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Message id (32-byte hex).
    #[arg(long)]
    pub message_id: String,
    /// JSON-RPC endpoint (EVM), or comma-separated liteservers (TON) or JSON-RPC endpoints
    /// (Solana); empty for the configured list.
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Owner-only key file of the account that pays for the call (secp256k1; TON and Solana: the
    /// Ed25519 seed of the wallet).
    #[arg(long, required_unless_present = "emit", conflicts_with = "emit")]
    pub key_file: Option<std::path::PathBuf>,
    /// Export an unsigned request for an external signer without signing or broadcasting.
    #[arg(long, conflicts_with_all = ["rebroadcast", "retry"])]
    pub emit: bool,
    /// EVM or Solana external fee payer address, required for unsigned export.
    #[arg(long, requires = "emit")]
    pub payer: Option<String>,
    /// TON: the raw `0:<hex>` address of the deployed `v5r1` wallet the key file controls.
    #[arg(long)]
    pub ton_wallet: Option<String>,
    /// Proof height: `record`, `latest` or a positive Taira height.
    #[arg(long, default_value = "record")]
    pub at: String,
}

/// Arguments of `iroha sccp committee-sync`.
#[derive(clap::Args, Debug)]
pub struct CommitteeSyncArgs {
    /// Original signed custody and exact-byte recovery policy.
    #[command(flatten)]
    flow: flows::FlowArgs,

    /// Original authority and complete certified World snapshot for the destination route.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// External network of the deployment.
    #[arg(long)]
    pub network: String,
    /// Route revision of the deployment; defaults to the route's live revision.
    #[arg(long)]
    pub revision: Option<u32>,
    /// JSON-RPC endpoint (EVM), or comma-separated liteservers (TON) or JSON-RPC endpoints
    /// (Solana); empty for the configured list.
    #[arg(long, default_value = "")]
    pub rpc_url: String,
    /// Owner-only key file of the account that pays for the calls (secp256k1; TON: the Ed25519
    /// seed of the wallet).
    #[arg(long)]
    pub key_file: std::path::PathBuf,
    /// TON: the raw `0:<hex>` address of the deployed `v5r1` wallet the key file controls.
    #[arg(long)]
    pub ton_wallet: Option<String>,
}

/// Arguments of `iroha sccp send`.
#[derive(clap::Args, Debug)]
pub struct SendArgs {
    /// Original signed genesis and complete certified source World cut.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// EVM JSON-RPC endpoint or TON liteserver list for the registered destination.
    #[arg(long, default_value = "")]
    rpc_url: String,
    /// Expected inclusion latency, added to twice the protocol maximum clock-drift bound.
    #[arg(long, default_value_t = SCCP_DEFAULT_INCLUSION_MARGIN_MS_V1, value_parser = clap::value_parser!(u64).range(1..))]
    inclusion_margin_ms: u64,
    /// Durable transfer identity and exact-byte recovery choice.
    #[command(flatten)]
    flow: flows::FlowArgs,
    /// External target network (`ethereum-mainnet`, `bsc-mainnet`, `ton-mainnet`, `ton-testnet`,
    /// `ton-testnet-kusd`). The network selects the asset: KUSD on the last, XOR on the others.
    #[arg(long)]
    pub network: String,
    /// Amount of the route's asset, for example `1.5`.
    #[arg(long)]
    pub amount: String,
    /// Recipient on the target: `0x`-hex (EVM, 20 bytes; mixed case must pass EIP-55), or a TON
    /// raw `0:<64 hex>` or user-friendly address (checksum, profile-appropriate flags and workchain 0 checked).
    #[arg(long)]
    pub recipient: String,
    /// Route revision to record on; defaults to the route's `Bidirectional` revision.
    #[arg(long)]
    pub revision: Option<u32>,
}

/// Arguments of `iroha sccp recent`.
#[derive(clap::Args, Debug)]
pub struct RecentArgs {
    /// `outbound` (Taira → external) or `inbound` (external → Taira).
    #[arg(long, default_value = "outbound")]
    pub direction: String,
    /// Only this external network.
    #[arg(long)]
    pub network: Option<String>,
    /// `next_before` cursor of the previous page.
    #[arg(long)]
    pub before: Option<String>,
    /// Records per page (at most 50).
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
}

/// Arguments naming one message.
#[derive(clap::Args, Debug)]
pub struct MessageArgs {
    /// Message id (32-byte hex).
    #[arg(long)]
    pub message_id: String,
}

/// Arguments of `iroha sccp proof`.
#[derive(clap::Args, Debug)]
pub struct ProofArgs {
    /// Message id (32-byte hex).
    #[arg(long)]
    pub message_id: String,
    /// Proof height: `record`, `latest` or a positive Taira height.
    #[arg(long, default_value = "record")]
    pub at: String,
}

/// Arguments of `iroha sccp committee`.
#[derive(clap::Args, Debug)]
pub struct CommitteeArgs {
    /// Positive generation; the current one when absent.
    #[arg(long)]
    pub generation: Option<std::num::NonZeroU64>,
}

/// Arguments of `iroha sccp finality`.
#[derive(clap::Args, Debug)]
pub struct FinalityArgs {
    /// Positive certified height; the durable tip when absent.
    #[arg(long)]
    pub height: Option<std::num::NonZeroU64>,
}

/// Arguments of `iroha sccp rotations`.
#[derive(clap::Args, Debug)]
pub struct RotationsArgs {
    /// Generation the destination currently trusts.
    #[arg(long)]
    pub after_generation: u64,
    /// Steps per page (at most 16).
    #[arg(long, default_value_t = 16)]
    pub limit: usize,
}

/// Parse an external network profile key.
pub fn parse_network(text: &str) -> Result<SccpNetworkV1> {
    SccpNetworkV1::from_profile_key(text)
        .filter(|network| network.is_external())
        .ok_or_else(|| eyre!("`{text}` is not an external SCCP network profile"))
}

/// Parse the profile key of a chain Taira runs a light client of. A route that shares another
/// profile's chain has none of its own.
pub fn parse_source_chain(text: &str) -> Result<SccpNetworkV1> {
    let network = parse_network(text)?;
    eyre::ensure!(
        network.is_source_chain(),
        "`{text}` is a route on `{0}`; its light client is `{0}`",
        network.source_chain().profile_key()
    );
    Ok(network)
}

/// Parse a 32-byte hex identifier (optional `0x`).
pub fn parse_word(text: &str) -> Result<[u8; 32]> {
    let bytes =
        hex::decode(text.strip_prefix("0x").unwrap_or(text)).wrap_err("identifier is not hex")?;
    <[u8; 32]>::try_from(bytes).map_err(|_| eyre!("identifier must be 32 bytes"))
}

/// Parse a `recent` direction.
pub fn parse_direction(text: &str) -> Result<SccpDirection> {
    match text {
        "outbound" => Ok(SccpDirection::Outbound),
        "inbound" => Ok(SccpDirection::Inbound),
        _ => Err(eyre!("direction must be `outbound` or `inbound`")),
    }
}

/// Parse only the shared current proof-height selector.
pub fn parse_proof_height(text: &str) -> Result<SccpProofHeightV1> {
    text.parse().map_err(|error| eyre!("proof height: {error}"))
}

/// Encode `text` as the target network's recipient bytes (§3.1).
pub fn parse_recipient(network: SccpNetworkV1, text: &str) -> Result<Vec<u8>> {
    let bytes = if network == SccpNetworkV1::SolanaMainnet {
        // Without a checksum in the address, this finds only some mistakes. A program's address
        // is no wallet: the program would credit an account that nobody can sign for.
        let address = solana::parse_address(text)?;
        eyre::ensure!(
            iroha_sccp::solana::address::can_sign(&address),
            "no key can sign for the recipient; give the address of a wallet, not of a token account"
        );
        address.to_vec()
    } else if network.is_ton() {
        // A user-friendly address must carry a valid checksum, profile-appropriate flags and workchain 0.
        let id = iroha_sccp_wallet::pure::ton_address::parse_ton_account(network, text)?;
        let mut bytes = vec![0_u8; 4];
        bytes.extend(id);
        bytes
    } else {
        let digits = text.strip_prefix("0x").unwrap_or(text);
        let bytes = hex::decode(digits).wrap_err("recipient is not hex")?;
        // A minted message cannot be voided, so a mistyped recipient loses the value for good.
        if !eip55_checksum_holds(digits, &bytes) {
            return Err(eyre!(
                "recipient fails its EIP-55 checksum; check the address or give it in one case"
            ));
        }
        bytes
    };
    let codec = iroha_sccp::v1::network::account_codec(network);
    if !iroha_sccp::v1::payload::is_valid_account(codec, &bytes) {
        return Err(eyre!(
            "recipient is not a valid {} account",
            network.profile_key()
        ));
    }
    Ok(bytes)
}

/// Whether the hex `digits` of the EVM address `bytes` are all one case or carry a valid
/// EIP-55 checksum: each letter is upper case exactly when the matching nibble of
/// `keccak256(lowercase hex)` is at least 8.
fn eip55_checksum_holds(digits: &str, bytes: &[u8]) -> bool {
    let mixed = digits.bytes().any(|digit| digit.is_ascii_lowercase())
        && digits.bytes().any(|digit| digit.is_ascii_uppercase());
    if !mixed {
        return true;
    }
    let lower = hex::encode(bytes);
    let hash = iroha_sccp::v1::hashes::keccak256(&[lower.as_bytes()]);
    digits
        .bytes()
        .zip(lower.bytes())
        .enumerate()
        .all(|(index, (given, expected))| {
            let nibble = if index % 2 == 0 {
                hash[index / 2] >> 4
            } else {
                hash[index / 2] & 0x0f
            };
            given
                == if nibble >= 8 {
                    expected.to_ascii_uppercase()
                } else {
                    expected
                }
        })
}

/// This machine's Unix time in milliseconds.
fn wall_clock_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn blocking<C: RunContext>(context: &C) -> Result<BlockingClient> {
    BlockingClient::from_client(context.client_from_config()?)
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Info => {
                let capabilities = blocking(context)?.sccp().capabilities()?;
                context.print_data(&capabilities)
            }
            Self::Routes => {
                let routes = blocking(context)?.sccp().registry()?;
                context.print_data(&routes)
            }
            Self::RegisterToken(args) => context.finish(vec![args.registration()]),
            Self::Token(args) => {
                let registration = blocking(context)?.sccp().token(&args.asset)?;
                context.print_data(&registration)
            }
            Self::Reconcile(command) => command.run(context),
            Self::FastPause(command) => command.run(context),
            Self::Evidence(command) => command.run(context),
            Self::Monitor(args) => args.run(context),
            Self::ExportCut(args) => world_cut::run(context, &args),
            Self::Send(args) => send(context, &args),
            Self::Burn(args) => transfers::burn(context, &args),
            Self::Settle(args) => transfers::settle(context, &args),
            Self::Void(args) => transfers::void(context, &args),
            Self::Refund(args) => transfers::refund(context, args),
            Self::TonRetry(args) => recovery::run(context, &args),
            Self::Status(args) => {
                let status = blocking(context)?
                    .sccp()
                    .message(&parse_word(&args.message_id)?)?;
                context.print_data(&status)
            }
            Self::Recent(args) => {
                let network = args.network.as_deref().map(parse_network).transpose()?;
                let page = blocking(context)?.sccp().recent_messages(
                    parse_direction(&args.direction)?,
                    network,
                    args.before.as_deref(),
                    args.limit,
                )?;
                context.print_data(&page)
            }
            Self::Proof(args) => {
                let bundle = blocking(context)?.sccp().message_proof(
                    &parse_word(&args.message_id)?,
                    parse_proof_height(&args.at)?,
                )?;
                context.print_data(&bundle)
            }
            Self::Committee(args) => {
                let client = blocking(context)?;
                let committee = match args.generation {
                    Some(generation) => client.sccp().committee(generation.get())?,
                    None => client.sccp().current_committee()?,
                };
                context.print_data(&committee)
            }
            Self::Finality(args) => {
                let certificate = blocking(context)?.sccp().finality(
                    args.height
                        .map_or(SccpFinalityAt::Latest, SccpFinalityAt::Height),
                )?;
                context.print_data(&certificate)
            }
            Self::Rotations(args) => {
                let chain = blocking(context)?
                    .sccp()
                    .rotations(args.after_generation, args.limit)?;
                context.print_data(&chain)
            }
            Self::Control(command) => command.run(context),
            Self::Deployment(command) => command.run(context),
            Self::Finalize(args) => finalize(context, &args),
            Self::CommitteeSync(args) => committee_sync(context, &args),
            Self::Governance(command) => command.run(context),
            Self::Deploy(args) => deploy(context, &args),
            Self::Claim(args) => claim(context, &args),
            Self::LightClient(command) => command.run(context),
            Self::LcProfile(args) => {
                let action = lc_profile_action(
                    &SccpLcProfileCatalogV1::compiled(),
                    parse_source_chain(&args.network)?,
                    args.version,
                )?;
                context.print_data(&vec![action])
            }
        }
    }
}

/// The route to `network` from Taira's registry, authenticated by the certified cut.
fn authenticated_route(
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
) -> Result<iroha::data_model::sccp::registry::SccpRouteV1> {
    let route = client
        .sccp()
        .registry()?
        .into_iter()
        .find(|route| route.network == network)
        .ok_or_else(|| eyre!("Taira has no route to {}", network.profile_key()))?;
    original.verify_route(network, &route)?;
    Ok(route)
}

/// The deployment and destination identity of `(network, revision)` from Taira's registry (the
/// live revision when `revision` is `None`).
fn route_deployment(
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    revision: Option<u32>,
) -> Result<(
    iroha::data_model::sccp::deployment::SccpDeploymentV1,
    iroha_sccp::v1::proof::DestinationV1,
)> {
    let route = authenticated_route(client, original, network)?;
    let record = match revision {
        Some(revision) => route.revisions.get(&revision),
        None => route
            .revisions
            .values()
            .find(|record| record.activation.is_live()),
    }
    .ok_or_else(|| eyre!("the {} route has no such revision", network.profile_key()))?;
    Ok((record.deployment, revision_destination(network, record)))
}

/// Destination identity of one route revision.
const fn revision_destination(
    network: SccpNetworkV1,
    record: &iroha::data_model::sccp::registry::SccpRouteRevisionV1,
) -> iroha_sccp::v1::proof::DestinationV1 {
    iroha_sccp::v1::proof::DestinationV1 {
        network,
        route_revision: record.revision,
        destination_word: record.destination_word,
    }
}

/// Revisions whose burns Taira can still have to settle, newest first. A replaced revision
/// drains as `InboundOnly` while its successor is live.
fn claimable_revisions(
    route: &iroha::data_model::sccp::registry::SccpRouteV1,
) -> impl Iterator<Item = &iroha::data_model::sccp::registry::SccpRouteRevisionV1> {
    use iroha::data_model::sccp::registry::SccpRouteActivationV1 as Activation;
    route
        .revisions
        .values()
        .rev()
        .filter(|record| !matches!(record.activation, Activation::Staged | Activation::Retired))
}

/// Find the source that has the burn. A transaction belongs to exactly one account, so at most
/// one of the sources has it. With none, report what each of them answered.
fn find_burn<T>(
    sources: impl IntoIterator<Item = T>,
    mut read: impl FnMut(&T) -> Result<Vec<u8>>,
) -> Result<(T, Vec<u8>)> {
    let mut refusals = Vec::new();
    for source in sources {
        match read(&source) {
            Ok(payload) => return Ok((source, payload)),
            Err(error) => refusals.push(format!("{error:#}")),
        }
    }
    eyre::ensure!(
        !refusals.is_empty(),
        "the route has no revision to claim from"
    );
    Err(eyre!("reading the burn: {}", refusals.join("; ")))
}

/// Connect to the EVM deployment of `(network, revision)` through `rpc_url`.
fn evm_destination(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    revision: Option<u32>,
    rpc_url: &str,
) -> Result<evm::EvmDestination> {
    use iroha::data_model::sccp::deployment::SccpDeploymentV1;
    match route_deployment(client, original, network, revision)? {
        (SccpDeploymentV1::Evm(deployment), destination) => evm::EvmDestination::connect(
            config,
            rpc_url,
            network,
            deployment.address,
            destination,
            deployment.runtime_code_hash,
        ),
        (SccpDeploymentV1::Ton(_), _) => {
            Err(eyre!("{} is a TON destination", network.profile_key()))
        }
        (SccpDeploymentV1::Solana(_), _) => {
            Err(eyre!("{} is a Solana destination", network.profile_key()))
        }
    }
}

/// Connect to the TON minter of `(network, revision)` through `liteservers` and load the wallet.
fn ton_destination(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    (network, revision): (SccpNetworkV1, Option<u32>),
    liteservers: &str,
    wallet: Option<&str>,
    key_file: &std::path::Path,
) -> Result<(ton::TonDestination, ton::TonWallet)> {
    use iroha::data_model::sccp::deployment::SccpDeploymentV1;
    let (SccpDeploymentV1::Ton(deployment), destination) =
        route_deployment(client, original, network, revision)?
    else {
        return Err(eyre!("{} is not a TON destination", network.profile_key()));
    };
    let destination = ton::TonDestination::connect(config, liteservers, &deployment, destination)?;
    let wallet = ton::TonWallet::load(
        destination.lite(),
        wallet.ok_or_else(|| eyre!("TON destinations need `--ton-wallet 0:<hex>`"))?,
        key_file,
    )?;
    Ok((destination, wallet))
}

fn require_requested_message(requested: &[u8; 32], returned: &[u8; 32]) -> Result<()> {
    eyre::ensure!(
        requested == returned,
        "proof bundle names a different requested message"
    );
    Ok(())
}

/// `iroha sccp finalize`: verify the bundle against the destination and mint.
fn finalize<C: RunContext>(context: &mut C, args: &FinalizeArgs) -> Result<()> {
    finalization::run(context, args)
}

fn deploy<C: RunContext>(context: &mut C, args: &DeployArgs) -> Result<()> {
    deployment::run(context, args)
}

/// The Ethereum evidence builder over `rpc_url` and `beacon_url`.
fn ethereum_builder(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    profile: iroha_sccp::light_client::profile::EthereumChainProfileV1,
    rpc_url: &str,
    beacon_url: Option<&str>,
) -> Result<iroha_sccp_rpc::builders::ethereum::EthereumBuilder> {
    use iroha_sccp_rpc::{
        BeaconClient, EndpointSet, FailoverPolicy, HttpEndpointKind, HttpTransport,
    };
    let execution = evm::connect_chain_config(config, rpc_url, SccpNetworkV1::EthereumMainnet)?;
    let endpoints = beacon_url
        .filter(|value| !value.trim().is_empty())
        .map_or_else(
            || config.endpoint_set(HttpEndpointKind::EthereumBeacon),
            |urls| {
                EndpointSet::parse(
                    &urls.split(',').map(str::trim).collect::<Vec<_>>(),
                    &config.secret_headers,
                )
            },
        )
        .map_err(|error| eyre!("beacon endpoints: {error}"))?;
    let transport = HttpTransport::new(endpoints, config.http_config(), FailoverPolicy::default())
        .map_err(|error| eyre!("beacon transport: {error}"))?;
    Ok(iroha_sccp_rpc::builders::ethereum::EthereumBuilder::new(
        profile,
        BeaconClient::new(transport),
        execution,
    ))
}

/// The evidence builder of `network`'s source chain, also when Taira's committee attests its
/// events: `client` then collects the signatures.
fn evidence_builder<'a>(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &'a BlockingClient,
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    network: SccpNetworkV1,
    rpc_url: &str,
    beacon_url: Option<&str>,
) -> Result<Box<dyn SourceChainBuilder + 'a>> {
    if network.is_attested() {
        return Ok(Box::new(solana::source::SolanaSource::new(
            solana::connect_client(config, rpc_url)?,
            client,
        )));
    }
    source_builder(config, profiles, network, rpc_url, beacon_url)
}

/// The evidence builder of a source chain whose own signatures prove its events, over `rpc_url`
/// (for Ethereum also `beacon_url`).
fn source_builder(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    network: SccpNetworkV1,
    rpc_url: &str,
    beacon_url: Option<&str>,
) -> Result<Box<dyn SourceChainBuilder>> {
    use iroha_sccp_rpc::builders::{bsc::BscBuilder, ton::TonBuilder};
    let builder: Box<dyn SourceChainBuilder> = match network.source_chain() {
        SccpNetworkV1::EthereumMainnet => Box::new(ethereum_builder(
            config,
            profiles.ethereum,
            rpc_url,
            beacon_url,
        )?),
        SccpNetworkV1::BscMainnet => Box::new(BscBuilder::new(
            profiles.bsc,
            evm::connect_chain_config(config, rpc_url, network)?,
        )),
        SccpNetworkV1::TonMainnet | SccpNetworkV1::TonTestnet => Box::new(TonBuilder::new(
            *profiles
                .ton_for(network.source_chain())
                .ok_or_else(|| eyre!("missing TON profile"))?,
            ton::connect_config(network, config, rpc_url)?,
        )),
        SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => {
            return Err(eyre!("{} is not a source chain", network.profile_key()));
        }
        SccpNetworkV1::SolanaMainnet => {
            return Err(eyre!("Taira's committee attests Solana's events"));
        }
    };
    Ok(builder)
}

/// The committee that attests the events of some networks, with the identity that it signs for.
#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
struct SccpAttestors {
    network_id: [u8; 32],
    instance: [u8; 32],
    generation: u64,
    keys: Vec<Vec<u8>>,
}

impl SccpAttestors {
    /// The current committee as Torii reports it, checked against `original` if there is one.
    fn read(
        client: &BlockingClient,
        original: Option<&origin::AuthenticatedOrigin>,
    ) -> Result<Self> {
        let capabilities = client.sccp().capabilities()?;
        let generation = match original {
            Some(original) => original.current_generation(&capabilities)?,
            None => {
                capabilities
                    .current_generation
                    .as_ref()
                    .ok_or_else(|| eyre!("SCCP is not initialized"))?
                    .generation
            }
        };
        let committee = client.sccp().committee(generation)?;
        let keys = match original {
            Some(original) => original.verify_generation(generation, committee)?.keys,
            None => committee.keys,
        };
        Ok(Self {
            network_id: capabilities.network_id,
            instance: capabilities.consensus_instance,
            generation,
            keys: keys.iter().map(|key| key.to_vec()).collect(),
        })
    }

    fn view(&self) -> Result<iroha_sccp::light_client::solana::SccpLcAttestorsV1> {
        Ok(iroha_sccp::light_client::solana::SccpLcAttestorsV1 {
            network_id: self.network_id,
            instance: self.instance,
            generation: self.generation,
            keys: self
                .keys
                .iter()
                .map(|key| key.as_slice().try_into())
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| eyre!("a committee key has another length"))?,
        })
    }
}

/// Taira's light client of one route's source chain as Torii serves it (§6), read once. The
/// checkpoints the builders look up are kept, so the evidence is verified locally against exactly
/// the data it was built from (§7.2 step 5).
struct ToriiLightClient<'a> {
    original: Option<&'a origin::AuthenticatedOrigin>,
    profiles: iroha_sccp::light_client::profile::SccpChainProfilesV1,
    client: &'a BlockingClient,
    /// The route whose events the evidence proves.
    network: SccpNetworkV1,
    light_client: SccpLightClientV1,
    sets: Vec<SccpLcConsensusSetV1>,
    checkpoints: std::cell::RefCell<Vec<SccpLcCheckpointV1>>,
    /// Taira's current committee, for a network whose events it attests.
    attestors: Option<SccpAttestors>,
}

impl<'a> ToriiLightClient<'a> {
    /// Read the light client of `network`'s source chain and its stored sets.
    fn read(
        client: &'a BlockingClient,
        network: SccpNetworkV1,
        profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    ) -> Result<Self> {
        Self::read_with(client, None, network, profiles)
    }

    fn read_with(
        client: &'a BlockingClient,
        original: Option<&'a origin::AuthenticatedOrigin>,
        network: SccpNetworkV1,
        profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    ) -> Result<Self> {
        Ok(Self {
            original,
            attestors: network
                .is_attested()
                .then(|| SccpAttestors::read(client, original))
                .transpose()?,
            profiles: *profiles,
            client,
            network,
            light_client: client
                .sccp()
                .light_client(network.source_chain())?
                .light_client,
            sets: client.sccp().light_client_sets(network.source_chain())?,
            checkpoints: std::cell::RefCell::new(Vec::new()),
        })
    }

    fn authenticated(
        client: &'a BlockingClient,
        original: &'a origin::AuthenticatedOrigin,
        network: SccpNetworkV1,
        profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    ) -> Result<Self> {
        let view = Self::read_with(client, Some(original), network, profiles)?;
        original.verify_light_client(network, &view.light_client)?;
        for set in &view.sets {
            original.verify_light_client_set(network, set)?;
        }
        Ok(view)
    }

    /// A local replay of what was read.
    fn replay(&self) -> Result<LightClientReplayV1> {
        let replay = LightClientReplayV1::new(
            &self.profiles,
            self.network,
            self.light_client,
            self.sets.clone(),
            self.checkpoints.borrow().clone(),
        );
        let attestors = self.attestors.as_ref().map(SccpAttestors::view);
        Ok(replay.with_attestors(attestors.transpose()?))
    }

    /// What the replay of `advances` and `source` needs, for the journal. Only the sets they
    /// read are kept: a light client retains far more than one record holds.
    fn retained_trust(
        &self,
        advances: &[iroha::data_model::isi::sccp::AdvanceSccpLightClientV1],
        source: &SourceEvidenceV1,
        now: u64,
    ) -> Result<SccpEvidenceItemV1> {
        let original = self
            .original
            .ok_or_else(|| eyre!("source trust was not authenticated to an original cut"))?;
        let advances = advances.iter().map(|advance| &advance.advance);
        retain_source_trust(SourceTrust {
            network: self.network,
            original_cut: original.receipt_cut(),
            verification_time_ms: now,
            light_client: self.light_client,
            sets: self.replay()?.sets_read_by(advances, source, now)?,
            attestors: self.attestors.clone(),
            checkpoints: self.checkpoints.borrow().clone(),
        })
    }
}

/// Original authenticated records sufficient to replay a retained source proof and backfills.
#[derive(norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SourceTrust {
    network: SccpNetworkV1,
    original_cut: norito::json::Value,
    verification_time_ms: u64,
    light_client: SccpLightClientV1,
    sets: Vec<SccpLcConsensusSetV1>,
    checkpoints: Vec<SccpLcCheckpointV1>,
    attestors: Option<SccpAttestors>,
}

fn retain_source_trust(mut trust: SourceTrust) -> Result<SccpEvidenceItemV1> {
    trust
        .checkpoints
        .sort_by_key(|checkpoint| checkpoint.data.source_height);
    trust.checkpoints.dedup();
    let bytes = norito::json::to_json_bounded_boxed(
        &trust,
        usize::try_from(iroha_sccp_wallet::journal::MAX_RECORD_BYTES)?,
    )
    .map_err(|error| eyre!("source trust exceeds durable evidence bound: {error:?}"))?;
    Ok(SccpEvidenceItemV1 {
        label: "source.original_trust".to_owned(),
        bytes: bytes.into_vec(),
    })
}

impl TairaLightClientView for ToriiLightClient<'_> {
    fn light_client(&self) -> std::result::Result<SccpLightClientV1, BuildError> {
        Ok(self.light_client)
    }

    fn sets(&self) -> std::result::Result<Vec<SccpLcConsensusSetV1>, BuildError> {
        Ok(self.sets.clone())
    }

    fn checkpoint_covering(
        &self,
        source_height: u64,
    ) -> std::result::Result<Option<SccpLcCheckpointV1>, BuildError> {
        match self
            .client
            .sccp()
            .light_client_checkpoints(self.network.source_chain(), source_height)
        {
            Ok(cover) => {
                let checkpoint = cover.nearest.checkpoint;
                if let Some(original) = self.original {
                    original
                        .verify_light_client_checkpoint(self.network, &checkpoint)
                        .map_err(|error| {
                            BuildError::Inconsistent(format!("original checkpoint: {error}"))
                        })?;
                }
                self.checkpoints.borrow_mut().push(checkpoint);
                Ok(Some(checkpoint))
            }
            // 404: the head is below the height; 410: no checkpoint above it is retained.
            Err(error) if matches!(error.http_status(), Some(404 | 410)) => Ok(None),
            Err(error) => Err(BuildError::Unavailable(format!(
                "reading Taira's checkpoints: {error}"
            ))),
        }
    }
}

/// Build the evidence of `event` against Taira's light client of `network`'s source chain with the
/// anchor chosen by the builder (§4.13.5), and verify it locally with the verifier Taira runs
/// before anything is paid for (§7.2 step 5).
fn prove(
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    builder: &dyn SourceChainBuilder,
    event: &SourceEventRefV1,
) -> Result<(
    SourceEvidenceV1,
    iroha_sccp::light_client::proof::SccpVerifiedProofV1,
    SccpEvidenceItemV1,
)> {
    let view = ToriiLightClient::authenticated(client, original, network, profiles)?;
    let now = original.source_verification_time_ms(wall_clock_ms());
    // Building looks up checkpoints, so each check starts from what is known then. The committee
    // was converted once here, so that a malformed one is an error of its own.
    view.replay()?;
    let evidence = iroha_sccp_rpc::builders::build_verified(
        builder,
        || builder.evidence(event, &view, now),
        |evidence| {
            view.replay()
                .map_err(|_| iroha_sccp::light_client::SccpLcError::MalformedFrame("committee"))?
                .verify_evidence(evidence, now)
                .map(|_| ())
        },
    )?;
    let verified = view.replay()?.verify_evidence(&evidence, now)?;
    require_ton_reference(event, &evidence)?;
    let trust = view.retained_trust(&[], &evidence, now)?;
    Ok((evidence, verified, trust))
}

fn require_ton_reference(event: &SourceEventRefV1, evidence: &SourceEvidenceV1) -> Result<()> {
    if let SourceEventRefV1::Ton {
        minter,
        lt,
        hash,
        message_index,
    } = event
    {
        use iroha_sccp::light_client::proof::SccpSourceProofV1;
        let (SccpSourceProofV1::Ton(proof) | SccpSourceProofV1::TonTestnet(proof)) =
            iroha_sccp::light_client::proof::SccpSourceProofV1::from_frame(
                evidence.proof.as_bytes(),
            )?
        else {
            return Err(eyre!("TON discovery produced another proof type"));
        };
        eyre::ensure!(
            proof.minter == *minter
                && proof.transaction_lt == *lt
                && proof.message_index == *message_index
                && iroha_sccp::ton_canonical_boc_single_root_hash_v1(&proof.transaction)
                    == Some(*hash),
            "authenticated TON transaction differs from the exact discovered original"
        );
    }
    Ok(())
}

/// `iroha sccp claim` for TON: `--tx-hash <lt>:<hash hex>` names the minter transaction whose
/// external message 0 is the `sccp_transfer_to_taira` event; the proof hangs from the burn's own
/// masterchain block, or from a back link of the newest stored epoch once the burn's epoch is
/// stale.
fn ton_claim(
    network: SccpNetworkV1,
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    args: &ClaimArgs,
) -> Result<(u32, Vec<u8>, recipient_claim::Evidence)> {
    use iroha::data_model::sccp::deployment::SccpDeploymentV1;
    use iroha_sccp::v1::payload::SccpTransferPayloadV1;
    use iroha_sccp_rpc::builders::ton::TonBuilder;
    eyre::ensure!(
        args.log_index.is_none(),
        "--log-index selects an EVM log; a TON burn is named by its transaction"
    );
    let (lt, hash) = args
        .tx_hash
        .split_once(':')
        .ok_or_else(|| eyre!("a TON transaction is `<lt>:<hash hex>`"))?;
    let lt: u64 = lt
        .parse()
        .map_err(|_| eyre!("the transaction lt is not a number"))?;
    let hash = parse_word(hash)?;
    let route = authenticated_route(client, original, network)?;
    let minters = claimable_revisions(&route).filter_map(|record| match record.deployment {
        SccpDeploymentV1::Ton(deployment) => Some((
            deployment.master_account,
            revision_destination(network, record),
        )),
        SccpDeploymentV1::Evm(_) | SccpDeploymentV1::Solana(_) => None,
    });
    let profiles = original.light_client_profiles(client)?;
    let builder = TonBuilder::new(
        *profiles
            .ton_for(network.source_chain())
            .ok_or_else(|| eyre!("missing TON profile"))?,
        ton::connect_config(network, config, &args.rpc_url)?,
    );
    let ((minter, destination), payload) = find_burn(minters, |(minter, destination)| {
        builder
            .transfer_payload(*minter, lt, hash, 0)
            .map_err(|error| eyre!("revision {}: {error}", destination.route_revision))
    })?;
    let decoded = SccpTransferPayloadV1::decode(&payload)
        .map_err(|error| eyre!("the burned payload does not decode: {error}"))?;
    require_claim_route(&decoded, destination)?;
    let revision = decoded.route_revision;
    let event = SourceEventRefV1::Ton {
        minter,
        lt,
        hash,
        message_index: 0,
    };
    let evidence = recipient_claim::prove_claim(
        &profiles,
        client,
        original,
        network,
        &builder,
        (&event, &payload),
        if args.self_claim {
            args.max_advances
        } else {
            0
        },
    )?;
    Ok((revision, payload, evidence))
}

/// `iroha sccp claim` for Solana: `--tx-hash` is the address of the burn's record. Its payload is
/// read from the account, and Taira's committee attests the whole record.
fn solana_claim(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    args: &ClaimArgs,
) -> Result<(u32, Vec<u8>, recipient_claim::Evidence)> {
    use iroha::data_model::sccp::deployment::SccpDeploymentV1;
    use iroha_sccp::v1::payload::SccpTransferPayloadV1;
    eyre::ensure!(
        args.log_index.is_none(),
        "--log-index selects an EVM log; a Solana burn is named by its record"
    );
    let record = solana::parse_address(&args.tx_hash)?;
    let registered = authenticated_route(client, original, network)?;
    let routes: Vec<_> = claimable_revisions(&registered)
        .filter_map(|revision| match revision.deployment {
            SccpDeploymentV1::Solana(deployment) => {
                Some((deployment, revision_destination(network, revision)))
            }
            SccpDeploymentV1::Evm(_) | SccpDeploymentV1::Ton(_) => None,
        })
        .collect();
    let rpc = solana::connect_client(config, &args.rpc_url)?;
    // Revisions can share the program. The record names the route that wrote it.
    let ((deployment, destination), payload) = find_burn(routes, |(deployment, destination)| {
        let (route, payload) =
            solana::source::burned_payload(&rpc, &deployment.program, &record)
                .map_err(|error| eyre!("revision {}: {error}", destination.route_revision))?;
        eyre::ensure!(
            route == deployment.route,
            "revision {}: the burn belongs to another route of the program",
            destination.route_revision
        );
        Ok(payload)
    })?;
    let decoded = SccpTransferPayloadV1::decode(&payload)
        .map_err(|error| eyre!("the burned payload does not decode: {error}"))?;
    require_claim_route(&decoded, destination)?;
    let event = SourceEventRefV1::Solana {
        program: deployment.program,
        route: deployment.route,
        record,
    };
    let profiles = original.light_client_profiles(client)?;
    let evidence = recipient_claim::prove_claim(
        &profiles,
        client,
        original,
        network,
        &solana::source::SolanaSource::new(rpc, client),
        (&event, &payload),
        if args.self_claim {
            args.max_advances
        } else {
            0
        },
    )?;
    Ok((decoded.route_revision, payload, evidence))
}

/// One burn that a transaction reports.
#[derive(Debug, PartialEq, Eq)]
struct EvmBurn {
    /// Position among the logs of the receipt.
    log_index: u32,
    emitter: [u8; 20],
    /// The payload as the log carries it.
    raw: Vec<u8>,
    payload: iroha_sccp::v1::payload::SccpTransferPayloadV1,
}

/// The burn at `log_index`, or the only one. A transaction can burn more than once, and a
/// claim that quietly took the first would leave the others for its user to discover.
fn select_burn(
    logs: Vec<(u32, iroha_sccp_rpc::evm::EvmLog)>,
    log_index: Option<u32>,
) -> Result<EvmBurn> {
    use iroha_sccp::v1::{evm_abi::TransferToTairaLogV1, payload::SccpTransferPayloadV1};
    let mut burns: Vec<EvmBurn> = logs
        .into_iter()
        .filter_map(|(index, log)| {
            let raw = TransferToTairaLogV1::decode(&log.topics, &log.data)
                .ok()?
                .payload;
            Some(EvmBurn {
                log_index: index,
                emitter: log.address,
                payload: SccpTransferPayloadV1::decode(&raw).ok()?,
                raw,
            })
        })
        .filter(|burn| log_index.is_none_or(|index| burn.log_index == index))
        .collect();
    match (burns.len(), log_index) {
        (1, _) => Ok(burns.remove(0)),
        (0, Some(index)) => Err(eyre!("log {index} is no valid SccpTransferToTaira event")),
        (0, None) => Err(eyre!(
            "the transaction emitted no valid SccpTransferToTaira log"
        )),
        _ => {
            let choices: Vec<String> = burns
                .iter()
                .map(|burn| {
                    format!(
                        "{} (nonce {}, amount {}, from 0x{})",
                        burn.log_index,
                        burn.payload.nonce,
                        burn.payload.amount,
                        hex::encode(burn.emitter)
                    )
                })
                .collect();
            Err(eyre!(
                "the transaction has {} burns; claim each with --log-index: {}",
                burns.len(),
                choices.join(", ")
            ))
        }
    }
}

/// `iroha sccp claim` for Ethereum and BSC: the payload comes from the receipt's
/// `SccpTransferToTaira` log.
fn evm_claim(
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    args: &ClaimArgs,
) -> Result<(u32, Vec<u8>, recipient_claim::Evidence)> {
    use iroha_sccp::v1::destination_abi::TOPIC_TRANSFER_TO_TAIRA;
    use iroha_sccp_rpc::builders::ethereum::EthereumEventV1;
    let tx_hash = parse_word(&args.tx_hash)?;
    let (_, logs) = evm::connect_chain_config(config, &args.rpc_url, network)?
        .transaction_logs(&tx_hash, TOPIC_TRANSFER_TO_TAIRA)
        .map_err(|error| eyre!("eth_getTransactionReceipt: {error}"))?
        .ok_or_else(|| eyre!("the transaction is not mined"))?;
    let EvmBurn {
        log_index,
        emitter,
        raw,
        payload,
    } = select_burn(logs, args.log_index)?;
    let (iroha::data_model::sccp::deployment::SccpDeploymentV1::Evm(deployment), destination) =
        route_deployment(client, original, network, Some(payload.route_revision))?
    else {
        return Err(eyre!("the selected source route has no EVM deployment"));
    };
    eyre::ensure!(
        emitter == deployment.address,
        "the burn event comes from a different registered deployment"
    );
    require_claim_route(&payload, destination)?;
    let event = SourceEventRefV1::Evm {
        tx_hash,
        event: EthereumEventV1::TransferToTaira { log_index },
    };
    let profiles = original.light_client_profiles(client)?;
    let builder = source_builder(
        config,
        &profiles,
        network,
        &args.rpc_url,
        args.beacon_url.as_deref(),
    )?;
    let evidence = recipient_claim::prove_claim(
        &profiles,
        client,
        original,
        network,
        builder.as_ref(),
        (&event, &raw),
        if args.self_claim {
            args.max_advances
        } else {
            0
        },
    )?;
    Ok((payload.route_revision, raw, evidence))
}

fn require_claim_route(
    payload: &iroha_sccp::v1::payload::SccpTransferPayloadV1,
    route: iroha_sccp::v1::proof::DestinationV1,
) -> Result<()> {
    eyre::ensure!(
        payload.source() == Some(route.network)
            && payload.target() == Some(SccpNetworkV1::SoraTaira)
            && payload.route_revision == route.route_revision,
        "the burn payload differs from the authenticated source route"
    );
    Ok(())
}

// Keep the ordered intent array explicit: Norito does not implement seven-element JSON tuples.
fn claim_intent(
    network: SccpNetworkV1,
    transaction_hash: &str,
    log_index: Option<u32>,
    account: &iroha::data_model::account::AccountId,
    self_claim: bool,
    register_self: bool,
    max_advances: u16,
) -> Result<[u8; 32]> {
    use norito::json::{Value, to_value};
    let fields = Value::Array(vec![
        to_value(&network)?,
        to_value(transaction_hash)?,
        to_value(&log_index)?,
        to_value(account)?,
        to_value(&self_claim)?,
        to_value(&register_self)?,
        to_value(&max_advances)?,
    ]);
    Ok(flows::intent(&norito::json::to_vec(&fields)?))
}

/// `iroha sccp claim`: prove a source-chain burn and submit `SubmitSccpInboundMessageV1`,
/// using one recipient bundle with `--self-claim`, or separate paid backfills otherwise.
fn claim<C: RunContext>(context: &mut C, args: &ClaimArgs) -> Result<()> {
    use iroha::data_model::isi::sccp::{AdvanceSccpLightClientV1, SubmitSccpInboundMessageV1};
    use iroha_sccp_wallet::{flow::SccpFlowActionV1 as Action, journal::SccpFlowKindV1};
    let network = parse_network(&args.network)?;
    let default_id = claim_intent(
        network,
        &args.tx_hash,
        args.log_index,
        &context.config().account,
        args.self_claim,
        args.register_self,
        args.max_advances,
    )?;
    let client = blocking(context)?;
    let original = origin::authenticate_origin(context, &client, &args.origin)?;
    let flow = flows::open(context, SccpFlowKindV1::Inbound, &args.flow, default_id)?;
    if flows::recover_taira(context, &original, &flow, Action::ProveInbound)? {
        return Ok(());
    }
    if flows::recover_advance(context, &original, &flow)? {
        return Ok(());
    }
    let config = context.sccp_config()?;
    let (revision, payload, evidence) = if network == SccpNetworkV1::SolanaMainnet {
        solana_claim(&config, &client, &original, network, args)?
    } else if network.is_ton() {
        ton_claim(network, &config, &client, &original, args)?
    } else {
        evm_claim(&config, &client, &original, network, args)?
    };
    let mut raw_evidence = evidence.trust.clone();
    raw_evidence.push(iroha_sccp_wallet::journal::SccpEvidenceItemV1 {
        label: "source.verified_proof".to_owned(),
        bytes: evidence.source.proof.as_bytes().to_vec(),
    });
    if args.self_claim {
        let parameters = original.parameters(&client.sccp().capabilities()?)?;
        recipient_claim::require_recipient(
            &context.config().account,
            &payload,
            parameters.inbound_self_claim_fee,
        )?;
        let instructions = recipient_claim::instructions(
            &context.config().account,
            args.register_self,
            network,
            revision,
            payload,
            evidence,
        )?;
        let limits: Parameters = client.client().query_single(FindParameters)?;
        recipient_claim::require_block_room(&instructions, &limits)?;
        flows::taira(
            context,
            &original,
            &flow,
            Action::ProveInbound,
            instructions,
            raw_evidence,
        )?;
        return Ok(());
    }
    for advance in evidence.source.backfills {
        let outcome = flows::taira(
            context,
            &original,
            &flow,
            Action::Advance,
            vec![
                AdvanceSccpLightClientV1 {
                    network: network.source_chain(),
                    expected_state_hash: None,
                    advance,
                }
                .into(),
            ],
            raw_evidence.clone(),
        )?;
        if !flows::confirmed(outcome.as_ref()) {
            return Ok(());
        }
    }
    flows::taira(
        context,
        &original,
        &flow,
        Action::ProveInbound,
        vec![InstructionBox::from(SubmitSccpInboundMessageV1 {
            network,
            revision,
            payload,
            proof: evidence.source.proof,
        })],
        raw_evidence,
    )?;
    Ok(())
}

/// `iroha sccp light-client advance`: advance Taira's light client of a source chain toward its latest
/// finality, stepped to the light client's per-advance bounds; run it again while the light
/// client is still behind.
fn lc_advance<C: RunContext>(context: &mut C, args: &LcAdvanceArgs) -> Result<()> {
    use iroha::data_model::isi::sccp::AdvanceSccpLightClientV1;
    let configuration = context.sccp_config()?;
    let config = &configuration;
    let network = parse_source_chain(&args.network)?;
    let client = blocking(context)?;
    let profiles = light_client::active_profiles(&client, *context.config().network_id.as_bytes())?;
    let view = ToriiLightClient::read(&client, network, &profiles)?;
    let builder = evidence_builder(
        config,
        &client,
        &profiles,
        network,
        &args.rpc_url,
        args.beacon_url.as_deref(),
    )?;
    let advance = recipient_claim::verified_advance(&*builder, &view.replay()?, wall_clock_ms())?;
    context.finish(vec![InstructionBox::from(AdvanceSccpLightClientV1 {
        network,
        expected_state_hash: Some(view.light_client.state_hash),
        advance,
    })])
}

/// `iroha sccp light-client bootstrap build`: print the `InitializeLightClient` action of the latest finalized
/// source block with the default params, for `iroha sccp governance propose --actions`.
fn lc_bootstrap<C: RunContext>(context: &mut C, args: &LcBootstrapArgs) -> Result<()> {
    use iroha::data_model::sccp::{
        governance::{SccpGovernanceActionV1, SccpInitializeLightClientActionV1},
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
    };
    let configuration = context.sccp_config()?;
    let config = &configuration;
    let network = parse_source_chain(&args.network)?;
    let client = blocking(context)?;
    let profiles = light_client::active_profiles(&client, *context.config().network_id.as_bytes())?;
    let builder = evidence_builder(
        config,
        &client,
        &profiles,
        network,
        &args.rpc_url,
        args.beacon_url.as_deref(),
    )?;
    let params = SccpLightClientParamsV1::defaults_for(network)
        .ok_or_else(|| eyre!("{} has no light-client defaults", network.profile_key()))?;
    let now = wall_clock_ms();
    let bootstrap = iroha_sccp_rpc::builders::build_verified(
        &*builder,
        || builder.bootstrap(),
        |bootstrap| {
            iroha_sccp::light_client::verify_bootstrap_with_profiles(
                &profiles, network, &params, bootstrap, now,
            )
            .map(|_| ())
        },
    )?;
    let action = SccpGovernanceActionV1::InitializeLightClient(SccpInitializeLightClientActionV1 {
        network,
        expected: if args.reinitialize {
            SccpLcInitExpectationV1::Unusable
        } else {
            SccpLcInitExpectationV1::Absent
        },
        params,
        bootstrap,
    });
    context.print_data(&vec![action])
}

/// `iroha sccp lc-profile`: the `ActivateLightClientProfile` action of compiled profile
/// `version` of `network` (the newest compiled version by default), carrying the profile hash
/// this release compiles, for `iroha sccp governance propose --actions` (§4.13.2). Reviewers
/// rebuild it with their own release before the vote.
fn lc_profile_action(
    catalog: &SccpLcProfileCatalogV1<'_>,
    network: SccpNetworkV1,
    version: Option<u32>,
) -> Result<iroha::data_model::sccp::governance::SccpGovernanceActionV1> {
    use iroha::data_model::sccp::governance::{
        SccpActivateLightClientProfileActionV1, SccpGovernanceActionV1,
    };
    use iroha::data_model::sccp::light_client::sccp_lc_genesis_profile_version_v1;
    let version = version.unwrap_or_else(|| catalog.latest_version(network));
    let profile_hash = catalog.profile_hash(network, version).ok_or_else(|| {
        eyre!(
            "this release does not compile {} light-client profile version {version}",
            network.profile_key()
        )
    })?;
    if version == sccp_lc_genesis_profile_version_v1(network) {
        return Err(eyre!(
            "{} light-client profile v1 is active from genesis and requires no activation",
            network.profile_key()
        ));
    }
    Ok(SccpGovernanceActionV1::ActivateLightClientProfile(
        SccpActivateLightClientProfileActionV1 {
            network,
            version,
            profile_hash,
        },
    ))
}

/// Select one bounded catch-up step; untrusted discovery cannot make an ahead destination regress.
fn sync_target(from: u64, current: u64) -> Result<u64> {
    eyre::ensure!(
        from > 0 && current >= from,
        "discovery is older than the destination committee"
    );
    Ok(current
        .min(from.saturating_add(iroha_sccp::v1::destination::MAX_CERTIFICATES_PER_CALL as u64)))
}

/// `iroha sccp committee-sync`: submit one bounded catch-up step, then re-observe on the next run.
fn committee_sync<C: RunContext>(context: &mut C, args: &CommitteeSyncArgs) -> Result<()> {
    finalization::maintain(context, args)
}

/// `iroha sccp send`: check the route (§7.1 steps 1–2) and record the transfer.
fn send<C: RunContext>(context: &mut C, args: &SendArgs) -> Result<()> {
    record::send(context, args)
}

/// The transfer `send` submitted, as its committed record must show it.
struct SentTransfer {
    sender: iroha::data_model::account::AccountId,
    amount: u128,
    recipient: Vec<u8>,
}

impl SentTransfer {
    /// Whether `record` is this transfer: same sender, amount and recipient.
    fn matches(
        &self,
        record: &iroha::data_model::sccp::outbound::SccpOutboundMessageRecordV1,
    ) -> bool {
        record.sender == self.sender
            && record.amount == self.amount
            && iroha_sccp::v1::payload::SccpTransferPayloadV1::decode(&record.payload)
                .is_ok_and(|payload| payload.recipient.bytes == self.recipient)
    }
}

/// Polls of [`locate_sent`] before giving up (one second apart).
const LOCATE_ATTEMPTS: usize = 10;

/// Find the committed record of `sent` among the nonces of `(network, revision)` from
/// `first_nonce` (the revision's next nonce before submission), lowest nonce first.
fn locate_sent(
    client: &BlockingClient,
    step: &iroha_sccp_wallet::journal::SccpJournalStep,
    network: SccpNetworkV1,
    revision: u32,
    first_nonce: u64,
    sent: &SentTransfer,
) -> Result<iroha_sccp::api::SccpOutboundMessageViewV1> {
    for attempt in 0..LOCATE_ATTEMPTS {
        if let Some(view) =
            record::locate_sent_scan(step, network, revision, first_nonce, sent, |from_nonce| {
                Ok(client.sccp().outbound(
                    network,
                    revision,
                    from_nonce,
                    iroha_sccp::api::MAX_OUTBOUND_PAGE,
                )?)
            })?
        {
            return Ok(view);
        }
        if attempt + 1 < LOCATE_ATTEMPTS {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    Err(eyre!(
        "the transaction committed but no {} revision {revision} record from nonce {first_nonce} \
         matches it; rerun the same flow to resume retained discovery",
        network.profile_key()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_commands_bind_the_canonical_definition_and_use_root_fee_options() {
        use clap::Parser as _;
        use iroha::data_model::sccp::escrow::sccp_taira_kusd_asset_definition_id;

        let asset = sccp_taira_kusd_asset_definition_id();
        let id = asset.to_string();
        let register = ["sccp", "register-token", "--asset", id.as_str()];
        let paid = crate::Args::try_parse_from(
            ["iroha", "--fee-payer", "authority"]
                .into_iter()
                .chain(register),
        )
        .expect("account-funded registration");
        assert!(paid.fee_payment.sponsor_literal().unwrap().is_none());
        let crate::Command::Sccp(Command::RegisterToken(args)) = paid.command else {
            panic!("expected a token registration");
        };
        let instruction = args.registration();
        let payload = instruction
            .as_any()
            .downcast_ref::<RegisterSccpTokenV1>()
            .unwrap();
        assert_eq!(payload.asset_definition, asset);
        let unsigned = crate::Args::try_parse_from(
            ["iroha", "--emit-instructions"].into_iter().chain(register),
        )
        .expect("unsigned instruction");
        assert!(unsigned.emit_instructions);
        let lookup = crate::Args::try_parse_from(["iroha", "sccp", "token", "--asset", &id])
            .expect("public lookup");
        assert!(matches!(
            lookup.command,
            crate::Command::Sccp(Command::Token(args)) if args.asset == asset
        ));
    }

    #[test]
    fn token_commands_require_a_single_asset_definition_id() {
        use clap::Parser as _;

        #[derive(clap::Parser, Debug)]
        struct Cli {
            #[command(subcommand)]
            command: Command,
        }
        for action in ["register-token", "token"] {
            assert!(Cli::try_parse_from(["sccp", action]).is_err());
            for invalid in ["KUSD", "kusd#sora", ""] {
                assert!(Cli::try_parse_from(["sccp", action, "--asset", invalid]).is_err());
            }
            let id = iroha::data_model::sccp::escrow::SCCP_TAIRA_KUSD_ASSET_DEFINITION_ID_V1;
            assert!(Cli::try_parse_from(["sccp", action, "--asset", id, "--asset", id]).is_err());
        }
        let help = Cli::try_parse_from(["sccp", "register-token", "--help"])
            .expect_err("help exits before reading configuration");
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
        let text = help
            .to_string()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let fee = iroha_core::smartcontracts::isi::sccp::token_registration::REGISTRATION_FEE_XOR;
        assert!(text.contains(&format!("{fee} XOR plus the transaction fee")));
        assert!(text.contains("--emit-instructions"));
    }

    #[test]
    fn a_burn_is_claimable_from_every_revision_that_still_settles() {
        use iroha::data_model::sccp::{
            deployment::{
                SccpCommitteePinV1, SccpDeploymentV1, SccpTonCodeRefV1, SccpTonDeploymentV1,
            },
            registry::{SccpRouteActivationV1 as Activation, SccpRouteRevisionV1, SccpRouteV1},
        };
        let escrow = iroha::data_model::account::AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![21; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let mut route = SccpRouteV1::empty(SccpNetworkV1::TonMainnet, escrow).unwrap();
        let code = SccpTonCodeRefV1 {
            hash: [8; 32],
            depth: 1,
        };
        for (revision, activation) in [
            (1, Activation::Retired),
            (2, Activation::InboundOnly),
            (3, Activation::Paused),
            (4, Activation::Bidirectional),
            (5, Activation::Staged),
        ] {
            let mut record = SccpRouteRevisionV1::staged(
                revision,
                SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                    master_account: [1; 32],
                    minter_code: code,
                    wallet_code: code,
                    bucket_code: code,
                }),
                SccpCommitteePinV1 {
                    generation: 1,
                    committee_root: [2; 32],
                    until_ms: 100,
                    start_height: 5,
                },
                1_000,
                1,
            );
            record.activation = activation;
            route.revisions.insert(revision, record);
        }
        let claimable: Vec<u32> = claimable_revisions(&route).map(|r| r.revision).collect();
        assert_eq!(claimable, [4, 3, 2]);

        // The burn of the drained revision is found behind the live one.
        let read = |known: u32| {
            move |revision: &u32| {
                eyre::ensure!(
                    *revision == known,
                    "revision {revision}: no such transaction"
                );
                Ok(vec![7])
            }
        };
        assert_eq!(find_burn(claimable.clone(), read(2)).unwrap(), (2, vec![7]));
        let missing = find_burn(claimable, read(9)).unwrap_err().to_string();
        for revision in ["revision 4", "revision 3", "revision 2"] {
            assert!(missing.contains(revision), "{missing}");
        }
        assert!(find_burn(Vec::new(), read(1)).is_err());
    }

    #[test]
    fn claim_intent_binds_each_ordered_recovery_input() {
        use iroha::data_model::account::AccountId;
        use iroha_crypto::{Algorithm, KeyPair};
        let account = AccountId::new(
            KeyPair::from_seed(vec![21; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let other_account = AccountId::new(
            KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let network = SccpNetworkV1::EthereumMainnet;
        let original = claim_intent(network, "transaction", None, &account, true, true, 4).unwrap();
        let fields = norito::json!([network, "transaction", null, account, true, true, 4]);
        assert_eq!(
            original,
            flows::intent(&norito::json::to_vec(&fields).unwrap())
        );
        for changed in [
            claim_intent(
                SccpNetworkV1::BscMainnet,
                "transaction",
                None,
                &account,
                true,
                true,
                4,
            ),
            claim_intent(network, "other transaction", None, &account, true, true, 4),
            claim_intent(network, "transaction", Some(0), &account, true, true, 4),
            claim_intent(network, "transaction", None, &other_account, true, true, 4),
            claim_intent(network, "transaction", None, &account, false, true, 4),
            claim_intent(network, "transaction", None, &account, true, false, 4),
            claim_intent(network, "transaction", None, &account, true, true, 5),
        ] {
            assert_ne!(original, changed.unwrap());
        }
    }

    #[test]
    fn a_claim_takes_the_only_burn_and_asks_which_of_several() {
        use iroha_sccp::v1::{evm_abi::TransferToTairaLogV1, payload::SccpTransferPayloadV1};
        let burn = |index: u32, nonce: u64| {
            let raw = SccpTransferPayloadV1::inbound(
                SccpNetworkV1::EthereumMainnet,
                nonce,
                1,
                500,
                vec![0x55; 20],
                vec![0x66; 34],
            )
            .unwrap()
            .encode()
            .unwrap();
            let (topics, data) = TransferToTairaLogV1 {
                message_id: [0x47; 32],
                sender: [0x55; 20],
                nonce,
                payload: raw.clone(),
            }
            .encode();
            let log = iroha_sccp_rpc::evm::EvmLog {
                address: [0x33; 20],
                topics,
                data,
                log_index: Some(u64::from(index) + 90),
                transaction_index: Some(4),
                transaction_hash: Some([1; 32]),
                block_hash: Some([2; 32]),
                block_number: Some(3),
                removed: false,
            };
            ((index, log), raw)
        };
        let ((_, mut foreign), _) = burn(0, 1);
        foreign.data.push(0);
        let (first, first_raw) = burn(2, 7);
        let (second, second_raw) = burn(5, 8);
        let only = select_burn(vec![(0, foreign.clone()), first.clone()], None).unwrap();
        assert_eq!((only.log_index, &only.raw), (2, &first_raw));
        assert_eq!((only.emitter, only.payload.nonce), ([0x33; 20], 7));
        let several = vec![(0, foreign.clone()), first, second];
        let error = select_burn(several.clone(), None).unwrap_err().to_string();
        assert!(
            error.contains("2 (nonce 7") && error.contains("5 (nonce 8"),
            "{error}"
        );
        let chosen = select_burn(several.clone(), Some(5)).unwrap();
        assert_eq!((chosen.log_index, chosen.raw), (5, second_raw));
        // Neither a foreign log nor an absent one can be claimed.
        for index in [0, 1] {
            assert!(select_burn(several.clone(), Some(index)).is_err());
        }
        assert!(select_burn(vec![(0, foreign)], None).is_err());
    }

    #[test]
    fn finalize_refuses_a_different_message_before_destination_work() {
        assert!(require_requested_message(&[1; 32], &[1; 32]).is_ok());
        assert!(require_requested_message(&[1; 32], &[2; 32]).is_err());
    }

    #[test]
    fn claim_requires_an_inbound_payload_for_the_authenticated_route() {
        use iroha_sccp::v1::{payload::SccpTransferPayloadV1, proof::DestinationV1};
        let route = DestinationV1 {
            network: SccpNetworkV1::EthereumMainnet,
            route_revision: 7,
            destination_word: [3; 32],
        };
        let payload = SccpTransferPayloadV1::inbound(
            route.network,
            1,
            route.route_revision,
            10,
            vec![1; 20],
            vec![2; 32],
        )
        .unwrap();
        require_claim_route(&payload, route).unwrap();
        for changed in [
            DestinationV1 {
                network: SccpNetworkV1::BscMainnet,
                ..route
            },
            DestinationV1 {
                route_revision: 8,
                ..route
            },
        ] {
            assert!(require_claim_route(&payload, changed).is_err());
        }
        let outbound = SccpTransferPayloadV1::outbound(
            route.network,
            1,
            route.route_revision,
            1_000,
            10,
            vec![2; 32],
            vec![1; 20],
        )
        .unwrap();
        assert!(require_claim_route(&outbound, route).is_err());
    }

    #[test]
    fn committee_sync_bounds_progress_and_refuses_older_discovery() {
        assert_eq!(sync_target(1, 1).unwrap(), 1);
        assert_eq!(sync_target(1, 7).unwrap(), 7);
        assert_eq!(sync_target(1, 100).unwrap(), 17);
        assert_eq!(sync_target(u64::MAX - 1, u64::MAX).unwrap(), u64::MAX);
        assert!(sync_target(2, 1).is_err());
        assert!(sync_target(0, 1).is_err());
    }

    #[test]
    fn profile_activations_name_only_compiled_later_versions() {
        let catalog = SccpLcProfileCatalogV1::compiled();
        let error = lc_profile_action(&catalog, SccpNetworkV1::EthereumMainnet, None)
            .expect_err("this release compiles only version 1");
        assert!(error.to_string().contains("active from genesis"), "{error}");
        for network in [SccpNetworkV1::TonMainnet, SccpNetworkV1::TonTestnet] {
            let error = lc_profile_action(&catalog, network, Some(1)).expect_err("genesis");
            assert!(error.to_string().contains("active from genesis"), "{error}");
        }
        let error =
            lc_profile_action(&catalog, SccpNetworkV1::BscMainnet, Some(2)).expect_err("unknown");
        assert!(error.to_string().contains("does not compile"), "{error}");
        drop(
            lc_profile_action(&catalog, SccpNetworkV1::SoraTaira, Some(2))
                .expect_err("Taira has none"),
        );
    }

    #[test]
    fn testnet_profile_activation_uses_the_selected_versions_hash() {
        use iroha::data_model::sccp::governance::{
            SccpActivateLightClientProfileActionV1, SccpGovernanceActionV1,
        };
        use iroha_sccp::light_client::profile::TON_TESTNET;

        let next = TON_TESTNET.with_supported_until_ms(TON_TESTNET.supported_until_ms + 1);
        let versions = [TON_TESTNET, next];
        let catalog = SccpLcProfileCatalogV1 {
            ton_testnet: &versions,
            ..SccpLcProfileCatalogV1::compiled()
        };
        for version in [None, Some(2)] {
            let network = SccpNetworkV1::TonTestnet;
            assert_eq!(
                lc_profile_action(&catalog, network, version).unwrap(),
                SccpGovernanceActionV1::ActivateLightClientProfile(
                    SccpActivateLightClientProfileActionV1 {
                        network,
                        version: 2,
                        profile_hash: next.profile_hash(),
                    }
                )
            );
        }
        assert!(lc_profile_action(&catalog, SccpNetworkV1::TonMainnet, Some(2)).is_err());
    }

    #[test]
    fn recipients_are_encoded_per_target_codec() {
        let evm = parse_recipient(
            SccpNetworkV1::EthereumMainnet,
            &format!("0x{}", "11".repeat(20)),
        )
        .expect("evm");
        assert_eq!(evm, vec![0x11; 20]);
        assert!(parse_recipient(SccpNetworkV1::EthereumMainnet, &"00".repeat(20)).is_err());
        // EIP-55 test vector: checksummed, lower-case and upper-case spellings are accepted;
        // one flipped letter case is refused.
        let checksummed = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
        let expected =
            parse_recipient(SccpNetworkV1::EthereumMainnet, checksummed).expect("valid checksum");
        for spelling in [
            checksummed.to_ascii_lowercase(),
            format!("0x{}", checksummed[2..].to_ascii_uppercase()),
        ] {
            assert_eq!(
                parse_recipient(SccpNetworkV1::BscMainnet, &spelling).expect("one case"),
                expected
            );
        }
        let mistyped = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAeD";
        let error = parse_recipient(SccpNetworkV1::EthereumMainnet, mistyped)
            .expect_err("a flipped case bit fails the checksum");
        assert!(error.to_string().contains("EIP-55"), "{error}");
        for network in [SccpNetworkV1::EthereumMainnet, SccpNetworkV1::BscMainnet] {
            assert!(
                parse_recipient(network, &format!("41{}", "22".repeat(20))).is_err(),
                "a 21-byte address of the retired TRON codec is no EVM recipient"
            );
        }
        let ton = parse_recipient(SccpNetworkV1::TonMainnet, &format!("0:{}", "33".repeat(32)))
            .expect("ton");
        assert_eq!(&ton[..4], &[0; 4]);
        assert_eq!(ton.len(), 36);
        assert!(parse_recipient(SccpNetworkV1::TonMainnet, &"33".repeat(32)).is_err());
        // The raw and user-friendly spellings of one account name the same recipient; one
        // flipped character of the user-friendly form fails its checksum.
        let raw = "0:83dfd552e63729b472fcbcc8c45ebcc6691702558b68ec7527e1ba403a0f31a8";
        let friendly = "EQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqB2N";
        let expected = parse_recipient(SccpNetworkV1::TonMainnet, raw).expect("raw");
        assert_eq!(
            parse_recipient(SccpNetworkV1::TonMainnet, friendly).expect("user-friendly"),
            expected
        );
        let testnet_friendly = "kQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqKYH";
        assert_eq!(
            parse_recipient(SccpNetworkV1::TonTestnet, testnet_friendly)
                .expect("testnet-only address"),
            expected
        );
        assert!(parse_recipient(SccpNetworkV1::TonMainnet, testnet_friendly).is_err());
        let flipped = friendly.replacen('D', "E", 1);
        let error = parse_recipient(SccpNetworkV1::TonMainnet, &flipped)
            .expect_err("one flipped character fails the checksum");
        assert!(error.to_string().contains("checksum"), "{error}");
        assert!(
            parse_recipient(
                SccpNetworkV1::TonMainnet,
                "kQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqKYH"
            )
            .is_err(),
            "a testnet-only address is no mainnet recipient"
        );
        assert!(
            parse_recipient(SccpNetworkV1::TonMainnet, &format!("0:{}", "00".repeat(32))).is_err()
        );
    }

    #[test]
    fn a_solana_recipient_is_a_wallet() {
        let network = SccpNetworkV1::SolanaMainnet;
        // The Ed25519 base point: some key signs for it.
        let mut wallet = [0x66_u8; 32];
        wallet[0] = 0x58;
        let text = iroha_sccp::solana::address::encode(&wallet);
        assert_eq!(parse_recipient(network, &text).unwrap(), wallet);
        assert!(parse_recipient(network, &hex::encode(wallet)).is_err());
        assert!(parse_recipient(network, &text[1..]).is_err());
        let program = iroha_sccp_rpc::solana::addresses::TOKEN_PROGRAM;
        let account = iroha_sccp_rpc::solana::addresses::token_account(&wallet, &program).unwrap();
        let account = iroha_sccp::solana::address::encode(&account);
        let error = parse_recipient(network, &account).unwrap_err();
        assert!(error.to_string().contains("no key can sign"), "{error}");
    }

    #[test]
    fn retained_attestors_give_back_the_same_committee() {
        let attestors = SccpAttestors {
            network_id: [1; 32],
            instance: [2; 32],
            generation: 3,
            keys: vec![vec![4; 48], vec![5; 48]],
        };
        let kept = norito::json::to_vec(&attestors).unwrap();
        let kept: SccpAttestors = norito::json::from_slice(&kept).unwrap();
        assert_eq!(kept, attestors);
        let view = kept.view().unwrap();
        assert_eq!((view.generation, view.keys.len()), (3, 2));
        let short = SccpAttestors {
            keys: vec![vec![4; 47]],
            ..attestors
        };
        assert!(short.view().is_err());
    }

    #[test]
    fn networks_words_and_current_proof_heights_parse() {
        assert_eq!(
            parse_network("ton-testnet").expect("ton testnet"),
            SccpNetworkV1::TonTestnet
        );
        assert_eq!(
            parse_network("bsc-mainnet").expect("bsc"),
            SccpNetworkV1::BscMainnet
        );
        assert_eq!(
            parse_network("ton-testnet-kusd").expect("ton testnet KUSD"),
            SccpNetworkV1::TonTestnetKusd
        );
        assert_eq!(
            parse_source_chain("ton-testnet").expect("ton testnet"),
            SccpNetworkV1::TonTestnet
        );
        let route = parse_source_chain("ton-testnet-kusd").expect_err("a route, not a chain");
        assert!(
            route
                .to_string()
                .contains("its light client is `ton-testnet`")
        );
        assert!(parse_network("sora-taira").is_err());
        assert!(
            parse_network("tron-mainnet").is_err(),
            "SCCP v1 has no TRON profile"
        );
        assert_eq!(parse_word(&"ab".repeat(32)).expect("word"), [0xab; 32]);
        assert!(parse_word("ab").is_err());
        assert_eq!(
            parse_proof_height("record").expect("record"),
            SccpProofHeightV1::Record
        );
        assert_eq!(
            parse_proof_height("9").expect("height"),
            SccpProofHeightV1::At(9)
        );
        for invalid in [
            "own",
            "later",
            "0",
            "+1",
            " 1",
            "1 ",
            "18446744073709551616",
        ] {
            assert!(parse_proof_height(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            parse_direction("inbound").expect("inbound"),
            SccpDirection::Inbound
        );
        assert!(parse_direction("both").is_err());
    }

    #[test]
    fn sent_transfers_match_their_committed_record() {
        use iroha::data_model::{
            account::AccountId,
            sccp::outbound::{SccpOutboundMessageRecordV1, SccpOutboundStatusV1},
        };
        use iroha_sccp::v1::payload::SccpTransferPayloadV1;
        let account = |seed: u8| {
            let key_pair = iroha_crypto::KeyPair::try_from_seed(
                vec![seed; 32],
                iroha_crypto::Algorithm::Ed25519,
            )
            .expect("seed");
            AccountId::new(key_pair.public_key().clone())
        };
        let payload = |recipient: [u8; 20]| {
            SccpTransferPayloadV1::outbound(
                SccpNetworkV1::EthereumMainnet,
                4,
                1,
                9,
                15,
                vec![1; 32],
                recipient.to_vec(),
            )
            .and_then(|payload| payload.encode())
            .expect("payload")
        };
        let record =
            |sender: AccountId, amount: u128, recipient: [u8; 20]| SccpOutboundMessageRecordV1 {
                network: SccpNetworkV1::EthereumMainnet,
                revision: 1,
                nonce: 4,
                height: 3,
                commitment_index: 0,
                deadline_ms: 9,
                sender,
                amount,
                payload: payload(recipient),
                leaf: [0; 32],
                status: SccpOutboundStatusV1::Recorded,
            };
        let sent = SentTransfer {
            sender: account(1),
            amount: 15,
            recipient: vec![0x11; 20],
        };
        assert!(sent.matches(&record(account(1), 15, [0x11; 20])));
        assert!(!sent.matches(&record(account(2), 15, [0x11; 20])));
        assert!(!sent.matches(&record(account(1), 16, [0x11; 20])));
        assert!(!sent.matches(&record(account(1), 15, [0x22; 20])));
    }

    #[test]
    fn source_builders_cover_every_source_chain() {
        let config = iroha_sccp_wallet::config::SccpClientConfig::from_user(
            iroha::config::sccp::SccpClientConfigUser::default(),
            std::path::Path::new("client.toml"),
        )
        .unwrap();
        let network = |network, rpc_url| {
            source_builder(
                &config,
                &iroha_sccp::light_client::profile::GENESIS_PROFILES,
                network,
                rpc_url,
                None,
            )
            .expect("builder")
            .network()
        };
        assert_eq!(
            network(SccpNetworkV1::TonMainnet, ""),
            SccpNetworkV1::TonMainnet
        );
        // Invalid explicit endpoints and non-source networks are refused before RPC.
        assert!(
            source_builder(
                &config,
                &iroha_sccp::light_client::profile::GENESIS_PROFILES,
                SccpNetworkV1::EthereumMainnet,
                "not a URL",
                None
            )
            .is_err()
        );
        assert!(
            source_builder(
                &config,
                &iroha_sccp::light_client::profile::GENESIS_PROFILES,
                SccpNetworkV1::SoraTaira,
                "https://taira.invalid",
                None
            )
            .is_err()
        );
    }

    #[test]
    fn creation_bytecode_must_match_the_locked_artifact() {
        locked_creation_keccak().expect("the lock pins the SccpTairaXor creation hash");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("creation.hex");
        std::fs::write(&path, "0x6080\n").expect("write");
        let error = locked_creation_bytecode(&path).expect_err("not the locked artifact");
        assert!(
            error.to_string().contains("differs from the locked"),
            "{error}"
        );
        std::fs::write(&path, "not hex").expect("write");
        assert!(locked_creation_bytecode(&path).is_err());
        assert!(locked_creation_bytecode(&dir.path().join("missing.hex")).is_err());
    }

    #[test]
    fn sccp_commands_parse() {
        use clap::Parser as _;
        #[derive(clap::Parser, Debug)]
        struct Cli {
            #[command(subcommand)]
            command: Command,
        }
        assert!(
            Cli::try_parse_from([
                "sccp",
                "send",
                "--network",
                "ethereum-mainnet",
                "--amount",
                "1.5",
                "--recipient",
                "0x1111111111111111111111111111111111111111",
            ])
            .is_err(),
            "send requires independent origin and destination observation"
        );
        Cli::try_parse_from(["sccp", "rotations", "--after-generation", "3"]).expect("rotations");
        Cli::try_parse_from(["sccp", "recent", "--direction", "inbound", "--limit", "5"])
            .expect("recent");
        Cli::try_parse_from(["sccp", "proof", "--message-id", "00"]).expect("proof");
        Cli::try_parse_from(["sccp", "finality", "--height", "1"]).expect("finality");
        Cli::try_parse_from(["sccp", "finality"]).expect("latest finality");
        assert!(Cli::try_parse_from(["sccp", "finality", "--height", "0"]).is_err());
        Cli::try_parse_from(["sccp", "committee", "--generation", "1"]).expect("native committee");
        assert!(Cli::try_parse_from(["sccp", "committee", "--generation", "0"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["sccp", "fast-pause", "status"])
                .unwrap()
                .command,
            Command::FastPause(fast_pause::Command::Status)
        ));
        assert!(matches!(
            Cli::try_parse_from(["sccp", "evidence", "anchor", "1"])
                .unwrap()
                .command,
            Command::Evidence(evidence::Command::Anchor(AnchorArgs { height })) if height.get() == 1
        ));
        assert!(Cli::try_parse_from(["sccp", "evidence", "anchor", "0"]).is_err());
        let public =
            iroha_crypto::KeyPair::from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .to_string();
        let hash = iroha_crypto::Hash::new(b"selected original").to_string();
        for command in [
            "send",
            "finalize",
            "committee-sync",
            "claim",
            "control",
            "deployment",
            "burn",
            "void",
            "refund",
        ] {
            let mut args = vec!["sccp", command];
            match command {
                "control" => args.push("apply"),
                "deployment" => args.push("verify"),
                _ => {}
            }
            args.extend(["--rpc-url", "http://localhost:8545"]);
            if !["claim", "deployment", "send", "refund"].contains(&command) {
                args.extend(["--key-file", "key"]);
            }
            if ["finalize", "void", "refund"].contains(&command) {
                args.extend(["--message-id", "00"]);
            } else {
                args.extend(["--network", "ethereum-mainnet"]);
            }
            if command == "claim" {
                args.extend(["--tx-hash", "00"]);
            }
            if command == "send" {
                args.extend([
                    "--amount",
                    "1.5",
                    "--recipient",
                    "0x1111111111111111111111111111111111111111",
                ]);
            }
            if command == "burn" {
                args.extend(["--amount", "1.5"]);
            }
            if ["control", "deployment", "burn"].contains(&command) {
                args.extend(["--revision", "1"]);
            }
            assert!(
                Cli::try_parse_from(&args).is_err(),
                "independent origin is mandatory for {command}"
            );
            args.extend([
                "--signed-genesis",
                "genesis.nrt",
                "--genesis-manifest",
                "genesis.json",
                "--genesis-public-key",
                &public,
                "--genesis-hash",
                &hash,
                "--at-height",
                "2",
                "--world-snapshot",
                "world.nrt",
                "--world-schema-hash",
                &hash,
            ]);
            Cli::try_parse_from(&args).expect("complete independent origin flags");
            if command == "deployment" {
                args[1] = "control";
                args[2] = "status";
                Cli::try_parse_from(&args).expect("control status is read-only and needs no key");
            }
        }
        Cli::try_parse_from(["sccp", "governance", "show", "00"]).expect("proposal show");
        for retired in ["roster", "roster-sync", "key", "bridge-key", "bridge-keys"] {
            assert!(Cli::try_parse_from(["sccp", retired]).is_err());
        }
        assert!(
            Cli::try_parse_from([
                "sccp",
                "proof",
                "--message-id",
                "00",
                "--attestation",
                "own"
            ])
            .is_err()
        );
    }
}
