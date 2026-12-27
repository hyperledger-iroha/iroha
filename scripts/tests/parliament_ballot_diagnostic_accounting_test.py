"""Check refusal routing, exact diagnostic literals and String growth bounds."""

import json
from pathlib import Path
import re

import pytest

import parliament_ballot_diagnostic_accounting as model


def test_diagnostic_text_is_the_exact_reviewed_display_payload():
    module = model.ROOT / model.BALLOT / "framing.rs"
    framing = module.read_text()
    header = framing.split("fn check_enc_header<", 1)[1].split("fn check_canonical_layout", 1)[0]
    assert re.findall(r'FrameLayout\(\s*"([^"]+)"', header) == list(model.HEADER_ERRORS.values())
    config = framing.split("fn check_canonical_layout", 1)[1].split("pub fn enc<", 1)[0]
    assert re.findall(r'FrameLayout\(\s*"([^"]+)"', config) == [model.LAYOUT_ERROR]
    for variant, prefix in (("Codec", model.CODEC_PREFIX), ("FrameLayout", model.HEADER_PREFIX)):
        assert f'#[error("{prefix}{{0}}")]\n    {variant}(' in framing
    core = (model.ROOT / "crates/norito/src/core.rs").read_text()
    for variant, text in model.CODEC_ERRORS.items():
        assert f'#[error("{text}")]\n    {variant},' in core
    for variant, template in model.NUMERIC_ERRORS.items():
        assert f'#[error("{template}")]\n    {variant} {{' in core
    scoped = (model.ROOT / "crates/norito/src/core/decode_attempt.rs").read_text()
    assert "std::fmt::Display::fmt(&self.resource, formatter)" in scoped
    assert "std::fmt::Display::fmt(&Error::from(*self), f)" in core
    assert "Ok(refusal) => AnonymousBallotCodecErrorV1::DecodeUnavailable(refusal)" in framing
    assert "Self::Codec(error.to_string())" in framing
    block = (model.ROOT / "crates/iroha_parliament_ballot/src/ballot/block.rs").read_text()
    assert block.index("error @ AnonymousBallotCodecErrorV1::DecodeUnavailable") < block.index("reason: error.to_string()")
    verify = (model.ROOT / model.WORKER / "verify.rs").read_text()
    assert 'Err(_) => return Outcome::unavailable("context_decode")' in verify
    assert 'BlockInvalidReasonV1::Malformed { .. } => "envelope_decode"' in verify


def test_every_append_split_is_covered_across_all_relevant_lengths():
    # Enumerate all possible forward growth sequences. While a buffer of
    # capacity C is live, its next growth can land at ANY length in C+1..L.
    # Chunk boundaries that fit between growths do not change the requests.
    def growths(capacities, maximum):
        current = capacities[-1] if capacities else 0
        for capacity in {max(8, 2 * current, end) for end in range(current + 1, maximum + 1)}:
            path = (*capacities, capacity)
            if capacity >= maximum:
                yield path
            else:
                yield from growths(path, maximum)

    for size in range(1, 122):
        bounds = model.string_requests(size)
        for actual in growths((), size):
            assert len(actual) <= len(bounds)
            assert all(n <= bound for n, bound in zip(reversed(actual), bounds))


@pytest.mark.parametrize("invalid", [False, True, 0, -1, 4.5, "yes"])
def test_invalid_lengths_fail_closed(invalid):
    with pytest.raises(ValueError, match="positive"):
        model.string_requests(invalid)


def test_overlap_rounds_each_owner_and_does_not_retain_old_buffers():
    assert model.storage("ß")["formatted_bytes_in_order"] == [2]
    assert model.storage("x" * 22, "y" * 53) == {
        "formatted_bytes_in_order": [22, 53],
        "peak_requested_bytes_upper": 44 + 106 + 53,
        "peak_buddy_bytes_upper": 64 + 128 + 64,
        "peak_buffers_upper": 3,
        "allocation_requests_upper": 7,
        "cumulative_requested_bytes_upper": (44 + 22 + 11) + (106 + 53 + 26 + 13),
        "cumulative_buddy_bytes_upper": (3 * 64) + (128 + 3 * 64),
    }
    # The first formatting can dominate the second, despite retention.
    assert model.storage("x" * 94, "a")["peak_requested_bytes_upper"] == 188 + 94


