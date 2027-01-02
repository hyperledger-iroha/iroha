"""Produce a fresh Taira deployment bundle offline on the validator host.

Only the native release generates or consumes signing material. No service is
stopped or started here. The caller selects an authorized fresh installation
before calling this module and retains the run directory for the validators.
"""
from __future__ import annotations

import base64
from collections import Counter
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import time
import tomllib

from taira_constants import CHAIN_DISCRIMINANT, CHAIN_ID, PEER_COUNT, RESET_ORIGIN, SLUGS, canonical_network_id
from taira_kusd_commission import XMSS_AT_ONCE, XMSS_TIMEOUT
from taira_kusd_custody import OPERATOR


RUNTIME_ROOT = Path("/data/taira-kusd/private/runtime/taira-public-reset")
INROU_CANARY = Path("/data/taira-kusd/private/runtime/taira-inrou-canary")
INROU_ASSETS = Path("/data/taira-kusd/private/runtime/taira-inrou-assets")
DEFAULT_ORIGINS = tuple(f"https://{role}.sora.org/" for role in SLUGS)
ALTERNATE_P2P_PORT = 25337
# Pin both the selected marker and the exact runtime compiled by the native signer.
# A smaller founding recipe cannot supply these SCCP routes, private payments and the token registration later.
# Any change to the selected additions requires a new BRIDGE_SELECTION id here.
# Polls share the anonymous ballot budget but confer no Parliament powers.
BRIDGE_FOUNDATION = ('runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1', ('--sccp-testnets', '--private-payments', '--application-polls=ml-dsa-65', '--sccp-token-registration'))
# The id that the programs give for the recipe above. This is the first print, from 210a1e2534. It is fixed only when the
# build with the SCCP keys of the generator and with these scripts prints the same.
BRIDGE_SELECTION = 'e4b5a5a11e02ed06b891fc37cf40dad7715f6785112c2f8458807ec7291c1ad3'
# The shortest gap between two blocks while work is waiting, for full blocks too. Without work no block is made, so this
# is no block time. Only block 1 can set it. The number is that of Taira's own template and fits the share of the disk.
# The generator writes 1 second on its own. The number stands by name in the list for the signature.
BLOCK_CADENCE_MS = 4000

# The races need some steps of the runtime after block 1, and the only chance to plan them without a vote is block 1.
# A step that lacks a support at its height only waits. The steps are planned for a ledger that holds only what genesis
# and the installation wrote. So all of them come before the network opens, and the heights are low.
# One row for each step in their order: the name, the lowest height at which it may become active, and the evidence, a
# file below this source tree and its SHA-256, which goes into genesis as the qualification of the step. `None` is not
# filled in yet, and nothing is founded with it. No other heights are allowed. Nothing else in the scripts counts the
# steps: another one needs a row here and a row in `RACE_PLACES`. The last one takes the old table of the races away.
# Parliament cannot open without it.
RACE_STEPS = (
    ("kernel", 26, ("configs/soranexus/taira/races/kernel.json",
        "cfa3ce2105d98b44e65568a937b4dd39577cd61ade20af4074b229cd57f63aa6")),
    ("cutover", 50, ("configs/soranexus/taira/races/cutover.json",
        "5c7e5e11bf36567c4f589d2fa3c2f9436f27a5feecfa4e3a172ad9f86378ffb2")),
    ("lifecycle", 74, ("configs/soranexus/taira/races/lifecycle.json",
        "9384c92c76c28450f11cff0e72609447894f398409993608fb92b0ec0cac754a")),
    ("start", 98, ("configs/soranexus/taira/races/start.json",
        "f49c0be07d574b9713b2dddf738b9ca1500f0446cbf80b2d881e83284398cc8b")),
    ("race_cutover", 122, ("configs/soranexus/taira/races/race_cutover.json",
        "1bf68cd40874f3c142b447d4483dcb75a4f0bd8e2d7bad543fe821ecff060448")),
    ("retire", 146, ("configs/soranexus/taira/races/retire.json",
        "87170cad32b7437489dafa4c2e8dfecbc9970b8812678cce00844ca4a8fdf68d")),
)
# The two options of `race-plan` for each step, and the three fields of its plan: the height, the qualification and the
# selection that the step leads to. A plan with any other field, or without one of these, is refused.
RACE_PLACES = {
    "kernel": ("--kernel-height", "--kernel-qualification",
               "kernel_height", "kernel_qualification", "kernel_selection"),
    "cutover": ("--cutover-height", "--cutover-qualification",
                "cutover_height", "cutover_qualification", "keyed_selection"),
    "lifecycle": ("--stock-heights", "--stock-qualifications",
                  "stock.lifecycle_height", "stock.lifecycle_qualification", "stock.lifecycle_selection"),
    "start": ("--stock-heights", "--stock-qualifications",
              "stock.start_height", "stock.start_qualification", "stock.start_selection"),
    "race_cutover": ("--stock-heights", "--stock-qualifications",
                     "stock.cutover_height", "stock.cutover_qualification", "stock.cutover_selection"),
    "retire": ("--stock-retire-height", "--stock-retire-qualification",
               "stock.retire.height", "stock.retire.qualification", "stock.retire.selection"),
}
RACE_PARAMETER = "runtime_upgrade_to_keyed_v1"
# The notice before a step and the number of heights in which it can still become active. The defaults of the program
# are those of a main network: days instead of 30 minutes.
NOTICE = ("runtime_upgrade_policy_v1", {"activation": {"approval_cushion_ms": 0, "blocks": 1, "ms": 1_800_000},
                                        "disable": {"approval_cushion_ms": 0, "blocks": 1, "ms": 1_800_000},
                                        "support_window_blocks": 10_800})
# The draw that seats the validators of each epoch and the bodies of Parliament: with ML-DSA-65 keys instead of a
# threshold key (BLS). It exists from block 1 or never.
DRAW = ("sumeragi_pq_beacon", "v1")
# The commands of the signed programs for the races and for the proofs with ML-DSA-65, first the program.
COMMANDS = {
    "race-plan": ("iroha", "taira", "race-plan"),
    "race-fees": ("iroha", "taira", "check-race-fees"),
}
# What genesis does in readable form. Everything else is refused, because the race steps are planned for a ledger with
# nothing else in it.
PLAIN_INSTRUCTIONS = {
    "ActivateFeeSponsorProgramRevision", "ActivatePublicLaneValidator", "CreateFeeSponsorProgram",
    "EnrollFeeSponsorBeneficiary", "EnsureAlias", "FundFeeSponsorProgram", "Grant", "Mint", "Register",
    "RegisterCitizen", "RegisterPublicLaneValidator", "Revoke", "SetAssetDefinitionAlias",
    "StageFeeSponsorProgramRevision",
}
PLAIN_KINDS = {"Register": {"Account", "AssetDefinition", "Domain", "Role"}, "Mint": {"Asset"},
               "Grant": {"Permission", "Role", "RolePermission"}, "Revoke": {"Permission", "Role", "RolePermission"}}
# The steps bring the rules for these permissions, so nobody holds one before.
LATER_PERMISSIONS = ("CanReadStateRow", "CanReadStateScope", "CanPublishContentBundle")
# The accounts that may register a trigger after block 1: nobody. Only genesis can bring this list in. After that only a
# holder of `CanSetParameters` can change it, which is the SCCP operator.
TRIGGER_POLICY = ("trigger_registration_policy_v1", [])
# The validators vote with ML-DSA-65: the algorithm, the length of 1,952 bytes, and the key.
VOTING_KEY = re.compile("ee01a00f[0-9A-F]{3904}")
# Every validator also has one-time keys (XMSS) for the proofs that anyone can check, one for each height up to
# 2**(depth - 1), which is 8,388,608: 388 days of work without a break at a gap of 4 seconds, and far more than the disk
# holds. Each step of the depth doubles the time that making them takes: an estimated 8 to 30 minutes here, one to four
# hours at 27. `XMSS_TIMEOUT` is the limit of one round, and `XMSS_AT_ONCE` says how many make theirs in it.
XMSS_DEPTH = 24
# Where the generator (`iroha_deploy::genesis::outbound`) leaves the private half of the SCCP key (BLS) of each
# validator, the field of [sumeragi] that names the folder, and the public file beside the folder, which holds `key`
# and `validator` as they stand in `sccp_outbound_seats_v1`. Both paths start in the network folder, with {index} from
# 0 to 3. The founding moves each folder and file to its lasting place and writes the field before the seating reads it.
OUTBOUND_KEYS = ("runtime/peer{index}/sccp-outbound", "sccp_outbound_dir", "runtime/peer{index}/sccp-outbound.public.json")
# Every ordinary signing algorithm of Iroha 3 in canonical order (`iroha_crypto::Algorithm::ALL`). Accounts and
# transactions may use only what the signed genesis admits. The policy does not touch the validator key rules.
SIGNING_ALGORITHMS = (
    "ed25519", "secp256k1", "bls_normal", "bls_small", "ml-dsa",
    "gost3410-2012-256-paramset-a", "gost3410-2012-256-paramset-b", "gost3410-2012-256-paramset-c",
    "gost3410-2012-512-paramset-a", "gost3410-2012-512-paramset-b", "sm2", "ml-dsa-87", "aigis-sig2-sm3",
)
# The initial executor lets an account pass on these permissions only if it holds them, and this release completes no
# Parliament vote on a new network. One that nobody receives in genesis can therefore never be given out later. Genesis
# gives them to the SCCP operator, which hands them to the accounts that do the work: its key stays with its owner,
# and no machine of the network holds it.
OPERATOR_PARAMETER = "sccp_test_network_operator"
FIRST_PERMISSIONS = (
    "CanBindSorafsAlias", "CanDeclareSorafsCapacity", "CanSubmitSorafsTelemetry", "CanFileSorafsCapacityDispute",
    "CanIssueSorafsReplicationOrder", "CanSetSorafsPricing", "CanSetSorafsReservePolicy", "CanManageSorafsModeration",
    "CanManageSorafsPopRegistry", "CanOperateSorafsPopIssuer", "CanUpsertSorafsProviderCredit",
    "CanManageSorafsStreamTokenGateway", "CanManageSorafsProofOutcomePolicy", "CanManageSorafsReputationJournalPolicy",
    "CanRecordSorafsReputationJournal", "CanResolveSorafsCapacityDispute", "CanManageConfidentialParams",
    "CanProposeRuntimeChangeSet", "CanManageSoranetVpnQuoteIssuers", "CanIngestSoranetPrivacy", "CanRegisterOracleFeed",
    "CanProposeOracleChange", "CanRollbackOracleChange", "CanResolveOracleDispute", "CanManageTwitterBindings",
    "CanResolveEscrowDispute", "DpnAdmin",
    # The executor never lets a holder pass on these two. The SCCP operator keeps them.
    "CanManageRoles", "CanManageFxCorridors",
    # The founding tool gives these to the faucet account. See `SERVICE_PERMISSIONS`.
    "CanEnactGovernance", "CanSetParameters", "CanSetHijiriParameters", "CanReadAllLedgerData", "CanManageSoracloud",
    "CanManageVerifyingKeys", "CanManageSmartContractCode", "CanGrantSmartContractCodeManagement",
)
# The owner decided on 2 January 2027 that the operator also governs the one FHE policy of this network. The service does
# not exist yet, but only a holder can pass this on, so it is now or never. `seat-parliament` writes the grant.
FHE_GOVERNANCE = {"name": "CanGovernSoracloudFhe", "payload": {
    "schema_version": 1, "service_name": "taira_fhe_check", "policy_name": "taira_bfv_exact_lift"}}
