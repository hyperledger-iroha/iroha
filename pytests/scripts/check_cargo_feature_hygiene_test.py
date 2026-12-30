"""Tests for the Cargo feature-ownership guard."""

from __future__ import annotations

import copy
import importlib.util
import re
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT_PATH = ROOT / "scripts" / "check_cargo_feature_hygiene.py"
SPEC = importlib.util.spec_from_file_location("check_cargo_feature_hygiene", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
FEATURE_HYGIENE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FEATURE_HYGIENE)


def test_kagemusha_simulator_stays_an_opt_in_behind_the_forbidden_test_utils() -> None:
    """A shipping graph selecting the simulator also selects `test-utils`, which the release guard forbids."""
    for package in ("iroha_core", "iroha_core_zk"):
        assert "kagemusha-simulator" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES[package]
    core = FEATURE_HYGIENE._load_toml(_manifest_path("iroha_core"))
    zk = FEATURE_HYGIENE._load_toml(_manifest_path("iroha_core_zk"))
    assert core["features"]["kagemusha-simulator"] == ["iroha_core_zk/kagemusha-simulator"]
    assert zk["features"]["kagemusha-simulator"] == ["test-utils"]


def test_repository_feature_hygiene() -> None:
    assert FEATURE_HYGIENE.check_repository(ROOT) == []


def test_offline_adoption_tools_are_classified_and_have_no_default_features() -> None:
    package = "iroha_adoption_import"
    owner = _guarded_document(package)
    features = FEATURE_HYGIENE.cargo_visible_features(owner)
    assert not FEATURE_HYGIENE.local_default_feature_closure(features)
    assert FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES.get(package) == (
        "adoption-tools", "cut-run", "native-successor", "seat-sign",
    )
    assert FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES[package] == ()
    assert FEATURE_HYGIENE.EXPECTED_FEATURES[package] == features
    assert _guarded_errors(package, owner) == []
    owner["features"]["default"] = ["cut-run"]
    assert any(
        "explicit opt-in feature `cut-run` is reachable from `default`" in error
        for error in _guarded_errors(package, owner)
    )


@pytest.mark.parametrize("feature", ("adoption-tools", "native-successor", "seat-sign"))
def test_cut_cannot_be_selected_through_another_adoption_tool(feature: str) -> None:
    package = "iroha_adoption_import"
    owner = _guarded_document(package)
    owner["features"][feature].append("cut-run")
    assert any(
        f"feature `{feature}` must be" in error for error in _guarded_errors(package, owner)
    )


def test_taira_cut_is_only_forwarded_by_the_non_default_offline_tool() -> None:
    core = _guarded_document("iroha_core")
    assert "taira-cut" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_core"]
    assert core["features"]["taira-cut"] == []
    owner = _guarded_document("iroha_adoption_import")
    assert not owner["package"]["publish"]
    assert "iroha_core/taira-cut" in owner["features"]["cut-run"]
    assert [
        (package, feature)
        for package, feature, target in FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS
        if target == "iroha_core/taira-cut"
    ] == [("iroha_adoption_import", "cut-run")]
    core["features"]["default"].append("taira-cut")
    assert any(
        "explicit opt-in feature `taira-cut` is reachable from `default`" in error
        for error in _guarded_errors("iroha_core", core)
    )


def test_core_test_library_owns_model_fixtures_only_through_its_test_opt_in() -> None:
    core = _guarded_document("iroha_core")
    features = FEATURE_HYGIENE.cargo_visible_features(core)
    closure = FEATURE_HYGIENE.local_default_feature_closure(features)
    assert closure.isdisjoint({"iroha-core-tests", "taira-cut"})
    assert "test-fixtures" not in core["dependencies"]["iroha_data_model"]["features"]
    assert "test-fixtures" in core["dev-dependencies"]["iroha_data_model"]["features"]
    assert [
        name for name, members in features.items() if "iroha_data_model/test-fixtures" in members
    ] == ["iroha-core-tests"]
    assert "iroha-core-tests" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_core"]
    assert "test-fixtures" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_data_model"]
    core["features"]["default"].append("iroha-core-tests")
    assert any(
        "explicit opt-in feature `iroha-core-tests` is reachable from `default`" in error
        for error in _guarded_errors("iroha_core", core)
    )


@pytest.mark.parametrize("selected", ["iroha/kaigi-soranet", "iroha_data_model/test-fixtures"])
def test_kaigi_transport_is_scoped_to_the_integration_campaign(selected: str) -> None:
    package = "integration_tests"
    path = ROOT / package / "Cargo.toml"
    doc = FEATURE_HYGIENE._load_toml(path)
    assert FEATURE_HYGIENE._check_expected_features(doc, path) == []
    features = FEATURE_HYGIENE.cargo_visible_features(doc)
    assert FEATURE_HYGIENE.local_default_feature_closure(features) == {"default", "telemetry"}
    dependency, opt_in = selected.split("/")
    for section in ("dependencies", "dev-dependencies"):
        assert opt_in not in doc[section].get(dependency, {}).get("features", [])
    assert [name for name, members in features.items() if selected in members] == [
        "privacy-release-evidence"
    ]
    assert [
        feature
        for owner, feature, target in FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS
        if owner == package and target == selected
    ] == ["privacy-release-evidence"]
    assert all(
        owner != package
        for owner, _, _ in FEATURE_HYGIENE.EXISTING_UNCLASSIFIED_NON_DEFAULT_FORWARDS
    )
    for feature in features.keys() - {"privacy-release-evidence"}:
        for member in ("privacy-release-evidence", selected):
            changed = copy.deepcopy(doc)
            changed["features"][feature].append(member)
            assert any(
                f"feature `{feature}` must be" in error
                for error in FEATURE_HYGIENE._check_expected_features(changed, path)
            ), (feature, member)
    doc["features"]["privacy-release-evidence"].remove(selected)
    assert any(
        "feature `privacy-release-evidence` must be" in error
        for error in FEATURE_HYGIENE._check_expected_features(doc, path)
    )
    doc["features"]["default"].append("privacy-release-evidence")
    assert any(
        "explicit opt-in feature `privacy-release-evidence` is reachable from `default`" in error
        for error in FEATURE_HYGIENE._check_expected_features(doc, path)
    )


def test_node_simd_selects_only_the_ballot_accelerator() -> None:
    """The node can accelerate verification without activating diagnostics or fixed tapes."""
    core = _guarded_document("iroha_core")
    assert "iroha_parliament_ballot/accel" in core["features"]["simd"]
    assert "features" not in core["dependencies"]["iroha_parliament_ballot"]
    assert _guarded_document("iroha_parliament_ballot")["features"]["accel"] == [
        "iroha_parliament_ballot_proof/accel"
    ]
    assert _guarded_document("iroha_parliament_ballot_proof")["features"]["accel"] == [
        "iroha_zkp_vole/accel"
    ]
    core["features"]["simd"].remove("iroha_parliament_ballot/accel")
    assert any("simd" in error for error in _guarded_errors("iroha_core", core))


def _manifest_path(package: str) -> Path:
    split_packages = {
        "iroha_cli_lib": "iroha_cli", "iroha_cli": "iroha_cli/bins",
        "irohad_lib": "irohad", "irohad": "irohad/bins",
    }
    return ROOT / "crates" / split_packages.get(package, package) / "Cargo.toml"


def _guarded_document(package: str) -> dict:
    return FEATURE_HYGIENE._load_toml(_manifest_path(package))


def test_core_model_fixtures_stay_test_only_and_adoption_cut_is_opt_in() -> None:
    core = _guarded_document("iroha_core")
    # taira_prefix::fixture reads the test committee from dependency builds of Core.
    assert "iroha_data_model/test-fixtures" in core["features"]["iroha-core-tests"]
    assert "iroha-core-tests" not in core["features"].get("default", [])
    assert "test-fixtures" not in core["dependencies"]["iroha_data_model"]["features"]
    assert "test-fixtures" in core["dev-dependencies"]["iroha_data_model"]["features"]
    assert "taira-cut" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_core"]
    assert core["features"]["taira-cut"] == []
    adoption = _guarded_document("iroha_adoption_import")
    assert not adoption["package"]["publish"]
    assert "iroha_core/taira-cut" in adoption["features"]["cut-run"]
    assert [
        (package, feature) for package, feature, target in
        (
            *FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS,
            *FEATURE_HYGIENE.EXISTING_UNCLASSIFIED_NON_DEFAULT_FORWARDS,
        )
        if target == "iroha_core/taira-cut"
    ] == [("iroha_adoption_import", "cut-run")]
    assert "cut-run" not in adoption["features"].get("default", [])


def test_payment_workflow_fixtures_do_not_enable_model_certificate_fixtures() -> None:
    manifest = _guarded_document("iroha_payment")
    assert manifest["features"]["test-fixtures"] == ["dep:rustix"]
    assert "test-fixtures" not in manifest["dependencies"]["iroha_data_model"]["features"]
    assert "test-fixtures" in manifest["dev-dependencies"]["iroha_data_model"]["features"]


def test_model_base_scratch_allocation_probe_is_test_only() -> None:
    manifest = _guarded_document("iroha_model_base")
    assert "iroha_allocation" not in manifest["dependencies"]
    assert manifest["dev-dependencies"]["iroha_allocation"]["workspace"] is True


def test_claim_services_use_base_codec_without_production_key_generation() -> None:
    for package in ("iroha_adoption_import", "iroha_claim_issuer"):
        codec = _guarded_document(package)["dependencies"]["norito"]
        assert codec["default-features"] is False
        assert codec["features"] == ["base-codec"]
    manifest = _guarded_document("iroha_adoption_import")
    assert "norito" not in manifest["dev-dependencies"]
    assert "rand" not in manifest["dependencies"]["iroha_crypto"].get("features", [])
    assert "iroha_crypto" not in manifest["dev-dependencies"]


