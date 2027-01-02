"""Profiles, transfer payloads, payload hashes and message ids (`specs/sccp.md` §2, §3.1–§3.3)."""

from __future__ import annotations

from dataclasses import dataclass

from .common import SccpError, be, be32, be64, word
from .keccak import keccak256

PAYLOAD_TAG = b"SCCP/PAYLOAD/V1"
MESSAGE_TAG = b"SCCP/MESSAGE/V1"
MAX_PAYLOAD_BYTES = 4096
MAX_TAIRA_ACCOUNT_BYTES = 1024


@dataclass(frozen=True)
class Profile:
    """One first-release profile (§2.1, §2.3)."""

    name: str
    tag: int
    domain: int
    route_id: str | None
    account_codec: int
    asset_id: str = "xor"


TAIRA = Profile("sora-taira", 0x40, 0, None, 3)
ETHEREUM = Profile("ethereum-mainnet", 0x41, 1, "taira_eth_xor", 2)
BSC = Profile("bsc-mainnet", 0x42, 2, "taira_bsc_xor", 2)
TON = Profile("ton-mainnet", 0x44, 4, "taira_ton_xor", 7)
TON_TESTNET = Profile("ton-testnet", 0x45, 6, "taira_ton_testnet_xor", 7)
TON_TESTNET_KUSD = Profile("ton-testnet-kusd", 0x46, 7, "taira_ton_testnet_kusd", 7, "kusd")
SOLANA_TESTNET = Profile("solana-testnet", 0x47, 8, "taira_solana_testnet_xor", 8)
ETHEREUM_SEPOLIA = Profile("ethereum-sepolia", 0x48, 9, "taira_eth_sepolia_xor", 2)
PROFILES = (TAIRA, ETHEREUM, BSC, TON, TON_TESTNET, TON_TESTNET_KUSD, SOLANA_TESTNET, ETHEREUM_SEPOLIA)
EXTERNAL = PROFILES[1:]
# The EIP-155 chain id of each EVM network.
EVM_CHAIN_IDS = {ETHEREUM: 1, BSC: 56, ETHEREUM_SEPOLIA: 11_155_111}
# The TON profiles with the `GLOBALID` each minter's profile tag fixes (§2.1, §5.3.1).
TON_GLOBAL_IDS = {TON: -239, TON_TESTNET: -3, TON_TESTNET_KUSD: -3}
# The genesis hash of each Solana cluster (`getGenesisHash`, base58 decoded).
SOLANA_GENESIS_HASHES = {
    # 4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY
    SOLANA_TESTNET: bytes.fromhex("3a132ece10305ec1830725502fa2b7e7eb8157e9123d4c1f654a71787161dc21"),
}
BY_NAME = {p.name: p for p in PROFILES}
BY_DOMAIN = {p.domain: p for p in PROFILES}

CODEC_CANONICAL_TEXT = 1
CODEC_EVM_ADDRESS20 = 2
CODEC_TAIRA_ACCOUNT = 3
CODEC_TON_ACCOUNT36 = 7
CODEC_SOLANA_ACCOUNT32 = 8


def identity_word(profile: Profile, taira_network_id: bytes) -> bytes:
    """§2.1 identity word."""
    if profile is TAIRA:
        if len(taira_network_id) != 32:
            raise ValueError("Taira NetworkId must be 32 bytes")
        return taira_network_id
    if profile in EVM_CHAIN_IDS:
        return word(EVM_CHAIN_IDS[profile])
    if profile in TON_GLOBAL_IDS:
        # two's-complement int256 of the TON global id
        return ((1 << 256) + TON_GLOBAL_IDS[profile]).to_bytes(32, "big")
    if profile in SOLANA_GENESIS_HASHES:
        return SOLANA_GENESIS_HASHES[profile]
    raise ValueError(profile)


def network_bytes(profile: Profile, taira_network_id: bytes) -> bytes:
    """`tag ‖ identity_word` (33 bytes)."""
    return bytes([profile.tag]) + identity_word(profile, taira_network_id)