# Every validator loads the keys of these two services and answers the internet, so their accounts keep only what the
# service does. The founding tool makes the faucet account the administrator of the network, and genesis undoes that.
# The faucet only sends tokens. It never enrolls anybody in the sponsor program, so it does not keep that right either.
SERVICE_PERMISSIONS = {
    "faucet": set(),
    "account_onboarding": {"CanEnrollFeeSponsorProgram", "CanManageAccountAlias", "CanRegisterAccount",
                           "CanPublishSpaceDirectoryManifestForAccountDomain"},
}
# What a transaction costs, in XOR (`root_fees_v1`): with "races" its instructions and its work, so that a driver can
# afford every step of a disputed race, and with "bytes" mostly its size. The generator writes "bytes", and the founding
# replaces it with `FEE_CHOICE`. `taira_price.py` can set either of them later.
FEES = {
    "bytes": {"base_fee": "0", "per_byte_fee": "0.000182465", "per_instruction_fee": "0",
              "per_gas_unit_fee": "0.000000051"},
    "races": {"base_fee": "0", "per_byte_fee": "0", "per_instruction_fee": "0.0001",
              "per_gas_unit_fee": "0.000000005"},
}
FEE_CHOICE = "races"
# The program that pays the fee when a new account is registered. Its sponsor is the genesis account, which fills it
# with 100,000,000 XOR. These limits replace the higher ones of the generator, so that the program lasts for all
# accounts. They are in XOR, and an epoch here is the number of blocks that the generator writes.
SPONSOR_PROGRAM = "default"
SPONSOR_EPOCH_BLOCKS = 3600
SPONSOR_LIMITS = {"per_transaction": "20", "per_block": "100", "per_beneficiary_epoch": "50",
                  "per_program_epoch": "1000", "reserve_floor": "1"}
# Whether the operator may change this program and create others for the same sponsor after the founding. Only the
# genesis account could do it otherwise. Nothing else depends on this line: with False, genesis gives it to nobody.
OPERATOR_MANAGES_SPONSOR = True
# What block 1 gives to the SCCP operator, in XOR, so that the operator key can pay for its own transactions, for example
# a change of the prices. Nobody else can send it anything before the faucet opens.
OPERATOR_XOR = "10000"
# An account without any right. It sends the supports for the race steps, and a small transaction when a block has to come
# and nobody makes one, so the operator key is not needed for that. Its key is made on the Mac and stays there. This is the
# public half. Nothing is founded with `None`.
CLOCK_KEY = "ed01201CBA71FA32F920F56867A68C2206A41BCEE309AA55F79E659FCC3F1B0DF91C63"
CLOCK_XOR = "100"
# The program keeps the movements of XOR and KUSD of one transaction for the proofs of execution (FASTPQ), at most 16
# (`FastpqSourcePolicyV1::bootstrap`). If one transaction of block 1 holds more, block 1 is valid, but the producer of
# these proofs stops there and no validator ever makes one. A bond and the money of the sponsor program each move once.
MOVEMENTS_PER_TRANSACTION = 16
MOVING_KINDS = ("Mint", "Burn", "Transfer")
MOVING_INSTRUCTIONS = ("RegisterCitizen", "RegisterPublicLaneValidator", "FundFeeSponsorProgram")
# The test coins that the native programs give out in block 1: the amount, how many accounts get it, and which. The
# founding refuses any other amount. A service account gets 10 XOR more for its fees.
STARTING_XOR = (("1000000000", 2, "the faucet and the account that opens new accounts, each"),
                ("100000000", 1, "the sponsor program"),
                ("10200000", 4, "each of the four validators, for its two bonds of 5,100,000 each"),
                ("5100000", 4, "each of the four validators, which it can spend"),
                ("1001000", 16, "each of the 16 first citizens, of which 1,000,000 are its bond"),
                ("10", 3, "each of the three service accounts, for fees"))
STARTING_KUSD = (("1000000000", 1, "the faucet"),)
# The bond rules of the validators. Nobody else can become one, because there are only four places.
VALIDATOR_PLACES = {"max_validators": 4, "min_self_bond": "5000000"}
# Data spaces beside `universal`, by their name hash. `bpng` joins the network later and needs its publisher now.
# A transaction may grant for one known data space only, and a genesis has no room for more transactions. So the
# operator holds these through a role, and passes them on one by one.
PUBLISHER_ROLE = "space_directory_publisher"
DATASPACES = {"dpn": 9884542487407331249, "is2": 9700280040122529948, "public": 3023328293465740382,
              "cbsi": 6983892400042691068, "is": 6647857470246403404, "bpng": 8648377547929788715}
# What Kagami leaves to the defaults of the program, by table of a validator config.
VALIDATOR_SETTINGS = {
    # The most memory, in bytes, that the reads of one validator may hold together. Then the most disk space for files
    # that strangers attach and for reports of provers, where the defaults are 1 GiB and 256 MiB.
    "torii": {"query_fanout_max_retained_bytes": 2_560_000_000, "attachments_global_max_bytes": 268_435_456,
              "zk_prover_reports_max_bytes": 67_108_864},
    # The most disk space, in bytes, for the published data that one validator keeps, and for one paid stream in it.
    # All four share one disk with two older networks. The defaults are 32 GiB and 6 GiB. Each operator may raise
    # these later with a restart, since genesis does not contain them.
    "torii.da_ingest": {"source_storage_budget_bytes": 3_221_225_472, "stream_storage_budget_bytes": 1_610_612_736},
    # The lanes of `universal` name no module of their own. Without this line the program refuses every support of a
    # validator for a runtime step that stands in genesis, so no such step could ever begin. The value is part of the
    # policy that genesis binds: all four need it before the signature, and nobody can add it later.
    "nexus.governance": {"default_module": "parliament"},
}
# What Kagami writes with a value of its own, which the founding replaces.
REPLACED_SETTINGS = {
    # How many transactions may wait at one validator, in all and from one account. Kagami writes 20,000 for both.
    # These values keep room for every account. Each operator may change them later with a restart.
    "queue": {"capacity": 1024, "capacity_per_user": 256},
}
# Kagami writes no header line for these tables. Of the second it writes only the modules.
TABLES_WITHOUT_HEADER = ("zk.fastpq.producer", "nexus.governance")
# Which form of the producer of the FASTPQ proofs this release founds: "on" or "still". A measurement with optimized
# programs decides before the founding, because a validator has one processor for everything, its votes included.
FASTPQ_FORM = "on"
# "on" proves with one thread, and the limits are those of the program. "still" proves nothing: block 1 holds more than
# one of both, and the producer does not repeat this refusal before the next start of the program.
FASTPQ_PRODUCER = {
    "on": {"worker_threads": 1},
    "still": {"worker_threads": 1, "max_source_entries": 1, "max_source_statements": 1},
}
# The instructions that genesis stores as a native frame and not as readable JSON. A frame could hide a grant, so every
# other one is refused.
NATIVE_INSTRUCTIONS = (
    "iroha.set_key_value", "consensus::RegisterConsensusKey",
    "iroha.instruction.v1::verifying_keys::RegisterVerifyingKey", "iroha.instruction.v1::zk::RegisterZkAsset",
    "iroha.instruction.v1::sccp::InitializeSccpV1", "iroha.sorafs.v1.provider_admission.initialize",
)
ORACLE_STAGES = ("Intake", "RulesCommittee", "CopReview", "TechnicalAudit", "PolicyJury", "Enactment")
# The council, the three storage providers with their owners, and the compliance role. Only public data. A provider
# that is missing here can join only through a vote that this release cannot complete.
SORAFS = Path(__file__).resolve().parents[1] / "configs/soranexus/taira/sorafs_founding.json"
# These name one storage provider. Governance allocates the identities, so genesis reserves some for later.
PROVIDER_PERMISSIONS = (
    "CanCompleteSorafsReplicationOrder", "CanManageSorafsStreamTokenCustody", "CanOperateSorafsStreamToken",
    "CanCheckSorafsStreamToken", "CanOperateSorafsRepair", "CanRecordSorafsProofOutcome",
)
RESERVED_PROVIDERS = tuple(hashlib.sha256(f"taira:sorafs:reserved-provider:v1:{number}".encode()).digest()
                           for number in range(1, 17))


def _directory(path: Path) -> None:
    """Match the native producer's owner-only directory requirements."""
    info = path.lstat()
    if (path.resolve(strict=True) != path or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700):
        raise ValueError(f"expected a direct owner-only directory at {path}")


def _file(path: Path, mode: int | None = 0o600) -> os.stat_result:
    """Check custody without reading the contents of private files."""
    info = path.lstat()
    if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
            or info.st_nlink != 1 or not info.st_size or path.resolve(strict=True) != path
            or info.st_mode & 0o022 or mode is not None and stat.S_IMODE(info.st_mode) != mode):
        raise ValueError(f"invalid Taira input or output at {path}")
    return info


def _replace(path: Path, text: str, mode: int = 0o600) -> None:
    """Exchange a file as a whole."""
    new = path.with_name(path.name + ".new")
    with os.fdopen(os.open(new, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, mode),
                   "w", encoding="utf-8") as written:
        written.write(text)
        written.flush()
        os.fsync(written.fileno())
    os.chmod(new, mode)
    os.replace(new, path)


def _run(output: Path, step: str, *command, pass_fds=(), report=False, cwd: Path | None = None):
    """Keep native diagnostics private. Never interpolate child output into errors."""
    log = output / f"{step}.log"
    with os.fdopen(os.open(log, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600), "wb") as err:
        try:
            child = subprocess.run(
                [str(arg) for arg in command], cwd=cwd or output, umask=0o077, pass_fds=pass_fds,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE if report else subprocess.DEVNULL,
                stderr=err, check=True, timeout=1200,
            )
            if report:
                return json.loads(child.stdout)
        except (subprocess.SubprocessError, ValueError, OSError):
            raise RuntimeError(f"Taira {step} failed. Inspect the private log at {log}") from None


def _private_folder(folder: Path) -> None:
    """An owner-only folder with nothing but owner-only files. Errors never say what lies in it."""
    _directory(folder)
    files = [entry.lstat() for entry in folder.iterdir()]
    if not files or any(not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o600
                        or info.st_uid != os.geteuid() or info.st_nlink != 1 for info in files):
        raise ValueError(f"expected only owner-only files in {folder}")


