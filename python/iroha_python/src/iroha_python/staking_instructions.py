"""Signable public-lane staking instructions built from authenticated preparations.

Each builder takes the :class:`StakingPreparationV1` returned by
``ToriiClient.prepare_public_lane_plan`` and the caller's own terms. Every term is
compared with the request that the preparation answers, and the preparation is
validated again under the caller's NetworkId and XOR pins. Withdrawal and reward
amounts come from the preparation, so review them before signing.

The result is the exact canonical ``InstructionBox``; native code decodes it again
before it can enter a transaction.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass, replace
from typing import TYPE_CHECKING, Any, Mapping

from norito.crc64 import crc64
from norito.header import COMPACT_LEN, NoritoHeader

from .crypto import NetworkId
from .kaigi import _INSTRUCTION_BOX_SCHEMA_HASH, _metadata
from .numeric_v1 import KotodamaQuantity
from .validator_staking import (
    StakingMonetaryPlanV1,
    StakingPeerIdV1,
    StakingPreparationV1,
    StakingPrepareBondV1,
    StakingPrepareClaimV1,
    StakingPrepareRegistrationV1,
    StakingPrepareUnbondV1,
    StakingRewardClaimPlanV1,
    _encode,
    _record,
    _uint,
    validate_staking_preparation_v1,
)

if TYPE_CHECKING:
    from .crypto import Instruction

# Reserved registration and bond metadata follow Rust DelegationContract.
_DELEGATION_LIMIT = "delegation_limit_xor_minor"
_OPERATOR_COMMISSION = "operator_commission_bps"
# Field order of each Rust instruction in crates/iroha_data_model/src/isi/staking.rs.
_LAYOUTS: dict[str, tuple[Any, ...]] = {
    "RegisterPublicLaneValidator": (
        "lane",
        "account",
        StakingPeerIdV1,
        "account",
        "quantity",
        "metadata",
        StakingMonetaryPlanV1,
    ),
    "BondPublicLaneStake": (
        "lane",
        "account",
        "account",
        "quantity",
        "metadata",
        StakingMonetaryPlanV1,
    ),
    "FinalizePublicLaneUnbond": ("lane", "account", "account", "hash", StakingMonetaryPlanV1),
    "ClaimPublicLaneRewards": ("lane", "account", StakingRewardClaimPlanV1),
}


@dataclass(frozen=True)
class StakingDelegationTermsV1:
    """Signed terms for one tenure. The baseline requires capacity in billionths of XOR.

    A commission-only registration omits the limit. Nominations restate the
    validator's retained terms even if the registration policy has changed.
    """

    commission_bps: int
    limit_xor_minor: int | None = None

    def __post_init__(self) -> None:
        if type(self.commission_bps) is not int or not 0 <= self.commission_bps <= 10_000:
            raise ValueError("operator commission must be an integer from 0 to 10000 basis points")
        if self.limit_xor_minor is not None:
            if type(self.limit_xor_minor) is not int or not 0 < self.limit_xor_minor < 1 << 64:
                raise ValueError("delegation limit must be a positive u64 count of XOR minor units")
            if self.commission_bps == 10_000:
                raise ValueError("operator commission must be below 10000 bps with a limit")

    def covers(self, amount: KotodamaQuantity) -> bool:
        """Check one nomination. The ledger also counts existing and pending nominations."""
        limit = self.limit_xor_minor
        return limit is None or amount.mantissa * 1_000_000_000 <= limit * 10**amount.scale


@dataclass(frozen=True)
class StakingInstructionV1:
    """One staking instruction as its canonical framed ``InstructionBox``."""

    name: str
    instruction_box: bytes

    def wire_id(self) -> str:
        """Return the stable registry identifier of the concrete instruction."""
        return "iroha.instruction.v1::staking::" + self.name

    def to_norito_bytes(self) -> bytes:
        """Return the canonical framed ``InstructionBox``."""
        return self.instruction_box

    def to_instruction(self) -> Instruction:
        """Admit the instruction through native code and require identical bytes."""
        from .crypto import Instruction

        instruction = Instruction.from_norito_bytes(self.instruction_box)
        if instruction.wire_id() != self.wire_id():
            raise RuntimeError("native staking instruction decoder changed the wire identifier")
        if bytes(instruction.to_norito_bytes()) != self.instruction_box:
            raise RuntimeError("native staking instruction decoder changed the canonical bytes")
        return instruction


def _frame(schema_hash: bytes, payload: bytes) -> bytes:
    return NoritoHeader(schema_hash, len(payload), crc64(payload), COMPACT_LEN).encode() + payload


def _instruction(name: str, *values: Any) -> StakingInstructionV1:
    payload = _record(
        _metadata(value, "metadata") if kind == "metadata" else _encode(kind, value)
        for kind, value in zip(_LAYOUTS[name], values, strict=True)
    )
    schema = hashlib.sha256(
        b"norito:v1:type-name\0iroha_data_model::isi::staking::" + name.encode("ascii")
    ).digest()[:16]
    inner = _frame(schema, payload)
    wire_id = ("iroha.instruction.v1::staking::" + name).encode("ascii")
    pair = _record([_record([wire_id]), _uint(len(inner), 64) + inner])
    return StakingInstructionV1(name, _frame(_INSTRUCTION_BOX_SCHEMA_HASH, pair))


def _bind(
    prepared: StakingPreparationV1,
    operation: type,
    network_id: NetworkId,
    xor_asset_definition_id: str,
    lane_id: int,
    **terms: Any,
) -> StakingPreparationV1:
    if type(prepared) is not StakingPreparationV1:
        raise TypeError("expected a typed staking preparation")
    request = prepared.request
    if type(request.operation) is not operation:
        raise ValueError(
            f"expected a {operation.__name__} preparation, not {type(request.operation).__name__}"
        )
    if replace(request, lane_id=lane_id).lane_id != request.lane_id:
        raise ValueError("preparation was requested for a different lane_id")
    for field, value in terms.items():
        restated = replace(request.operation, **{field: value})
        if restated.to_norito() != request.operation.to_norito():
            raise ValueError(f"preparation was requested for a different {field}")
    return validate_staking_preparation_v1(prepared, request, network_id, xor_asset_definition_id)


def _signed_metadata(
    metadata: Mapping[str, Any] | None, delegation: StakingDelegationTermsV1 | None
) -> dict[str, Any]:
    if delegation is not None and type(delegation) is not StakingDelegationTermsV1:
        raise TypeError("delegation must be StakingDelegationTermsV1 or None")
    if metadata is not None and not isinstance(metadata, Mapping):
        raise TypeError("metadata must be a mapping")
    values = dict(metadata or {})
    if _DELEGATION_LIMIT in values or _OPERATOR_COMMISSION in values:
        raise ValueError("metadata cannot contain reserved delegation fields")
    if delegation is not None:
        if delegation.limit_xor_minor is not None:
            values[_DELEGATION_LIMIT] = delegation.limit_xor_minor
        values[_OPERATOR_COMMISSION] = delegation.commission_bps
    return values


def build_register_public_lane_validator_instruction(
    prepared: StakingPreparationV1,
    *,
    network_id: NetworkId,
    xor_asset_definition_id: str,
    lane_id: int,
    validator: str,
    peer_id: StakingPeerIdV1,
    initial_stake: KotodamaQuantity,
    delegation: StakingDelegationTermsV1 | None = None,
    metadata: Mapping[str, Any] | None = None,
) -> StakingInstructionV1:
    """Register with the selected terms or omit ``delegation`` for self-stake only."""
    signed = _signed_metadata(metadata, delegation)
    # A candidate preparation schedules a fresh peer key for RegisterPublicLaneCandidate.
    _bind(
        prepared,
        StakingPrepareRegistrationV1,
        network_id,
        xor_asset_definition_id,
        lane_id,
        validator=validator,
        peer_id=peer_id,
        amount=initial_stake,
        candidate=False,
    )
    return _instruction(
        "RegisterPublicLaneValidator",
        lane_id,
        validator,
        peer_id,
        validator,
        initial_stake,
        signed,
        prepared.plan,
    )


def build_bond_public_lane_stake_instruction(
    prepared: StakingPreparationV1,
    *,
    network_id: NetworkId,
    xor_asset_definition_id: str,
    lane_id: int,
    validator: str,
    staker: str,
    amount: KotodamaQuantity,
    delegation: StakingDelegationTermsV1 | None = None,
    metadata: Mapping[str, Any] | None = None,
) -> StakingInstructionV1:
    """Build a self-bond or a nomination that restates the full registered agreement."""
    signed = _signed_metadata(metadata, delegation)
    if staker == validator and delegation is not None:
        raise ValueError("a self-bond cannot change the registered delegation terms")
    if staker != validator and delegation is None:
        raise ValueError("a nomination requires the validator's exact delegation terms")
    _bind(
        prepared,
        StakingPrepareBondV1,
        network_id,
        xor_asset_definition_id,
        lane_id,
        validator=validator,
        staker=staker,
        amount=amount,
    )
    if delegation is not None and not delegation.covers(amount):
        raise ValueError("the nomination exceeds the signed delegation limit")
    return _instruction(
        "BondPublicLaneStake", lane_id, validator, staker, amount, signed, prepared.plan
    )


def build_finalize_public_lane_unbond_instruction(
    prepared: StakingPreparationV1,
    *,
    network_id: NetworkId,
    xor_asset_definition_id: str,
    lane_id: int,
    validator: str,
    staker: str,
    request_id: bytes,
) -> StakingInstructionV1:
    """Build the payout of one matured withdrawal request."""
    _bind(
        prepared,
        StakingPrepareUnbondV1,
        network_id,
        xor_asset_definition_id,
        lane_id,
        validator=validator,
        staker=staker,
        request_id=request_id,
    )
    return _instruction(
        "FinalizePublicLaneUnbond", lane_id, validator, staker, bytes(request_id), prepared.plan
    )


def build_claim_public_lane_rewards_instruction(
    prepared: StakingPreparationV1,
    *,
    network_id: NetworkId,
    xor_asset_definition_id: str,
    lane_id: int,
    recipient: str,
) -> StakingInstructionV1:
    """Build one exact funded reward claim."""
    _bind(
        prepared,
        StakingPrepareClaimV1,
        network_id,
        xor_asset_definition_id,
        lane_id,
        recipient=recipient,
    )
    return _instruction("ClaimPublicLaneRewards", lane_id, recipient, prepared.plan)


__all__ = [
    "StakingDelegationTermsV1",
    "StakingInstructionV1",
    "build_bond_public_lane_stake_instruction",
    "build_claim_public_lane_rewards_instruction",
    "build_finalize_public_lane_unbond_instruction",
    "build_register_public_lane_validator_instruction",
]