def test_refusal_is_separate_from_malformed_and_context_is_never_stringified_twice():
    result = model.report()
    for scope in ("envelope", "context"):
        assert result[scope]["decode_unavailable"] == model.storage()
    context, envelope = result["context"], result["envelope"]
    assert context["header"] == context["layout_configuration"] == model.storage()
    assert list(envelope["header"]) == ["short", "magic", "version", "schema", "compression", "flags"]
    assert [r["formatted_bytes_in_order"] for r in envelope["header"].values()] == [
        [78], [74], [73], [94], [76], [93],
    ]
    assert envelope["header"]["schema"] == {
        "formatted_bytes_in_order": [94],
        "peak_requested_bytes_upper": 188 + 94, "peak_buddy_bytes_upper": 256 + 128,
        "peak_buffers_upper": 2, "allocation_requests_upper": 5,
        "cumulative_requested_bytes_upper": 188 + 94 + 47 + 23 + 11,
        "cumulative_buddy_bytes_upper": 256 + 128 + 64 * 3,
    }
    assert envelope["layout_configuration"]["formatted_bytes_in_order"] == [105]
    sizes = {"LengthMismatch": 15, "ChecksumMismatch": 17, "NonCanonicalEncoding": 22, "InvalidMagic": 20,
             "SchemaMismatch": 15, "InvalidNonZero": 23, "InvalidUtf8": 12, "MissingLayoutFlags": 20,
             "MissingPayloadContext": 23}
    assert envelope["codec"].keys() == context["codec"].keys() == sizes.keys()
    for name, length in sizes.items():
        assert context["codec"][name]["formatted_bytes_in_order"] == [length]
        assert envelope["codec"][name]["formatted_bytes_in_order"] == [length, length + 31]
    for flag in ("complete_allocation_coverage", "complete_workspace_certificate", "worker_executed",
                 "independent_review", "profile_qualified", "production_qualified"):
        assert result[flag] is False


def test_network_marker_borrows_static_text_until_the_codec_formats_it():
    result = model.report()
    for source in ("ballot.rs", "context.rs"):
        assert "pub network_id: NetworkId," in (model.ROOT / model.BALLOT / source).read_text()
    network = (model.ROOT / "crates/iroha_data_model/src/id.rs").read_text()
    assert "<HashOf<BlockHeader> as norito::core::DeserializePayload<'a>>::try_deserialize(" in network
    digest = (model.ROOT / "crates/iroha_crypto/src/hash.rs").read_text()
    assert "<Hash as norito::core::DeserializePayload>::try_deserialize(" in digest
    assert "Self::decode_archived(archived)" in digest
    assert 'Error::InvalidValue {\n            context: "hash lsb",' in digest
    core = (model.ROOT / "crates/norito/src/core.rs").read_text()
    assert '#[error("invalid {context}")]\n    InvalidValue {' in core
    assert model.NETWORK_MARKER_ERROR == "invalid hash lsb"
    assert result["context"]["invalid_network_marker"] == model.storage("invalid hash lsb")
    envelope = result["envelope"]["invalid_network_marker"]
    assert envelope["formatted_bytes_in_order"] == [16, 47]
    assert envelope["peak_requested_bytes_upper"] == 32 + 94 + 47
    assert envelope["peak_buddy_bytes_upper"] == 64 + 128 + 64


