from __future__ import annotations

from array import array
from pathlib import Path
from typing import Any

import pytest

import iroha_python.crypto as crypto_module
from iroha_python.crypto import (
    AIGIS_SIG2_SM3_ALGORITHM,
    BLS_NORMAL_ALGORITHM,
    BLS_SMALL_ALGORITHM,
    ED25519_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_A_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_B_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_C_ALGORITHM,
    GOST_3410_2012_512_PARAMSET_A_ALGORITHM,
    GOST_3410_2012_512_PARAMSET_B_ALGORITHM,
    ML_DSA_87_ALGORITHM,
    ML_DSA_ALGORITHM,
    PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES,
    PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1,
    PRIVACY_REQUIRED_BRIDGE_ABI_VERSION,
    SECP256K1_ALGORITHM,
    SM2_ALGORITHM,
    SUPPORTED_CRYPTO_ALGORITHMS,
    CryptoKeyPair,
    derive_keypair_from_seed,
    generate_keypair,
    is_privacy_native_available,
    load_keypair,
    load_keypair_from_multihash,
    normalize_crypto_algorithm,
    parse_private_key_multihash,
    parse_public_key_multihash,
    privacy_bridge_abi_version,
    privacy_compiled_profile_catalog_v1,
    private_key_multihash,
    public_key_multihash,
    sign,
    supported_crypto_algorithms,
    verify,
    verify_ed25519,
)

EXPECTED_ALGORITHMS = (
    ED25519_ALGORITHM,
    SECP256K1_ALGORITHM,
    ML_DSA_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_A_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_B_ALGORITHM,
    GOST_3410_2012_256_PARAMSET_C_ALGORITHM,
    GOST_3410_2012_512_PARAMSET_A_ALGORITHM,
    GOST_3410_2012_512_PARAMSET_B_ALGORITHM,
    BLS_NORMAL_ALGORITHM,
    BLS_SMALL_ALGORITHM,
    SM2_ALGORITHM,
    ML_DSA_87_ALGORITHM,
    AIGIS_SIG2_SM3_ALGORITHM,
)


def test_first_release_crypto_module_excludes_camel_case_aliases() -> None:
    retired_aliases = (
        "computeConfidentialRootV2",
        "deriveConfidentialNextZeroPathV2",
        "deriveConfidentialDiversifierV2",
        "deriveConfidentialOwnerTagV2",
        "deriveConfidentialNoteV2",
        "buildConfidentialTransferProofV2",
        "buildConfidentialTransferProofV2WithPaths",
        "buildConfidentialUnshieldProofV3",
        "buildConfidentialUnshieldProofV3WithPaths",
    )
    for name in retired_aliases:
        assert name not in crypto_module.__all__
        assert not hasattr(crypto_module, name)


def test_sm2_fixture_generation_requires_the_native_implementation(monkeypatch) -> None:
    class MissingSm2Fixture:
        pass

    monkeypatch.setattr(crypto_module, "_crypto", MissingSm2Fixture())

    with pytest.raises(AttributeError, match="sm2_fixture_from_seed"):
        crypto_module.sm2_fixture_from_seed("1234567812345678", b"seed", b"message")


def _signed_byte_array(data: bytes) -> array[int]:
    return array("b", (byte if byte < 128 else byte - 256 for byte in data))


def test_lane_privacy_attachment_rejects_padded_verifier_selectors() -> None:
    base = {
        "commitment_id": 7,
        "leaf": b"l" * 32,
        "leaf_index": 0,
        "audit_path": [b"a" * 32, b"b" * 32],
        "proof_backend": "halo2/ipa",
        "proof_bytes": b"proof",
        "verifying_key_name": "vk_lane_privacy",
    }

    normalized = crypto_module._normalize_lane_privacy_attachment(base)
    assert normalized["proof_backend"] == "halo2/ipa"
    assert normalized["verifying_key_name"] == "vk_lane_privacy"

    for override, message in [
        (
            {"proof_backend": " halo2/ipa"},
            r"proof_backend must use the bounded portable",
        ),
        (
            {"proof_backend": "halo2/ipa "},
            r"proof_backend must use the bounded portable",
        ),
        (
            {"verifying_key_name": " vk_lane_privacy"},
            r"verifying_key_name must use the bounded portable",
        ),
        (
            {"verifying_key_name": "vk_lane_privacy "},
            r"verifying_key_name must use the bounded portable",
        ),
    ]:
        with pytest.raises(ValueError, match=message):
            crypto_module._normalize_lane_privacy_attachment({**base, **override})


