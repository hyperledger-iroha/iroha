"""Connect metadata parsing and formatting without native SDK operations."""

import os
import runpy
from pathlib import Path
from types import SimpleNamespace

import pytest

if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") == "1":
    from iroha_python import connect_models as models
else:
    # The package initializer loads the native extension. These models are standalone.
    source = Path(__file__).resolve().parents[1] / "src/iroha_python/connect_models.py"
    models = SimpleNamespace(**runpy.run_path(str(source)))


def test_registry_and_manifest_keep_distinct_extra_fields():
    entry = {
        "app_id": "reader",
        "display_name": "Reader",
        "namespaces": ["one", "two"],
        "metadata": {"lang": "en"},
        "policy": {"mode": "open"},
        "extension": 1,
    }
    page = models.ConnectAppRegistryPage.from_payload(
        {"items": [entry], "total": "1", "next_cursor": "", "extension": 2}
    )
    manifest = models.ConnectAdmissionManifest.from_payload(
        {"entries": [entry], "version": "3", "extension": 4}
    )
    (app,) = page.items
    assert (page.total, page.next_cursor, page.extra) == (1, "", {"extension": 2})
    assert app.namespaces == ("one", "two")
    assert app.extra == {"extension": 1}
    assert app.to_payload() == entry
    assert manifest.entries[0].extra == {"display_name": "Reader", "extension": 1}
    assert manifest.to_payload() == {"version": 3, "entries": [entry], "extension": 4}


@pytest.mark.parametrize(
    ("model", "payload", "message"),
    [
        (models.ConnectAppRecord, {"app_id": "a", "icon_url": 2}, "app entry `icon_url`"),
        (models.ConnectAppRegistryPage, {"items": 1}, "app registry `items` must be a list"),
        (models.ConnectAppRegistryPage, {"next_cursor": 1}, "app registry cursor"),
        (models.ConnectAdmissionManifest, {"version": "oops"}, "manifest `version` must be numeric"),
        (models.ConnectAdmissionManifest, {"updated_at": 0}, "manifest `updated_at` must be a string"),
    ],
)
def test_diagnostics_retain_the_original_field_label(model, payload, message):
    with pytest.raises(TypeError, match=message):
        model.from_payload(payload)


@pytest.mark.parametrize(
    ("model", "message"),
    [
        (models.ConnectAppRecord, "connect app entry `namespaces` must contain strings"),
        (models.ConnectAdmissionManifestEntry, "connect admission entry `namespaces` values must be strings"),
    ],
)
def test_entry_defaults_and_error_priority(model, message):
    empty = model.from_payload({"app_id": "a", "namespaces": None, "metadata": {}, "policy": None})
    assert (empty.namespaces, empty.metadata, empty.policy) == ((), {}, {})
    with pytest.raises(TypeError) as raised:
        model.from_payload({"app_id": "a", "namespaces": [1], "metadata": 1})
    assert str(raised.value) == message


def test_policy_controls_retain_zero_and_false_and_omit_null_fields():
    policy = models.ConnectAppPolicyControls.from_payload(
        {"ping_interval_ms": None, "ws_max_sessions": "0", "relay_enabled": False, "other": 5}
    )
    assert list(policy.to_payload().items()) == [
        ("other", 5), ("relay_enabled", False), ("ws_max_sessions", 0)
    ]
    with pytest.raises(TypeError, match="field `ping_interval_ms` must be numeric") as raised:
        models.ConnectAppPolicyControls.from_payload({"ping_interval_ms": "oops"})
    assert isinstance(raised.value.__cause__, ValueError)