def test_adoption_tools_only_link_core_for_the_native_successor() -> None:
    manifest = _guarded_document("iroha_adoption_import")
    assert manifest["features"]["adoption-tools"] == []
    for package in ("iroha_core", "iroha_core_privacy"):
        dependency = manifest["dependencies"][package]
        assert dependency["optional"] is True
        assert dependency.get("default-features") is False
        assert f"dep:{package}" in manifest["features"]["native-successor"]


def test_taira_cut_is_exclusive_to_the_opt_in_offline_runner() -> None:
    core = _guarded_document("iroha_core")
    adoption = _guarded_document("iroha_adoption_import")
    assert "taira-cut" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_core"]
    assert "cut-run" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_adoption_import"]
    assert core["features"]["taira-cut"] == []
    assert all("taira-cut" not in members for members in core["features"].values())
    assert "iroha_core/taira-cut" in adoption["features"]["cut-run"]
    runner = next(target for target in adoption["bin"] if target["name"] == "taira-cut-run")
    assert runner["required-features"] == ["cut-run"]
    forwards = FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS
    assert [row for row in forwards if row[2] == "iroha_core/taira-cut"] == [
        ("iroha_adoption_import", "cut-run", "iroha_core/taira-cut")
    ]
    core["features"]["taira-cut"].append("iroha-core-tests")
    assert any("feature `taira-cut` must be" in error for error in _guarded_errors("iroha_core", core))
    adoption["features"]["seat-sign"].append("cut-run")
    assert any(
        "feature `seat-sign` must be" in error
        for error in _guarded_errors("iroha_adoption_import", adoption)
    )


def test_adopted_history_readers_select_model_fixtures_only_for_core_tests() -> None:
    """Torii compiles Core as a dependency without its dev-dependency features."""
    core = _guarded_document("iroha_core")
    model = core["dependencies"]["iroha_data_model"]["features"]
    assert "transparent_api" in model and "test-fixtures" not in model
    assert "iroha_core/iroha-core-tests" in _guarded_document("iroha_torii")["features"]["test-fixtures"]
    assert [
        feature for feature, members in core["features"].items()
        if "iroha_data_model/test-fixtures" in members
    ] == ["iroha-core-tests"]
    assert ("iroha_core", "iroha-core-tests", "iroha_data_model/test-fixtures") in (
        FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS
    )


@pytest.mark.parametrize(("package", "feature"), [
    ("iroha_core", "taira-cut"),
    ("iroha_core", "iroha-core-tests"),
    ("iroha_adoption_import", "cut-run"),
])
def test_taira_tooling_and_fixture_features_cannot_be_defaults(package: str, feature: str) -> None:
    document = _guarded_document(package)
    document["features"].setdefault("default", []).append(feature)
    assert any(
        f"explicit opt-in feature `{feature}` is reachable from `default`" in error
        for error in _guarded_errors(package, document)
    )


def _guarded_errors(package: str, document: dict) -> list[str]:
    return FEATURE_HYGIENE._check_expected_features(document, _manifest_path(package))


@pytest.mark.parametrize(
    "package,label,requirements",
    [
        ("iroha_data_model", "model JSON", FEATURE_HYGIENE.MANDATORY_MODEL_JSON_DEPENDENCIES),
        ("iroha_cli_lib", "CLI runtime", FEATURE_HYGIENE.MANDATORY_CLI_RUNTIME_DEPENDENCIES),
    ],
)
def test_mandatory_dependencies_reject_malformed_feature_lists(package, label, requirements) -> None:
    document = _guarded_document(package)
    for name, required in requirements.items():
        document["dependencies"][name]["features"] = [*required, 1]
    assert _guarded_errors(package, document) == [
        f"{_manifest_path(package)}: mandatory {label} dependency `{name}` must "
        f"select {list(required)!r} unconditionally"
        for name, required in requirements.items()
    ]


def test_feature_violations_keep_category_then_feature_order(monkeypatch) -> None:
    features = {"default": ["shared"], "shared": [], "z": [], "a": []}
    document = {"package": {"name": "sample"}, "features": features}
    pins = {"default": ("shared",), "shared": ()}
    monkeypatch.setitem(FEATURE_HYGIENE.EXPECTED_FEATURES, "sample", pins)
    monkeypatch.setitem(FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES, "sample", ("shared",))
    monkeypatch.setitem(FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES, "sample", ("shared",))
    errors = FEATURE_HYGIENE._check_expected_features(document, Path("Cargo.toml"))
    unclassified = (
        "is unclassified; add it to the portable default closure, "
        "contextual shipping inventory, or explicit opt-in inventory"
    )
    assert errors == [
        f"Cargo.toml: Cargo feature `a` {unclassified}",
        f"Cargo.toml: Cargo feature `z` {unclassified}",
        "Cargo.toml: feature `shared` is classified as both contextual shipping and explicit opt-in",
        "Cargo.toml: contextual shipping feature `shared` is reachable from local `default`",
        "Cargo.toml: explicit opt-in feature `shared` is reachable from `default`",
        "Cargo.toml: default-reachable feature `shared` lacks an exact portable feature pin",
    ]


def test_model_json_dependencies_are_unconditional_and_reject_owner_removal() -> None:
    document = _guarded_document("iroha_data_model")
    assert _guarded_errors("iroha_data_model", document) == []
    for name in FEATURE_HYGIENE.MANDATORY_MODEL_JSON_DEPENDENCIES:
        for mutation in ("remove", "optional"):
            changed = copy.deepcopy(document)
            if mutation == "remove":
                del changed["dependencies"][name]
            else:
                changed["dependencies"][name]["optional"] = True
            assert changed != document
            errors = _guarded_errors("iroha_data_model", changed)
            assert any(
                f"mandatory model JSON dependency `{name}` must be a non-optional normal dependency"
                in error
                for error in errors
            ), (name, mutation, errors)


def test_model_json_dependencies_reject_disabled_protocol_features() -> None:
    document = _guarded_document("iroha_data_model")
    assert _guarded_errors("iroha_data_model", document) == []
    for name, required in FEATURE_HYGIENE.MANDATORY_MODEL_JSON_DEPENDENCIES.items():
        for feature in required:
            changed = copy.deepcopy(document)
            changed["dependencies"][name]["features"].remove(feature)
            assert changed != document
            errors = _guarded_errors("iroha_data_model", changed)
            assert any(
                f"mandatory model JSON dependency `{name}` must select {list(required)!r} unconditionally"
                in error
                for error in errors
            ), (name, feature, errors)


def test_model_json_feature_cannot_return_as_an_empty_alias() -> None:
    document = _guarded_document("iroha_data_model")
    assert _guarded_errors("iroha_data_model", document) == []
    changed = copy.deepcopy(document)
    changed["features"]["json"] = []
    assert changed != document
    assert any(
        "Cargo feature `json` is unclassified" in error
        for error in _guarded_errors("iroha_data_model", changed)
    )


def test_retired_kagemusha_switches_cannot_return_as_empty_aliases() -> None:
    for package, retired in (
        ("iroha", "kagemusha-ordinary-native"),
        ("iroha_core_zk", "kagemusha-production-prover"),
        ("iroha_core_zk", "kagemusha-real-proof-harness"),
    ):
        document = _guarded_document(package)
        assert retired not in document["features"]
        changed = copy.deepcopy(document)
        changed["features"][retired] = []
        assert any(f"Cargo feature `{retired}` is unclassified" in error for error in _guarded_errors(package, changed))


def test_production_exports_have_no_feature_opt_out() -> None:
    core = ROOT / "crates/iroha_core_zk/src"
    for source in core.rglob("*.rs"):
        assert 'feature = "kagemusha-production-prover"' not in source.read_text(), source
    core_entry = (core / "lib.rs").read_text()
    assert 'pub mod kagemusha_wallet_advance_v1;' in core_entry
    assert 'pub mod kagemusha_v1_recursion;' not in core_entry
    assert not (core / "kagemusha_v1_recursion").exists()
    assert 'mod kagemusha_v1_state;' not in core_entry
    assert not (core / "kagemusha_v1_state").exists()


def test_client_has_no_ordinary_native_surface() -> None:
    client = (ROOT / "crates/iroha/src/client.rs").read_text()
    assert "mod ordinary_native;" not in client
    assert "pub use ordinary_native::" not in client
    document = _guarded_document("iroha")
    assert _guarded_errors("iroha", document) == []
    assert "iroha_core_zk" not in document["dependencies"]
    assert "dev-tools" not in document["features"]
    assert "bin" not in document


NATIVE_CORE_OWNERS = (
    ("iroha_core", "kaigi_zk"),
    ("iroha_core_zk", "kaigi_zk"),
    ("iroha_core_zk", "iroha_plonk"),
    ("iroha_core_zk", "iroha_plonk_gadgets"),
    ("iroha_core_zk", "iroha_pasta"),
)


@pytest.mark.parametrize("package,owner", NATIVE_CORE_OWNERS)
def test_native_core_owner_is_mandatory_with_defaults_disabled(
    package: str, owner: str
) -> None:
    """Native backend ownership is independent of Cargo feature selection."""
    document = _guarded_document(package)
    assert _guarded_errors(package, document) == []
    assert document["dependencies"][owner].get("optional", False) is False
    changed = copy.deepcopy(document)
    changed["features"]["default"] = []
    owners = FEATURE_HYGIENE.MANDATORY_CORE_BACKENDS[package]
    assert owner in owners
    assert FEATURE_HYGIENE._check_mandatory_core_backends(
        changed, _manifest_path(package), owners
    ) == []