def _workspace(output: Path, iroha: Path, path: Path) -> None:
    """Use the operator's guest workspace, or build it once from the pinned host assets."""
    if path == INROU_CANARY and not os.path.lexists(path):
        kernel = INROU_ASSETS / "vmlinux-x86_64"
        rootfs = INROU_ASSETS / "rootfs-x86_64.ext4"
        initrd = INROU_ASSETS / "initrd-x86_64.img"
        for source in (kernel, rootfs, initrd):
            _file(source, None)
        _run(output, "inrou-workspace", iroha, "taira", "inrou-workspace",
             "--kernel", kernel, "--rootfs", rootfs, "--initrd", initrd, "--output-dir", path,
             "--json")
    for directory, expected in (
        (path, {"container_manifest.json", "service_manifest.json", "bundle.tgz", "inrou"}),
        (path / "inrou", {"x86_64"}),
        (path / "inrou/x86_64", {"vmlinux", "rootfs.ext4", "initrd.img"}),
    ):
        _directory(directory)
        if set(os.listdir(directory)) != expected:
            raise ValueError(f"unexpected or incomplete Inrou workspace at {directory}")
        for name in expected - {"inrou", "x86_64"}:
            _file(directory / name)


def _units(output: Path, bin_dir: Path) -> list[str]:
    """Use the unit renderer embedded in the signed release. Each validator has this one unit for good."""
    directory = output / "units-initial"
    _run(output, "units-initial", bin_dir / "iroha", "taira", "public-reset", "prepare-validator-units",
         "--import-root", bin_dir.parent.parent, "--source-manifest", output / "source-manifest.json",
         "--network-dir", output / "network", "--output-dir", directory)
    _directory(directory)
    units = [directory / (role.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service") for role in SLUGS]
    for unit in units:
        _file(unit, 0o644)
    return [str(path) for path in units]


def _network_id(network: Path) -> str:
    path = network / "genesis.expected_hash"
    if _file(path).st_size != 75:
        raise ValueError("generated NetworkId length differs")
    identity = path.read_bytes().decode("ascii")
    return canonical_network_id(identity.removesuffix("\n"))


def require_selection() -> None:
    """The controller asks first as well, so that a release without the id never uses up an attempt."""
    if not re.fullmatch("[0-9a-f]{64}", BRIDGE_SELECTION or ""):
        raise ValueError("the runtime selection id of this release is not filled in yet")
    _race_steps()
    if CLOCK_KEY is None:
        raise ValueError("the public key of the account that sends the supports for the race steps is not filled in yet")
    if not isinstance(CLOCK_KEY, str) or not re.fullmatch("ed0120[0-9A-F]{64}", CLOCK_KEY) or CLOCK_KEY == OPERATOR:
        raise ValueError("the account that sends the supports needs an Ed25519 public key of its own, in capital letters")

def _clock_command(iroha: Path) -> list:
    return [iroha, "--machine", "tools", "address", "convert", CLOCK_KEY, "--network-prefix", CHAIN_DISCRIMINANT,
            "--format", "json"]


def clock_account(iroha: Path) -> str:
    """The account of `CLOCK_KEY`, as the program writes it. This changes nothing."""
    try:
        child = subprocess.run([str(word) for word in _clock_command(iroha)], env={"PATH": "/usr/bin:/bin"},
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
                               timeout=60)
        report = json.loads(child.stdout)
        account, prefix = (report["i105"][name] for name in ("value", "network_prefix"))
    except (subprocess.SubprocessError, OSError, ValueError, KeyError, TypeError):
        raise ValueError("the program does not accept the public key of the account that sends the supports") from None
    if not isinstance(account, str) or not account or prefix != CHAIN_DISCRIMINANT:
        raise ValueError("the account that sends the supports does not belong to this network")
    return account


def choices() -> list[str]:
    """What block 1 decides on its own, in the words that the owner reads before the signature."""
    def lasts(blocks: int) -> str:
        minutes = blocks * BLOCK_CADENCE_MS / 60_000
        return f"{minutes / 60:.1f} hours" if minutes >= 120 else f"{minutes:.0f} minutes"
    fees, limits, last = FEES[FEE_CHOICE], SPONSOR_LIMITS, RACE_STEPS[-1][1]
    return [
        f"Shortest gap between two blocks while work is waiting: {BLOCK_CADENCE_MS / 1000:g} seconds. Without work no "
        "block is made. This is the value of the Taira template. It can be changed until the signature, and never after it.",
        f"A transaction costs {fees['base_fee']} XOR, and {fees['per_byte_fee']} per byte, {fees['per_instruction_fee']} "
        f"per instruction and {fees['per_gas_unit_fee']} per unit of work.",
        f'The sponsor program "{SPONSOR_PROGRAM}" pays at most {limits["per_transaction"]} XOR per transaction and '
        f'{limits["per_block"]} per block. In {SPONSOR_EPOCH_BLOCKS:,} blocks, which last at least '
        f'{lasts(SPONSOR_EPOCH_BLOCKS)}, it pays at most {limits["per_beneficiary_epoch"]} for one account and '
        f'{limits["per_program_epoch"]} in all.',
        "The key of the SCCP operator administers the network. It sets the fees and the other parameters, opens and "
        "closes routes and pools, and gives out rights and roles. It manages verifying keys, the code of contracts, the "
        f"one FHE policy and SoraFS, and publishes for the data spaces {', '.join(DATASPACES)}.",
        "All rights of the SCCP operator by name: " + ", ".join(sorted(
            {row["name"] for row in _first_permissions()} | {FHE_GOVERNANCE["name"]}
            | ({"CanManageFeeSponsorProgram"} if OPERATOR_MANAGES_SPONSOR else set()))) + ".",
        "With CanManageFeeSponsorProgram the SCCP operator may change the sponsor program and create others for the "
        "same sponsor." if OPERATOR_MANAGES_SPONSOR else "Only the genesis account may change this program.",
        f"The SCCP operator gets {int(OPERATOR_XOR):,} XOR, so that the operator key can pay for its own transactions, "
        "for example a change of the prices.",
        f"An account without any right gets {int(CLOCK_XOR):,} XOR. It sends the supports for the race steps, and small "
        "transactions when a block has to come. Its key stays on the Mac. "
        + (f"Public key: {CLOCK_KEY}" if CLOCK_KEY else "THE KEY IS NOT MADE YET."),
        "Test coins in block 1: " + "; ".join(
            f"{int(amount):,} {asset} for {who}" for asset, rows in (("XOR", STARTING_XOR), ("KUSD", STARTING_KUSD))
            for amount, _, who in rows) + ".",
        f"The network has exactly {VALIDATOR_PLACES['max_validators']} places for validators, and these four take them.",
        "Nobody may register a trigger after block 1, until the SCCP operator allows an account to. Only a contract that "
        "Parliament has accepted may bring its own.",
        "Steps of the runtime make the races possible. Each comes at its block or later, and only after the four "
        f"validators have supported it: {', '.join(f'{name} {height}' for name, height, _ in RACE_STEPS)}. Block {last} comes "
        f"{lasts(last)} after block 1 at the earliest, and only if enough transactions ask for blocks. No step comes "
        f"earlier than {NOTICE[1]['activation']['ms'] // 60_000} minutes after the time that stands in block 1.",
    ]


def _race_steps() -> list[tuple[str, int, str]]:
    """Name, height and qualification of every step, after each evidence was compared with its SHA-256."""
    if missing := [name for name, _, evidence in RACE_STEPS if evidence is None]:
        raise ValueError(f"the evidence of the race steps is not filled in yet: {', '.join(missing)}")
    sums = [digest for _, _, (_, digest) in RACE_STEPS]
    if (any(not re.fullmatch("[0-9a-f]{64}", digest) or not int(digest, 16) for digest in sums)
            or len(set(sums)) != len(sums)):
        raise ValueError("every race step needs evidence of its own with its SHA-256")
    for name, _, (path, digest) in RACE_STEPS:
        evidence = Path(__file__).resolve().parents[1] / path
        if not stat.S_ISREG(evidence.lstat().st_mode) or hashlib.sha256(evidence.read_bytes()).hexdigest() != digest:
            raise ValueError(f"the evidence of the race step {name} is not the file with this SHA-256")
    return [(name, height, digest) for name, height, (_, digest) in RACE_STEPS]


def _race_options(steps) -> list:
    """The options of `race-plan`. Some take the values of several steps."""
    options = {}
    for name, *values in steps:
        for option, value in zip(RACE_PLACES[name], values):
            options.setdefault(option, []).append(value)
    return [word for option, values in options.items() for word in (option, *values)]


def _plan_fields(plan: dict, place: str = "") -> dict:
    """Every field of a plan by its whole name, so that nothing in it can stay unseen."""
    found = {}
    for field, value in plan.items():
        inner = _plan_fields(value, f"{place}{field}.") if isinstance(value, dict) else None
        found.update(inner or {place + field: value})
    return found


def planned_steps(plan: dict) -> list[dict]:
    """The steps in a plan, in our order, after each of them was compared with `RACE_STEPS`."""
    fields, steps = _plan_fields(plan) if isinstance(plan, dict) else {}, _race_steps()
    places = {name: RACE_PLACES[name][2:] for name, _, _ in steps}
    if (fields.keys() != {"baseline", "schema", *(field for place in places.values() for field in place)}
            or fields["baseline"] != BRIDGE_SELECTION):
        raise ValueError("the race steps of genesis must start from our foundation and have the form of this release")
    found = [(name, *(fields[field] for field in places[name])) for name, _, _ in steps]
    if [row[:3] for row in found] != steps:
        raise ValueError("the race steps of genesis must have the heights and the evidence of this script")
    selections = [BRIDGE_SELECTION, *(selection for *_, selection in found)]
    if (any(not isinstance(value, str) or not re.fullmatch("[0-9a-f]{64}", value) for value in selections)
            or len(set(selections)) != len(selections)):
        raise ValueError("every race step of genesis must lead to a selection of its own")
    return [{"name": name, "height": height, "qualification": digest, "predecessor": before, "successor": after}
            for (name, height, digest, after), before in zip(found, selections)]


def _compact(value) -> str:
    """JSON as the native programs write it into a parameter."""
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def _plan_races(output: Path, bin_dir: Path, manifest: Path) -> dict:
    """Let the program derive the steps from our table, and put them with the draw into the unsigned genesis."""
    folder = output / "race-plan"
    program, *command = COMMANDS["race-plan"]
    _run(output, "race-plan", bin_dir / program, *command, "--taira-foundation", "--pq-beacon",
         *_race_options(_race_steps()), "--output", folder)
    _directory(folder)
    if {entry.name for entry in folder.iterdir()} != {"genesis-custom.json", "parameter.norito", "schema.hex"}:
        raise ValueError(f"unexpected race plan in {folder}")
    _file(folder / "genesis-custom.json")
    text = (folder / "genesis-custom.json").read_text("utf-8")
    added = json.loads(text)
    # The program compares the payload with its own text, byte for byte.
    if text != _compact(added) + "\n" or set(added) != {RACE_PARAMETER, DRAW[0]} or any(
            not isinstance(row, dict) or row.keys() != {"id", "payload"} or row["id"] != name
            for name, row in added.items()):
        raise ValueError("the race plan must hold the steps and the draw, in the compact form of the program")
    text = manifest.read_text("utf-8")
    document = json.loads(text)
    parameters = document["transactions"][0].get("parameters") or {}
    custom = parameters.get("custom") or {}
    # The program reads the steps only behind these two. It sorts the parameters by name.
    if not {BRIDGE_FOUNDATION[0], NOTICE[0]} <= custom.keys() or any(
            name in text for name in (*added, "runtime_provenance_policy_v1")):
        raise ValueError("genesis is not ready for the race plan: the foundation and the notice must stand in the "
                         "first transaction, and nothing may have set steps, a draw or endorsements before")
    marks = {json.dumps(f"payload of {name}"): _compact(row["payload"]) for name, row in added.items()}
    custom.update({name: {"id": name, "payload": f"payload of {name}"} for name in added})
    parameters["custom"] = dict(sorted(custom.items()))
    text = json.dumps(document, ensure_ascii=False, indent=2) + "\n"
    for mark, payload in marks.items():
        before, after = text.split(mark)
        text = before + payload + after
    _replace(manifest, text, stat.S_IMODE(_file(manifest, None).st_mode))
    return {name: row["payload"] for name, row in added.items()}


def _check_race_fees(output: Path, bin_dir: Path, manifest: Path) -> None:
    """Let the program decide on the real unsigned parameters whether the fees allow the races."""
    path = output / "race-fees.json"
    _replace(path, _compact(json.loads(manifest.read_bytes())["transactions"][0]["parameters"]["custom"]) + "\n")
    program, *command = COMMANDS["race-fees"]
    _run(output, "race-fees", bin_dir / program, *command, "--custom", path)


def _require_races(manifest: Path, planned: dict) -> None:
    """Genesis must have the draw with ML-DSA-65 keys and our steps, and nothing that they are not planned for."""
    _file(manifest, None)
    text = manifest.read_bytes()
    document = json.loads(text)
    name, value = DRAW
    if text.count(name.encode()) != 2 or _parameter(document, name) != value:   # The name and the id.
        raise ValueError("genesis must select the draw with ML-DSA-65 keys exactly once")
    if json.dumps(_parameter(document, NOTICE[0]), sort_keys=True) != json.dumps(NOTICE[1], sort_keys=True):
        raise ValueError("genesis must give 30 minutes of notice and 10,800 heights for each step, as Taira does")
    plan = _parameter(document, RACE_PARAMETER)
    if plan != planned[RACE_PARAMETER]:
        raise ValueError("genesis has other race steps than the program has planned")
    planned_steps(plan)
    for transaction in document["transactions"]:
        for row in transaction.get("instructions") or []:
            # `_require_first_permissions` checks the frames.
            if isinstance(row, dict) and (not row.keys() <= PLAIN_INSTRUCTIONS or any(
                    not (row.get(kind) or {}).keys() <= known for kind, known in PLAIN_KINDS.items())):
                raise ValueError(f"genesis does something that the race steps are not planned for: {json.dumps(row)[:200]}")
    for name in LATER_PERMISSIONS:
        if name.encode() in text:
            raise ValueError(f"genesis must not name {name}, which would stop a race step")


def _generate(output: Path, bin_dir: Path, base_port: int, p2p_port: int,
              sccp_operator: str | None = None) -> str:
    """Found a new NPoS root and atomically publish the seated genesis identity last."""
    if BRIDGE_FOUNDATION is None:
        raise ValueError("the founding recipe of this release is not chosen yet")
    require_selection()
    if sccp_operator is None:
        raise ValueError("a founding needs the public key of the SCCP operator")
    network = output / "network"
    manifest = network / "genesis.json"
    kagami = bin_dir / "kagami"
    clock = clock_account(bin_dir / "iroha")
    _run(output, "network", kagami, "sora-network", "generate", "--profile", "nexus",
         "--peers", 4, "--block-cadence-ms", BLOCK_CADENCE_MS, "--mldsa-validators",
         "--chain-id", CHAIN_ID, "--bind-host", "127.0.0.1", "--public-host", "127.0.0.1",
         "--base-api-port", base_port, "--base-p2p-port", p2p_port, "--out-dir", network)
    _directory(network)
    _place_outbound_keys(network)
    _add_settings(network)
    keys = _voting_keys(network)
    before = _network_id(network)
    _run(output, "parliament", bin_dir / "iroha", "--config", network / "client.toml",
         "taira", "seat-parliament", "--localnet-dir", network,
         "--sccp-operator-public-key", sccp_operator, "--fhe-governor-public-key", sccp_operator,
         *BRIDGE_FOUNDATION[1])
    _give_first_permissions(manifest, clock)
    # What is wrong already must not cost the hours that the one-time keys take.
    _require_first_permissions(manifest, clock)
    _require_money(manifest)
    _require_bridges(manifest)
    planned = _plan_races(output, bin_dir, manifest)
    _check_race_fees(output, bin_dir, manifest)
    _require_voters(manifest, keys)
    _require_races(manifest, planned)
    _require_cadence(manifest)
    rows = _enroll(output, kagami, keys)
    _run(output, "sign-genesis", kagami, "genesis", "sign", manifest,
         "--private-key-file", network / "genesis.private_key",
         "--config", network / "peer0.toml", "--out-file", network / "genesis.signed.nrt",
         "--bound-manifest-out", manifest,
         "--nexus-context-output", network / "nexus-amx-context.v1.bin",
         "--sccp-reset-history", output / "sccp-reset-history", "--fresh-sccp-reset-nonce",
         # The signer finds the seat of each row by its voting key. The order of the rows means nothing, but the
         # text must be compact, with sorted fields.
         "--xmss-roster", json.dumps(rows, sort_keys=True, separators=(",", ":")),
         "--expected-hash-out", network / "genesis.expected_hash", "--replace-expected-hash", before)
    after = _network_id(network)
    if before == after:
        raise ValueError("Parliament seating did not change the signed genesis identity")
    _require_settings(network)
    _require_first_permissions(manifest, clock)
    _require_money(manifest)
    _require_bridges(manifest)
    _require_voters(manifest, keys)
    _require_races(manifest, planned)
    _require_cadence(manifest)
    _require_one_time_keys(manifest, rows)
    _require_algorithms(manifest)
    _take_seats(output, bin_dir, after, keys)
    return after


def _issuer(output: Path, role: str) -> Path:
    """Where a validator keeps its one-time keys as long as the network lives.

    A copy could sign one height twice, which gives the key away. So nothing may copy, pack or upload this folder.
    The folder of a broken attempt is never used again.
    """
    return output / "xmss" / role / "xmss-issuer-v1"


def _outbound(output: Path, role: str) -> Path:
    """Where a validator keeps the private half of its SCCP key. Nothing may pack or upload this folder either.

    The one exception is `outbound.key`, and only with the owner's own yes. `outbound-record.norito` is never copied:
    with an older one the validator could sign the same height twice. Nothing of `_issuer` is ever copied.
    """
    return output / "outbound" / role


def _outbound_public(output: Path, role: str) -> Path:
    """What the generator says about the key in `_outbound`."""
    return output / "outbound" / f"{role}.json"


def _place_outbound_keys(network: Path) -> None:
    """Move the SCCP key that the generator has made for each validator to its lasting place."""
    (network.parent / "outbound").mkdir(mode=0o700)
    for index, role in enumerate(SLUGS):
        made, public = (network / OUTBOUND_KEYS[part].format(index=index) for part in (0, 2))
        _private_folder(made)
        _file(public, None)
        made.rename(_outbound(network.parent, role))
        public.rename(_outbound_public(network.parent, role))


def _seat(output: Path, role: str) -> Path:
    """Where a validator gets the key with which it confirms results, and its part of the draw.

    The installer moves this folder into the working directory of the validator. There is only ever one of it, so
    nothing may copy, pack or upload it. A broken attempt keeps its own, and the next attempt makes new ones, because
    its network has another id. Only `pins.norito` and `export/enrollment.norito` are public.
    """
    return output / "pq" / role / "pq-finality"


def enrollment_command(program: Path, network_id: str, authority: str, key: str, *, decisions: bool) -> list:
    """One validator keeps the public file of every decision, from block 1 on. The others need none of them to run."""
    return [program, "enroll", "--network-id", network_id, "--genesis-authority", authority, "--validator", key,
            "--replicas", len(SLUGS) - 1, "--retain-public-stock", *([] if decisions else ["--omit-decision-export"])]


def pins_command(program: Path, network_id: str, genesis: Path, digest: str, enrollments: list[Path]) -> list:
    return [program, "pins", "--genesis", genesis, "--genesis-sha256", digest, "--network-id", network_id,
            "--chain", CHAIN_ID, *(item for path in enrollments for item in ("--enrollment", path))]


def _private_tree(folder: Path) -> None:
    """Owner-only folders and files at every depth, each file with one name. The installer demands the same."""
    _directory(folder)
    for path in folder.rglob("*"):
        info = path.lstat()
        directory = stat.S_ISDIR(info.st_mode)
        if (info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != (0o700 if directory else 0o600)
                or not directory and (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1)):
            raise ValueError(f"expected only owner-only folders and files in {folder}")


def _take_seats(output: Path, bin_dir: Path, network_id: str, keys: list[str]) -> None:
    """Every validator makes its own key, and then all four write down the same list of the public halves.

    This needs the signed genesis, because each key belongs to exactly this network.
    """
    network, program = output / "network", bin_dir / "iroha3d_taira"
    genesis, authority = network / "genesis.signed.nrt", network / "genesis.public_key"
    for path in (genesis, authority):
        _file(path, None)
    (output / "pq").mkdir(mode=0o700)
    for role, key in zip(SLUGS, keys, strict=True):
        folder = _seat(output, role).parent
        folder.mkdir(mode=0o700)
        _run(output, f"seat-{role}", *enrollment_command(program, network_id, authority.read_text().strip(), key,
                                                         decisions=role == SLUGS[0]), cwd=folder)
        _private_tree(_seat(output, role))
    digest = hashlib.sha256(genesis.read_bytes()).hexdigest()
    enrollments = [_seat(output, role) / "export/enrollment.norito" for role in SLUGS]
    for role in SLUGS:
        _run(output, f"pins-{role}", *pins_command(program, network_id, genesis, digest, enrollments),
             cwd=_seat(output, role).parent)
    seat_rows(output)


def seat_rows(output: Path) -> list[dict]:
    """What the signed inventory of the installer must say about the four seats."""
    rows = []
    for role in SLUGS:
        seat = _seat(output, role)
        _private_tree(seat)
        for path in (seat / "pins.norito", seat / "export/enrollment.norito"):
            _file(path)
        rows.append({"validator": role, "source_path": str(seat),
                     "pins_sha256": hashlib.sha256((seat / "pins.norito").read_bytes()).hexdigest(),
                     "enrollment_sha256": hashlib.sha256((seat / "export/enrollment.norito").read_bytes()).hexdigest()})
    if len({row["enrollment_sha256"] for row in rows}) != len(rows):
        raise ValueError("every validator must confirm results with a key of its own")
    if len({row["pins_sha256"] for row in rows}) != 1:
        raise ValueError("the validators must have the same list of keys")
    return rows


def _voting_keys(network: Path) -> list[str]:
    """The public voting key of every validator, in the order of the seats."""
    keys = [tomllib.loads(config).get("public_key") for config in _configs(network)]
    if not all(isinstance(key, str) and VOTING_KEY.fullmatch(key) for key in keys) or len(set(keys)) != len(keys):
        raise ValueError("every validator must vote with an ML-DSA-65 key of its own")
    return keys


def _child_setup():
    """What each child does before it becomes Kagami: it gives way to the older networks here, and never outlives us.

    Without the second part, a worker that is killed would leave four programs busy for hours with keys that nobody
    may use any more.
    """
    parent, prctl = os.getpid(), None
    if sys.platform == "linux":
        # Everything is looked up before the fork. The child only calls.
        prctl = ctypes.CDLL(None).prctl
        prctl.argtypes = (ctypes.c_int, ctypes.c_ulong)

    def setup():
        os.nice(10)
        # 1 is PR_SET_PDEATHSIG. It does not notice a parent that has ended before this call.
        if prctl is not None and (prctl(1, signal.SIGKILL) or os.getppid() != parent):
            os._exit(1)
    return setup


def _start_enrollment(output: Path, kagami: Path, role: str, key: str) -> subprocess.Popen:
    _issuer(output, role).parent.mkdir(mode=0o700)
    streams = [os.open(output / f"xmss-{role}.{kind}",
                       os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600) for kind in ("json", "log")]
    try:
        return subprocess.Popen(
            [str(kagami), "xmss", "enroll", "--issuer-dir", str(_issuer(output, role)),
             "--validator-public-key", key, "--tree-depth", str(XMSS_DEPTH)],
            cwd=output, umask=0o077, stdin=subprocess.DEVNULL, stdout=streams[0], stderr=streams[1],
            preexec_fn=_child_setup())
    finally:
        for stream in streams:
            os.close(stream)


def _enroll(output: Path, kagami: Path, keys: list[str]) -> list[dict]:
    """Make the one-time keys of all validators, `XMSS_AT_ONCE` at the same time, and return their public rows.

    A failure, the time limit and an interruption end all of them. Nothing has been signed by then.
    """
    (output / "xmss").mkdir(mode=0o700)
    children, shown, started, stopped = {}, None, time.monotonic(), []
    waiting = list(zip(SLUGS, keys, strict=True))
    # Only noted here, so that no signal can come between the start of a child and its entry in `children`.
    handlers = {number: signal.signal(number, lambda number, _: stopped.append(number))
                for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)}
    try:
        while not stopped:
            if all(child.returncode == 0 for child in children.values()):
                for role, key in waiting[:XMSS_AT_ONCE]:
                    children[role] = _start_enrollment(output, kagami, role, key)
                del waiting[:XMSS_AT_ONCE]
                limit = len(children) // XMSS_AT_ONCE * XMSS_TIMEOUT
            running = [child for child in children.values() if child.poll() is None]
            minutes = int(time.monotonic() - started) // 60
            for role, child in children.items():
                if child.returncode or child.returncode is None and minutes * 60 >= limit:
                    raise RuntimeError(f"Taira xmss-{role} {'failed' if child.returncode else 'took too long'}. "
                                       f"Inspect the private log at {output / f'xmss-{role}.log'}")
            # The controller repeats this line at the terminal. Once the connection has ended, nobody can receive it,
            # and the error stops the founding here, before the signature.
            line = (f"[Taira] One-time keys of the validators: {len(children) - len(running)} of {len(keys)} "
                    f"ready after {minutes} minutes (estimate: under one hour)")
            if line != shown:
                print(line, file=sys.stderr, flush=True)
                shown = line
            if not running:
                if not waiting:
                    break
                continue
            try:
                running[0].wait(1)
            except subprocess.TimeoutExpired:
                pass
    finally:
        for child in children.values():
            child.kill()
        for child in children.values():
            child.wait()
        for number, handler in handlers.items():
            signal.signal(number, handler)
    if stopped:
        raise SystemExit(f"stopped by signal {stopped[0]} before the signature")
    for role in SLUGS:
        _private_folder(_issuer(output, role))
    return _public_rows(output, keys)


def _public_rows(output: Path, keys: list[str]) -> list[dict]:
    """One row from every validator, with its own voting key and one-time keys that no other validator has."""
    rows = []
    for role, key in zip(SLUGS, keys, strict=True):
        path = output / f"xmss-{role}.json"
        _file(path)
        try:
            row = json.loads(path.read_bytes())
        except ValueError:
            row = None
        if (not isinstance(row, dict) or row.keys() != {"validator", "xmss_key_hex"} or row["validator"] != key
                or not isinstance(row["xmss_key_hex"], str) or not re.fullmatch("[0-9a-f]{80}", row["xmss_key_hex"])):
            raise ValueError(f"expected one public XMSS key of {role} in {path}")
        rows.append(row)
    if len({row["xmss_key_hex"] for row in rows}) != len(keys):
        raise ValueError("two validators must never share one XMSS key")
    return rows


def _sorafs(account: str | None = None) -> tuple[list[bytes], list]:
    """The provider identities, and the instructions that found SoraFS with `account` as compliance operator."""
    data = json.loads(SORAFS.read_bytes())
    role = data["register_compliance_role"]
    admission = data["initialize_provider_admission"]
    digest = hashlib.sha256(base64.b64decode(admission, validate=True)).hexdigest()
    providers = [bytes.fromhex(provider["provider_id_hex"]) for provider in data["providers"]]
    if (data["schema"] != "taira.sorafs.founding-file.v1"
            or role["Register"]["Role"]["grant_to"] != "LEDGER_ADMINISTRATOR"
            or digest != data["initialize_provider_admission_sha256"]
            or len(data["register_owner_accounts"]) != len(providers) or sorted(set(providers)) != providers
            or set(providers) & set(RESERVED_PROVIDERS)):
        raise ValueError(f"invalid SoraFS founding data in {SORAFS.name}")
    role["Register"]["Role"]["grant_to"] = account
    return providers, [*data["register_owner_accounts"], role, admission]


def _first_permissions() -> list[dict]:
    """Every permission that only genesis can bring onto the network, as the native JSON writes it."""
    return [*({"name": name, "payload": None} for name in FIRST_PERMISSIONS),
            *({"name": "CanVoteOracleChangeStage",
               "payload": {"stage": {"oracle_change_stage": stage, "value": None}}}
              for stage in ORACLE_STAGES),
            {"name": "CanManageAccountAlias", "payload": {"scope": {"scope": "dataspace", "value": 0}}},
            {"name": "CanPublishSpaceDirectoryManifest", "payload": {"dataspace": 0}},
            *({"name": name, "payload": {"provider_id": [provider.hex().upper()]}}
              for provider in (*_sorafs()[0], *RESERVED_PROVIDERS) for name in PROVIDER_PERMISSIONS)]


def _publisher_role(account: str) -> dict:
    permissions = [{"name": "CanPublishSpaceDirectoryManifest", "payload": {"dataspace": dataspace}}
                   for dataspace in sorted(DATASPACES.values())]
    return {"Register": {"Role": {"id": PUBLISHER_ROLE, "permissions": permissions, "grant_to": account}}}


def _operator(document: dict) -> tuple[list, int, str]:
    """The SCCP operator that genesis names: the instructions that register it, its place there and the account."""
    named = [custom[OPERATOR_PARAMETER]["payload"] for transaction in document["transactions"]
             for custom in [(transaction.get("parameters") or {}).get("custom") or {}] if OPERATOR_PARAMETER in custom]
    found = [(rows, place) for transaction in document["transactions"]
             for rows in [transaction.get("instructions") or []] for place, row in enumerate(rows)
             if isinstance(row, dict) and ((row.get("Register") or {}).get("Account") or {}).get("id") in named]
    if len(named) != 1 or len(found) != 1:
        raise ValueError(f"genesis must name and register one SCCP operator, found {len(named)} and {len(found)}")
    return *found[0], named[0]


def _grant(account: str, permission: dict) -> dict:
    return {"Grant": {"Permission": {"destination": account, "object": permission}}}


def _first_instructions(account: str) -> list:
    """What genesis does for the SCCP operator, in this order, after it has registered the account and given it its XOR."""
    return [*(_grant(account, permission) for permission in _first_permissions()),
            _publisher_role(account), *_sorafs(account)[1]]


def _first_money(document: dict, operator: str, clock: str) -> list:
    """The XOR of the SCCP operator, then the account that sends the supports and its XOR."""
    asset = _parameter(document, "root_fees_v1")["fee_asset_id"]

    def mint(account: str, amount: str) -> dict:
        return {"Mint": {"Asset": {"destination": f"{asset}#{account}", "object": amount}}}
    return [mint(operator, OPERATOR_XOR),
            {"Register": {"Account": {"controller": None, "id": clock, "label": None, "metadata": {}, "opaque_ids": [],
                                      "uaid": None}}},
            mint(clock, CLOCK_XOR)]


def _movements(transaction: dict) -> int:
    """How often a transaction of genesis moves, creates or destroys XOR or KUSD."""
    return sum(name in MOVING_INSTRUCTIONS or name in MOVING_KINDS and "Asset" in row[name]
               for row in transaction.get("instructions") or [] if isinstance(row, dict) for name in row)


def _require_movements(document: dict) -> None:
    """Refuse a transaction that moves money too often for the proofs of execution."""
    for number, transaction in enumerate(document["transactions"], 1):
        if (found := _movements(transaction)) > MOVEMENTS_PER_TRANSACTION:
            raise ValueError(f"transaction {number} of {len(document['transactions'])} of genesis moves money {found} times. "
                             f"With more than {MOVEMENTS_PER_TRANSACTION} the validators never make a proof of execution")


def _sponsor(document: dict) -> dict:
    """The one revision of the one sponsor program that genesis founds."""
    found = [(name, row[name]) for transaction in document["transactions"]
             for row in transaction.get("instructions") or [] if isinstance(row, dict)
             for name in row if "FeeSponsorProgram" in name]
    made = {name: value for name, value in found}
    try:
        revision = made["StageFeeSponsorProgramRevision"]["revision"]
        program = revision["program_id"]
        if (sorted(name for name, _ in found) != ["ActivateFeeSponsorProgramRevision", "CreateFeeSponsorProgram",
                                                  "FundFeeSponsorProgram", "StageFeeSponsorProgramRevision"]
                or program["name"] != SPONSOR_PROGRAM or revision["revision"] != 1
                or made["CreateFeeSponsorProgram"]["program"]["id"] != program
                or made["FundFeeSponsorProgram"]["program_id"] != program
                or made["ActivateFeeSponsorProgramRevision"] != {
                    "activate_at_height": 1, "program_id": program, "revision": 1}):
            raise KeyError
        budget, = revision["asset_budgets"]
        if (budget.keys() != {"asset_definition_id", "epoch_length_blocks", *SPONSOR_LIMITS}
                or budget["asset_definition_id"] != _parameter(document, "root_fees_v1")["fee_asset_id"]):
            raise KeyError
    except (KeyError, TypeError, ValueError):
        raise ValueError(f"genesis must found exactly one sponsor program, {SPONSOR_PROGRAM}, with one budget in XOR") from None
    return revision


def _sponsor_grants(document: dict, account: str) -> list:
    """What `OPERATOR_MANAGES_SPONSOR` gives to the SCCP operator."""
    sponsor = _sponsor(document)["program_id"]["sponsor"]
    return [_grant(account, {"name": "CanManageFeeSponsorProgram", "payload": {"sponsor": sponsor}})
            ] if OPERATOR_MANAGES_SPONSOR else []


def _require_fees(document: dict, choice: str) -> dict:
    """The fees of genesis, which must be those of `choice`."""
    fees = _parameter(document, "root_fees_v1")
    found = {name: fees.get(name) for name in FEES[choice]}
    if found != FEES[choice]:
        raise ValueError(f'genesis must have the fees "{choice}" of this script, found {json.dumps(found)}')
    return fees


def _require_money(manifest: Path) -> None:
    """Genesis must have the chosen fees, and the sponsor program must not pay more than `SPONSOR_LIMITS`."""
    _file(manifest, None)
    document = json.loads(manifest.read_bytes())
    _require_fees(document, FEE_CHOICE)
    _require_movements(document)
    budget = _sponsor(document)["asset_budgets"][0]
    for name, wanted in {**SPONSOR_LIMITS, "epoch_length_blocks": SPONSOR_EPOCH_BLOCKS}.items():
        if type(budget[name]) is not type(wanted) or budget[name] != wanted:
            raise ValueError(f"the sponsor program {SPONSOR_PROGRAM} must have {name} {wanted}, found {budget[name]}")
    served = [row["EnrollFeeSponsorBeneficiary"].get("beneficiary") for transaction in document["transactions"]
              for row in transaction.get("instructions") or [] if isinstance(row, dict) and "EnrollFeeSponsorBeneficiary" in row]
    if sorted(served) != sorted(_services(manifest.parent)):
        raise ValueError("the sponsor program must pay for exactly the faucet account and the onboarding account")
    fee_asset = _parameter(document, "root_fees_v1")["fee_asset_id"]
    found = Counter(("XOR" if mint["destination"].split("#", 1)[0] == fee_asset else "KUSD", mint["object"])
                    for transaction in document["transactions"] for row in transaction.get("instructions") or []
                    if isinstance(row, dict) and "Mint" in row for kind, mint in row["Mint"].items() if kind == "Asset")
    wanted = Counter({("XOR", OPERATOR_XOR): 1, ("XOR", CLOCK_XOR): 1})
    wanted.update({(asset, amount): count for asset, rows in (("XOR", STARTING_XOR), ("KUSD", STARTING_KUSD))
                   for amount, count, _ in rows})
    if found != wanted:
        raise ValueError(f"genesis gives out other test coins than announced: {sorted((found - wanted).items())} too many, "
                         f"{sorted((wanted - found).items())} missing")


def _config_files(network: Path) -> list[Path]:
    paths = [network / f"peer{index}.toml" for index in range(PEER_COUNT)]
    for path in paths:
        _file(path)
    return paths


def _configs(network: Path) -> list[str]:
    return [path.read_text("utf-8") for path in _config_files(network)]


def _table(config: dict, name: str) -> dict:
    for part in name.split("."):
        config = config.get(part, {})
    return config


def _settings(output: Path, role: str) -> dict:
    """The settings above, the FASTPQ producer, and the places of the one-time keys and the SCCP key of this validator."""
    return {**VALIDATOR_SETTINGS, **REPLACED_SETTINGS, "zk.fastpq.producer": FASTPQ_PRODUCER[FASTPQ_FORM],
            "sumeragi": {"xmss_issuer_dir": str(_issuer(output, role)), OUTBOUND_KEYS[1]: str(_outbound(output, role))}}


def _add_settings(network: Path) -> None:
    """Write `_settings` into the config of every validator, and change nothing else."""
    for role, path in zip(SLUGS, _config_files(network), strict=True):
        text = path.read_text("utf-8")
        for name in TABLES_WITHOUT_HEADER:
            if not re.search(rf"(?m)^\[{re.escape(name)}\]$", text):
                text += f"\n[{name}]\n"
        wanted = tomllib.loads(text)
        for name, settings in _settings(network.parent, role).items():
            lines = "".join(f"{key} = {json.dumps(value)}\n" for key, value in settings.items())
            table, head = _table(wanted, name), rf"^\[{re.escape(name)}\]\n"
            if name in REPLACED_SETTINGS:
                if not settings.keys() <= table.keys():
                    raise ValueError(f"{path.name} must have one table {name} with {' and '.join(settings)}")
                for key in settings:    # Take its line out. The comparison below finds everything else that is lost.
                    text = re.sub(rf"({head}(?:[^\[\n].*\n)*?){key} = .*\n", r"\1", text, count=1, flags=re.M)
                    del table[key]
            text, tables = re.subn(head, lambda found: found.group() + lines, text, flags=re.M)
            if tables != 1 or settings.keys() & table.keys():
                raise ValueError(f"{path.name} must have one table {name} without {' and '.join(settings)}")
            table.update(settings)
        if tomllib.loads(text) != wanted:
            raise ValueError(f"the settings would change something else in {path.name}")
        _replace(path, text)
    _require_settings(network)


def _require_settings(configs: Path) -> None:
    """All four configs must have `_settings`: those that genesis is signed with, and the finished ones.

    Genesis binds all of [nexus] but reads it from the first config alone. Another validator with another table would
    never join, so the table must be the same in all four, and the default module must be Parliament's.
    """
    files = list(zip(SLUGS, _config_files(configs), map(tomllib.loads, _configs(configs)), strict=True))
    for role, path, config in files:
        for name, settings in _settings(configs.parent, role).items():
            for key, value in settings.items():
                found = _table(config, name).get(key)
                if type(found) is not type(value) or found != value:
                    raise ValueError(f"{path.name} must have {name}.{key} = {json.dumps(value)}")
        modules = _table(config, "nexus.governance.modules")
        if {name: module.get("module_type") for name, module in modules.items()} != {"parliament": "parliament_sortition_jit"}:
            raise ValueError(f"{path.name} must define the governance module of Parliament and no other")
        if config["nexus"] != files[0][2]["nexus"]:
            raise ValueError(f"{path.name} must have the same [nexus] as {files[0][1].name}")


def _services(network: Path) -> dict[str, set[str]]:
    """The service accounts that all validators use, with the permissions that each may hold."""
    configs = [tomllib.loads(config) for config in _configs(network)]
    accounts = {name: {config["torii"][name]["authority"] for config in configs} for name in SERVICE_PERMISSIONS}
    if any(len(found) != 1 for found in accounts.values()) or len(set.union(*accounts.values())) != len(accounts):
        raise ValueError("the validators must share one faucet account and another onboarding account")
    return {found.pop(): SERVICE_PERMISSIONS[name] for name, found in accounts.items()}


def _too_much(instruction: object, services: dict[str, set[str]]) -> bool:
    """Whether an instruction gives a service account a role or a permission that its service does not need."""
    if not isinstance(instruction, dict):
        return False
    grant = instruction.get("Grant") or {}
    if permission := grant.get("Permission"):
        needed = services.get(permission["destination"])
        return needed is not None and permission["object"]["name"] not in needed
    role = (instruction.get("Register") or {}).get("Role") or {}
    return role.get("grant_to") in services or (grant.get("Role") or {}).get("destination") in services


def _known_native(instruction: str) -> bool:
    """Whether a native frame names an instruction of the list. The name stands right behind the header, uncompressed."""
    frame = base64.b64decode(instruction, validate=True)
    return frame[:4] == b"NRT0" and any(
        frame[40:].startswith(bytes([len(name) + 1, len(name)]) + name.encode()) for name in NATIVE_INSTRUCTIONS)


def _give_first_permissions(manifest: Path, clock: str) -> None:
    """Complete the unsigned genesis."""
    mode = stat.S_IMODE(_file(manifest, None).st_mode)
    document = json.loads(manifest.read_bytes())
    rows, place, account = _operator(document)
    # The transaction of the operator holds citizens too, and with their bonds it is full (`_require_movements`). So the
    # operator and its money go to the end of the one before. What the operator may do stays where it was registered.
    earlier = [transaction["instructions"] for transaction in document["transactions"] if transaction.get("instructions")]
    place_of_rows = next(index for index, found in enumerate(earlier) if found is rows)
    if not place_of_rows:
        raise ValueError("genesis must not register the SCCP operator in its first transaction")
    earlier[place_of_rows - 1].extend([rows[place], *_first_money(document, account, clock)])
    rows[place:place + 1] = [*_sponsor_grants(document, account), *_first_instructions(account)]
    _sponsor(document)["asset_budgets"][0].update(SPONSOR_LIMITS)
    _require_fees(document, "bytes").update(FEES[FEE_CHOICE])
    name, accounts = TRIGGER_POLICY
    # `_require_bridges` refuses another list, should the generator ever write one.
    document["transactions"][0]["parameters"]["custom"].setdefault(name, {"id": name, "payload": accounts})
    services = _services(manifest.parent)
    for transaction in document["transactions"]:
        if rows := transaction.get("instructions"):
            transaction["instructions"] = [row for row in rows if not _too_much(row, services)]
    new = manifest.with_name(manifest.name + ".permissions")
    descriptor = os.open(new, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, mode)
    with os.fdopen(descriptor, "w", encoding="utf-8") as written:
        json.dump(document, written, ensure_ascii=False, indent=2)
        written.write("\n")
        written.flush()
        os.fsync(written.fileno())
    os.chmod(new, mode)
    os.replace(new, manifest)


def _require_first_permissions(manifest: Path, clock: str) -> None:
    """Refuse a genesis after which a permission could never be given out, or a machine of the network would hold it."""
    _file(manifest, None)
    document = json.loads(manifest.read_bytes())
    _, _, account = _operator(document)
    signed = [row for transaction in document["transactions"] for row in transaction.get("instructions") or []]
    money = _first_money(document, account, clock)
    for instruction in (*_first_instructions(account), _grant(account, FHE_GOVERNANCE),
                        *_sponsor_grants(document, account), *money):
        if signed.count(instruction) != 1:
            raise ValueError(f"genesis must do exactly once: {json.dumps(instruction, ensure_ascii=False)[:200]}")
    # These two lines are all that genesis says about it, so it has no right. Its key signs on its own.
    if sum(clock in json.dumps(row, ensure_ascii=False) for row in signed) != len(money) - 1:
        raise ValueError("genesis must only register the account that sends the supports, and give it its XOR")
    # A storage provider must be nobody else here, least of all a validator. Its admission is a frame without names.
    for row in _sorafs(account)[1]:
        owner = isinstance(row, dict) and row["Register"].get("Account", {}).get("id")
        if owner and sum(owner in json.dumps(other, ensure_ascii=False) for other in signed) != 1:
            raise ValueError("genesis must only register the account of a storage provider, and use it for nothing else")
    services = _services(manifest.parent)
    if excess := [row for row in signed if _too_much(row, services)]:
        raise ValueError(f"genesis gives a service account too much: {json.dumps(excess[0], ensure_ascii=False)[:200]}")
    # An executor would replace every rule about permissions, and a trigger program can hold instructions of its own.
    if document.get("executor") is not None or any(
            transaction.get("ivm_triggers") for transaction in document["transactions"]):
        raise ValueError("genesis carries a program that nobody has checked")
    if hidden := [row for row in signed if isinstance(row, str) and not _known_native(row)]:
        raise ValueError(f"genesis hides an instruction that nobody has checked: {hidden[0][:200]}")
    # The first opens and closes routes and creates pools. Anywhere else, a role included, both are refused.
    for name, times in (("CanEnactGovernance", 1), (FHE_GOVERNANCE["name"], 1),
                        ("CanManageFeeSponsorProgram", int(OPERATOR_MANAGES_SPONSOR))):
        if sum(name in json.dumps(row) for row in signed) != times:
            raise ValueError(f"genesis must name {name} only once, for the SCCP operator" if times else
                             f"genesis must give {name} to nobody")
    if clock == account:
        raise ValueError("the account that sends the supports must not be the SCCP operator")
    if any(name in config for config in _configs(manifest.parent) for name in (account, clock)):
        raise ValueError("the SCCP operator and the account that sends the supports must not be an account of a validator")


def _require_bridges(manifest: Path) -> None:
    """Check the bound manifest after native signing, including the anonymous ballot budget."""
    _file(manifest, None)
    document = json.loads(manifest.read_bytes())
    parameters = [(tx.get("parameters") or {}).get("custom") or {} for tx in document["transactions"]]
    signed = [name for custom in parameters for name in custom
              if re.fullmatch("runtime_[a-z0-9_]+_foundation_v1", name)]
    expected = BRIDGE_FOUNDATION[0]
    if signed != [expected]:
        raise ValueError(f"genesis must select exactly {expected}, found {signed or 'no recipe'}")
    if any(custom[expected] != {"id": expected, "payload": BRIDGE_SELECTION}
           for custom in parameters if expected in custom):
        raise ValueError("signed genesis differs from the release runtime selection")
    name = "application_poll_stamp_v1"
    stamps = [custom[name] for custom in parameters if name in custom]
    if (len(stamps) != 1 or not isinstance(stamps[0], dict) or stamps[0].get("id") != name
            or type(stamps[0].get("payload")) is not int or stamps[0]["payload"] != 22):
        raise ValueError("signed genesis must carry exactly one application poll stamp of 22 bits")
    name = "parliament_ballot_v1"
    budgets = [custom[name] for custom in parameters if name in custom]
    if len(budgets) != 1 or not isinstance(budgets[0], dict) or budgets[0].get("id") != name:
        raise ValueError("signed genesis must carry exactly one anonymous ballot budget")
    # Native signing checks the numeric limits against the actual block cadence.
    budget = budgets[0].get("payload")
    if not isinstance(budget, dict) or any(type(budget.get(field)) is not int or budget[field] <= 0
                                          for field in ("max_verification_reservations_per_block",
                                                        "max_verifier_input_bytes_per_block")):
        raise ValueError("signed genesis must reserve capacity for anonymous ballots")
    name, accounts = TRIGGER_POLICY
    if _parameter(document, name) != accounts:
        raise ValueError("genesis must let nobody register a trigger after block 1")


def _parameter(document: dict, name: str):
    """The value of a custom parameter that genesis must carry exactly once."""
    found = [custom[name] for transaction in document["transactions"]
             for custom in [(transaction.get("parameters") or {}).get("custom") or {}] if name in custom]
    if len(found) != 1 or not isinstance(found[0], dict) or found[0].keys() != {"id", "payload"} or found[0]["id"] != name:
        raise ValueError(f"genesis must carry exactly one {name}")
    return found[0]["payload"]


def _require_cadence(manifest: Path) -> None:
    """Block 1 must fix the chosen time between two blocks, because no later block can change it."""
    _file(manifest, None)
    document = json.loads(manifest.read_bytes())
    rows = [transaction["parameters"].get("sumeragi") or {}
            for transaction in document["transactions"] if transaction.get("parameters")]
    # The other lanes have a copy of these values. An account can write there with a call to a contract address.
    lanes = _parameter(document, "sumeragi_lane_policy")
    rows.append(lanes.get("lane_params") or {})
    found, retries = ([row[name] for row in rows if row.get(name) is not None]
                      for name in ("block_cadence_ms", "payload_retry_interval_ms"))
    if len(found) != 2 or any(type(value) is not int or value != BLOCK_CADENCE_MS for value in found):
        raise ValueError(f"genesis must fix {BLOCK_CADENCE_MS} ms between two blocks, in all lanes, found {found}")
    if len(retries) != 2 or any(type(value) is not int or value < BLOCK_CADENCE_MS for value in retries):
        raise ValueError(f"validators must not send a block again before the next one is due, after {BLOCK_CADENCE_MS} ms: "
                         f"genesis says {retries}")


def _require_voters(manifest: Path, keys: list[str]) -> None:
    """Genesis must seat the voting keys of our validators, each with its own SCCP key."""
    _file(manifest, None)
    document = json.loads(manifest.read_bytes())
    seated = [row["peer"] for transaction in document["transactions"] for row in transaction.get("topology") or []]
    if sorted(seated) != sorted(keys):
        raise ValueError("genesis must seat exactly the ML-DSA-65 keys of our validators")
    bonds = _parameter(document, "sumeragi_npos_parameters")
    if any(type(bonds.get(name)) is not type(wanted) or bonds[name] != wanted for name, wanted in VALIDATOR_PLACES.items()):
        raise ValueError("genesis must have exactly four places for validators, with a bond of 5,000,000 XOR each")
    # Destinations check this key of a validator. The native code sorts the rows and checks each proof of possession.
    rows = _parameter(document, "sccp_outbound_seats_v1")
    if (not isinstance(rows, list)
            or any(not isinstance(row, dict) or row.keys() != {"key", "proof_of_possession", "validator"}
                   or any(not isinstance(row[name], str) or not re.fullmatch(digits, row[name]) for name, digits in
                          (("key", "[0-9A-F]{96}"), ("proof_of_possession", "[0-9A-F]{192}"))) for row in rows)
            or sorted(str(row["validator"]) for row in rows) != sorted(keys)
            or len({row["key"] for row in rows}) != len(keys)):
        raise ValueError("genesis must give each of our validators one SCCP key of its own")
    # No node stops for a key that is not in its row, so a swap would otherwise show only after the founding. Never open
    # the folder with the signer for this: its first call binds the folder to one network for good.
    listed = {row["validator"]: row["key"] for row in rows}
    for role, key in zip(SLUGS, keys, strict=True):
        if json.loads(_outbound_public(manifest.parent.parent, role).read_bytes()) != dict(key=listed[key], validator=key):
            raise ValueError(f"the SCCP key of {role} in genesis is not the one that lies in its folder")


def _require_one_time_keys(manifest: Path, rows: list[dict]) -> None:
    """Genesis must carry the one-time keys of our validators and no other.

    The signer puts them into the order of the seats and checks that against the block it has signed.
    """
    roster = _parameter(json.loads(manifest.read_bytes()), "sumeragi_xmss_v1")
    if (not isinstance(roster, str) or sorted(roster[at:at + 80] for at in range(0, len(roster), 80))
            != sorted(row["xmss_key_hex"] for row in rows)):
        raise ValueError("signed genesis must carry exactly the XMSS keys of our validators")


def _require_algorithms(manifest: Path) -> None:
    """Refuse a genesis that admits fewer, more or reordered signing algorithms."""
    _file(manifest, None)
    policy = json.loads(manifest.read_bytes()).get("crypto_admission_policy")
    if policy != {"allowed_algorithms": list(SIGNING_ALGORITHMS)}:
        found = policy.get("allowed_algorithms") if isinstance(policy, dict) else None
        missing = [name for name in SIGNING_ALGORITHMS if name not in (found if isinstance(found, list) else ())]
        raise ValueError("genesis must admit exactly the Iroha 3 signing algorithms, "
                         f"missing {', '.join(missing) or 'none, but the list differs'}")


def native_commands(bins: Path, network: str) -> list[list]:
    """Every command of this script with all its options, for a question to the programs before anything begins.

    The values only have the right form, and `network` is any valid id. A test compares this list with the commands that a founding really runs.
    """
    none, digest = Path("/none"), "0" * 64
    iroha, kagami, daemon = (bins / name for name in ("iroha", "kagami", "iroha3d_taira"))
    race_plan, race_fees = ([bins / program, *words] for program, *words in COMMANDS.values())
    reset = [iroha, "taira", "public-reset"]
    return [
        _clock_command(iroha),
        [iroha, "taira", "inrou-workspace", "--kernel", none, "--rootfs", none, "--initrd", none, "--output-dir", none,
         "--json"],
        [kagami, "sora-network", "generate", "--profile", "nexus", "--peers", 4, "--block-cadence-ms", BLOCK_CADENCE_MS,
         "--mldsa-validators", "--chain-id", CHAIN_ID, "--bind-host", "127.0.0.1", "--public-host", "127.0.0.1",
         "--base-api-port", 8080, "--base-p2p-port", 1337, "--out-dir", none],
        [iroha, "--config", none, "taira", "seat-parliament", "--localnet-dir", none, "--sccp-operator-public-key",
         OPERATOR, "--fhe-governor-public-key", OPERATOR, *BRIDGE_FOUNDATION[1]],
        [*race_plan, "--taira-foundation", "--pq-beacon",
         *_race_options((name, height, digest) for name, height, _ in RACE_STEPS), "--output", none],
        [*race_fees, "--custom", none],
        [kagami, "xmss", "enroll", "--issuer-dir", none, "--validator-public-key", OPERATOR, "--tree-depth", XMSS_DEPTH],
        [kagami, "genesis", "sign", none, "--private-key-file", none, "--config", none, "--out-file", none,
         "--bound-manifest-out", none, "--nexus-context-output", none, "--sccp-reset-history", none,
         "--fresh-sccp-reset-nonce", "--xmss-roster", "[]", "--expected-hash-out", none, "--replace-expected-hash",
         network],
        enrollment_command(daemon, network, OPERATOR, OPERATOR, decisions=False),
        pins_command(daemon, network, none, digest, [none] * 4),
        [kagami, "keys", "--algorithm", "ed25519", "--out-dir", none],
        [*reset, "prepare-public-inputs", "--localnet-dir", none, "--canary-public-key", none, "--output-dir", none],
        [*reset, "prepare-runtime-clients", "--localnet-dir", none, "--public-inputs-dir", none, "--canary-key-dir", none,
         "--output-dir", none, "--staging-root", none, "--staging-api-base-port", 8080, "--staging-p2p-base-port", 1337],
        [*reset, "client-config-rebase", "--config-fd", 3, "--config-source-path", none, "--expected-network-id", network,
         "--network-id", network, "--expected-torii-url", "http://127.0.0.1:1/", "--torii-url", "http://127.0.0.1:2/",
         "--output", none],
        [*reset, "operator-keygen", "--private-key-file", none],
        [*reset, "materialize-validator-config", "--config-fd", 3, "--localnet-dir", none, "--validator", SLUGS[0],
         "--network-id", network, "--operator-public-key", OPERATOR, "--genesis-file", none,
         "--torii-bind-address", "127.0.0.1:1", "--output", none],
        [iroha, "--config", none, "taira", "inrou-stage", "--mode", "deploy", "--container", none, "--service", none,
         "--bundle-file", none, "--sorafs-retention-epoch", 1, "--placement-target", "account,peer", "--stage-dir", none,
         "--bind-validator-config-dir", none, "--json"],
        [*reset, "prepare-validator-units", "--import-root", none, "--source-manifest", none, "--network-dir", none,
         "--output-dir", none],
    ]


def _project_config(output: Path, iroha: Path, step: str, command: str,
                    source: Path, target: Path, *options) -> None:
    """Only the native CLI reads the private config through this pinned descriptor."""
    expected = _file(source)
    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW), "rb") as held:
        fd = held.fileno()
        if not os.path.samestat(expected, os.fstat(fd)):
            raise ValueError("generated config changed")
        _run(output, step, iroha, "taira", "public-reset", command, "--config-fd", fd,
             *options, "--output", target, pass_fds=(fd,))
    _file(target)


