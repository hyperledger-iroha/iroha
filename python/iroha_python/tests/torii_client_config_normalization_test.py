"""Retry settings from configuration layers and direct client arguments."""

import os
import runpy
from pathlib import Path
from types import SimpleNamespace

import pytest

if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") == "1":
    from iroha_python import torii_client_config_normalization as config
else:
    # Exercise the standalone option parser without initializing the native SDK.
    source = Path(__file__).resolve().parents[1] / "src/iroha_python/torii_client_config_normalization.py"
    config = SimpleNamespace(**runpy.run_path(str(source)))


def test_retry_layers_omit_unset_values_but_preserve_zero_and_empty_sets():
    settings = config._retry_options({
        "timeout_ms": "250",
        "max_retries": "3",
        "backoff_multiplier": "1.5",
        "max_backoff": 2,
        "retry_methods": " get , POST, get, ",
        "retry_statuses": " 429, 503, 429, ",
    })
    assert settings["retry_statuses"] == {429, 503}
    settings.update(config._retry_options({
        "timeout": "",
        "backoff_initial_ms": 0,
        "max_retries": 0,
        "retry_statuses": [],
        "retry_methods": None,
    }))
    assert settings == {
        "timeout": 0.25,
        "max_retries": 0,
        "backoff_initial": 0.0,
        "backoff_multiplier": 1.5,
        "max_backoff": 2.0,
        "retry_methods": {"GET", "POST"},
        "retry_statuses": set(),
    }


@pytest.mark.parametrize("key", ["timeout", "backoff_initial", "max_backoff"])
def test_unit_conflicts_are_checked_before_converting_any_values(key):
    with pytest.raises(TypeError, match=f"cannot contain both {key}_ms and {key}"):
        config._retry_options({"max_retries": False, key: 0, f"{key}_ms": 0})


@pytest.mark.parametrize(
    ("options", "error", "message"),
    [
        ({"timeout_ms": 0}, ValueError, "timeout_ms must be greater than 0"),
        ({"backoff_initial": -1}, ValueError, "duration must be greater than 0"),
        ({"max_backoff_ms": "inf"}, ValueError, "duration_ms must be finite"),
        ({"backoff_multiplier": "0.9"}, ValueError, "backoff_multiplier must be at least 1"),
        ({"retry_statuses": [" 429"]}, TypeError, "retry_statuses entries must be integers"),
        ({"retry_methods": [" GET"]}, TypeError, "retry_methods entries must be non-empty strings"),
    ],
)
def test_config_diagnostics(options, error, message):
    with pytest.raises(error, match=message):
        config._retry_options(options)


def test_direct_arguments_require_iterables_and_integer_statuses():
    assert config._normalize_retry_statuses(None) == frozenset({429, 502, 503, 504})
    assert config._normalize_retry_methods(None) == frozenset({"GET", "HEAD", "OPTIONS"})
    assert config._normalize_retry_methods(iter(["get", "GET"])) == frozenset({"GET"})
    assert config._normalize_retry_statuses((400, 599)) == frozenset({400, 599})
    with pytest.raises(TypeError, match="retry_on_status entries must be HTTP status integers"):
        config._normalize_retry_statuses(["429"])
    with pytest.raises(TypeError, match="retry_on_methods must be an iterable"):
        config._normalize_retry_methods("GET")