@pytest.mark.parametrize("package,owner", NATIVE_CORE_OWNERS)
@pytest.mark.parametrize(
    "mutation",
    ["remove", "optional", "dev-only", "build-only", "foreign-path", "foreign-package"],
)
def test_native_core_owner_rejects_optional_or_replaced_dependencies(
    package: str, owner: str, mutation: str
) -> None:
    """Every native backend must retain its canonical normal dependency."""
    document = _guarded_document(package)
    changed = copy.deepcopy(document)
    if mutation == "remove":
        del changed["dependencies"][owner]
    elif mutation == "optional":
        changed["dependencies"][owner]["optional"] = True
    elif mutation in ("dev-only", "build-only"):
        section = "dev-dependencies" if mutation == "dev-only" else "build-dependencies"
        changed.setdefault(section, {})[owner] = changed["dependencies"].pop(owner)
    elif mutation == "foreign-path":
        changed["dependencies"][owner]["path"] = "../unreviewed-owner"
    else:
        changed["dependencies"][owner]["package"] = "foreign_backend"
    assert changed != document
    assert any(
        f"mandatory Core backend `{owner}` must retain its non-optional local owner"
        in error
        for error in _guarded_errors(package, changed)
    ), (package, owner, mutation)


@pytest.mark.parametrize("package,owner", NATIVE_CORE_OWNERS)
def test_native_core_owner_accepts_explicit_canonical_package(
    package: str, owner: str
) -> None:
    document = copy.deepcopy(_guarded_document(package))
    document["dependencies"][owner]["package"] = owner
    assert _guarded_errors(package, document) == []


@pytest.mark.parametrize("feature", ["zk-halo2", "zk-halo2-ipa"])
@pytest.mark.parametrize("members", [[], ["dep:kaigi_zk"], ["zk-ipa-native"]])
def test_retired_node_backend_features_cannot_return(
    feature: str, members: list[str]
) -> None:
    """Retired backend aliases and dependency forwarders are prohibited."""
    document = _guarded_document("iroha_core")
    assert feature not in document["features"]
    changed = copy.deepcopy(document)
    changed["features"][feature] = members
    assert any(
        f"Cargo feature `{feature}` is unclassified" in error
        for error in _guarded_errors("iroha_core", changed)
    )


def test_core_backend_switches_cannot_return_or_remove_no_default_symbols() -> None:
    document = _guarded_document("iroha_core_zk")
    retired = ("proofs-halo2", "zk-halo2", "zk-halo2-ipa", "zk-ipa-native", "circuit-params")
    for name in retired:
        assert name not in document["features"]
        changed = copy.deepcopy(document)
        changed["features"][name] = []
        assert any(f"Cargo feature `{name}` is unclassified" in error for error in _guarded_errors("iroha_core_zk", changed)), name
    core = ROOT / "crates/iroha_core_zk/src"
    for source in core.rglob("*.rs"):
        for name in retired:
            assert f'feature = "{name}"' not in source.read_text(), (source, name)
    provider = (core / "kagemusha_wallet_advance_v1.rs").read_text()
    assert "KagemushaWalletProviderV1" in provider
    assert not (core / "kagemusha_v1_test_fixtures.rs").exists()


def test_stark_field_dependency_is_mandatory_and_rejects_mutations() -> None:
    """The native STARK/FRI verifier and its shared field codec are compiled into every build."""

    package = "iroha_core_zk"
    document = _guarded_document(package)
    assert _guarded_errors(package, document) == []
    assert document["dependencies"]["fastpq_prover"].get("optional", False) is False
    assert "fastpq_prover" not in FEATURE_HYGIENE.cargo_visible_features(document)
    for mutation in ("remove", "optional", "dev-only", "foreign-package"):
        changed = copy.deepcopy(document)
        if mutation == "remove":
            del changed["dependencies"]["fastpq_prover"]
        elif mutation == "optional":
            changed["dependencies"]["fastpq_prover"]["optional"] = True
        elif mutation == "dev-only":
            changed.setdefault("dev-dependencies", {})["fastpq_prover"] = changed[
                "dependencies"
            ].pop("fastpq_prover")
        else:
            changed["dependencies"]["fastpq_prover"]["package"] = "foreign_field"
        assert changed != document
        assert any(
            "STARK field dependency `fastpq_prover` must be a non-optional normal dependency"
            in error
            for error in _guarded_errors(package, changed)
        ), mutation
    changed = copy.deepcopy(document)
    changed["dependencies"]["fastpq_prover"]["optional"] = True
    changed["features"]["zk-stark"] = ["dep:fastpq_prover"]
    errors = _guarded_errors(package, changed)
    assert any("must be a non-optional normal dependency" in error for error in errors)
    assert any("Cargo feature `zk-stark` is unclassified" in error for error in errors)


RETIRED_STARK_FEATURES = (
    ("iroha_core", "zk-stark"),
    ("iroha_core", "proofs-stark"),
    ("iroha_core", "proofs-full"),
    ("iroha_core_zk", "zk-stark"),
    ("iroha_core_zk", "proofs-stark"),
    ("iroha_core_privacy", "zk-stark"),
    ("iroha_torii", "zk-stark"),
    ("iroha_torii", "proofs-stark"),
    ("iroha_torii", "proofs-full"),
    ("irohad_lib", "zk-stark"),
    ("irohad", "zk-stark"),
)


@pytest.mark.parametrize("package,feature", RETIRED_STARK_FEATURES)
def test_retired_stark_features_cannot_return(package: str, feature: str) -> None:
    """A consensus verifier is never a build option: STARK has no Cargo feature."""
    document = _guarded_document(package)
    assert feature not in document["features"]
    assert feature not in FEATURE_HYGIENE.EXPECTED_FEATURES[package]
    assert feature not in FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES[package]
    assert feature not in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES[package]
    for members in FEATURE_HYGIENE.EXPECTED_FEATURES[package].values():
        assert not any(
            member == feature or member.endswith(f"/{feature}") for member in members
        ), (package, feature, members)
    changed = copy.deepcopy(document)
    changed["features"][feature] = []
    assert any(
        f"Cargo feature `{feature}` is unclassified" in error
        for error in _guarded_errors(package, changed)
    )


def test_stark_sources_have_no_feature_opt_out() -> None:
    """No Rust source in the STARK owners names a retired STARK feature."""
    retired = sorted({feature for _package, feature in RETIRED_STARK_FEATURES})
    for owner in ("iroha_core", "iroha_core_zk", "iroha_core_privacy", "iroha_torii", "irohad"):
        for source in (ROOT / "crates" / owner).rglob("*.rs"):
            text = source.read_text(encoding="utf-8")
            for name in retired:
                assert f'feature = "{name}"' not in text, (source, name)


def test_rejects_unclassified_explicit_feature_omitted_from_default() -> None:
    document = copy.deepcopy(_guarded_document("iroha_core"))
    document["features"]["new-portable-production-capability"] = []

    errors = _guarded_errors("iroha_core", document)

    assert any(
        "Cargo feature `new-portable-production-capability` is unclassified" in error
        for error in errors
    )


def test_rejects_removed_algebraic_ipa_feature() -> None:
    for package in ("iroha_zkp_halo2", "ivm", "iroha_core", "iroha_torii"):
        document = copy.deepcopy(_guarded_document(package))
        document["features"]["goldilocks_backend"] = []
        assert any(
            "Cargo feature `goldilocks_backend` is unclassified" in error
            for error in _guarded_errors(package, document)
        ), package


def test_rejects_unclassified_implicit_optional_dependency_feature() -> None:
    document = copy.deepcopy(_guarded_document("iroha_core"))
    document["dependencies"]["new_optional_backend"] = {
        "version": "1",
        "optional": True,
    }

    errors = _guarded_errors("iroha_core", document)

    assert any(
        "Cargo feature `new_optional_backend` is unclassified" in error
        for error in errors
    )


def test_non_weak_optional_dependency_forward_activates_implicit_feature() -> None:
    document = {
        "features": {"default": ["backend/accelerated"]},
        "dependencies": {"backend": {"version": "1", "optional": True}},
    }
    features = FEATURE_HYGIENE.cargo_visible_features(document)

    assert FEATURE_HYGIENE.local_default_feature_closure(features) == frozenset(
        {"default", "backend"}
    )

    document["features"]["default"] = ["backend?/accelerated"]
    weak_features = FEATURE_HYGIENE.cargo_visible_features(document)
    assert FEATURE_HYGIENE.local_default_feature_closure(
        weak_features
    ) == frozenset({"default"})


def test_rejects_broken_portable_default_closure() -> None:
    document = copy.deepcopy(_guarded_document("iroha_core"))
    document["features"]["default"].remove("simd")

    errors = _guarded_errors("iroha_core", document)

    assert any(
        "portable feature `simd` is not reachable from `default`" in error
        for error in errors
    )


def test_consensus_selects_the_portable_ed25519_feature() -> None:
    document = _guarded_document("iroha_crypto")
    assert _guarded_errors("iroha_crypto", document) == []
    for feature, member in (("consensus", "ed25519-native"), ("ed25519-native", "dep:graviola")):
        changed = copy.deepcopy(document)
        changed["features"][feature].remove(member)
        assert any(
            f"feature `{feature}` must be" in error
            for error in _guarded_errors("iroha_crypto", changed)
        )


@pytest.mark.parametrize(
    "mutation",
    ["absent", "unconditional", "one-architecture", "mandatory", "defaults", "alias"],
)
def test_graviola_is_optional_only_on_its_two_supported_architectures(mutation: str) -> None:
    document = copy.deepcopy(_guarded_document("iroha_crypto"))
    native = 'cfg(any(target_arch = "aarch64", target_arch = "x86_64"))'
    dependencies = document["target"][native]["dependencies"]
    spec = dependencies["graviola"]
    if mutation == "absent":
        del dependencies["graviola"]
    elif mutation == "unconditional":
        document["dependencies"]["graviola"] = dependencies.pop("graviola")
    elif mutation == "one-architecture":
        document["target"]['cfg(target_arch = "aarch64")'] = document["target"].pop(native)
    elif mutation == "mandatory":
        del spec["optional"]
    elif mutation == "defaults":
        del spec["default-features"]
    else:
        document["dependencies"]["other-native"] = {**spec, "package": "graviola"}
    errors = _guarded_errors("iroha_crypto", document)
    assert any("Ed25519 backend `graviola`" in error for error in errors)