def test_lane_privacy_attachment_normalizer_enforces_first_release_contract() -> None:
    base: dict[str, Any] = {
        "commitment_id": 7,
        "leaf": b"l" * 32,
        "leaf_index": 1,
        "audit_path": [b"a" * 32],
        "proof_backend": "halo2/ipa",
        "proof_bytes": b"proof",
        "verifying_key_name": "vk_lane_privacy",
    }
    assert crypto_module._normalize_lane_privacy_attachment(base) == base

    cases: list[tuple[dict[str, Any], type[Exception], str]] = [
        ({"shadow": 1}, ValueError, "unknown first-release field"),
        ({"commitment_id": True}, TypeError, "unsigned 16-bit"),
        ({"commitment_id": -1}, ValueError, "unsigned 16-bit"),
        ({"commitment_id": 1 << 16}, ValueError, "unsigned 16-bit"),
        ({"leaf_index": True}, TypeError, "unsigned 32-bit"),
        ({"leaf_index": -1}, ValueError, "unsigned 32-bit"),
        ({"leaf_index": 1 << 32}, ValueError, "unsigned 32-bit"),
        ({"proof_backend": "Halo2/ipa"}, ValueError, "portable"),
        ({"proof_backend": "halo2/ipa/../vk"}, ValueError, "portable"),
        ({"proof_backend": "halo2/ipa\ud800"}, ValueError, "portable"),
        ({"verifying_key_name": "vk_transfer_"}, ValueError, "portable"),
        ({"verifying_key_name": "a" * 257}, ValueError, "portable"),
        ({"proof_bytes": b""}, ValueError, "non-empty"),
        ({"audit_path": []}, ValueError, "between 1 and 255"),
        ({"audit_path": [b"a" * 32] * 256}, ValueError, "between 1 and 255"),
        ({"audit_path": [None]}, ValueError, "must contain a sibling"),
        ({"audit_path": [b"a" * 31]}, ValueError, "exactly 32 bytes"),
        ({"audit_path": {b"a" * 32}}, TypeError, "list or tuple"),
        ({"leaf_index": 2}, ValueError, "not representable"),
    ]
    for override, error_type, message in cases:
        with pytest.raises(error_type, match=message):
            crypto_module._normalize_lane_privacy_attachment({**base, **override})


def test_lane_privacy_attachment_normalizer_requires_every_declared_field() -> None:
    base = {
        "commitment_id": 7,
        "leaf": b"l" * 32,
        "leaf_index": 0,
        "audit_path": [b"a" * 32],
        "proof_backend": "halo2/ipa",
        "proof_bytes": b"proof",
        "verifying_key_name": "vk_lane_privacy",
    }
    for field in base:
        with pytest.raises(KeyError, match="missing required key"):
            crypto_module._normalize_lane_privacy_attachment(
                {key: value for key, value in base.items() if key != field}
            )


def test_proof_box_size_helper_tracks_compact_prefix_transitions() -> None:
    prefix_width = crypto_module._norito_compact_len_prefix_bytes_v1
    assert prefix_width(127) == 1
    assert prefix_width(128) == 2
    assert prefix_width(16_383) == 2
    assert prefix_width(16_384) == 3

    encoded_len = crypto_module._proof_box_canonical_encoded_len_v1
    # The proof member includes its eight-byte V1 sequence count, so its
    # compact framing crosses the same boundaries at proof lengths 120 and
    # 16_376 respectively.
    assert encoded_len("a", 120) - encoded_len("a", 119) == 2
    assert encoded_len("a", 16_376) - encoded_len("a", 16_375) == 2


@pytest.mark.parametrize("boundary", (128, 16_384))
def test_proof_box_size_helper_rejects_negative_lengths_at_prefix_boundaries(
    boundary: int,
) -> None:
    with pytest.raises(ValueError, match="non-negative"):
        crypto_module._proof_box_canonical_encoded_len_v1("a", -boundary)


