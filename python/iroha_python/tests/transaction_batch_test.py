"""Focused tests for ordered mixed transaction batch authoring."""

from __future__ import annotations

from typing import Any

import pytest

import iroha_python.crypto as crypto_module
import iroha_python.tx as tx_module
from iroha_python import (
    ContractCall,
    ContractCallIntent,
    ToriiClient,
    TransactionConfig,
    TransactionDraft,
)
from iroha_torii_client.client import (
    ContractCallBatchPlan,
    ContractCallBatchPreparedItem,
)


VALID_HASH = "00" * 31 + "01"
VALID_ADDRESS = "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
VALID_AUTHORITY = "sorauﾛ1NcMBm2dﾌBokヱDﾑﾅekAbｶﾍﾜﾇﾐMFｽヱﾋZﾘ2u4WGUMMS63EY6"


def config(*, gas_limit: int | None = 1000) -> TransactionConfig:
    return TransactionConfig(
        chain_id="test-chain",
        authority=VALID_AUTHORITY,
        fee_payment={
            "payer": "authority",
            "value": {"charge_limits": [], "gas_limit": gas_limit},
        },
        creation_time_ms=42,
    )


def test_contract_call_defensively_copies_and_bounds_arguments() -> None:
    source = bytearray(b"args")
    call = ContractCall(VALID_ADDRESS, VALID_HASH, "run", source)
    source[:] = b"nope"

    assert call.arguments == b"args"
    with pytest.raises(ValueError, match="1048576-byte limit"):
        ContractCall(VALID_ADDRESS, VALID_HASH, "run", b"x" * (1024 * 1024 + 1))
    with pytest.raises(ValueError, match="least significant bit"):
        ContractCall(VALID_ADDRESS, "00" * 32, "run")
    with pytest.raises(ValueError, match="entrypoint"):
        ContractCall(VALID_ADDRESS, VALID_HASH, " ")