def _project_validators(output: Path, bin_dir: Path, commit: str, identity: str,
                        base_port: int) -> list[str]:
    """Rebind generated peers through the descriptor-only native config producer.

    `operator.key` has nothing to do with the SCCP operator. With it, this host reads the state of the validators.
    """
    network = output / "network"
    configs = output / "configs"
    configs.mkdir(mode=0o700)
    cli = (bin_dir / "iroha", "taira", "public-reset")
    key = output / "operator.key"
    report = _run(output, "operator-keygen", *cli, "operator-keygen", "--private-key-file", key,
                  report=True)
    _file(key)
    if (report.get("schema") != "iroha.taira.public-reset.operator-key.v1"
            or report.get("path") != str(key) or not report.get("public_key")):
        raise ValueError("unexpected validator operator identity")
    projected = []
    for index, role in enumerate(SLUGS):
        source = network / f"peer{index}.toml"
        target = configs / source.name
        _project_config(output, bin_dir / "iroha", role, "materialize-validator-config",
                        source, target, "--localnet-dir", network, "--validator", role,
                        "--network-id", identity, "--operator-public-key", report["public_key"],
                        "--genesis-file", f"/data/taira-kusd/srv/taira/{role}/releases/{commit}/genesis/genesis.json",
                        "--torii-bind-address", f"127.0.0.1:{base_port + index}")
        projected.append(str(target))
    _require_settings(configs)
    for role in SLUGS:
        _private_folder(_outbound(output, role))
    return projected