def test_proof_box_max_helper_is_exact_at_closed_64_mib_limit() -> None:
    backend = "halo2/ipa::transfer_v1"
    maximum = crypto_module._proof_box_max_proof_bytes_v1(backend)
    encoded_len = crypto_module._proof_box_canonical_encoded_len_v1
    assert maximum == 64 * 1024 * 1024 - 36
    assert encoded_len(backend, maximum) == 64 * 1024 * 1024
    assert encoded_len(backend, maximum + 1) > 64 * 1024 * 1024


def test_supported_crypto_algorithms_include_all_rust_signature_suites() -> None:
    assert supported_crypto_algorithms() == SUPPORTED_CRYPTO_ALGORITHMS
    assert tuple(SUPPORTED_CRYPTO_ALGORITHMS) == EXPECTED_ALGORITHMS


def test_privacy_compiled_profile_catalog_archive_cap_is_stable() -> None:
    assert PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES == 256 * 1024


def test_privacy_compiled_profile_catalog_contract_is_reexported_from_package_root() -> None:
    import iroha_python

    assert (
        iroha_python.PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES
        == PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES
    )
    assert (
        iroha_python.PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1
        == PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1
    )
    assert "PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES" in iroha_python.__all__
    assert (
        "PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1"
        in iroha_python.__all__
    )
    assert dict(PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1) == {
        "VALID": 0,
        "NULL_POINTER": 1,
        "EMPTY": 2,
        "ARCHIVE_TOO_LARGE": 3,
        "DECODE_RESOURCE_LIMIT": 4,
        "SCHEMA_MISMATCH": 5,
        "NON_CANONICAL": 6,
        "MALFORMED_ARCHIVE": 7,
        "INVALID_CATALOG": 8,
    }
    for retired in (
        "privacy_capabilities_v1",
        "privacy_validate_capabilities_v1",
        "PRIVACY_NATIVE_ARCHIVE_MAX_BYTES",
        "PRIVACY_CAPABILITY_VALIDATION_STATUS_V1",
        "PRIVACY_FFI_STATUS_ERROR",
        "privacy_proof_request_v1",
        "privacy_build_proof_v1",
        "privacy_verify_proof_v1",
    ):
        assert not hasattr(iroha_python, retired)
        assert retired not in iroha_python.__all__


def test_algorithm_aliases_normalize_to_canonical_labels() -> None:
    aliases = {
        "ed-25519": ED25519_ALGORITHM,
        "ECDSA-SECP256K1-SHA256": SECP256K1_ALGORITHM,
        "mldsa65": ML_DSA_ALGORITHM,
        "ML-DSA-65": ML_DSA_ALGORITHM,
        "gost-3410-2012-256-paramset-a": GOST_3410_2012_256_PARAMSET_A_ALGORITHM,
        "gost3410_2012_512_paramset_b": GOST_3410_2012_512_PARAMSET_B_ALGORITHM,
        "bls-normal": BLS_NORMAL_ALGORITHM,
        "bls-small": BLS_SMALL_ALGORITHM,
        "SM2": SM2_ALGORITHM,
    }

    for alias, canonical in aliases.items():
        assert normalize_crypto_algorithm(alias) == canonical


def test_algorithm_labels_reject_empty_strings_before_native_normalization() -> None:
    with pytest.raises(ValueError, match="algorithm must be a non-empty string"):
        normalize_crypto_algorithm("")


def test_algorithm_labels_reject_empty_strings_across_public_api() -> None:
    keypair = derive_keypair_from_seed(b"strict empty algorithm label boundary", ED25519_ALGORITHM)
    message = b"strict empty algorithm label boundary message"
    signature = sign(ED25519_ALGORITHM, keypair.private_key, message)

    calls = (
        lambda: normalize_crypto_algorithm(""),
        lambda: generate_keypair(""),
        lambda: derive_keypair_from_seed(b"strict empty algorithm label boundary", ""),
        lambda: load_keypair(keypair.private_key, ""),
        lambda: public_key_multihash("", keypair.public_key),
        lambda: private_key_multihash("", keypair.private_key),
        lambda: sign("", keypair.private_key, message),
        lambda: verify("", keypair.public_key, message, signature),
        lambda: CryptoKeyPair("", keypair.private_key, keypair.public_key),
    )
    for call in calls:
        with pytest.raises(ValueError, match="algorithm must be a non-empty string"):
            call()