@pytest.mark.parametrize("name", ["ed25519-dalek", "curve25519-dalek"])
@pytest.mark.parametrize("mutation", ["absent", "optional", "defaults"])
def test_ed25519_portable_backends_remain_unconditional(name: str, mutation: str) -> None:
    document = copy.deepcopy(_guarded_document("iroha_crypto"))
    if mutation == "absent":
        del document["dependencies"][name]
    elif mutation == "optional":
        document["dependencies"][name]["optional"] = True
    else:
        document["dependencies"][name]["default-features"] = True
    errors = _guarded_errors("iroha_crypto", document)
    assert any(f"Ed25519 backend `{name}`" in error for error in errors)


def test_crypto_backend_versions_and_feature_order_are_independent_of_portability() -> None:
    document = copy.deepcopy(_guarded_document("iroha_crypto"))
    native = 'cfg(any(target_arch = "aarch64", target_arch = "x86_64"))'
    document["target"][native]["dependencies"]["graviola"]["version"] = "0.4.6"
    document["dependencies"]["ed25519-dalek"]["version"] = "=3.0.1"
    document["dependencies"]["curve25519-dalek"]["version"] = "5.0.1"
    document["dependencies"]["ed25519-dalek"]["features"].reverse()
    assert _guarded_errors("iroha_crypto", document) == []


@pytest.mark.parametrize("feature", ["alloc", "rand_core", "zeroize"])
def test_portable_signing_retains_its_required_dalek_features(feature: str) -> None:
    document = copy.deepcopy(_guarded_document("iroha_crypto"))
    document["dependencies"]["ed25519-dalek"]["features"].remove(feature)
    errors = _guarded_errors("iroha_crypto", document)
    assert any("Ed25519 backend `ed25519-dalek`" in error for error in errors)


def test_rejects_exact_portable_forwarder_mutation() -> None:
    document = copy.deepcopy(_guarded_document("iroha_core"))
    document["features"]["gost"] = []

    errors = _guarded_errors("iroha_core", document)

    assert any("feature `gost` must be" in error for error in errors)


def test_rejects_unpinned_contextual_shipping_forwarder(monkeypatch) -> None:
    monkeypatch.delitem(
        FEATURE_HYGIENE.EXPECTED_FEATURES["iroha_data_model"],
        "transparent_api",
    )

    errors = _guarded_errors(
        "iroha_data_model", _guarded_document("iroha_data_model")
    )

    assert any(
        "contextual shipping feature `transparent_api` lacks an exact feature pin"
        in error
        for error in errors
    )


def test_rejects_contextual_shipping_forwarder_mutation() -> None:
    document = copy.deepcopy(_guarded_document("iroha_data_model"))
    document["features"]["transparent_api"] = []

    errors = _guarded_errors("iroha_data_model", document)

    assert any("feature `transparent_api` must be" in error for error in errors)


def test_rejects_contextual_shipping_feature_reachable_from_default() -> None:
    document = copy.deepcopy(_guarded_document("iroha_data_model"))
    document["features"]["default"].append("transparent_api")

    errors = _guarded_errors("iroha_data_model", document)

    assert any(
        "contextual shipping feature `transparent_api` is reachable from local "
        "`default`" in error
        for error in errors
    )


def test_rejects_explicit_opt_in_reachable_from_default() -> None:
    for feature in ("quic", "mutation-testing"):
        document = copy.deepcopy(_guarded_document("iroha_core"))
        document["features"]["default"].append(feature)

        errors = _guarded_errors("iroha_core", document)

        assert any(
            f"explicit opt-in feature `{feature}` is reachable from `default`" in error
            for error in errors
        ), errors


def test_rejects_stale_explicit_opt_in_name(monkeypatch) -> None:
    current = FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_core"]
    monkeypatch.setitem(
        FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES,
        "iroha_core",
        tuple(sorted((*current, "retired-opt-in"))),
    )

    errors = _guarded_errors("iroha_core", _guarded_document("iroha_core"))

    assert any(
        "stale explicit opt-in feature `retired-opt-in`" in error for error in errors
    )


@pytest.mark.parametrize("owner", ["dep:iroha_zkp_halo2", "sorafs_car/da-ipa"])
def test_torii_ipa_commitment_requires_both_owners(owner: str) -> None:
    """Torii's IPA feature must select the shared chunk commitment implementation."""
    document = _guarded_document("iroha_torii")
    assert _guarded_errors("iroha_torii", document) == []
    document["features"]["ipa-commitment"].remove(owner)
    assert any(
        "feature `ipa-commitment` must be" in error
        for error in _guarded_errors("iroha_torii", document)
    )


def test_xtask_only_selects_torii_profiling_on_unix() -> None:
    """Workspace feature unification must keep the Unix sampler off Windows."""
    document = FEATURE_HYGIENE._load_toml(ROOT / "xtask" / "Cargo.toml")
    workspace = FEATURE_HYGIENE._load_toml(ROOT / "Cargo.toml")["workspace"]
    dependencies = FEATURE_HYGIENE._non_dev_dependencies(
        document, workspace["dependencies"]
    )
    assert [
        edge.section
        for edge in dependencies
        if edge.package == "iroha_torii" and "profiling" in edge.selected_opt_ins
    ] == ["target.cfg(unix).dependencies"]


@pytest.mark.parametrize("members", [[], ["dep:pprof"], ["dep:bytes"], ["pprof", "dep:bytes"]])
def test_torii_profiling_retains_both_explicit_dependency_owners(members) -> None:
    """Profiling owns target pprof and host bytes without exporting a pprof alias."""
    document = _guarded_document("iroha_torii")
    assert _guarded_errors("iroha_torii", document) == []
    visible = FEATURE_HYGIENE.cargo_visible_features(document)
    assert "pprof" not in visible
    assert "profiling" not in FEATURE_HYGIENE.local_default_feature_closure(visible)
    document["features"]["profiling"] = members
    assert any(
        "feature `profiling` must be" in error
        for error in _guarded_errors("iroha_torii", document)
    )


def _member_rows(*, implicit_norito_defaults: bool = False) -> list[str]:
    rows = []
    for name in sorted(FEATURE_HYGIENE.FOUNDATIONAL_DEPENDENCIES):
        if implicit_norito_defaults and name == "norito":
            rows.append(
                f'{name} = {{ workspace = true, features = ["json"] }}'
            )
        else:
            rows.append(
                f"{name} = {{ workspace = true, default-features = false }}"
            )
    return rows


def _write_member(
    root: Path,
    member: str,
    rows: list[str],
    *,
    package_name: str | None = None,
) -> None:
    member_root = root / member
    member_root.mkdir(parents=True, exist_ok=True)
    (member_root / "Cargo.toml").write_text(
        "\n".join(
            [
                "[package]",
                f'name = "{package_name or member_root.name}"',
                'version = "0.1.0"',
                "",
                "[dependencies]",
                *rows,
                "",
            ]
        ),
        encoding="utf-8",
    )


def _write_fixture(
    root: Path,
    *,
    root_features: bool = False,
    member_defaults: bool = False,
    non_default_member_defaults: bool = False,
) -> None:
    dependency_rows = []
    for name in sorted(FEATURE_HYGIENE.FOUNDATIONAL_DEPENDENCIES):
        injected = ', features = ["broad"]' if root_features and name == "norito" else ""
        dependency_rows.append(
            f'{name} = {{ path = "deps/{name}", default-features = false{injected} }}'
        )

    (root / "Cargo.toml").write_text(
        "\n".join(
            [
                "[workspace]",
                'members = ["crates/*", "crates/consumer"]',
                'default-members = ["crates/consumer"]',
                'exclude = ["crates/excluded"]',
                "",
                "[workspace.dependencies]",
                *dependency_rows,
                "",
            ]
        ),
        encoding="utf-8",
    )
    _write_member(
        root,
        "crates/consumer",
        _member_rows(implicit_norito_defaults=member_defaults),
    )
    _write_member(
        root,
        "crates/excluded",
        _member_rows(implicit_norito_defaults=True),
    )
    if non_default_member_defaults:
        _write_member(
            root,
            "crates/tool",
            _member_rows(implicit_norito_defaults=True),
        )


def test_accepts_explicit_workspace_member_feature_ownership(tmp_path: Path) -> None:
    _write_fixture(tmp_path)

    assert FEATURE_HYGIENE.check_repository(tmp_path) == []


def test_rejects_irohad_normal_dependency_selecting_core_quic(
    tmp_path: Path,
) -> None:
    _write_fixture(tmp_path)
    rows = _member_rows()
    rows[rows.index("iroha_core = { workspace = true, default-features = false }")] = (
        'iroha_core = { workspace = true, default-features = false, features = ["quic"] }'
    )
    _write_member(tmp_path, "crates/consumer", rows, package_name="irohad")

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert any(
        "package `irohad` [dependencies] dependency `iroha_core` selects explicit "
        "opt-in feature `quic`" in error
        for error in errors
    )


def test_rejects_stale_nonshipping_dependency_allowlist_entry(monkeypatch) -> None:
    current = FEATURE_HYGIENE.NONSHIPPING_EXPLICIT_OPT_IN_DEPENDENCY_ALLOWLIST
    monkeypatch.setattr(
        FEATURE_HYGIENE,
        "NONSHIPPING_EXPLICIT_OPT_IN_DEPENDENCY_ALLOWLIST",
        tuple(sorted((*current, ("irohad", "iroha_core", "quic")))),
    )

    errors = FEATURE_HYGIENE.check_repository(ROOT)

    assert any(
        "stale non-shipping explicit opt-in dependency allowlist entry "
        "`irohad -> iroha_core/quic`" in error
        for error in errors
    )


def _write_consumer(
    root: Path,
    sections: str,
    *,
    package_name: str = "consumer",
    normal_rows: list[str] | None = None,
) -> None:
    """Write `crates/consumer` with the given rows and extra manifest sections."""

    rows = _member_rows() if normal_rows is None else normal_rows
    (root / "crates" / "consumer" / "Cargo.toml").write_text(
        "\n".join(
            [
                "[package]",
                f'name = "{package_name}"',
                'version = "0.1.0"',
                "",
                "[dependencies]",
                *rows,
                "",
                sections,
                "",
            ]
        ),
        encoding="utf-8",
    )