def test_numeric_fields_charge_both_strings_only_for_the_malformed_envelope():
    result = model.report()
    widths = {"UnsupportedVersion": 38, "UnsupportedMinorVersion": 52, "DecodeFlagsMismatch": 48,
              "ArchiveLengthExceeded": 70, "SequenceLengthExceeded": 78, "FieldLengthExceeded": 75,
              "TotalElementsExceeded": 87, "TotalAllocationExceeded": 90, "AllocationFailed": 60}
    env = result["envelope"]["numeric_codec_max"]
    context = result["context"]["numeric_codec_max"]
    assert env.keys() == context.keys() == widths.keys()
    for name, width in widths.items():
        assert env[name]["formatted_bytes_in_order"] == [width, width + 31]
        assert context[name]["formatted_bytes_in_order"] == [width]
    assert env["TotalAllocationExceeded"] == {
        "formatted_bytes_in_order": [90, 121],
        "peak_requested_bytes_upper": 180 + 242 + 121,
        "peak_buddy_bytes_upper": 256 + 256 + 128,
        "peak_buffers_upper": 3,
        "allocation_requests_upper": 10,
        "cumulative_requested_bytes_upper": 816,
        "cumulative_buddy_bytes_upper": 1152,
    }
    assert context["TotalAllocationExceeded"]["peak_requested_bytes_upper"] == 270
    assert result["envelope"]["decode_unavailable"]["peak_buffers_upper"] == 0


def test_owned_diagnostics_follow_the_archived_choice_and_bond_paths():
    core = (model.ROOT / "crates/norito/src/core.rs").read_text()
    assert '#[error("{0}")]\n    Message(String),' in core
    assert "T::try_deserialize(borrowed_archived_marker::<T>(field))?" in core
    derive = (model.ROOT / "crates/norito_derive/src/binary_decode.rs").read_text()
    assert "norito::core::decode_context_field_canonical::<#ty>" in derive
    assert f'Error::Message("{model.LITERAL_MESSAGES[model.ENUM_MESSAGE]}".into())' in derive
    ballot = model.ROOT / model.BALLOT
    assert "pub vote: BallotChoiceV1," in (ballot / "ballot.rs").read_text()
    assert "pub policy: FrozenBallotPolicyV1," in (ballot / "context.rs").read_text()
    policy = (ballot / "policy.rs").read_text()
    assert "pub sortition_policy: FrozenSortitionPolicyV1," in policy
    assert "pub minimum_citizenship_bond: Quantity," in policy
    bigint = (model.ROOT / "crates/iroha_primitives/src/bigint.rs").read_text()
    for key, message in model.LITERAL_MESSAGES.items():
        if key != model.ENUM_MESSAGE:
            assert f'Error::Message("{message}".into())' in bigint
    assert f'#[error("{model.BIGINT_NONCANONICAL}")]\n    NonCanonical,' in bigint
    assert "Error::Message(BigIntError::NonCanonical.to_string())" in bigint
    numeric = (model.ROOT / "crates/iroha_primitives/src/numeric.rs").read_text()
    for variant, (prefix, detail) in model.FORMATTED_MESSAGES.items():
        assert f'#[error("{detail}")]\n    {variant},' in numeric
        if variant == "NegativeQuantity":
            archived = numeric.split("DeserializePayload<'a> for Quantity {", 1)[1].split("impl<'a>", 1)[0]
            assert f'Error::Message(format!("{prefix}{{error}}"))' in archived
        else:
            assert f'Error::Message(format!("{prefix}{{err}}"))' in numeric


def test_enum_message_drops_before_the_block_checker_constructs_its_reason():
    report = model.report()
    envelope = report["envelope"]["owned_messages"]
    assert envelope.keys() == {"InvalidEnumDiscriminant"}
    assert envelope[model.ENUM_MESSAGE] == {
        "formatted_bytes_in_order": [25, 25, 56],
        # The first 25-byte allocation is retired before the last two
        # buffers can overlap. Its allocation still counts cumulatively.
        "peak_requested_bytes_upper": 50 + 112 + 56,
        "peak_buddy_bytes_upper": 64 + 128 + 64,
        "peak_buffers_upper": 3,
        "allocation_requests_upper": 8,
        "cumulative_requested_bytes_upper": 25 + (50 + 25 + 12) + (112 + 56 + 28 + 14),
        "cumulative_buddy_bytes_upper": 7 * 64 + 128,
    }
    context = report["context"]["owned_messages"][model.ENUM_MESSAGE]
    assert context["formatted_bytes_in_order"] == [25, 25]
    assert context["peak_requested_bytes_upper"] == 25 + 50 + 25
    assert context["allocation_requests_upper"] == 4
    assert context["cumulative_buddy_bytes_upper"] == 4 * 64