def test_mldsa_seed_derivation_rejects_empty_input() -> None:
    with pytest.raises(ValueError, match="ML-DSA seed material must not be empty"):
        derive_keypair_from_seed(b"", ML_DSA_ALGORITHM)


def test_algorithm_labels_reject_surrounding_whitespace_across_public_api() -> None:
    keypair = derive_keypair_from_seed(b"strict algorithm label boundary", ED25519_ALGORITHM)
    message = b"strict algorithm label boundary message"
    signature = sign(ED25519_ALGORITHM, keypair.private_key, message)

    labels = (
        " ed25519",
        "ed25519 ",
        "\ted25519",
        "ed25519\n",
        " eD-25519 ",
    )

    for label in labels:
        calls = (
            lambda label=label: normalize_crypto_algorithm(label),
            lambda label=label: generate_keypair(label),
            lambda label=label: derive_keypair_from_seed(
                b"strict algorithm label boundary", label
            ),
            lambda label=label: load_keypair(keypair.private_key, label),
            lambda label=label: public_key_multihash(label, keypair.public_key),
            lambda label=label: private_key_multihash(label, keypair.private_key),
            lambda label=label: sign(label, keypair.private_key, message),
            lambda label=label: verify(
                label, keypair.public_key, message, signature
            ),
            lambda label=label: CryptoKeyPair(
                label, keypair.private_key, keypair.public_key
            ),
        )
        for call in calls:
            with pytest.raises(
                ValueError,
                match="algorithm must not contain surrounding whitespace",
            ):
                call()


@pytest.mark.parametrize(
    ("label", "message"),
    [
        ("", "algorithm must be a non-empty string"),
        (" ed25519", "algorithm must not contain surrounding whitespace"),
        ("ed25519 ", "algorithm must not contain surrounding whitespace"),
        ("\ted25519", "algorithm must not contain surrounding whitespace"),
        ("ed25519\n", "algorithm must not contain surrounding whitespace"),
        (" eD-25519 ", "algorithm must not contain surrounding whitespace"),
    ],
)
def test_algorithm_labels_reject_empty_and_padded_native_inputs(
    label: str,
    message: str,
) -> None:
    keypair = derive_keypair_from_seed(b"strict native algorithm label boundary", ED25519_ALGORITHM)
    payload = b"strict native algorithm label boundary message"
    signature = sign(ED25519_ALGORITHM, keypair.private_key, payload)

    calls = (
        lambda: crypto_module._crypto.normalize_crypto_algorithm(label),
        lambda: crypto_module._crypto.generate_keypair(label),
        lambda: crypto_module._crypto.derive_keypair_from_seed(
            b"strict native algorithm label boundary",
            label,
        ),
        lambda: crypto_module._crypto.load_keypair(keypair.private_key, label),
        lambda: crypto_module._crypto.public_key_multihash(label, keypair.public_key, False),
        lambda: crypto_module._crypto.private_key_multihash(label, keypair.private_key, False),
        lambda: crypto_module._crypto.sign(label, keypair.private_key, payload),
        lambda: crypto_module._crypto.verify(label, keypair.public_key, payload, signature),
    )
    for call in calls:
        with pytest.raises(ValueError, match=message):
            call()


@pytest.mark.parametrize(
    "label",
    [
        "ed\00025519",
        "ed\u001f25519",
        "ed\u007f25519",
        "ed\u200b25519",
        "\u0435d25519",
        "ed\uff0d25519",
    ],
)
def test_algorithm_labels_reject_control_and_confusable_native_inputs(label: str) -> None:
    with pytest.raises(ValueError, match="unsupported crypto algorithm"):
        normalize_crypto_algorithm(label)