def _rows_without(*dependencies: str) -> list[str]:
    return [
        row for row in _member_rows() if row.split(" = ", 1)[0] not in dependencies
    ]


def _forward_errors(errors: list[str]) -> list[str]:
    return [error for error in errors if " forwards `" in error]


@pytest.mark.parametrize(
    ("dependency", "feature"),
    [
        (dependency, feature)
        for dependency in ("iroha_core", "iroha_data_model")
        for feature in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES[dependency]
    ],
)
def test_rejects_feature_forward_of_every_listed_explicit_opt_in(
    tmp_path: Path, dependency: str, feature: str
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(tmp_path, f'[features]\nprobe = ["{dependency}/{feature}"]')

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert _forward_errors(errors) == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package `consumer` "
        f"feature `probe` forwards `{dependency}/{feature}`, explicit opt-in "
        f"feature `{feature}` of dependency `{dependency}`, through a non-dev "
        "dependency declaration; select it from a dev-dependency edge instead"
    ]


def test_rejects_weak_feature_forward_of_explicit_opt_in(tmp_path: Path) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\nprobe = ["iroha_core?/quic"]',
        normal_rows=[
            *_rows_without("iroha_core"),
            "iroha_core = { workspace = true, default-features = false, optional = true }",
        ],
    )

    errors = _forward_errors(FEATURE_HYGIENE.check_repository(tmp_path))

    assert len(errors) == 1
    assert "feature `probe` forwards `iroha_core?/quic`" in errors[0]


def test_rejects_feature_forward_through_a_renamed_dependency(tmp_path: Path) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\nprobe = ["core/quic"]',
        normal_rows=[
            *_rows_without("iroha_core"),
            'core = { package = "iroha_core", path = "../../deps/iroha_core", '
            "default-features = false }",
        ],
    )

    errors = _forward_errors(FEATURE_HYGIENE.check_repository(tmp_path))

    assert len(errors) == 1
    assert "dependency `core` (package `iroha_core`)" in errors[0]


def test_repeated_alias_checks_both_selections_and_one_forward(tmp_path: Path) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        """[target.'cfg(unix)'.dependencies]
core = { package = "iroha_core", optional = true, features = ["bench"] }
[target.'cfg(windows)'.dependencies]
core = { package = "iroha_core", optional = true, features = ["quic"] }
[features]
probe = ["core?/profiling"]
""",
        normal_rows=[],
    )

    unix, windows, forward = FEATURE_HYGIENE.check_repository(tmp_path)
    assert "[target.cfg(unix).dependencies]" in unix and "feature `bench`" in unix
    assert "[target.cfg(windows).dependencies]" in windows and "feature `quic`" in windows
    assert "forwards `core?/profiling`" in forward
    for error in (unix, windows, forward):
        assert "dependency `core` (package `iroha_core`)" in error


@pytest.mark.parametrize(
    "table",
    [
        "build-dependencies",
        "build_dependencies",
        "target.'cfg(unix)'.dependencies",
        "target.'cfg(unix)'.build-dependencies",
    ],
)
def test_rejects_feature_forward_through_build_and_target_dependencies(
    tmp_path: Path, table: str
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        "\n".join(
            [
                "[features]",
                'probe = ["iroha_core/quic"]',
                "",
                f"[{table}]",
                "iroha_core = { workspace = true, default-features = false }",
            ]
        ),
        normal_rows=_rows_without("iroha_core"),
    )

    errors = _forward_errors(FEATURE_HYGIENE.check_repository(tmp_path))

    assert len(errors) == 1
    assert "feature `probe` forwards `iroha_core/quic`" in errors[0]


@pytest.mark.parametrize(
    "table",
    ["dev-dependencies", "dev_dependencies", "target.'cfg(unix)'.dev-dependencies"],
)
def test_accepts_feature_forward_to_a_dev_only_dependency(
    tmp_path: Path, table: str
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        "\n".join(
            [
                "[features]",
                'probe = ["iroha_core/quic"]',
                "",
                f"[{table}]",
                "iroha_core = { workspace = true, default-features = false }",
            ]
        ),
        normal_rows=_rows_without("iroha_core"),
    )

    assert FEATURE_HYGIENE.check_repository(tmp_path) == []


@pytest.mark.parametrize(
    "table",
    [
        "dependencies",
        "build-dependencies",
        "build_dependencies",
        "target.'cfg(unix)'.dependencies",
        "target.'cfg(unix)'.build-dependencies",
    ],
)
def test_rejects_explicit_opt_in_on_every_non_dev_dependency_table(
    tmp_path: Path, table: str
) -> None:
    _write_fixture(tmp_path)
    selection = (
        'iroha_core = { workspace = true, default-features = false, features = ["quic"] }'
    )
    if table == "dependencies":
        _write_consumer(
            tmp_path, "", normal_rows=[*_rows_without("iroha_core"), selection]
        )
    else:
        _write_consumer(
            tmp_path, f"[{table}]\n{selection}", normal_rows=_rows_without("iroha_core")
        )

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert errors == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package `consumer` "
        f"[{table.replace(chr(39), '')}] dependency `iroha_core` selects explicit "
        "opt-in feature `quic` from a non-dev dependency declaration"
    ]


@pytest.mark.parametrize(
    "table",
    ["dev-dependencies", "dev_dependencies", "target.'cfg(unix)'.dev-dependencies"],
)
def test_accepts_explicit_opt_in_on_a_dev_dependency_edge(
    tmp_path: Path, table: str
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        f"[{table}]\n"
        'iroha_core = { workspace = true, default-features = false, features = ["quic"] }',
    )

    assert FEATURE_HYGIENE.check_repository(tmp_path) == []


def _forward_list_errors(errors: list[str]) -> list[str]:
    return [error for error in errors if "forward" in error]


def _set_forward_lists(
    monkeypatch,
    *,
    opt_in: tuple[tuple[str, str, str], ...] = (),
    unclassified: tuple[tuple[str, str, str], ...] = (),
) -> None:
    monkeypatch.setattr(FEATURE_HYGIENE, "EXISTING_OPT_IN_TO_OPT_IN_FORWARDS", opt_in)
    monkeypatch.setattr(
        FEATURE_HYGIENE, "EXISTING_UNCLASSIFIED_NON_DEFAULT_FORWARDS", unclassified
    )


def test_existing_forward_lists_hold_only_their_own_class() -> None:
    opt_in = FEATURE_HYGIENE.EXISTING_OPT_IN_TO_OPT_IN_FORWARDS
    unclassified = FEATURE_HYGIENE.EXISTING_UNCLASSIFIED_NON_DEFAULT_FORWARDS

    assert opt_in and unclassified
    assert not set(opt_in) & set(unclassified)
    for consumer, feature, _member in opt_in:
        assert feature in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES[consumer]
    for consumer, _feature, _member in unclassified:
        assert consumer not in FEATURE_HYGIENE.EXPECTED_FEATURES


def test_accepts_an_existing_opt_in_to_opt_in_forward(
    tmp_path: Path, monkeypatch
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\nsm-ffi-openssl = ["iroha_core/quic"]',
        package_name="iroha_config",
    )
    _set_forward_lists(
        monkeypatch, opt_in=(("iroha_config", "sm-ffi-openssl", "iroha_core/quic"),)
    )

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert _forward_list_errors(errors) == []


def test_rejects_an_opt_in_to_opt_in_row_whose_consumer_feature_is_not_an_opt_in(
    tmp_path: Path, monkeypatch
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\nprobe = ["iroha_core/quic"]',
        package_name="iroha_config",
    )
    _set_forward_lists(
        monkeypatch, opt_in=(("iroha_config", "probe", "iroha_core/quic"),)
    )

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert _forward_list_errors(errors) == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package "
        "`iroha_config` feature `probe` forwards `iroha_core/quic` and is listed "
        "as an existing opt-in-to-opt-in forward, but `probe` is not an explicit "
        "opt-in of `iroha_config`"
    ]


def test_accepts_an_existing_unclassified_non_default_forward(
    tmp_path: Path, monkeypatch
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(tmp_path, '[features]\nprobe = ["iroha_core/quic"]')
    _set_forward_lists(
        monkeypatch, unclassified=(("consumer", "probe", "iroha_core/quic"),)
    )

    assert FEATURE_HYGIENE.check_repository(tmp_path) == []


def test_rejects_an_unclassified_row_whose_feature_is_default_reachable(
    tmp_path: Path, monkeypatch
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\ndefault = ["probe"]\nprobe = ["iroha_core/quic"]',
    )
    _set_forward_lists(
        monkeypatch, unclassified=(("consumer", "probe", "iroha_core/quic"),)
    )

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert errors == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package `consumer` "
        "feature `probe` forwards `iroha_core/quic` and is listed as an existing "
        "unclassified non-default forward, but `probe` is reachable from the "
        "local `default` of `consumer`"
    ]


def test_rejects_an_unclassified_row_whose_consumer_is_classified(
    tmp_path: Path, monkeypatch
) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\nsm-ffi-openssl = ["iroha_core/quic"]',
        package_name="iroha_config",
    )
    _set_forward_lists(
        monkeypatch,
        unclassified=(("iroha_config", "sm-ffi-openssl", "iroha_core/quic"),),
    )

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert _forward_list_errors(errors) == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package "
        "`iroha_config` feature `sm-ffi-openssl` forwards `iroha_core/quic` and "
        "is listed as an existing unclassified non-default forward, but this "
        "script classifies `iroha_config`; move the row to the opt-in-to-opt-in "
        "list if the feature is an explicit opt-in, otherwise select the opt-in "
        "from a dev-dependency edge"
    ]