def test_bond_decode_accounts_for_the_owned_error_and_its_copy_only():
    rows = model.report()["context"]["owned_messages"]
    widths = {
        "BigIntLengthOverflow": 15, "BigIntBufferTooShort": 16, "BigIntInvalid": 14,
        "BigIntNonCanonical": 51, "MantissaTooLarge": 47, "ScaleTooLarge": 44,
        "NonCanonical": 70, "NegativeQuantity": 45,
    }
    assert rows.keys() == {model.ENUM_MESSAGE, *widths}
    for name, size in widths.items():
        assert rows[name]["formatted_bytes_in_order"] == [size, size]
        assert rows[name]["peak_buffers_upper"] == 3
        with pytest.raises(ValueError, match="no numeric bond"):
            model.message_storage(name, envelope=True)
    assert rows["BigIntBufferTooShort"]["peak_requested_bytes_upper"] == 16 + 32 + 16
    assert rows["BigIntNonCanonical"]["peak_requested_bytes_upper"] == 102 + 102 + 51
    assert rows["NonCanonical"] == {
        "formatted_bytes_in_order": [70, 70],
        "peak_requested_bytes_upper": 140 + 140 + 70,
        "peak_buddy_bytes_upper": 256 + 256 + 128,
        "peak_buffers_upper": 3,
        "allocation_requests_upper": 8,
        "cumulative_requested_bytes_upper": (140 + 70 + 35) + (140 + 70 + 35 + 17 + 8),
        "cumulative_buddy_bytes_upper": (256 + 128 + 64) + (256 + 128 + 64 * 3),
    }


def test_message_preallocation_covers_every_forward_growth_sequence(monkeypatch):
    # The code in format_inner doubles the literal length to start.
    # Any split can force a new capacity when the next write crosses it.
    def possible(path, width):
        if path[-1] >= width:
            yield path
        else:
            for n in {max(path[-1] * 2, end) for end in range(path[-1] + 1, width + 1)}:
                yield from possible([*path, n], width)

    for name, (prefix, detail) in model.FORMATTED_MESSAGES.items():
        size = len((prefix + detail).encode())
        copy = model.storage("x" * size)
        combined = model.message_storage(name, envelope=False)
        for path in possible([2 * len(prefix)], size):
            assert len(path) + copy["allocation_requests_upper"] <= combined["allocation_requests_upper"]
            assert sum(path) + copy["cumulative_requested_bytes_upper"] <= combined["cumulative_requested_bytes_upper"]
            assert path[-1] + copy["peak_requested_bytes_upper"] <= combined["peak_requested_bytes_upper"]
    with pytest.raises(ValueError, match="unknown diagnostic"):
        model.message_storage("unknown", envelope=False)
    monkeypatch.setitem(model.FORMATTED_MESSAGES, "BadPrefix", ("unreviewed: ", "x"))
    with pytest.raises(ValueError, match="format capacity"):
        model.message_storage("BadPrefix", envelope=False)


def test_sortition_check_must_remain_a_reviewed_diagnostic_owner(monkeypatch):
    target = model.ROOT / "crates/iroha_data_model/src/parameter/parliament_lifecycle.rs"
    original = Path.read_bytes
    source = original(target)
    field = b'"minimum_citizenship_bond"'
    assert field in source
    altered = source.replace(field, b'"invalid bond"')
    monkeypatch.setattr(Path, "read_bytes", lambda p: altered if p == target else original(p))
    with pytest.raises(ValueError, match="diagnostic message source changed"):
        model.source_inventory(model.ROOT)


@pytest.mark.parametrize("relative", model.SOURCES + model.MESSAGE_SOURCES
                         + tuple(model.NETWORK_INPUTS) + tuple(model.REFUSAL_INPUTS))
def test_edited_sources_refuse_before_report(monkeypatch, relative):
    original = Path.read_bytes
    target = model.ROOT / relative
    monkeypatch.setattr(Path, "read_bytes", lambda path: original(path) + (b" " if path == target else b""))
    with pytest.raises(ValueError, match="source changed"):
        model.report()


@pytest.mark.parametrize("name", ["thiserror", "thiserror-impl", "iroha_data_model",
                                  "iroha_primitives", "norito", "macro_edge"])
