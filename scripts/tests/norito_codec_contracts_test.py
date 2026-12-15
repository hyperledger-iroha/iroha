#!/usr/bin/env python3
"""Current codec gate tests with passing baselines and diagnostic-specific mutations."""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import re
import sys
import unittest
from pathlib import Path


SCRIPT_ROOT = Path(__file__).resolve().parents[1]
SOURCE_ROOT = SCRIPT_ROOT.parent
OVERLAY_ROOT: Path | None = None


def load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


GATE = load_module("norito_codec_contract_gate", SCRIPT_ROOT / "check_norito_codec_contracts.py")


class NoritoCodecContractsTest(unittest.TestCase):
    """Mutation results are valid only after the same validator's baseline passes."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.sources = GATE.read_sources(SOURCE_ROOT)
        if OVERLAY_ROOT is not None:
            for path in (OVERLAY_ROOT / "crates").rglob("*.rs"):
                cls.sources[str(path.relative_to(OVERLAY_ROOT))] = path.read_text()

    def assert_rejected(self, validator, sources, diagnostic: str) -> None:
        validator(self.sources)  # Establish this exact validator's valid baseline first.
        self.assertNotEqual(sources, self.sources, "a mutation must change its input")
        with self.assertRaises(GATE.ContractError) as raised:
            validator(sources)
        self.assertEqual(str(raised.exception), diagnostic)

    def mutated(self, path: str, old: str, new: str, owner: str | None = None):
        sources = dict(self.sources)
        original = sources[path]
        start, end = 0, len(original)
        if owner is not None:
            region = GATE.operation(sources, path, owner)
            start, end = region.opening, region.end + 1
        body = original[start:end]
        self.assertIn(old, body, "mutation target must exist in its current owner")
        changed = body.replace(old, new, 1)
        self.assertNotEqual(body, changed)
        sources[path] = original[:start] + changed + original[end:]
        return sources

    def test_unmodified_source_passes_each_current_validator(self) -> None:
        for validator in GATE.VALIDATORS:
            with self.subTest(validator=validator.__name__):
                validator(self.sources)
        GATE.validate(self.sources)

    def test_scoped_contract_mutations_have_exact_diagnostics(self) -> None:
        selection_owner = GATE.role(self.sources, GATE.COLUMNAR, GATE.selects_complete_layout, "columnar.selection_owner").name
        cases = (
            (GATE.validate_columnar, GATE.COLUMNAR, None, "DESC_U64_STR_BOOL: u8 = 0x13", "DESC_U64_STR_BOOL: u8 = 0x12", "columnar.wire_value:DESC_U64_STR_BOOL"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "ncb_len < aos_len", "ncb_len <= aos_len", "columnar.aos_wins_equal_length"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, 'feature = "adaptive-telemetry-log"', 'feature = "wrong-telemetry-log"', "columnar.telemetry_feature_isolation"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, '#[cfg(not(feature = "simdutf8-validate"))]', '#[cfg(feature = "simdutf8-validate")]', "columnar.utf8_deterministic_fallback"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "bytes.len().saturating_sub(prefix.len())", "usize::MAX", "columnar.row_count_bounds"),
            (GATE.validate_encoding, GATE.CORE, "encoded_payload_len_recording", "value.serialize(&mut encoder)?;", "let _ = value;", "encoding.actual_measurement"),
            (GATE.validate_encoding, GATE.CORE, "encoded_payload_len", "encoded_payload_len_recording(value, None)", "Ok(0)", "encoding.actual_measurement"),
            (GATE.validate_encoding, GATE.CORE, "write_len_prefixed", "LengthPrefix::Layout(effective_layout_flags())", "LengthPrefix::Fixed", "encoding.field_uses_owned_measurement"),
            (GATE.validate_encoding, GATE.CORE, "write_framed_payload", "let measured_len = writer.measure_child(value)?;", "let measured_len = 0;", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.CORE, "write_framed_payload", "LengthPrefix::Fixed => writer.write_all(&length.to_le_bytes())?,", "LengthPrefix::Fixed => value.serialize(writer)?,", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.CORE, "write_framed_payload", "if writer.write_measured_immutable_child(value, measured_len)? {", "if writer.write_measured_immutable_child(value, measured_len)? || true {", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.rejected_write || super::encode_work::thread_accounting_active()", "if super::encode_work::thread_accounting_active()", "encoding.framed_child_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.limit.is_some()\n            || (matches!", "if false\n            || (matches!", "encoding.framed_child_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.limit.is_some()\n            || (matches!", "if self.limit.is_some()\n            && (matches!", "encoding.framed_child_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "EncoderSink::Writer(_) | EncoderSink::Compare(_) => return Ok(false)", "EncoderSink::Writer(_) | EncoderSink::Compare(_) => 0", "encoding.framed_child_declines_streams"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "value.serialize(self)?;", "let _ = value;", "encoding.framed_child_single_emission"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.rejected_write {", "if false {", "encoding.framed_child_rejects_overrun"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "patch_prefix(buffer, prefix_at, reserved, compact)?", "()", "encoding.framed_child_patches_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", ".checked_sub(prefix_at)", ".checked_sub(0)", "encoding.framed_child_counts_counted_length"),
            (GATE.validate_encoding, GATE.ENCODER, "patch_prefix", "let length = buffer.len() - body_at;", "let length = 0;", "encoding.prefix_patch_uses_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_buffer", "if self.limit.is_some()\n            || self.rejected_write", "if self.rejected_write", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_buffer", "EncoderSink::Writer(_)\n            | EncoderSink::Scratch(_)", "EncoderSink::Scratch(_)", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "return super::encoded_payload_len(value);", "return Ok(0);", "encoding.measure_child_actual_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "let length = super::encoded_payload_len_recording(value, Some(lengths))?;", "let length = lengths.entries[0];", "encoding.measure_child_actual_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "if lengths.next < lengths.used {", "if lengths.next <= lengths.used {", "encoding.measure_child_replays_recorded_only"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "|| super::decode_limits_active()", "", "encoding.staged_child_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "if used != measured {", "if false {", "encoding.staged_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "let result = if self.rejected_write {", "let result = if false {", "encoding.staged_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_payload", "|| self.lengths.is_some()", "", "encoding.immutable_payload_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_payload", "|| lengths.next != lengths.used", "", "encoding.immutable_payload_consumes_every_length"),
            (GATE.validate_encoding, GATE.FRAMES, "write_frame_with_prefix", "if writer.in_place_buffer().is_some() {", "if true {", "encoding.frame_in_place_only_for_buffers"),
            (GATE.validate_encoding, GATE.FRAMES, "append_frame_in_place", "let checksum = crc64(payload);", "let checksum = 0;", "encoding.frame_in_place_actual_bytes"),
            (GATE.validate_encoding, GATE.FRAMES, "append_frame_in_place", ".ok_or_else(|| Error::NonCanonicalEncoding)?;", ".ok_or_else(|| Error::LengthMismatch)?;", "encoding.frame_in_place_rechecks_destination"),
            (GATE.validate_encoding, GATE.CORE, "serialize_to_writer_exact", "if exact.rejected_write()", "if false", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.FRAMES, "write_frame_with_prefix", "encoded_frame_len(value)?", "0", "encoding.frame_owned_measurement"),
            (GATE.validate_encoding, GATE.FRAMES, None, "return Err(Error::ChecksumMismatch);", "return Ok(());", "encoding.frame_rejects:ChecksumMismatch"),
            (GATE.validate_encoding, GATE.FRAMES, None, "serialize_result?;", "let _ = serialize_result;", "encoding.frame_preserves_child_error"),
            (GATE.validate_codegen, GATE.DERIVE, None, "let _norito_depth = norito::core::EncodeValueDepthGuard::enter()?;", "let _norito_depth = ();", "codegen.binary_depth_guard"),
            (GATE.validate_codegen, GATE.ATTRS, None, 'path.path.is_ident("u8")', 'path.path.is_ident("u16")', "codegen.raw_array_is_u8_only"),
            (GATE.validate_codegen, GATE.DERIVE, None, "rust_discriminant.checked_add(1)", "Some(rust_discriminant)", "codegen.explicit_enum_indices"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json", "w.ensure_document_depth()?;", "let _ = &w;", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_from_json_fallback", "w.deserialize_value()", "todo!()", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "deserialize_value", "self.ensure_document_depth()?;", "let _ = &self;", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json", "return Err(norito::json::Error::unknown_field(w.last_key()).into());", "w.skip_value()?;", "codegen.strict_json_rejection"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json_write", "dyn norito::json::JsonWriteSink", "dyn std::fmt::Write", "codegen.bounded_json_sink"),
            (GATE.validate_codegen, GATE.JSON_WRITER, None, "norito::json::BoundedJsonError::Unsupported", "norito::json::BoundedJsonError::DepthLimit", "codegen.bounded_json_helper_rejection"),
            (GATE.validate_codegen, GATE.JSON_BOUNDED, "write_json_field_value", "value.json_serialize_to(output)", "Ok(())", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "required_field", "Error::missing_field(key)", "Error::unknown_field(key)", "codegen.structured_missing_fields"),
            (GATE.validate_codegen, GATE.JSON_BOUNDED, "write_json_named_field", "write_json_field_value(value, output)", "Ok(())", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json_write", "attrs.named_field_writer(&key, quote!(&self.#fname))", "quote!()", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "visit_indexed_object_fields", "Err(_) if deny_unknown_fields", "Err(_) if false", "codegen.strict_indexed_fields"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_struct_json_deserialize", "#(#entries),*], #deny_unknown_fields", "#(#entries),*], false", "codegen.strict_indexed_fields"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "parse_tagged_fields", "else if deny_unknown_fields", "else if false", "codegen.strict_enum_envelope"),
            (GATE.validate_identity, GATE.IDENTITY, "uncached_frame_hash", "T::frame_name()", "T::nominal_name()", "identity.frame_hash_uses_declared_name"),
            (GATE.validate_identity, GATE.IDENTITY, "frame_hash", "frame_hash_memo::cached(uncached_frame_hash::<T>)", "crate::core::schema_hash_for_name(&T::nominal_name())", "identity.frame_hash_uses_declared_name"),
            (GATE.validate_identity, GATE.IDENTITY_DERIVE, None, "::norito::NoritoSchema>::nominal_name()", "::norito::NoritoSchema>::frame_name()", "identity.generic_nominal_arguments"),
            (GATE.validate_identity, GATE.IDENTITY_DERIVE, None, "let mut arguments = Vec::new();", "let mut arguments = Vec::new(); IntoSchema::update_schema_map(map);", "identity.no_structural_marker_expansion"),
        )
        for validator, path, owner, old, new, diagnostic in cases:
            with self.subTest(diagnostic=diagnostic):
                self.assert_rejected(validator, self.mutated(path, old, new, owner), diagnostic)

    def test_comment_cannot_restore_a_removed_type_classifier(self) -> None:
        sources = self.mutated(GATE.ATTRS, 'path.path.is_ident("u8")', 'path.path.is_ident("u16") /* path.path.is_ident("u8") */')
        self.assert_rejected(GATE.validate_codegen, sources, "codegen.raw_array_is_u8_only")

    def test_missing_owner_is_not_hidden_by_a_test_copy(self) -> None:
        sources = dict(self.sources)
        sources[GATE.FRAMES] = "#[cfg(test)]\nmod copied_owner {\n" + sources[GATE.FRAMES] + "\n}\n"
        self.assert_rejected(GATE.validate_encoding, sources, f"owner.operation:{GATE.FRAMES}::write_frame_with_prefix")

    def test_current_runtime_contract_cannot_be_ignored(self) -> None:
        name = GATE.RUNTIME_CONTRACTS[GATE.CODEGEN][0]
        sources = self.mutated(GATE.CODEGEN, f"#[test]\nfn {name}", f"#[test]\n#[ignore]\nfn {name}")
        self.assert_rejected(GATE.validate_runtime_registration, sources, f"runtime.disabled:{GATE.CODEGEN}::{name}")

    def test_second_owner_of_a_contract_is_rejected(self) -> None:
        # Callers that fall back to AoS or return NCB early are not size-selection owners;
        # a second function yielding both complete layouts is.
        selection = "\nfn second_layout_choice(aos: Vec<u8>, ncb: Vec<u8>) -> (u8, Vec<u8>) {\n    if aos.len() <= ncb.len() { (ADAPTIVE_TAG_AOS, aos) } else { (ADAPTIVE_TAG_NCB, ncb) }\n}\n"
        self.assert_rejected(GATE.validate_columnar, {**self.sources, GATE.COLUMNAR: self.sources[GATE.COLUMNAR] + selection}, "columnar.selection_owner")
        table = "\nfn second_length_table() -> usize {\n    let lengths = ChildLengths { entries: [0; 128], used: 0, next: 0 };\n    lengths.used\n}\n"
        self.assert_rejected(GATE.validate_encoding, {**self.sources, GATE.ENCODER: self.sources[GATE.ENCODER] + table}, "encoding.immutable_payload_owner")

    def test_private_helper_renaming_preserves_the_gate(self) -> None:
        GATE.validate(self.sources)
        roles = GATE.encoding_roles(self.sources)
        skip = roles["count_destination"]
        owner = GATE.role(self.sources, GATE.CORE, lambda item: f".{skip.name}(" in item.code, "encoding.measured_emission_owner")
        factory = re.fullmatch(r"Self::(\w+)\(EncoderSink::Counting\(counter\)\)", roles["count_constructor"].code).group(1)
        guard_type = re.search(r"let\w+=(\w+)\{encoder:self,previous_limit,\};", roles["exact_scope"].code).group(1)
        names = [item.name for item in roles.values()] + [owner.name, factory, guard_type]
        names += ["charge", "ValueGuard", "frame_hash_memo", "cached", "uncached_frame_hash"]
        # The measured-field helpers are found from their owners' bodies, not by name.
        framed = GATE.role(self.sources, GATE.CORE, lambda item: f".{roles['framed_child'].name}(" in item.code, "encoding.framed_payload_owner")
        measure = re.search(r"letmeasured_len=writer\.(\w+)\(value\)\?;", framed.code).group(1)
        staged = re.search(r"ifwriter\.(\w+)\(value,measured_len\)\?", framed.code).group(1)
        recording = re.fullmatch(r"(\w+)\(value,None\)", GATE.operation(self.sources, GATE.CORE, "encoded_payload_len").code).group(1)
        immutable = [item.name for item in GATE.functions(GATE.production(self.sources[GATE.ENCODER])) if "ChildLengths{" in item.code]
        self.assertEqual(len(immutable), 1)
        names += [measure, staged, recording, immutable[0]]
        combined = dict(self.sources)
        for index, name in enumerate(names):
            with self.subTest(helper=name):
                renamed = f"renamed_codec_owner_{index}"
                sources = {path: re.sub(rf"\b{re.escape(name)}\b", renamed, text) for path, text in self.sources.items()}
                self.assertNotEqual(sources, self.sources)
                GATE.validate(sources)
                combined = {path: re.sub(rf"\b{re.escape(name)}\b", renamed, text) for path, text in combined.items()}
        GATE.validate(combined)

    def test_encoder_ownership_mutations_reject_bypasses(self) -> None:
        roles = GATE.encoding_roles(self.sources)
        cases = (
            (GATE.ENCODER, roles["count_destination"].name, f"if !self.{roles['count_kind'].name}()", "if false", "encoding.count_destination_isolation"),
            (GATE.ENCODER, roles["count_destination"].name, "super::encode_work::charge(0)?;", "self.written = length;", "encoding.count_destination_isolation"),
            (GATE.ENCODER, roles["count_constructor"].name, "EncoderSink::Counting(counter)", "EncoderSink::Writer(counter)", "encoding.count_constructor_destination"),
            (GATE.ENCODER, roles["buffer_constructor"].name, "EncoderSink::Buffer(buffer)", "EncoderSink::Writer(buffer)", "encoding.buffer_constructor_destination"),
            (GATE.ENCODER, roles["byte_sink_constructor"].name, "Self::for_buffer(&mut sink.buf)", "Self::new(sink)", "encoding.byte_sink_uses_buffer"),
            (GATE.CORE, "write_counted_payload", f"writer.{roles['exact_scope'].name}(measured_len, |writer| {{\n            let _work = encode_work::ValueGuard::enter()?;\n            value.serialize(writer)\n        }})", "value.serialize(writer)", "encoding.measured_emission_uses_scope"),
            (GATE.CORE, "serialize_to_writer_exact", "serialize_to_writer(value, &mut exact)", "Ok(())", "encoding.public_exact_checks_output"),
        )
        for path, owner, old, new, diagnostic in cases:
            with self.subTest(owner=owner, diagnostic=diagnostic):
                self.assert_rejected(GATE.validate_encoding, self.mutated(path, old, new, owner), diagnostic)

    def test_scoped_runtime_contract_cannot_be_ignored(self) -> None:
        for name in GATE.RUNTIME_CONTRACTS[GATE.ENCODER_TESTS]:
            with self.subTest(test=name):
                sources = self.mutated(GATE.ENCODER_TESTS, f"#[test]\nfn {name}", f"#[test]\n#[ignore]\nfn {name}")
                self.assert_rejected(GATE.validate_runtime_registration, sources, f"runtime.disabled:{GATE.ENCODER_TESTS}::{name}")

    def test_lexer_ignores_literals_and_handles_array_return_types(self) -> None:
        source = 'fn frame() -> [u8; 16] { /* { nested /* } */ } */ let _ = r#"fn fake() { }"#; [0; 16] }'
        self.assertEqual([item.name for item in GATE.functions(source)], ["frame"])
        self.assertEqual(GATE.compact('// fake guard\n"another guard"'), "")
        with self.assertRaises(GATE.ContractError) as raised:
            GATE.functions("fn broken() {")
        self.assertEqual(str(raised.exception), "source.unbalanced_body")

    def test_history_verifier_distinguishes_verified_mismatched_and_missing_images(self) -> None:
        payload = b"historical source\n"
        record = {"images": [{"owner": "fixture", "role": "preimage", "git_blob": "recorded-id", "sha256": hashlib.sha256(payload).hexdigest(), "recorded_lines": 1}]}
        baseline = GATE.verify_history(record, lambda _: payload)
        self.assertEqual(baseline[0]["status"], "verified")
        mutated = b"changed historical source\n"
        self.assertNotEqual(payload, mutated)
        self.assertEqual(GATE.verify_history(record, lambda _: mutated)[0]["status"], "mismatch")
        self.assertEqual(GATE.verify_history(record, lambda _: None)[0]["status"], "unverified")
        postimage = {"images": [{**record["images"][0], "role": "postimage", "git_blob": None}]}
        self.assertEqual(GATE.verify_history(postimage, lambda _: self.fail("missing IDs must never be synthesized"))[0]["status"], "unverified")
        empty_record = {"images": []}
        self.assertNotEqual(record, empty_record)
        with self.assertRaises(GATE.ContractError) as raised:
            GATE.verify_history(empty_record, lambda _: payload)
        self.assertEqual(str(raised.exception), "history.images_missing")

        # Current oversize source is reported separately by the existing CI guard.
        # This validator fixture never treats that unrelated failure as evidence
        # that any codec ownership mutation was detected.


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--source-root", type=Path, default=SOURCE_ROOT)
    parser.add_argument("--overlay", type=Path)
    args, remainder = parser.parse_known_args()
    SOURCE_ROOT = args.source_root
    OVERLAY_ROOT = args.overlay
    unittest.main(argv=[sys.argv[0], *remainder])