@pytest.mark.parametrize(
    ("list_name", "label"),
    [
        ("opt_in", "existing opt-in-to-opt-in forward"),
        ("unclassified", "existing unclassified non-default forward"),
    ],
)
def test_reports_a_stale_existing_forward_row(
    tmp_path: Path, monkeypatch, list_name: str, label: str
) -> None:
    _write_fixture(tmp_path)
    _set_forward_lists(monkeypatch, **{list_name: (("consumer", "stale", "iroha_core/bench"),)})

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert errors == [
        f"{tmp_path / 'Cargo.toml'}: stale {label} `consumer` feature `stale` -> "
        "`iroha_core/bench` is no longer a forward of an explicit opt-in through a "
        "non-dev dependency declaration"
    ]


@pytest.mark.parametrize(
    ("constant", "label"),
    [
        ("EXISTING_OPT_IN_TO_OPT_IN_FORWARDS", "existing opt-in-to-opt-in forward"),
        (
            "EXISTING_UNCLASSIFIED_NON_DEFAULT_FORWARDS",
            "existing unclassified non-default forward",
        ),
    ],
)
def test_rejects_an_unsorted_existing_forward_list(
    tmp_path: Path, monkeypatch, constant: str, label: str
) -> None:
    _write_fixture(tmp_path)
    current = getattr(FEATURE_HYGIENE, constant)
    monkeypatch.setattr(FEATURE_HYGIENE, constant, (*current[1:], current[0]))

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert errors == [
        f"{tmp_path / 'Cargo.toml'}: {label} list must be sorted and contain no "
        "duplicates"
    ]


def test_rejects_a_forward_in_both_existing_lists(tmp_path: Path, monkeypatch) -> None:
    _write_fixture(tmp_path)
    _write_consumer(tmp_path, '[features]\nprobe = ["iroha_core/quic"]')
    row = ("consumer", "probe", "iroha_core/quic")
    _set_forward_lists(monkeypatch, opt_in=(row,), unclassified=(row,))

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert errors == [
        f"{tmp_path / 'Cargo.toml'}: forward `consumer` feature `probe` -> "
        "`iroha_core/quic` is in both existing forward lists",
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package `consumer` "
        "feature `probe` forwards `iroha_core/quic` and is listed as an existing "
        "opt-in-to-opt-in forward, but `probe` is not an explicit opt-in of "
        "`consumer`",
    ]


def test_workspace_members_expand_globs_deduplicate_and_respect_excludes(
    tmp_path: Path,
) -> None:
    _write_fixture(tmp_path)
    workspace = FEATURE_HYGIENE._load_toml(tmp_path / "Cargo.toml")["workspace"]

    manifests = FEATURE_HYGIENE.workspace_member_manifests(tmp_path, workspace)

    assert [manifest.relative_to(tmp_path).as_posix() for manifest in manifests] == [
        "crates/consumer/Cargo.toml"
    ]


def test_rejects_workspace_feature_injection(tmp_path: Path) -> None:
    _write_fixture(tmp_path, root_features=True)

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert any(
        "workspace dependency `norito` must not inject features" in error
        for error in errors
    )


@pytest.mark.parametrize("defaults", [None, True])
def test_rejects_privacy_workspace_default_feature_drift(
    tmp_path: Path, defaults: bool | None,
) -> None:
    _write_fixture(tmp_path)
    assert FEATURE_HYGIENE.check_repository(tmp_path) == []
    manifest = tmp_path / "Cargo.toml"
    row = 'iroha_core_privacy = { path = "deps/iroha_core_privacy", default-features = false }'
    replacement = (
        'iroha_core_privacy = { path = "deps/iroha_core_privacy" }'
        if defaults is None else row.replace("false", "true")
    )
    source = manifest.read_text(encoding="utf-8")
    assert source.count(row) == 1
    manifest.write_text(source.replace(row, replacement), encoding="utf-8")

    assert FEATURE_HYGIENE.check_repository(tmp_path) == [
        f"{manifest}: workspace dependency `iroha_core_privacy` "
        "must set `default-features = false`"
    ]


@pytest.mark.parametrize("feature", ["simd"])
def test_rejects_privacy_workspace_feature_injection(
    tmp_path: Path, feature: str,
) -> None:
    _write_fixture(tmp_path)
    assert FEATURE_HYGIENE.check_repository(tmp_path) == []
    manifest = tmp_path / "Cargo.toml"
    row = 'iroha_core_privacy = { path = "deps/iroha_core_privacy", default-features = false }'
    source = manifest.read_text(encoding="utf-8")
    assert source.count(row) == 1
    manifest.write_text(
        source.replace(row, row[:-2] + f', features = ["{feature}"] }}'),
        encoding="utf-8",
    )

    assert FEATURE_HYGIENE.check_repository(tmp_path) == [
        f"{manifest}: workspace dependency `iroha_core_privacy` "
        "must not inject features"
    ]


@pytest.mark.parametrize("defaults", [None, True])
def test_rejects_privacy_member_default_feature_drift(
    tmp_path: Path, defaults: bool | None,
) -> None:
    _write_fixture(tmp_path)
    assert FEATURE_HYGIENE.check_repository(tmp_path) == []
    rows = _member_rows()
    row = "iroha_core_privacy = { workspace = true, default-features = false }"
    rows[rows.index(row)] = (
        "iroha_core_privacy = { workspace = true }"
        if defaults is None else row.replace("false", "true")
    )
    _write_member(tmp_path, "crates/consumer", rows)

    assert FEATURE_HYGIENE.check_repository(tmp_path) == [
        f"{tmp_path / 'crates/consumer/Cargo.toml'}: [dependencies] "
        "`iroha_core_privacy` must set `default-features = false` "
        "and select features locally"
    ]


def test_rejects_implicit_default_features_in_default_member(tmp_path: Path) -> None:
    _write_fixture(tmp_path, member_defaults=True)

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert any(
        "[dependencies] `norito` must set `default-features = false`" in error
        for error in errors
    )


def test_rejects_implicit_defaults_in_non_default_member_with_local_features(
    tmp_path: Path,
) -> None:
    _write_fixture(tmp_path, non_default_member_defaults=True)

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    assert any(
        "crates/tool/Cargo.toml" in error
        and "[dependencies] `norito` must set `default-features = false`" in error
        for error in errors
    )


def _model_storage_errors(documents: dict, workspace_dependencies: dict) -> list[str]:
    packages = {
        name: FEATURE_HYGIENE._non_dev_dependencies(document, workspace_dependencies)
        for name, document in documents.items()
    }
    return FEATURE_HYGIENE._check_model_storage_boundary(packages)


def test_model_storage_boundary_rejects_direct_and_transitive_engines() -> None:
    for engine in ("mv", "concread"):
        direct = {"iroha_model_base": {"dependencies": {engine: "1"}}}
        assert _model_storage_errors(direct, {})
        indirect = {
            "iroha_data_model": {"dependencies": {"iroha_crypto": {"path": "../iroha_crypto"}}},
            "iroha_crypto": {"dependencies": {"engine": {"package": engine, "optional": True}}},
        }
        errors = _model_storage_errors(indirect, {})
        assert errors == [
            f"model storage dependency boundary: iroha_data_model -> iroha_crypto -> {engine}; "
            "model codecs must not depend on runtime storage"
        ]


def test_model_storage_boundary_resolves_workspace_aliases_and_targets() -> None:
    documents = {"iroha_model_base": {"target": {"cfg(unix)": {
        "dependencies": {"storage": {"workspace": True, "optional": True}}
    }}}}
    errors = _model_storage_errors(
        documents, {"storage": {"package": "mv", "path": "crates/mv"}}
    )
    assert any("iroha_model_base -> mv" in error for error in errors)


def test_model_storage_boundary_allows_real_dev_storage_tests() -> None:
    documents = {
        "iroha_data_model": {"dependencies": {"iroha_model_base": "1", "norito": "1"},
                             "dev-dependencies": {"mv": "1"}},
        "iroha_model_base": {"dependencies": {"norito": "1"},
                             "target": {"cfg(unix)": {"dev-dependencies": {"concread": "1"}}}},
        "norito": {},
    }
    assert _model_storage_errors(documents, {}) == []


def test_model_storage_boundary_includes_build_dependencies_and_terminates_cycles() -> None:
    documents = {
        "iroha_model_base": {"dependencies": {"codec": "1"}},
        "codec": {"dependencies": {"iroha_model_base": "1"},
                  "build-dependencies": {"mv": "1"}},
    }
    errors = _model_storage_errors(documents, {})
    assert len(errors) == 1
    assert "iroha_model_base -> codec -> mv" in errors[0]


def test_repository_model_dependency_closure_excludes_storage() -> None:
    workspace = FEATURE_HYGIENE._load_toml(ROOT / "Cargo.toml")["workspace"]
    documents = {}
    for manifest in FEATURE_HYGIENE.workspace_member_manifests(ROOT, workspace):
        document = FEATURE_HYGIENE._load_toml(manifest)
        documents[document["package"]["name"]] = document
    assert _model_storage_errors(
        documents, workspace.get("dependencies", {})
    ) == []


def test_round_trace_examples_require_the_opt_in_simulator() -> None:
    document = _guarded_document("iroha_sumeragi")
    assert "sim" not in document["features"]["default"]
    examples = {target["name"]: target for target in document.get("example", [])}
    for name in ("makoto_round_core_traces", "makoto_round_driver_traces"):
        assert name in examples
        assert examples[name]["required-features"] == ["sim"]


def test_orchestrator_fetches_have_manifest_and_chunk_types_without_cli_tools() -> None:
    document = _guarded_document("sorafs_orchestrator")
    dependencies = document["dependencies"]
    cli = document["features"]["cli-orchestrator"]
    for name in ("sorafs_manifest", "sorafs_chunker"):
        assert not dependencies[name].get("optional", False)
        assert f"dep:{name}" not in cli
    for name in ("iroha_version", "sha3"):
        assert dependencies[name].get("optional") is True
        assert f"dep:{name}" in cli