def test_display_dependencies_are_bound(monkeypatch, name):
    read = model.tomllib.load

    def altered(stream):
        data = read(stream)
        target = "thiserror" if name == "macro_edge" else name
        package, = [p for p in data["package"] if p["name"] == target
                    and (not target.startswith("thiserror") or p["version"] == "2.0.21")]
        if name in model.DISPLAY_PACKAGES:
            package["checksum"] = "0" * 64
        else:
            package["dependencies"] = []
        return data

    monkeypatch.setattr(model.tomllib, "load", altered)
    with pytest.raises(ValueError, match="diagnostic Display"):
        model.source_inventory(model.ROOT)


def test_failure_placement_charges_one_decode_and_its_overlapping_buffers():
    result = model.report()
    placement = result["failure_placement"]
    assert not placement["all_inputs_proved"]
    assert placement["typed_local_refusal"]["additional_heap_requests"] == 0
    assert placement["typed_local_refusal"]["existing_counter_owners_retained_upper"] == 1
    assert placement["prefix_bytes"] == 20 << 20 and placement["bin_bytes"] == 256 << 10
    assert placement["context_owners"]["count_pairs"] == 511_456
    assert placement["including_ordinary_phases"] == {
        "named_simultaneous_owners_upper": 17,
        "additional_live_bins_available": 63,
    }
    assert placement["stages"] == {
        "context": {
            "alternatives": 30, "requested_upper_bytes": 586224 + 350,
            "buddy_upper_bytes": 704960 + 640, "simultaneous_owner_count_upper": 10 + 3,
            "additional_live_bins_available_at_failure": 67,
        },
        "envelope": {
            "alternatives": 27, "requested_upper_bytes": 1015562 + 543,
            "buddy_upper_bytes": 1052160 + 640, "simultaneous_owner_count_upper": 14 + 3,
            "additional_live_bins_available_at_failure": 63,
        },
    }


def test_failure_placement_rejects_an_oversized_owner_or_excessive_overlap():
    result = model.report()
    store = model.workspace
    phases = store.canonical_phases(store.typed_retained(model.ROOT), store.wire.report(model.ROOT))
    row = result["context"]["owned_messages"]["NonCanonical"]
    row["peak_buffers_upper"] = 70
    placement = model.decode_failure_placement(phases, result)
    assert placement["including_ordinary_phases"]["additional_live_bins_available"] == 0
    row["peak_buffers_upper"] += 1
    with pytest.raises(ValueError, match="insufficient frontend bins"):
        model.decode_failure_placement(phases, result)
    row["peak_buffers_upper"] = 1
    row["peak_buddy_bytes_upper"] = 1 << 19
    with pytest.raises(ValueError, match="exceeds one frontend bin"):
        model.decode_failure_placement(phases, result)
    result["context"]["decode_unavailable"] = model.storage("local refusal")
    with pytest.raises(ValueError, match="local refusal unexpectedly formatted"):
        model.decode_failure_placement(phases, result)
    result = model.report()
    phases["phases"]["vote_message"]["including_prevalidation"]["simultaneous_owner_count_upper"] = 81
    with pytest.raises(ValueError, match="ordinary path"):
        model.decode_failure_placement(phases, result)


def test_failure_placement_refuses_an_unreviewed_worker(monkeypatch):
    monkeypatch.setattr(model.workspace, "REVIEWED", "0" * 64)
    with pytest.raises(ValueError, match="context owner source changed"):
        model.report()


def test_cli_strict_failure_preserves_partial_report(tmp_path, capsys):
    assert model.main([]) == 0
    standard = capsys.readouterr().out
    certificate = model.context_owners.workspace_certificate(None)
    assert certificate["complete_workspace_certificate"] is False
    assert json.loads(standard) == {**model.report(), **certificate}
    receipt = tmp_path / "receipt.json"
    assert model.main(["--output", str(receipt), "--require-complete"]) == 1
    assert receipt.read_text() == standard
    assert model.main(["--output", str(receipt)]) == 2
    assert receipt.read_text() == standard
    assert "unavailable" in capsys.readouterr().err