def _validator_rows(path: Path) -> list[dict]:
    _file(path)
    rows = json.loads(path.read_bytes())
    if (not isinstance(rows, list) or [row["slug"] for row in rows] != list(SLUGS)
            or any(len({row[key] for row in rows}) != 4 for key in ("account_id", "peer_id"))):
        raise ValueError("Inrou requires four distinct generated validator and peer identities")
    return rows


def _project_clients(output: Path, iroha: Path, identity: str, base_port: int,
                     origins: tuple[str, ...]) -> tuple[Path, list[Path], Path]:
    """Keep generated clients intact and project only their routes for the public edge."""
    clients = output / "clients"
    runtime = clients / "runtime-client.toml"
    validators = [clients / f"validator-client-{i}.toml" for i in range(1, 5)]
    for path in (runtime, *validators):
        _file(path)
    manifest = clients / "validator-clients.json"
    rows = _validator_rows(manifest)
    probes = tuple(f"http://127.0.0.1:{base_port + i}/" for i in range(4))
    generated = probes if base_port != 8080 else DEFAULT_ORIGINS
    if any(row["probe_origin"] != probes[i] or row["torii_origin"] != generated[i]
           for i, row in enumerate(rows)):
        raise ValueError("native validator client routes differ from the generated network")
    if generated == origins:
        return runtime, validators, manifest

    target = output / "public-clients"
    target.mkdir(mode=0o700)
    _directory(target)
    def rebase(source: Path, before: str, after: str) -> Path:
        destination = target / source.name
        _project_config(output, iroha, f"rebase-{source.stem}", "client-config-rebase",
                        source, destination, "--config-source-path", source,
                        "--expected-network-id", identity, "--network-id", identity,
                        "--expected-torii-url", before, "--torii-url", after)
        return destination

    if base_port != 8080:
        runtime = rebase(runtime, probes[0], RESET_ORIGIN + "/")
    for i, row in enumerate(rows):
        if generated[i] != origins[i]:
            validators[i] = rebase(validators[i], generated[i], origins[i])
        row["torii_origin"] = origins[i]
    manifest = target / manifest.name
    with os.fdopen(os.open(manifest, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600),
                   "w", encoding="utf-8") as published:
        json.dump(rows, published, separators=(",", ":"))
        published.write("\n")
        published.flush()
        os.fsync(published.fileno())
    return runtime, validators, manifest