def lane_bytes(source: Profile, target: Profile, taira_network_id: bytes) -> bytes:
    """`network_bytes(source) ‖ network_bytes(target)` (66 bytes); exactly one endpoint is Taira."""
    if (source is TAIRA) == (target is TAIRA):
        raise ValueError("a lane has exactly one Taira endpoint")
    return network_bytes(source, taira_network_id) + network_bytes(target, taira_network_id)


@dataclass(frozen=True)
class Payload:
    """A decoded §3.2 transfer payload."""

    source_domain: int
    dest_domain: int
    nonce: int
    route_revision: int
    deadline_ms: int
    amount: int
    sender_codec: int
    sender: bytes
    recipient_codec: int
    recipient: bytes
    route_id: str
    asset_id: str = "xor"


def _codec_for(source: Profile, dest: Profile) -> tuple[int, int]:
    if source is TAIRA:
        return CODEC_TAIRA_ACCOUNT, dest.account_codec
    return source.account_codec, CODEC_TAIRA_ACCOUNT


def validate_account(codec: int, data: bytes) -> None:
    """Codec validity of §3.1 (`BadPayload` otherwise)."""
    if codec == CODEC_CANONICAL_TEXT:
        ok = 1 <= len(data) <= 256 and all(0x21 <= b <= 0x7E for b in data)
    elif codec == CODEC_EVM_ADDRESS20:
        ok = len(data) == 20 and any(data)
    elif codec == CODEC_TAIRA_ACCOUNT:
        ok = 1 <= len(data) <= MAX_TAIRA_ACCOUNT_BYTES
    elif codec == CODEC_TON_ACCOUNT36:
        ok = len(data) == 36 and data[:4] == bytes(4) and any(data[4:])
    elif codec == CODEC_SOLANA_ACCOUNT32:
        ok = len(data) == 32 and any(data)
    else:
        ok = False
    if not ok:
        raise SccpError("BadPayload", f"invalid account for codec {codec}")


def encode_payload(p: Payload) -> bytes:
    """Encode a §3.2 payload after checking every rule (raises `BadPayload`)."""
    out = (
        bytes([0x02, 0x01])
        + be32(p.source_domain)
        + be32(p.dest_domain)
        + be64(p.nonce)
        + be32(p.route_revision)
        + be64(p.deadline_ms)
        + be32(0)
        + bytes([CODEC_CANONICAL_TEXT])
        + be(len(p.asset_id), 2)
        + p.asset_id.encode("ascii")
        + be(p.amount, 16)
        + bytes([p.sender_codec])
        + be(len(p.sender), 2)
        + p.sender
        + bytes([p.recipient_codec])
        + be(len(p.recipient), 2)
        + p.recipient
        + bytes([CODEC_CANONICAL_TEXT])
        + be(len(p.route_id), 2)
        + p.route_id.encode("ascii")
    )
    decode_payload(out)
    return out