@pytest.mark.parametrize(
    "label",
    [
        "ml dsa",
        "ml.dsa",
        "ml/dsa",
        "ml@dsa",
        "ml#dsa",
        "\u212ad25519",
        "ML-DSA-44",
        "ML_DSA_87",
        "dilithium",
        "dilithium3",
    ],
)
def test_algorithm_labels_reject_punctuation_confusables_and_other_mldsa_suites(
    label: str,
) -> None:
    with pytest.raises(ValueError, match="unsupported crypto algorithm"):
        normalize_crypto_algorithm(label)


def test_asset_definition_id_derivation_is_one_way() -> None:
    asset = crypto_module.AssetDefinitionId.from_domain_and_name("example.labnet", "rose")

    assert asset.canonical_address() == "4htRmCQLEeVHBCCXMqxuKtNq7LsT"
    assert asset.value == "4htRmCQLEeVHBCCXMqxuKtNq7LsT"
    assert not hasattr(asset, "domain")


@pytest.mark.parametrize(
    ("domain_id", "name", "message"),
    [
        ("labnet", "rose", "domain id"),
        ("example.labnet", "", "asset name"),
        ("example.labnet", "not valid", "asset name"),
    ],
)
def test_asset_definition_id_rejects_invalid_domain_or_name(
    domain_id: str,
    name: str,
    message: str,
) -> None:
    with pytest.raises(ValueError, match=message):
        crypto_module.AssetDefinitionId.from_domain_and_name(domain_id, name)


def test_aigis_signs_and_verifies_the_pqmagic_reference_fixture() -> None:
    fixture = Path(__file__).resolve().parents[3] / "crates/iroha_aigis/tests/fixtures/empty-context.bin"
    raw = fixture.read_bytes()
    public_key, signature = raw[:1312], raw[1312:]
    message = b"Iroha Aigis-Sig2 SM3"
    keypair = CryptoKeyPair.from_private_key(AIGIS_SIG2_SM3_ALGORITHM, bytes(range(32)))
    assert keypair.public_key == public_key
    assert keypair.sign(message) == signature
    assert keypair.verify(message, signature)
    assert not keypair.verify(b"", signature)


def test_default_key_generation_uses_mldsa65() -> None:
    seed = bytes(range(32))
    expected = derive_keypair_from_seed(seed, ML_DSA_ALGORITHM)
    assert derive_keypair_from_seed(seed).public_key == expected.public_key
    assert CryptoKeyPair.from_seed(seed).public_key == expected.public_key
    for keypair in (generate_keypair(), CryptoKeyPair.generate()):
        assert keypair.algorithm == ML_DSA_ALGORITHM
        assert keypair.verify(seed, keypair.sign(seed))


def test_all_supported_algorithms_sign_verify_and_roundtrip_keys() -> None:
    message = b"python sdk all-algorithm signing smoke"

    for algorithm in SUPPORTED_CRYPTO_ALGORITHMS:
        keypair = derive_keypair_from_seed(f"iroha-python:{algorithm}".encode(), algorithm)
        signature = keypair.sign(message)

        assert keypair.algorithm == algorithm
        assert signature
        assert keypair.verify(message, signature)
        assert verify(algorithm, keypair.public_key, message, signature)
        assert not verify(algorithm, keypair.public_key, b"tampered", signature)

        loaded = load_keypair(keypair.private_key, algorithm)
        assert loaded.algorithm == algorithm
        assert loaded.private_key == keypair.private_key
        assert loaded.public_key == keypair.public_key
        assert loaded.verify(message, sign(algorithm, loaded.private_key, message))

        public_multihash = public_key_multihash(algorithm, keypair.public_key, prefixed=True)
        private_multihash = private_key_multihash(algorithm, keypair.private_key, prefixed=True)
        parsed_public_algorithm, parsed_public = parse_public_key_multihash(public_multihash)
        parsed_private_algorithm, parsed_private = parse_private_key_multihash(private_multihash)
        from_multihash = load_keypair_from_multihash(private_multihash)

        assert parsed_public_algorithm == algorithm
        assert parsed_public == keypair.public_key
        assert parsed_private_algorithm == algorithm
        assert parsed_private == keypair.private_key
        assert from_multihash == keypair
        assert CryptoKeyPair.from_private_key_multihash(private_multihash) == keypair


