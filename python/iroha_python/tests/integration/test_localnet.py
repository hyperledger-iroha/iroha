"""Read the public Torii endpoints on the candidate under test.

Run `./scripts/test_env.py setup`, then set IROHA_TORII_URL to
http://127.0.0.1:8080 for pytest. Run `./scripts/test_env.py cleanup` afterwards.
"""

import os

import pytest
from iroha_torii_client import ToriiClient as TransportClient

pytestmark = pytest.mark.integration


@pytest.fixture
def torii_url() -> str:
    """Keep the ordinary local suite offline unless a live node is selected."""
    url = os.environ.get("IROHA_TORII_URL")
    if url is None:
        pytest.skip("set IROHA_TORII_URL to exercise a running node")
    return url


def test_live_sdk_sees_applied_genesis(torii_url: str) -> None:
    """The version route requires an applied block, beyond simple HTTP liveness."""
    from iroha_python import ToriiClient

    with ToriiClient(torii_url, timeout=5) as sdk:
        assert sdk.get_health() == "Healthy"
        assert sdk.get_node_version() == "1"


def test_live_transport_sees_applied_genesis(torii_url: str) -> None:
    """The standalone transport negotiates both public text responses."""
    with TransportClient(torii_url, timeout=5) as transport:
        assert transport.get_health_status() == "Healthy"
        assert transport.get_node_version() == "1"