def test_transaction_draft_keeps_instruction_call_instruction_order(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    captured: dict[str, Any] = {}

    def fake_build_signed_transaction(*args: Any, **kwargs: Any) -> str:
        captured["args"] = args
        captured["kwargs"] = kwargs
        return "signed"

    monkeypatch.setattr(tx_module, "build_signed_transaction", fake_build_signed_transaction)
    first = object()
    last = object()
    draft = TransactionDraft(config())
    draft.add_instruction(first)  # type: ignore[arg-type]
    call = draft.add_contract_call(VALID_ADDRESS, VALID_HASH, "run", bytearray(b"abc"))
    draft.add_instruction(last)  # type: ignore[arg-type]

    assert tuple(draft.entries) == (first, call, last)
    assert tuple(draft.instructions) == (first, last)
    assert draft.sign(b"private") == "signed"
    assert captured["kwargs"]["instructions"] is None
    assert captured["kwargs"]["entries"] == [first, call, last]


def test_instruction_only_draft_stays_legacy_unless_batch_is_explicit(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    calls: list[dict[str, Any]] = []

    def fake_build_signed_transaction(*_args: Any, **kwargs: Any) -> str:
        calls.append(kwargs)
        return "signed"

    monkeypatch.setattr(tx_module, "build_signed_transaction", fake_build_signed_transaction)
    instruction = object()
    legacy = TransactionDraft(config())
    legacy.add_instruction(instruction)  # type: ignore[arg-type]
    legacy.sign(b"private")

    explicit = TransactionDraft(config()).use_executable_batch()
    explicit.add_instruction(instruction)  # type: ignore[arg-type]
    explicit.sign(b"private")

    assert calls[0]["instructions"] == [instruction]
    assert calls[0]["entries"] is None
    assert calls[1]["instructions"] is None
    assert calls[1]["entries"] == [instruction]


class RecordingBuilder:
    """Minimal native-builder stand-in used to inspect authoring calls."""

    def __init__(self, *_args: Any) -> None:
        self.operations: list[tuple[Any, ...]] = []

    def use_executable_batch(self) -> None:
        self.operations.append(("batch",))

    def add_instruction(self, instruction: Any) -> None:
        self.operations.append(("instruction", instruction))

    def add_contract_call(self, *call: Any) -> None:
        self.operations.append(("call", *call))

    def set_creation_time_ms(self, value: int) -> None:
        self.operations.append(("time", value))

    def sign(self, private_key: bytes) -> str:
        self.operations.append(("sign", private_key))
        return "signed"


def test_build_signed_transaction_entries_select_batch_and_reject_dual_inputs(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    builders: list[RecordingBuilder] = []

    def make_builder(*args: Any) -> RecordingBuilder:
        builder = RecordingBuilder(*args)
        builders.append(builder)
        return builder

    monkeypatch.setattr(crypto_module, "TransactionBuilder", make_builder)
    instruction = object()
    call = ContractCall(VALID_ADDRESS, VALID_HASH, "run", b"abc")

    result = crypto_module.build_signed_transaction(
        "test-chain",
        "authority",
        b"private",
        fee_payment={"payer": "authority", "value": {}},
        entries=[instruction, call],  # type: ignore[list-item]
        creation_time_ms=42,
    )

    assert result == "signed"
    assert builders[0].operations == [
        ("time", 42),
        ("batch",),
        ("instruction", instruction),
        ("call", VALID_ADDRESS, VALID_HASH, "run", b"abc"),
        ("sign", b"private"),
    ]
    with pytest.raises(ValueError, match="mutually exclusive"):
        crypto_module.build_signed_transaction(
            "test-chain",
            "authority",
            b"private",
            fee_payment={"payer": "authority", "value": {}},
            instructions=[],
            entries=[],
        )


class FakeNativeInstruction:
    """Native instruction fixture with an exact stable framed representation."""

    def to_norito_bytes(self) -> bytes:
        return b"native-instruction"

    def wire_id(self) -> str:
        return "Log"


class RecordingDraft:
    """Transaction-draft stand-in used to inspect the high-level batch helper."""

    instances: list["RecordingDraft"] = []

    def __init__(self, transaction_config: TransactionConfig) -> None:
        self.config = transaction_config
        self.operations: list[tuple[Any, ...]] = []
        type(self).instances.append(self)

    def use_executable_batch(self) -> "RecordingDraft":
        self.operations.append(("batch",))
        return self

    def add_contract_call(self, *call: Any) -> None:
        self.operations.append(("call", *call))

    def add_instruction(self, instruction: Any) -> None:
        self.operations.append(("instruction", instruction))

    def sign(self, private_key: bytes) -> str:
        self.operations.append(("sign", private_key))
        return "signed-envelope"

    def sign_hex_private_key(self, private_key_hex: str) -> str:
        self.operations.append(("sign-hex", private_key_hex))
        return "signed-envelope"


def contract_batch_plan(
    *,
    instruction_bytes: bytes = b"native-instruction",
) -> ContractCallBatchPlan:
    binding = {
        "version": 1,
        "items": [
            {
                "index": 0,
                "kind": "contract_call",
                "contract_address": VALID_ADDRESS,
                "dataspace": "universal",
                "code_hash_hex": VALID_HASH,
                "abi_hash_hex": VALID_HASH,
                "entrypoint": "run",
                "payload_digest_hex": "22" * 32,
                "arguments_digest_hex": "33" * 32,
            },
            {
                "index": 1,
                "kind": "instruction",
                "wire_id": "Log",
                "instruction_digest_hex": "44" * 32,
            },
        ],
    }
    return ContractCallBatchPlan(
        binding=binding,
        binding_digest_hex="55" * 32,
        prepared_entries=(
            ContractCallBatchPreparedItem(
                index=0,
                kind="contract_call",
                contract_address=VALID_ADDRESS,
                code_hash_hex=VALID_HASH,
                abi_hash_hex=VALID_HASH,
                entrypoint="run",
                arguments=b"arguments",
            ),
            ContractCallBatchPreparedItem(
                index=1,
                kind="instruction",
                wire_id="Log",
                instruction=instruction_bytes,
            ),
        ),
    )


def test_client_contract_batch_signs_one_bound_ordered_executable(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    RecordingDraft.instances.clear()
    monkeypatch.setattr(crypto_module, "_NativeInstruction", FakeNativeInstruction)
    monkeypatch.setattr(tx_module, "TransactionDraft", RecordingDraft)
    client = ToriiClient("http://torii.example")
    intent = ContractCallIntent(
        "run",
        contract_address=VALID_ADDRESS,
        expected_code_hash_hex=VALID_HASH,
        expected_abi_hash_hex=VALID_HASH,
    )
    instruction = FakeNativeInstruction()
    prepared_requests: list[Any] = []
    submitted: list[Any] = []

    def prepare(entries: Any) -> ContractCallBatchPlan:
        prepared_requests.append(entries)
        return contract_batch_plan()

    client.prepare_contract_call_batch = prepare  # type: ignore[method-assign]
    client.submit_transaction_envelope = (  # type: ignore[method-assign]
        lambda envelope: submitted.append(envelope) or {"status": "queued"}
    )
    client._envelope_hash_hex = lambda _envelope: "ab" * 32  # type: ignore[method-assign]
    client.wait_for_transaction_status = (  # type: ignore[method-assign]
        lambda *_args, **_kwargs: pytest.fail("wait=False must not poll")
    )

    result = client.call_contract_batch_and_wait(
        chain_id="test-chain",
        authority="ed0120" + "11" * 32,
        fee_payment={
            "payer": "authority",
            "value": {"charge_limits": [], "gas_limit": 1_000},
        },
        entries=[intent, instruction],
        private_key=b"private",
        metadata={"purpose": "court-order"},
        creation_time_ms=42,
        wait=False,
    )

    assert prepared_requests == [
        [
            intent,
            {"instruction_b64": "bmF0aXZlLWluc3RydWN0aW9u"},
        ]
    ]
    assert submitted == ["signed-envelope"]
    draft = RecordingDraft.instances[0]
    assert draft.operations == [
        ("batch",),
        ("call", VALID_ADDRESS, VALID_HASH, "run", b"arguments"),
        ("instruction", instruction),
        ("sign", b"private"),
    ]
    assert draft.config.metadata == {
        "purpose": "court-order",
        "contract_batch_binding_v1": {
            "binding": contract_batch_plan().binding,
            "binding_digest_hex": "55" * 32,
        },
    }
    assert result["tx_hash_hex"] == "ab" * 32


def test_client_contract_batch_rejects_reserved_metadata_and_prepared_substitution(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    RecordingDraft.instances.clear()
    monkeypatch.setattr(crypto_module, "_NativeInstruction", FakeNativeInstruction)
    monkeypatch.setattr(tx_module, "TransactionDraft", RecordingDraft)
    client = ToriiClient("http://torii.example")
    intent = ContractCallIntent("run", contract_address=VALID_ADDRESS)
    instruction = FakeNativeInstruction()
    prepare_calls = 0

    def prepare(_entries: Any) -> ContractCallBatchPlan:
        nonlocal prepare_calls
        prepare_calls += 1
        return contract_batch_plan(instruction_bytes=b"substituted")

    client.prepare_contract_call_batch = prepare  # type: ignore[method-assign]
    with pytest.raises(ValueError, match="reserved key"):
        client.call_contract_batch_and_wait(
            chain_id="test-chain",
            authority=VALID_AUTHORITY,
            fee_payment={
                "payer": "authority",
                "value": {"charge_limits": [], "gas_limit": 1_000},
            },
            entries=[intent, instruction],
            private_key=b"private",
            metadata={"contract_batch_binding_v1": {}},
            wait=False,
        )
    assert prepare_calls == 0

    client.submit_transaction_envelope = (  # type: ignore[method-assign]
        lambda _envelope: pytest.fail("substituted plan must not be submitted")
    )
    with pytest.raises(RuntimeError, match="changed native instruction 1"):
        client.call_contract_batch_and_wait(
            chain_id="test-chain",
            authority=VALID_AUTHORITY,
            fee_payment={
                "payer": "authority",
                "value": {"charge_limits": [], "gas_limit": 1_000},
            },
            entries=[intent, instruction],
            private_key=b"private",
            wait=False,
        )