def test_cli_runtime_features_are_mandatory_normal_dependencies() -> None:
    document = _guarded_document("iroha_cli_lib")
    assert _guarded_errors("iroha_cli_lib", document) == []
    for name, required in FEATURE_HYGIENE.MANDATORY_CLI_RUNTIME_DEPENDENCIES.items():
        for mutation in ("remove", "optional", "remove-feature"):
            changed = copy.deepcopy(document)
            if mutation == "remove":
                del changed["dependencies"][name]
            elif mutation == "optional":
                changed["dependencies"][name]["optional"] = True
            else:
                changed["dependencies"][name]["features"].remove(required[0])
            assert any("mandatory CLI runtime dependency" in error
                       for error in _guarded_errors("iroha_cli_lib", changed)), (name, mutation)


def test_cli_visual_codecs_retain_the_default_and_use_only_the_gif_dependency() -> None:
    document = _guarded_document("iroha_cli_lib")
    assert _guarded_errors("iroha_cli_lib", document) == []
    assert set(document["features"]["default"]) == {"bridge", "offline-visual-codecs"}
    assert document["features"]["offline-visual-codecs"] == ["dep:gif"]
    assert document["dependencies"]["gif"]["optional"] is True
    for members in ([], ["dep:image"], ["dep:gif", "dep:image"]):
        changed = copy.deepcopy(document)
        changed["features"]["offline-visual-codecs"] = members
        assert any(
            "feature `offline-visual-codecs` must be" in error
            for error in _guarded_errors("iroha_cli_lib", changed)
        )


def test_cli_library_rejects_retired_target_gate_aliases() -> None:
    for feature in ("cli", "dev-tools"):
        document = copy.deepcopy(_guarded_document("iroha_cli_lib"))
        document["features"][feature] = []
        assert any(f"Cargo feature `{feature}` is unclassified" in error
                   for error in _guarded_errors("iroha_cli_lib", document))


def test_cli_executable_keeps_only_real_target_and_option_features() -> None:
    document = _guarded_document("iroha_cli")
    assert _guarded_errors("iroha_cli", document) == []
    assert document["features"]["cli"] == []
    assert document["features"]["dev-tools"] == ["cli"]
    assert set(document["features"]["default"]) == {"cli", "bridge", "offline-visual-codecs"}


def test_peer_transport_selects_the_native_cipher_only_for_its_consumer() -> None:
    """Peer records use the TLS provider without changing standalone crypto defaults."""
    crypto = _guarded_document("iroha_crypto")
    peers = _guarded_document("iroha_p2p")
    assert _guarded_errors("iroha_crypto", crypto) == []
    assert "p2p-accel" in FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES["iroha_crypto"]
    assert crypto["features"]["p2p-accel"] == ["dep:aws-lc-rs"]
    assert crypto["dependencies"]["aws-lc-rs"]["optional"] is True
    assert "p2p-accel" in peers["features"]["default"]
    assert peers["features"]["p2p-accel"] == ["iroha_crypto/p2p-accel"]


def test_crypto_dispatch_is_optional_and_macos_only() -> None:
    """Only parallel crypto needs the macOS synchronous work queue."""
    crypto = _guarded_document("iroha_crypto")
    assert _guarded_errors("iroha_crypto", crypto) == []
    assert crypto["features"]["rayon"] == ["dep:rayon", "dep:dispatch", "soranet_pq/rayon"]
    assert "dispatch" not in crypto["dependencies"]
    macos = crypto["target"]['cfg(target_os = "macos")']["dependencies"]
    assert macos["dispatch"]["optional"] is True

    crypto["features"]["rayon"].remove("soranet_pq/rayon")
    errors = _guarded_errors("iroha_crypto", crypto)
    assert any("feature `rayon` must be" in error for error in errors), errors


def test_mldsa_metal_requires_explicit_apple_silicon_acceleration() -> None:
    """Keep the daemon's opt-in and all three target-specific dependencies explicit."""
    crypto = _guarded_document("iroha_crypto")
    assert _guarded_errors("iroha_crypto", crypto) == []
    daemon = _guarded_document("irohad_lib")
    assert "iroha_crypto/mldsa-metal" in daemon["features"]["accel-metal"]
    target = 'cfg(all(target_os = "macos", target_arch = "aarch64"))'
    for name in ("objc2", "objc2-foundation", "objc2-metal"):
        assert name not in crypto["dependencies"]
        assert crypto["target"][target]["dependencies"][name]["optional"] is True
        changed = copy.deepcopy(crypto)
        changed["features"]["mldsa-metal"].remove(f"dep:{name}")
        errors = _guarded_errors("iroha_crypto", changed)
        assert any("feature `mldsa-metal` must be" in error for error in errors), errors

    crypto["features"]["node-crypto"].append("mldsa-metal")
    errors = _guarded_errors("iroha_crypto", crypto)
    assert any("explicit opt-in feature `mldsa-metal` is reachable" in error for error in errors), errors


def test_mldsa_metal_is_an_explicit_daemon_opt_in() -> None:
    """Keep the Apple backend behind the daemon's explicit Metal aggregate."""
    crypto = _guarded_document("iroha_crypto")
    assert _guarded_errors("iroha_crypto", crypto) == []
    assert "mldsa-metal" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["iroha_crypto"]
    assert "iroha_crypto/mldsa-metal" in _guarded_document("irohad_lib")["features"]["accel-metal"]
    apple = crypto["target"]['cfg(all(target_os = "macos", target_arch = "aarch64"))']
    for name in ("objc2", "objc2-foundation", "objc2-metal"):
        assert name not in crypto["dependencies"]
        assert apple["dependencies"][name]["optional"] is True

    for member in ("pqc", "dep:objc2", "dep:objc2-foundation", "dep:objc2-metal"):
        changed = copy.deepcopy(crypto)
        changed["features"]["mldsa-metal"].remove(member)
        assert any(
            "feature `mldsa-metal` must be" in error
            for error in _guarded_errors("iroha_crypto", changed)
        ), member

    changed = copy.deepcopy(crypto)
    changed["features"]["node-crypto"].append("mldsa-metal")
    assert any(
        "explicit opt-in feature `mldsa-metal` is reachable from `default`" in error
        for error in _guarded_errors("iroha_crypto", changed)
    )


def test_bls_requires_explicit_arrayvec_dependency_forwarding() -> None:
    """BLS must activate the bounded threshold transcript's optional dependency."""

    document = _guarded_document("iroha_crypto")
    assert _guarded_errors("iroha_crypto", document) == []
    assert "dep:arrayvec" in document["features"]["bls"]
    changed = copy.deepcopy(document)
    changed["features"]["bls"].remove("dep:arrayvec")
    assert changed != document

    errors = _guarded_errors("iroha_crypto", changed)

    assert any(
        "feature `bls` must be" in error and "'dep:arrayvec'" in error
        for error in errors
    ), errors


def test_sample_fault_injection_is_dev_only_and_rejects_normal_dependency(
    monkeypatch,
) -> None:
    """The sample's test opt-in cannot leak back into its ordinary model graph."""

    manifest = ROOT / "data_model/samples/executor_custom_data_model/Cargo.toml"
    document = FEATURE_HYGIENE._load_toml(manifest)
    assert "fault_injection" not in document["dependencies"]["iroha_data_model"]["features"]
    assert "fault_injection" in document["dev-dependencies"]["iroha_data_model"]["features"]
    assert FEATURE_HYGIENE.check_repository(ROOT) == []
    changed = copy.deepcopy(document)
    changed["dependencies"]["iroha_data_model"]["features"].append("fault_injection")
    assert changed != document
    original_load = FEATURE_HYGIENE._load_toml

    def mutated_load(path: Path) -> dict:
        return copy.deepcopy(changed) if path == manifest else original_load(path)

    monkeypatch.setattr(FEATURE_HYGIENE, "_load_toml", mutated_load)
    errors = FEATURE_HYGIENE.check_repository(ROOT)

    assert any(
        "package `executor_custom_data_model` [dependencies] dependency `iroha_data_model`"
        in error
        and "selects explicit opt-in feature `fault_injection` from a non-dev dependency declaration"
        in error
        for error in errors
    ), errors


@pytest.mark.parametrize("mutation", ("remove", "optional", "weak", "wrong-platform", "extra-feature", "normal-only", "alias"))
def test_mandatory_daemon_cuda_target_dependency_is_exact(mutation: str) -> None:
    document = _guarded_document("irohad_lib")
    assert _guarded_errors("irohad_lib", document) == []
    changed = copy.deepcopy(document)
    scope = 'cfg(any(target_os = "linux", target_os = "windows"))'
    row = changed["target"][scope]["dependencies"]["ivm"]
    if mutation == "remove":
        del changed["target"][scope]["dependencies"]["ivm"]
    elif mutation == "optional":
        row["optional"] = True
    elif mutation == "weak":
        row["features"] = ["cuda?"]
    elif mutation == "wrong-platform":
        changed["target"]['cfg(target_os = "macos")'] = changed["target"].pop(scope)
    elif mutation == "extra-feature":
        row["features"] = ["cuda", "cuda-hardware-tests"]
    elif mutation == "normal-only":
        changed["dependencies"]["ivm"]["features"] = ["cuda"]
        del changed["target"][scope]["dependencies"]["ivm"]
    else:
        changed["features"]["ivm-cuda"] = ["ivm/cuda"]
    assert any("mandatory daemon CUDA" in error for error in _guarded_errors("irohad_lib", changed))


