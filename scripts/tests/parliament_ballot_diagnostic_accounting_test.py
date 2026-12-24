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


@pytest.mark.parametrize("relative", model.SOURCES)
def test_edited_sources_refuse_before_report(monkeypatch, relative):
    original = Path.read_bytes
    target = model.ROOT / relative
    monkeypatch.setattr(Path, "read_bytes", lambda path: original(path) + (b" " if path == target else b""))
    with pytest.raises(ValueError, match="source changed"):
        model.report()


@pytest.mark.parametrize("name", ["thiserror", "thiserror-impl", "iroha_data_model", "norito", "macro_edge"])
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


def test_cli_strict_failure_preserves_partial_report(tmp_path, capsys):
    assert model.main([]) == 0
    standard = capsys.readouterr().out
    assert json.loads(standard) == model.report()
    receipt = tmp_path / "receipt.json"
    assert model.main(["--output", str(receipt), "--require-complete"]) == 1
    assert receipt.read_text() == standard
    assert model.main(["--output", str(receipt)]) == 2
    assert receipt.read_text() == standard
    assert "unavailable" in capsys.readouterr().err
