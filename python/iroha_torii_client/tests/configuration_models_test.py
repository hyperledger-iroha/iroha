"""Configuration snapshot conversion and error reporting in the lightweight SDK."""

from dataclasses import dataclass

import pytest

from iroha_torii_client import (
    ConfidentialGasSchedule,
    ConfigurationSnapshot,
    LoggerConfig,
    NetworkConfig,
    QueueConfig,
)


@pytest.mark.parametrize(
    ("model", "first", "message"),
    [
        (NetworkConfig, "block_gossip_size", "network section is missing numeric gossip fields"),
        (QueueConfig, "capacity", "queue section missing numeric `capacity`"),
        (ConfidentialGasSchedule, "proof_base", "confidential gas section missing numeric fields"),
    ],
)
def test_numeric_configuration_errors_retain_context_and_cause(model, first, message):
    for payload, cause in [({}, KeyError), ({first: None}, TypeError), ({first: "x"}, ValueError)]:
        with pytest.raises(RuntimeError) as raised:
            model.from_payload(payload)
        assert str(raised.value) == message
        assert isinstance(raised.value.__cause__, cause)


def test_only_mappings_are_decoded_as_optional_configuration():
    required = {
        "public_key": "example",
        "logger": {"level": "Info"},
        "network": {
            "block_gossip_size": "32",
            "block_gossip_period_ms": 150,
            "transaction_gossip_size": 16,
            "transaction_gossip_period_ms": 75,
        },
    }
    snapshot = ConfigurationSnapshot.from_payload(
        dict(required, queue=[], confidential_gas=None, transport={"norito_rpc": False})
    )
    assert snapshot.logger.to_payload() == {"level": "Info", "filter": None}
    assert snapshot.network == NetworkConfig(32, 150, 16, 75)
    assert snapshot.queue is None and snapshot.confidential_gas is None
    assert snapshot.transport.norito_rpc is None
    assert ConfigurationSnapshot.from_payload(required).transport is None
    with pytest.raises(RuntimeError, match="queue section missing numeric"):
        ConfigurationSnapshot.from_payload(dict(required, queue={}))
    with pytest.raises(RuntimeError, match="filter"):
        LoggerConfig.from_payload({"level": "Info", "filter": False})


def test_gas_schedule_round_trip_uses_only_the_declared_configuration_fields():
    @dataclass(frozen=True)
    class LabeledSchedule(ConfidentialGasSchedule):
        label: str = "local"

    values = {
        "proof_base": 20,
        "per_public_input": 4,
        "per_proof_byte": 3,
        "per_nullifier": 2,
        "per_commitment": 1,
    }
    schedule = LabeledSchedule.from_payload(dict(values, proof_base="20", label="ignored"))
    assert schedule.label == "local"
    assert schedule.to_payload() == values