def test_key_representations_redact_secret_material() -> None:
    keypair = derive_keypair_from_seed(b"repr must not disclose private keys", ED25519_ALGORITHM)
    representation = repr(keypair)

    assert keypair.private_key.hex() not in representation
    assert keypair.public_key.hex() in representation

    ed25519 = crypto_module.derive_ed25519_keypair_from_seed(b"redacted ed25519 repr")
    assert ed25519.private_key.hex() not in repr(ed25519)
    assert ed25519.public_key.hex() in repr(ed25519)

    confidential = crypto_module.derive_confidential_keyset(bytes([0x31]) * 32)
    assert repr(confidential) == "ConfidentialKeyset(<redacted>)"
    assert all(value not in repr(confidential) for value in confidential.as_hex().values())


def test_key_containers_reject_non_bytes_and_invalid_lengths() -> None:
    with pytest.raises(TypeError, match="private_key must be bytes"):
        crypto_module.Ed25519KeyPair(  # type: ignore[arg-type]
            private_key=32,
            public_key=bytes(32),
        )
    with pytest.raises(ValueError, match="public_key must be exactly 32 bytes"):
        crypto_module.Ed25519KeyPair(private_key=bytes(32), public_key=bytes(31))
    pair = crypto_module.derive_ed25519_keypair_from_seed(b"pair consistency")
    with pytest.raises(ValueError, match="public_key does not match private_key"):
        crypto_module.Ed25519KeyPair(
            private_key=pair.private_key,
            public_key=bytes([pair.public_key[0] ^ 1]) + pair.public_key[1:],
        )
    generic = derive_keypair_from_seed(b"generic pair consistency", ED25519_ALGORITHM)
    with pytest.raises(ValueError, match="public_key does not match private_key"):
        CryptoKeyPair(
            algorithm=ED25519_ALGORITHM,
            private_key=generic.private_key,
            public_key=bytes([generic.public_key[0] ^ 1]) + generic.public_key[1:],
        )
    with pytest.raises(ValueError, match="sk_spend must be exactly 32 bytes"):
        crypto_module.ConfidentialKeyset(
            sk_spend=bytes(31),
            nk=bytes(32),
            ivk=bytes(32),
            ovk=bytes(32),
            fvk=bytes(32),
        )