def _stage_inrou(output: Path, iroha: Path, workspace: Path,
                 runtime: Path, manifest: Path) -> None:
    """Bind the canary's signed stage to the final four validator configs."""
    rows = _validator_rows(manifest)
    placements = []
    for row in rows:
        placements.extend(("--placement-target", f"{row['account_id']},{row['peer_id']}"))
    # Assembly checks this stage against the dedicated canary, not the faucet signer.
    _run(output, "inrou-stage", iroha, "--config", runtime,
         "taira", "inrou-stage", "--mode", "deploy",
         "--container", workspace / "container_manifest.json",
         "--service", workspace / "service_manifest.json", "--bundle-file", workspace / "bundle.tgz",
         "--sorafs-retention-epoch", int(time.time()) + 30 * 24 * 60 * 60,
         *placements, "--stage-dir", output / "inrou-stage",
         "--bind-validator-config-dir", output / "configs", "--json")
    _directory(output / "inrou-stage")
    _file(output / "inrou-stage/receipt.json")


def prepare_genesis(output: Path, bin_dir: Path, commit: str, inrou_dir: Path,
                    source_manifest: Path, *, base_port: int = 8080,
                    public_origins: tuple[str, ...] | list[str] | None = None,
                    sccp_operator: str | None = None) -> dict:
    """Create fresh host-local keys, genesis, clients, Inrou stage and initial units.

    The host worker has already authenticated the imported release and published
    the native source manifest in this new run. It retains the parent directory
    after deployment since the installed units refer to generated signer files.
    """
    if (type(base_port) is not int or not 1 <= base_port <= 65532
            or base_port != 8080 and any(port in range(1337, 1341) or port in range(8080, 8084)
                                         or port == 8088 or port in range(ALTERNATE_P2P_PORT, ALTERNATE_P2P_PORT + 4)
                                         for port in range(base_port, base_port + 4))):
        raise ValueError("expected four non-overlapping Taira Torii ports")
    origins = DEFAULT_ORIGINS if public_origins is None else tuple(public_origins)
    if (len(origins) != 4 or any(not isinstance(url, str)
            or not re.fullmatch(r"https://[a-z0-9.-]+(?::[1-9][0-9]{0,4})?/", url)
            for url in origins) or len(set(origins)) != 4):
        raise ValueError("expected four distinct public HTTPS validator origins")
    output, bin_dir, inrou_dir, source_manifest = map(Path, (output, bin_dir, inrou_dir, source_manifest))
    imported = bin_dir.parent.parent
    if (output.parent != RUNTIME_ROOT or imported.parent != RUNTIME_ROOT
            or bin_dir != imported / "artifacts/bin" or not re.fullmatch("[0-9a-f]{40}", commit)
            or not re.fullmatch(f"release-import-{commit}-[0-9a-f]{{64}}", imported.name)
            or source_manifest != output / "source-manifest.json" or output == imported):
        raise ValueError("fresh Taira run and native import must bind the selected release")
    _directory(output)
    _directory(imported)
    _file(source_manifest)
    for executable in ("kagami", "iroha", "iroha3d_taira"):
        _file(bin_dir / executable, 0o755)
    if any(os.path.lexists(output / name) for name in (
        "network", "sccp-reset-history", "canary-key", "public-inputs", "clients", "public-clients", "configs",
        "operator.key", "inrou-stage", "units-initial", "xmss", "outbound", "race-plan", "race-fees.json", "pq",
    )):
        raise ValueError("fresh Taira genesis requires a new runtime directory")
    iroha = bin_dir / "iroha"
    _workspace(output, iroha, inrou_dir)
    # Native client preparation checks the exact generated API and P2P slots.
    # Only that producer needs the staged layout. Validator state remains on the serving paths.
    p2p_port = 1337 if base_port == 8080 else ALTERNATE_P2P_PORT
    layout = () if base_port == 8080 else (
        "--staging-root", output, "--staging-api-base-port", base_port, "--staging-p2p-base-port", p2p_port,
    )
    network_id = _generate(output, bin_dir, base_port, p2p_port, sccp_operator)
    network = output / "network"
    canary = output / "canary-key"
    public = output / "public-inputs"
    clients = output / "clients"
    cli = (iroha, "taira", "public-reset")
    _run(output, "canary-key", bin_dir / "kagami", "keys", "--algorithm", "ed25519", "--out-dir", canary)
    record = _run(output, "public-inputs", *cli, "prepare-public-inputs",
                  "--localnet-dir", network, "--canary-public-key", canary / "public.key",
                  "--output-dir", public, report=True)
    if (record.get("schema") != "iroha.taira.public-reset.public-inputs.v1"
            or record.get("network_id") != network_id
            or record.get("genesis_hash") != network_id[5:69].lower()):
        raise ValueError("native public inputs differ from the seated genesis")
    _run(output, "runtime-clients", *cli, "prepare-runtime-clients", "--localnet-dir", network,
         "--public-inputs-dir", public, "--canary-key-dir", canary, "--output-dir", clients, *layout)
    _directory(clients)
    token = network / "runtime/onboarding.token"
    _file(token)
    _file(clients / "faucet-policy.json")
    runtime, validator_clients, manifest = _project_clients(output, iroha, network_id, base_port, origins)
    configs = _project_validators(output, bin_dir, commit, network_id, base_port)
    _stage_inrou(output, iroha, inrou_dir, runtime, manifest)
    return {
        "qualification_scope": "full_inrou", "network": str(network), "network_id": network_id,
        "genesis_hash": record["genesis_hash"], "public_inputs": str(public),
        "canary_key_dir": str(canary), "runtime_client": str(runtime),
        "validator_clients": [str(path) for path in validator_clients],
        "validator_clients_file": str(manifest),
        "faucet_policy": str(clients / "faucet-policy.json"), "operator_key": str(output / "operator.key"),
        "onboarding_token": str(token), "inrou_stage": str(output / "inrou-stage"),
        "validator_configs": configs, "initial_units": _units(output, bin_dir), "seats": seat_rows(output),
    }