def test_contextual_cuda_pins_both_exact_dependency_members() -> None:
    document = _guarded_document("ivm")
    assert _guarded_errors("ivm", document) == []
    assert FEATURE_HYGIENE.EXPECTED_FEATURES["ivm"]["cuda"] == (
        "dep:cust", "iroha_accel/cuda",
    )
    assert "cuda" in FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES["ivm"]
    assert "cuda" not in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES["ivm"]
    assert "cuda" not in FEATURE_HYGIENE.local_default_feature_closure(
        FEATURE_HYGIENE.cargo_visible_features(document)
    )
    for members in (
        [], ["dep:cust"], ["iroha_accel/cuda"],
        ["cust", "iroha_accel/cuda"],
        ["dep:cust", "iroha_accel?/cuda"],
        ["iroha_accel/cuda", "dep:cust"],
        ["dep:cust", "iroha_accel/cuda", "cuda-hardware-tests"],
    ):
        changed = copy.deepcopy(document)
        changed["features"]["cuda"] = members
        assert changed != document
        assert any(
            "feature `cuda` must be ['dep:cust', 'iroha_accel/cuda']" in error
            for error in _guarded_errors("ivm", changed)
        ), members


@pytest.mark.parametrize(
    ("package", "aggregates"),
    [
        ("norito", ("default", "node-codec", "base-codec")),
        ("irohad_lib", ("default", "daemon")),
        ("iroha", ("default",)),
        ("iroha_data_model", ("default", "application-model")),
        ("iroha_torii", ("default", "node-api")),
        ("norito", ("default", "node-codec", "base-codec")),
    ],
)
def test_unit_mutation_testing_is_empty_explicit_and_excluded_from_defaults(
    package: str, aggregates: tuple[str, ...],
) -> None:
    document = _guarded_document(package)
    assert _guarded_errors(package, document) == []
    assert FEATURE_HYGIENE.EXPECTED_FEATURES[package]["mutation-testing"] == ()
    assert document["features"]["mutation-testing"] == []
    assert "mutation-testing" in FEATURE_HYGIENE.EXPLICIT_OPT_IN_FEATURES[package]
    assert "mutation-testing" not in FEATURE_HYGIENE.CONTEXTUAL_SHIPPING_FEATURES[package]
    assert "mutation-testing" not in FEATURE_HYGIENE.local_default_feature_closure(
        FEATURE_HYGIENE.cargo_visible_features(document)
    )
    changed = copy.deepcopy(document)
    del changed["features"]["mutation-testing"]
    assert any(
        "missing feature aggregate `mutation-testing`" in error
        for error in _guarded_errors(package, changed)
    )
    changed = copy.deepcopy(document)
    changed["features"]["mutation-testing"] = ["iroha_core/mutation-testing"]
    assert any(
        "feature `mutation-testing` must be []" in error
        for error in _guarded_errors(package, changed)
    )
    for aggregate in aggregates:
        changed = copy.deepcopy(document)
        changed["features"][aggregate].append("mutation-testing")
        assert any(
            "explicit opt-in feature `mutation-testing` is reachable from `default`" in error
            for error in _guarded_errors(package, changed)
        ), aggregate


@pytest.mark.parametrize(
    "package", ["irohad_lib", "iroha", "iroha_data_model", "iroha_torii", "norito"]
)
def test_unit_mutation_dependency_is_nonshipping_even_through_an_alias(
    tmp_path: Path, package: str,
) -> None:
    _write_fixture(tmp_path)
    assert FEATURE_HYGIENE.check_repository(tmp_path) == []
    assert not any(
        owner == package and feature == "mutation-testing"
        for _consumer, owner, feature in
        FEATURE_HYGIENE.NONSHIPPING_EXPLICIT_OPT_IN_DEPENDENCY_ALLOWLIST
    )
    for section in ("dependencies", "build-dependencies", "dev-dependencies"):
        rows = _member_rows()
        if section != "dependencies":
            rows.extend(["", f"[{section}]"])
        rows.append(
            f'unit_owner = {{ package = "{package}", version = "0.1.0", '
            'default-features = false, features = ["mutation-testing"] }'
        )
        _write_member(tmp_path, "crates/consumer", rows)
        errors = FEATURE_HYGIENE.check_repository(tmp_path)
        if section == "dev-dependencies":
            assert errors == []
        else:
            assert any(
                f"package `consumer` [{section}] dependency `unit_owner` "
                f"(package `{package}`) selects explicit opt-in feature `mutation-testing` "
                "from a non-dev dependency declaration" in error
                for error in errors
            ), (section, errors)


RELAY_MANIFEST = ROOT / "tools" / "soranet-relay" / "Cargo.toml"


@pytest.mark.parametrize("aggregate", ["default", "runtime"])
def test_relay_loopback_listener_is_excluded_from_defaults(aggregate: str) -> None:
    """The relay's test listener opens circuits that its daemon does not serve yet."""
    document = FEATURE_HYGIENE._load_toml(RELAY_MANIFEST)
    errors = FEATURE_HYGIENE._check_expected_features(document, RELAY_MANIFEST)
    assert errors == []
    document["features"][aggregate].append("loopback-testing")
    errors = FEATURE_HYGIENE._check_expected_features(document, RELAY_MANIFEST)
    assert any(
        "explicit opt-in feature `loopback-testing` is reachable from `default`" in error
        for error in errors
    ), errors


@pytest.mark.parametrize(
    "table",
    [
        "dependencies",
        "build-dependencies",
        "target.'cfg(unix)'.dependencies",
        "dev-dependencies",
    ],
)
def test_relay_loopback_listener_is_selected_only_by_tests(
    tmp_path: Path, table: str
) -> None:
    _write_fixture(tmp_path)
    selection = (
        'relay = { package = "soranet-relay", version = "0.0.0", '
        'features = ["loopback-testing"] }'
    )
    if table == "dependencies":
        _write_consumer(tmp_path, "", normal_rows=[*_member_rows(), selection])
    else:
        _write_consumer(tmp_path, f"[{table}]\n{selection}")

    errors = FEATURE_HYGIENE.check_repository(tmp_path)

    if table == "dev-dependencies":
        assert errors == []
        return
    assert errors == [
        f"{tmp_path / 'crates' / 'consumer' / 'Cargo.toml'}: package `consumer` "
        f"[{table.replace(chr(39), '')}] dependency `relay` (package `soranet-relay`) "
        "selects explicit opt-in feature `loopback-testing` from a non-dev dependency "
        "declaration"
    ]


def test_rejects_a_forward_of_the_relay_loopback_listener(tmp_path: Path) -> None:
    _write_fixture(tmp_path)
    _write_consumer(
        tmp_path,
        '[features]\ndefault = ["soranet-relay/loopback-testing"]',
        normal_rows=[*_member_rows(), 'soranet-relay = { version = "0.0.0" }'],
    )

    errors = _forward_errors(FEATURE_HYGIENE.check_repository(tmp_path))

    assert len(errors) == 1
    assert "forwards `soranet-relay/loopback-testing`, explicit opt-in feature" in errors[0]


def test_model_governance_feature_cannot_return_as_an_alias_or_gate() -> None:
    """Canonical governance is unconditional and has no retired feature alias."""
    document = _guarded_document("iroha_data_model")
    assert _guarded_errors("iroha_data_model", document) == []
    assert "governance" not in document["features"]
    assert document["features"]["application-model"] == ["pqc", "bls", "gost", "sm"]
    for gated in (False, True):
        changed = copy.deepcopy(document)
        changed["features"]["governance"] = []
        if gated:
            changed["features"]["application-model"].insert(0, "governance")
        assert changed != document
        errors = _guarded_errors("iroha_data_model", changed)
        if gated:
            assert any(
                "default-reachable feature `governance` lacks an exact portable feature pin"
                in error for error in errors
            ), errors
            assert any("feature `application-model` must be" in error for error in errors)
        else:
            assert any(
                "Cargo feature `governance` is unclassified" in error for error in errors
            ), errors


def test_parliament_ballot_model_dev_features_are_explicit(monkeypatch) -> None:
    """Block construction and certificate fixtures stay exclusive to explicit test dependencies."""
    manifest = _manifest_path("iroha_parliament_ballot")
    document = FEATURE_HYGIENE._load_toml(manifest)
    assert document["dependencies"]["iroha_data_model"]["features"] == ["application-model"]
    assert document["dependencies"]["iroha_data_model"]["default-features"] is False
    assert document["dev-dependencies"]["iroha_data_model"]["features"] == [
        "transparent_api",
        "test-fixtures",
    ]
    assert document["dev-dependencies"]["iroha_data_model"]["default-features"] is False
    assert FEATURE_HYGIENE.check_repository(ROOT) == []
    changed = copy.deepcopy(document)
    del changed["dev-dependencies"]["iroha_data_model"]["default-features"]
    original_load = FEATURE_HYGIENE._load_toml

    def mutated_load(path: Path) -> dict:
        return copy.deepcopy(changed) if path == manifest else original_load(path)

    monkeypatch.setattr(FEATURE_HYGIENE, "_load_toml", mutated_load)
    errors = FEATURE_HYGIENE.check_repository(ROOT)
    assert any(
        str(manifest) in error
        and "[dev-dependencies] `iroha_data_model` must set `default-features = false`" in error
        for error in errors
    ), errors


def test_kaigi_campaign_forward_is_limited_to_release_evidence(monkeypatch) -> None:
    manifest = ROOT / "integration_tests" / "Cargo.toml"
    original_load = FEATURE_HYGIENE._load_toml
    document = original_load(manifest)
    evidence = "privacy-release-evidence"
    member = "iroha/kaigi-soranet"
    features = document["features"]
    assert member in features[evidence]
    assert evidence not in FEATURE_HYGIENE.local_default_feature_closure(
        FEATURE_HYGIENE.cargo_visible_features(document)
    )

    def mutated_load(path: Path) -> dict:
        return copy.deepcopy(document) if path == manifest else original_load(path)

    monkeypatch.setattr(FEATURE_HYGIENE, "_load_toml", mutated_load)
    features["default"].append(evidence)
    errors = FEATURE_HYGIENE.check_repository(ROOT)
    assert any(
        f"explicit opt-in feature `{evidence}` is reachable from `default`" in error
        for error in errors
    ), errors
    features["default"].pop()
    features["other-campaign"] = [member]
    errors = FEATURE_HYGIENE.check_repository(ROOT)
    assert any(
        f"feature `other-campaign` forwards `{member}`" in error for error in errors
    ), errors