def test_native_key_factory_results_do_not_repeat_key_derivation(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class CountingNative:
        def __init__(self) -> None:
            self.generic_loads = 0
            self.ed25519_loads = 0
            self.sm2_loads = 0

        @staticmethod
        def normalize_crypto_algorithm(algorithm: str) -> str:
            return algorithm

        def load_keypair(self, private_key: bytes, algorithm: str):
            self.generic_loads += 1
            return private_key, b"generic-public"

        def load_ed25519_keypair(self, private_key: bytes):
            self.ed25519_loads += 1
            return private_key, bytes([0x22]) * crypto_module.ED25519_PUBLIC_KEY_LENGTH

        def load_sm2_keypair(self, private_key: bytes, _distid: str | None):
            self.sm2_loads += 1
            return private_key, bytes([0x33]) * crypto_module.SM2_PUBLIC_KEY_LENGTH

    native = CountingNative()
    monkeypatch.setattr(crypto_module, "_crypto", native)

    generic = crypto_module.load_keypair(b"generic-private", ED25519_ALGORITHM)
    ed25519 = crypto_module.load_ed25519_keypair(
        bytes([0x11]) * crypto_module.ED25519_PRIVATE_KEY_LENGTH
    )
    sm2 = crypto_module.load_sm2_keypair(
        bytes([0x44]) * crypto_module.SM2_PRIVATE_KEY_LENGTH
    )

    assert generic.public_key == b"generic-public"
    assert len(ed25519.public_key) == crypto_module.ED25519_PUBLIC_KEY_LENGTH
    assert len(sm2.public_key) == crypto_module.SM2_PUBLIC_KEY_LENGTH
    assert (native.generic_loads, native.ed25519_loads, native.sm2_loads) == (1, 1, 1)


@pytest.mark.parametrize(
    "private_key_hex",
    ["", "00", "00" * 31, "00" * 33, "AA" * 32, "  " + "00" * 32],
)
def test_private_key_hex_requires_exact_lowercase_encoding(private_key_hex: str) -> None:
    with pytest.raises(ValueError, match="lowercase hexadecimal"):
        crypto_module.load_ed25519_keypair_from_hex(private_key_hex)
    with pytest.raises(ValueError, match="lowercase hexadecimal"):
        crypto_module.derive_confidential_keyset_from_hex(private_key_hex)


@pytest.mark.parametrize("distid", ["", " SM2", "SM2 ", "x" * 8_192])
def test_sm2_distid_rejects_ambiguous_or_oversize_values(distid: str) -> None:
    with pytest.raises(ValueError, match="distid"):
        crypto_module.generate_sm2_keypair(distid)


def test_native_verify_rejects_empty_and_all_zero_signatures_before_backend() -> None:
    keypair = derive_keypair_from_seed(
        b"python native verify checked signature admission",
        ED25519_ALGORITHM,
    )
    message = b"python native verify checked signature admission message"

    for signature in (b"", bytes(64)):
        assert not verify(ED25519_ALGORITHM, keypair.public_key, message, signature)
        assert not verify_ed25519(keypair.public_key, message, signature)

    signature = bytearray(keypair.sign(message))
    malformed_r_cases = (
        (
            "small-order",
            bytes(
                [
                    1,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ]
            ),
        ),
        ("noncanonical", bytes.fromhex("ee" + ("ff" * 30) + "7f")),
    )
    for _label, replacement_r in malformed_r_cases:
        malformed = bytearray(signature)
        malformed[:32] = replacement_r
        assert not verify(ED25519_ALGORITHM, keypair.public_key, message, bytes(malformed))
        assert not verify_ed25519(keypair.public_key, message, bytes(malformed))


def _privacy_compiled_profile_catalog_archive() -> bytes:
    frame = bytearray(43)
    frame[0:4] = b"NRT0"
    frame[6:22] = bytes([0x50]) * 16
    frame[23:31] = (3).to_bytes(8, "little")
    frame[31:39] = bytes.fromhex("b9d3a80ccd5d1324")
    frame[40:43] = bytes([0xA5, 0x5A, 0x11])
    return bytes(frame)


_DEFAULT_COMPILED_PROFILE_CATALOG_ARCHIVE = object()


class _CompiledProfileCatalogNative:
    def __init__(
        self,
        archive: object = _DEFAULT_COMPILED_PROFILE_CATALOG_ARCHIVE,
        *,
        abi: object = PRIVACY_REQUIRED_BRIDGE_ABI_VERSION,
    ) -> None:
        self.archive = (
            _privacy_compiled_profile_catalog_archive()
            if archive is _DEFAULT_COMPILED_PROFILE_CATALOG_ARCHIVE
            else archive
        )
        self.abi = abi

    def privacy_bridge_abi_version(self) -> object:
        return self.abi

    def privacy_compiled_profile_catalog_v1(self) -> object:
        return self.archive

    def privacy_validate_compiled_profile_catalog_v1(self, archive: bytes) -> int:
        return (
            PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1["VALID"]
            if archive == _privacy_compiled_profile_catalog_archive()
            else PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1[
                "MALFORMED_ARCHIVE"
            ]
        )


def test_privacy_native_local_catalog_surface_is_minimal(monkeypatch: pytest.MonkeyPatch) -> None:
    import iroha_python

    monkeypatch.setattr(crypto_module, "_crypto", _CompiledProfileCatalogNative())
    assert is_privacy_native_available()
    assert privacy_bridge_abi_version() == PRIVACY_REQUIRED_BRIDGE_ABI_VERSION
    assert (
        privacy_compiled_profile_catalog_v1()
        == _privacy_compiled_profile_catalog_archive()
    )

    for surface in (crypto_module, iroha_python):
        for retired in (
            "privacy_capabilities_v1",
            "privacy_validate_capabilities_v1",
            "PRIVACY_CAPABILITY_VALIDATION_STATUS_V1",
            "PRIVACY_NATIVE_ARCHIVE_MAX_BYTES",
            "privacy_proof_request_v1",
            "privacy_build_proof_v1",
            "privacy_verify_proof_v1",
            "PRIVACY_FFI_ERROR_PRODUCTION_DISABLED",
        ):
            assert not hasattr(surface, retired)


def test_privacy_native_availability_rejects_missing_stale_and_malformed_bridges(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    for native in (
        object(),
        _CompiledProfileCatalogNative(abi=PRIVACY_REQUIRED_BRIDGE_ABI_VERSION - 1),
        _CompiledProfileCatalogNative(abi=PRIVACY_REQUIRED_BRIDGE_ABI_VERSION + 1),
        _CompiledProfileCatalogNative(abi=True),
        _CompiledProfileCatalogNative(abi="21"),
        _CompiledProfileCatalogNative(archive=b""),
        _CompiledProfileCatalogNative(archive=b"not-norito"),
    ):
        monkeypatch.setattr(crypto_module, "_crypto", native)
        assert not is_privacy_native_available()

    missing_validator = _CompiledProfileCatalogNative()
    missing_validator.privacy_validate_compiled_profile_catalog_v1 = None  # type: ignore[method-assign]
    monkeypatch.setattr(crypto_module, "_crypto", missing_validator)
    assert not is_privacy_native_available()


def test_privacy_compiled_profile_catalog_rejects_adversarial_native_outputs(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    bad_magic = bytearray(_privacy_compiled_profile_catalog_archive())
    bad_magic[0] ^= 0xFF
    wrong_schema = bytearray(_privacy_compiled_profile_catalog_archive())
    wrong_schema[6:22] = bytes([0x42]) * 16
    bad_crc = bytearray(_privacy_compiled_profile_catalog_archive())
    bad_crc[31] ^= 0x01

    for output in (
        None,
        "json is not Norito",
        b"\x50",
        [0x50, 0x00],
        memoryview(array("H", [0x5050] * 24)),
        bytes(bad_magic),
        bytes(wrong_schema),
        bytes(bad_crc),
    ):
        monkeypatch.setattr(
            crypto_module, "_crypto", _CompiledProfileCatalogNative(output)
        )
        with pytest.raises((RuntimeError, TypeError)):
            privacy_compiled_profile_catalog_v1()
        assert not is_privacy_native_available()


def test_privacy_compiled_profile_catalog_is_defensively_copied(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    native_archive = bytearray(_privacy_compiled_profile_catalog_archive())
    monkeypatch.setattr(
        crypto_module, "_crypto", _CompiledProfileCatalogNative(native_archive)
    )
    returned = privacy_compiled_profile_catalog_v1()
    native_archive[0] ^= 0xFF
    assert returned == _privacy_compiled_profile_catalog_archive()


def test_privacy_compiled_profile_catalog_native_exceptions_are_sanitized(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class LeakingNative(_CompiledProfileCatalogNative):
        def privacy_compiled_profile_catalog_v1(self) -> object:
            raise RuntimeError("secret native implementation detail")

    monkeypatch.setattr(crypto_module, "_crypto", LeakingNative())
    with pytest.raises(
        RuntimeError, match="native privacy_compiled_profile_catalog_v1 failed"
    ) as error:
        privacy_compiled_profile_catalog_v1()
    assert "secret native implementation detail" not in str(error.value)
    assert error.value.__cause__ is None


def test_vega_device_digest_preserves_compiled_profile_unavailability(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class UnavailableVegaNative:
        @staticmethod
        def privacy_vega_device_authentication_digest_v1(*_args: object) -> bytes:
            raise RuntimeError(
                "compiled Vega privacy profile is unavailable: "
                "native privacy engine for VegaExistingCredentialZkV1 "
                "is not governance-available"
            )

    monkeypatch.setattr(crypto_module, "_crypto", UnavailableVegaNative())
    network_id = crypto_module.NetworkId.from_bytes(bytes([0xA5]) * 32)
    with pytest.raises(RuntimeError, match="compiled Vega privacy profile is unavailable") as error:
        crypto_module.privacy_vega_device_authentication_digest_v1(
            network_id,
            bytes([0xD2]) * 32,
            bytes([0xA1]) * 32,
            1,
            bytes([0xA2]) * 32,
            bytes.fromhex("02") + bytes([0x01]) * 32,
            2026,
            7,
            28,
            18,
            bytes([0xB4]) * 32,
            bytes([0xC3]) * 32,
        )
    assert "invalid Vega device-authentication statement" not in str(error.value)