def decode_payload(data: bytes, *, check_recipient: bool = True) -> Payload:
    """Decode and validate a §3.2 payload; any violation raises `SccpError("BadPayload")`.

    With `check_recipient=False` only the recipient's codec length is checked, so
    that a destination can report the recipient rules of §5.1.5 as `BadRecipient`.
    """

    def fail(why: str) -> SccpError:
        return SccpError("BadPayload", why)

    if len(data) > MAX_PAYLOAD_BYTES:
        raise fail("payload exceeds 4096 bytes")
    pos = 0

    def take(n: int) -> bytes:
        nonlocal pos
        if pos + n > len(data):
            raise fail("truncated")
        chunk = data[pos : pos + n]
        pos += n
        return chunk

    def uint(n: int) -> int:
        return int.from_bytes(take(n), "big")

    if take(1) != b"\x02" or take(1) != b"\x01":
        raise fail("kind/version")
    source_domain = uint(4)
    dest_domain = uint(4)
    nonce = uint(8)
    route_revision = uint(4)
    deadline_ms = uint(8)
    if uint(4) != 0:
        raise fail("asset_home_domain")
    if uint(1) != CODEC_CANONICAL_TEXT:
        raise fail("asset codec")
    asset_id = take(uint(2))
    validate_account(CODEC_CANONICAL_TEXT, asset_id)
    amount = uint(16)
    sender_codec = uint(1)
    sender = take(uint(2))
    recipient_codec = uint(1)
    recipient = take(uint(2))
    if uint(1) != CODEC_CANONICAL_TEXT:
        raise fail("route id codec")
    route_id = take(uint(2))
    validate_account(CODEC_CANONICAL_TEXT, route_id)
    if pos != len(data):
        raise fail("trailing bytes")
    if source_domain not in BY_DOMAIN or dest_domain not in BY_DOMAIN:
        raise fail("unknown domain")
    source, dest = BY_DOMAIN[source_domain], BY_DOMAIN[dest_domain]
    if source is dest or (source is TAIRA) == (dest is TAIRA):
        raise fail("exactly one endpoint must be Taira")
    if route_revision == 0:
        raise fail("zero revision")
    if (deadline_ms != 0) != (source is TAIRA):
        raise fail("deadline rule")
    if amount == 0 or ((source in TON_GLOBAL_IDS or dest in TON_GLOBAL_IDS) and amount >= 1 << 96):
        raise fail("amount")
    # The supply of an SPL token is a u64.
    if (source in SOLANA_GENESIS_HASHES or dest in SOLANA_GENESIS_HASHES) and amount >= 1 << 64:
        raise fail("amount")
    if (sender_codec, recipient_codec) != _codec_for(source, dest):
        raise fail("codecs")
    validate_account(sender_codec, sender)
    if check_recipient:
        validate_account(recipient_codec, recipient)
    elif len(recipient) != {CODEC_EVM_ADDRESS20: 20, CODEC_TON_ACCOUNT36: 36, CODEC_SOLANA_ACCOUNT32: 32}.get(
        recipient_codec, len(recipient)
    ) or not (
        1 <= len(recipient) <= MAX_TAIRA_ACCOUNT_BYTES
    ):
        raise fail("recipient length")
    external = dest if source is TAIRA else source
    if asset_id.decode("ascii") != external.asset_id:
        raise fail("asset id")
    if route_id.decode("ascii") != external.route_id:
        raise fail("route id")
    return Payload(
        source_domain,
        dest_domain,
        nonce,
        route_revision,
        deadline_ms,
        amount,
        sender_codec,
        sender,
        recipient_codec,
        recipient,
        route_id.decode("ascii"),
        asset_id.decode("ascii"),
    )


def payload_hash(payload: bytes) -> bytes:
    """`keccak256("SCCP/PAYLOAD/V1" ‖ payload)` (§3.3)."""
    return keccak256(PAYLOAD_TAG, payload)


def message_id(source: Profile, target: Profile, taira_network_id: bytes, payload: bytes) -> bytes:
    """`keccak256("SCCP/MESSAGE/V1" ‖ lane_bytes ‖ payload_hash)` (§3.3)."""
    return keccak256(MESSAGE_TAG, lane_bytes(source, target, taira_network_id), payload_hash(payload))


def outbound_payload(
    target: Profile,
    nonce: int,
    route_revision: int,
    deadline_ms: int,
    amount: int,
    sender: bytes,
    recipient: bytes,
) -> bytes:
    """A Taira→`target` transfer payload (§4.4 step 11)."""
    return encode_payload(
        Payload(
            source_domain=0,
            dest_domain=target.domain,
            nonce=nonce,
            route_revision=route_revision,
            deadline_ms=deadline_ms,
            amount=amount,
            sender_codec=CODEC_TAIRA_ACCOUNT,
            sender=sender,
            recipient_codec=target.account_codec,
            recipient=recipient,
            route_id=target.route_id,
            asset_id=target.asset_id,
        )
    )
