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
            (GATE.validate_columnar, GATE.COLUMNAR, None, "0x23, 0x25", "0x25, 0x23", "columnar.wire_table:U32_DESCRIPTORS"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "0xE5, 0xE7", "0xE5, 0xE6", "columnar.wire_table:ENUM_DESCRIPTORS"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "0xB7, 0xF7", "0xB7", "columnar.wire_table:STR_U32_DESCRIPTORS"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "0x38, 0x78", "0x38, 0x78, 0xB4", "columnar.wire_table:BYTES_U32_DESCRIPTORS"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "ncb_len < aos_len", "ncb_len <= aos_len", "columnar.aos_wins_equal_length"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, "ADAPTIVE_TAG_AOS", "ADAPTIVE_TAG_NCB", "columnar.aos_wins_equal_length"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, "if tag == ADAPTIVE_TAG_NCB", "if tag != ADAPTIVE_TAG_NCB", "columnar.tag_matches_layout"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, "ncb.len;", "ncb.len + 1;", "columnar.tag_matches_layout"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, "ncb.encode(Some(tag))", "ncb.encode(None)", "columnar.tag_matches_layout"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, "aos_len, Some(tag)", "aos_len, None", "columnar.tag_matches_layout"),
            (GATE.validate_columnar, GATE.COLUMNAR, selection_owner, 'feature = "adaptive-telemetry-log"', 'feature = "wrong-telemetry-log"', "columnar.telemetry_feature_isolation"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, '#[cfg(not(feature = "simdutf8-validate"))]', '#[cfg(feature = "simdutf8-validate")]', "columnar.utf8_deterministic_fallback"),
            (GATE.validate_columnar, GATE.COLUMNAR, None, "bytes.len().saturating_sub(prefix.len())", "usize::MAX", "columnar.row_count_bounds"),
            (GATE.validate_encoding, GATE.CORE, "encoded_payload_len_recording", "value.serialize(&mut encoder)?;", "let _ = value;", "encoding.actual_measurement"),
            (GATE.validate_encoding, GATE.CORE, "encoded_payload_len", "encoded_payload_len_recording(value, None)", "Ok(0)", "encoding.actual_measurement"),
            (GATE.validate_encoding, GATE.CORE, "write_len_prefixed", "LengthPrefix::Layout(flags)", "LengthPrefix::Fixed", "encoding.field_uses_owned_measurement"),
            (GATE.validate_encoding, GATE.CORE, "write_measured_child", "let measured_len = writer.measure_child(value)?;", "let measured_len = 0;", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.CORE, "write_measured_child", "LengthPrefix::Fixed => writer.write_all(&length.to_le_bytes())?,", "LengthPrefix::Fixed => value.serialize(writer)?,", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.CORE, "write_measured_child", "if writer.write_measured_immutable_child(value, measured_len)? {", "if writer.write_measured_immutable_child(value, measured_len)? || true {", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.rejected_write || super::encode_work::thread_accounting_active()", "if super::encode_work::thread_accounting_active()", "encoding.framed_child_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.limit.is_some()\n            || (matches!", "if false\n            || (matches!", "encoding.framed_child_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.limit.is_some()\n            || (matches!", "if self.limit.is_some()\n            && (matches!", "encoding.framed_child_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "EncoderSink::Writer(_) | EncoderSink::Compare(_) => {", "EncoderSink::Compare(_) => {", "encoding.framed_child_declines_streams"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "value.serialize(self)?;", "let _ = value;", "encoding.framed_child_single_emission"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if self.rejected_write {", "if false {", "encoding.framed_child_rejects_overrun"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "self.patch_prefix(body_at, reserved)?", "()", "encoding.framed_child_patches_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "count_framed_child", ".checked_sub(start)", ".checked_sub(0)", "encoding.framed_child_counts_counted_length"),
            (GATE.validate_encoding, GATE.ENCODER, "patch_prefix", ".checked_sub(body_at)", ".checked_sub(0)", "encoding.prefix_patch_uses_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "field.begin_child(compact, measured)?;", "", "encoding.scratch_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "self.patch_prefix(start, if compact { 1 } else { FIXED_PREFIX_LEN })?", "()", "encoding.framed_child_patches_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "&self.sink else {\n                    return Err(Error::LengthMismatch);", "&self.sink else {\n                    return Ok(());", "encoding.scratch_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if !matches!(self.sink, EncoderSink::Buffer(_))", "if false", "encoding.framed_child_patches_written_length"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_frame_bytes", "if self.limit.is_some()\n            || self.rejected_write", "if self.rejected_write", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_frame_bytes", "_ => None,", "EncoderSink::Writer(_) => Some(&[]), _ => None,", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "return super::encoded_payload_len(value);", "return Ok(0);", "encoding.measure_child_actual_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "let length = super::encoded_payload_len_recording(value, Some(lengths))?;", "let length = lengths.entries[0];", "encoding.measure_child_actual_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "if lengths.next < lengths.used {", "if lengths.next <= lengths.used {", "encoding.measure_child_replays_recorded_only"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "|| super::decode_limits_active()", "", "encoding.staged_child_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "if used != measured {", "if false {", "encoding.staged_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_measured_immutable_child", "let result = if self.rejected_write {", "let result = if false {", "encoding.staged_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_stream", "|| self.lengths.is_some()", "", "encoding.immutable_payload_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_stream", "|| lengths.next != lengths.used", "", "encoding.immutable_payload_consumes_every_length"),
            (GATE.validate_encoding, GATE.FRAMES, "write_frame_with_prefix", "if writer.in_place_frame_bytes().is_some() {", "if true {", "encoding.frame_in_place_only_for_buffers"),
            (GATE.validate_encoding, GATE.FRAMES, "append_frame_in_place", "let checksum = crc64(payload);", "let checksum = 0;", "encoding.frame_in_place_actual_bytes"),
            (GATE.validate_encoding, GATE.ENCODER, "finish_in_place_frame", "bytes.len() < payload_end", "false", "encoding.frame_in_place_rechecks_destination"),
            (GATE.validate_encoding, GATE.CORE, "write_fixed_len_prefixed", "LengthPrefix::Fixed", "LengthPrefix::Layout(0)", "encoding.field_uses_owned_measurement"),
            (GATE.validate_encoding, GATE.CORE, "write_measured_child", "if writer.write_unrecorded_child(value, prefix)? {", "if true {", "encoding.framed_payload_measured_fallback"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if matches!(self.sink, EncoderSink::Compare(_))", "if true", "encoding.framed_child_declines_streams"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "value.serialize(self)?;\n        if self.rejected_write", "if self.rejected_write", "encoding.framed_child_single_emission"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "field.used.checked_sub(start) != Some(len)", "false", "encoding.scratch_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_framed_child", "if lengths.next >= lengths.used", "if lengths.next > lengths.used", "encoding.scratch_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "count_framed_child", "counter.add(prefix)?;", "counter.add(0)?;", "encoding.framed_child_counts_counted_length"),
            (GATE.validate_encoding, GATE.ENCODER, "compare_framed_child", "scope.encoder.written != end", "false", "encoding.compared_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "compare_framed_child", "end <= limit", "true", "encoding.compared_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_frame_bytes", "self.lengths.is_none() && ", "", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "in_place_frame_bytes", " && !super::decode_limits_active()", "", "encoding.in_place_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "*next < plan.used", "*next <= plan.used", "encoding.measure_child_replays_recorded_only"),
            (GATE.validate_encoding, GATE.ENCODER, "measure_child", "lengths.stream = None;", "()", "encoding.measure_child_replays_recorded_only"),
            (GATE.validate_encoding, GATE.ENCODER, "write_unrecorded_child", "|| self.limit.is_none()", "", "encoding.unrecorded_child_declines_untrusted"),
            (GATE.validate_encoding, GATE.ENCODER, "write_unrecorded_child", "&scratch[..used]", "scratch", "encoding.unrecorded_child_actual_bytes"),
            (GATE.validate_encoding, GATE.ENCODER, "stage_payload", "if field.used == usize::MAX", "if false", "encoding.unrecorded_child_exact_fill"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_stream", "plan.layout == super::effective_layout_flags()", "true", "encoding.immutable_payload_declines_bounds"),
            (GATE.validate_encoding, GATE.ENCODER, "write_immutable_stream", "consumed != plan.used", "false", "encoding.immutable_payload_consumes_every_length"),
            (GATE.validate_encoding, GATE.ENCODER, "end_after", "end <= self.bytes.len()", "true", "encoding.frame_in_place_commits_written_extent"),
            (GATE.validate_encoding, GATE.ENCODER, "end_after", "self.used = usize::MAX;", "", "encoding.frame_in_place_commits_written_extent"),
            (GATE.validate_encoding, GATE.ENCODER, "finish_in_place_frame", ".rotate_right(head_len)", ".rotate_right(0)", "encoding.frame_in_place_commits_written_extent"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "if self.rejected_write", "if false", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "if scope.encoder.rejected_write", "if false", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "self.written.checked_add(expected_len)", "Some(expected_len)", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "limit.min(expected_end)", "expected_end", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "result?;", "let _ = result;", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.ENCODER, "with_exact_length", "scope.encoder.written == expected_end", "true", "encoding.public_exact_checks_output"),
            (GATE.validate_encoding, GATE.FRAMES, "write_frame_with_prefix", "encoded_frame_len(value)?", "0", "encoding.frame_owned_measurement"),
            (GATE.validate_encoding, GATE.FRAMES, None, "return Err(Error::ChecksumMismatch);", "return Ok(());", "encoding.frame_rejects:ChecksumMismatch"),
            (GATE.validate_encoding, GATE.FRAMES, None, "serialize_result?;", "let _ = serialize_result;", "encoding.frame_preserves_child_error"),
            (GATE.validate_codegen, GATE.DERIVE, None, "let _norito_depth = norito::core::EncodeValueDepthGuard::enter()?;", "let _norito_depth = ();", "codegen.binary_depth_guard"),
            (GATE.validate_codegen, GATE.DERIVE, "u8_array_len", 'path.path.is_ident("u8")', 'path.path.is_ident("u16")', "codegen.raw_array_is_u8_only"),
            (GATE.validate_codegen, GATE.ENUM_INDEX, None, "rust_discriminant.checked_add(1)", "Some(rust_discriminant)", "codegen.explicit_enum_indices"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json_struct", "w.ensure_document_depth()?;", "let _ = &w;", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_from_json_fallback", "w.deserialize_value()", "todo!()", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "deserialize_value", "self.ensure_document_depth()?;", "let _ = &self;", "codegen.json_document_depth"),
            (GATE.validate_codegen, GATE.DERIVE, "derive_fast_json_struct", "return Err(norito::json::Error::unknown_field(w.last_key()).into());", "w.skip_value()?;", "codegen.strict_json_rejection"),
            (GATE.validate_codegen, GATE.DERIVE, "expand_fast_json_write", "dyn norito::json::JsonWriteSink", "dyn std::fmt::Write", "codegen.bounded_json_sink"),
            (GATE.validate_codegen, GATE.JSON_WRITER, None, "norito::json::BoundedJsonError::Unsupported", "norito::json::BoundedJsonError::DepthLimit", "codegen.bounded_json_helper_rejection"),
            (GATE.validate_codegen, GATE.JSON_BOUNDED, "write_json_field_value", "value.json_serialize_to(output)", "Ok(())", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.JSON_PARSER, "required_field", "Error::missing_field(key)", "Error::unknown_field(key)", "codegen.structured_missing_fields"),
            (GATE.validate_codegen, GATE.JSON_BOUNDED, "write_json_named_field", "write_json_field_value(value, output)", "Ok(())", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.DERIVE, "named_struct_writer", "named_field_writer(&attrs, &key, quote!(&self.#name))", "quote!()", "codegen.bounded_json_field_dispatch"),
            (GATE.validate_codegen, GATE.DERIVE, "enum_writer", "named_field_writer(&attrs, &key, quote!(#binding))", "quote!()", "codegen.bounded_json_field_dispatch"),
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
        sources = self.mutated(GATE.DERIVE, 'path.path.is_ident("u8")', 'path.path.is_ident("u16") /* path.path.is_ident("u8") */')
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
        framed = GATE.validate_framed_child(self.sources, roles["framed_child"])
        measure = re.search(r"letmeasured_len=writer\.(\w+)\(value\)\?;", framed.code).group(1)
        staged = re.search(r"ifwriter\.(\w+)\(value,measured_len\)\?", framed.code).group(1)
        recording = re.fullmatch(r"(\w+)\(value,None\)", GATE.operation(self.sources, GATE.CORE, "encoded_payload_len").code).group(1)
        immutable = [item.name for item in GATE.functions(GATE.production(self.sources[GATE.ENCODER])) if "ChildLengths{" in item.code]
        self.assertEqual(len(immutable), 1)
        names += [framed.name, measure, staged, recording, immutable[0]]
        names += ["reserve_prefix", "patch_prefix", "patch_varint", "begin_child", "end_after", "append", "encode_varint", "note_compact_len"]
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
            (GATE.CORE, "serialize_to_writer_exact", "value.serialize(encoder)", "Ok(())", "encoding.public_exact_checks_output"),
            (GATE.CORE, "serialize_to_writer_exact", "expected_len, |encoder|", "0, |encoder|", "encoding.public_exact_checks_output"),
            (GATE.CORE, "serialize_to_writer_exact", "Encoder::new(writer).with_exact_length(expected_len, |encoder| value.serialize(encoder))", "serialize_to_writer(value, writer)", "encoding.public_exact_checks_output"),
            (GATE.ENCODER, None, "EncoderSink::Writer(writer))", "EncoderSink::Counting(writer))", "encoding.public_exact_checks_output"),
        )
        for path, owner, old, new, diagnostic in cases:
            with self.subTest(owner=owner, diagnostic=diagnostic):
                self.assert_rejected(GATE.validate_encoding, self.mutated(path, old, new, owner), diagnostic)

    def test_prefix_reservation_and_patch_mutations_have_exact_diagnostics(self) -> None:
        # These mutations exercise the values handed across the constructor, reservation,
        # child, patch and move boundaries. Never accept a stale mutation or a different failure.
        cases = (
            (None, "FIXED_PREFIX_LEN: usize = 8;", "FIXED_PREFIX_LEN: usize = 4;", "prefix_constant:FIXED_PREFIX_LEN"),
            (None, "WIDE_PREFIX_LEN: usize = 3;", "WIDE_PREFIX_LEN: usize = 2;", "prefix_constant:WIDE_PREFIX_LEN"),
            (None, "WIDE_BODY_MIN: usize = 1 << 14;", "WIDE_BODY_MIN: usize = 1 << 7;", "prefix_constant:WIDE_BODY_MIN"),
            (None, "WIDE_PREFIX_BUDGET: u8 = 16;", "WIDE_PREFIX_BUDGET: u8 = 17;", "prefix_constant:WIDE_PREFIX_BUDGET"),
            ("with_sink", "wide_prefixes_left: 0,", "wide_prefixes_left: 1,", "prefix_budget_starts_empty"),
            ("for_byte_sink", "sink.headroom >= super::Header::SIZE", "true", "byte_sink_uses_buffer"),
            ("for_byte_sink", "sink.buf.capacity() - sink.buf.len()", "sink.buf.capacity()", "byte_sink_uses_buffer"),
            ("for_byte_sink", "if preallocated", "if true", "byte_sink_uses_buffer"),
            ("for_byte_sink", "wide_prefixes_left = WIDE_PREFIX_BUDGET", "wide_prefixes_left = u8::MAX", "byte_sink_uses_buffer"),
            ("write_framed_child", "&mut self.wide_prefixes_left", "&mut 16", "prefix_reservation_binding"),
            ("write_framed_child", "(buffer.len(), reserved)", "(buffer.len(), 1)", "prefix_reservation_binding"),
            ("write_framed_child", "(buffer.len(), reserved)", "(buffer.capacity(), reserved)", "prefix_reservation_binding"),
            ("reserve_prefix", "if !compact", "if compact", "prefix_reserves_actual_width"),
            ("reserve_prefix", "[0; FIXED_PREFIX_LEN]", "[0; 1]", "prefix_reserves_actual_width"),
            ("reserve_prefix", "*wide_left != 0", "true", "prefix_reserves_actual_width"),
            ("reserve_prefix", "buffer.capacity() - buffer.len()", "buffer.capacity()", "prefix_reserves_actual_width"),
            ("reserve_prefix", ">= WIDE_BODY_MIN + WIDE_PREFIX_LEN", ">= WIDE_BODY_MIN", "prefix_reserves_actual_width"),
            ("reserve_prefix", "*wide_left -= 1;", "", "prefix_reserves_actual_width"),
            ("reserve_prefix", "[0; WIDE_PREFIX_LEN]", "[0; 2]", "prefix_reserves_actual_width"),
            ("reserve_prefix", "buffer.push(0);", "buffer.extend_from_slice(&[0; 2]);", "prefix_reserves_actual_width"),
            ("begin_child", "measured.unwrap_or_default()", "measured.unwrap_or(1)", "scratch_prefix_width"),
            ("begin_child", "to_le_bytes()", "to_be_bytes()", "scratch_prefix_width"),
            ("begin_child", "len < 128", "len <= 128", "scratch_prefix_width"),
            ("begin_child", "prefix[..width]", "prefix[..1]", "scratch_prefix_width"),
            ("append", ".end_after(bytes.len())", ".end_after(0)", "scratch_prefix_capacity"),
            ("append", "self.used = end;", "", "scratch_prefix_capacity"),
            ("write_framed_child", "if measured.is_none()", "if measured.is_some()", "framed_child_patches_written_length"),
            ("write_framed_child", "if compact { 1 } else { FIXED_PREFIX_LEN }", "1", "framed_child_patches_written_length"),
            ("write_framed_child", "patch_prefix(body_at, reserved)", "patch_prefix(body_at, 1)", "framed_child_patches_written_length"),
            ("write_framed_child", "tls.note_compact_len();", "", "framed_child_patches_written_length"),
            ("patch_prefix", "field.bytes[..field.used]", "field.bytes[..]", "prefix_patch_uses_written_length"),
            ("patch_prefix", "reserved == FIXED_PREFIX_LEN", "reserved == 3", "prefix_patch_dispatch"),
            ("patch_prefix", "to_le_bytes()", "to_be_bytes()", "prefix_patch_dispatch"),
            ("patch_prefix", "reserved == 1 && length < 128", "length < 128", "prefix_patch_dispatch"),
            ("patch_prefix", "length < 128", "length <= 128", "prefix_patch_dispatch"),
            ("patch_prefix", "patch_varint(body_at, length, reserved)", "patch_varint(body_at, length, 1)", "prefix_patch_dispatch"),
            ("patch_varint", "encode_varint(length as u64", "encode_varint(reserved as u64", "prefix_move_extent"),
            ("patch_varint", "body_at - reserved", "body_at - 1", "prefix_move_extent"),
            ("patch_varint", "body_at + length", "body_at + reserved", "prefix_move_extent"),
            ("patch_varint", "start + width", "start + reserved", "prefix_move_extent"),
            ("patch_varint", "new_start + length", "body_at + length", "prefix_move_extent"),
            ("patch_varint", "width > reserved", "width < reserved", "prefix_move_buffer"),
            ("patch_varint", "buffer.resize(new_end, 0);", "", "prefix_move_buffer"),
            ("patch_varint", "width != reserved", "width > reserved", "prefix_move_buffer"),
            ("patch_varint", "body_at..body_end, new_start", "body_at..body_end, start", "prefix_move_buffer"),
            ("patch_varint", "buffer.truncate(new_end);", "", "prefix_move_buffer"),
            ("patch_varint", "field.end_after(width - 1)?", "field.end_after(width)?", "prefix_move_scratch"),
            ("patch_varint", "field.bytes.copy_within(body_at..body_end, new_start);", "", "prefix_move_scratch"),
            ("patch_varint", "field.bytes[..field.used]", "field.bytes[..]", "prefix_move_scratch"),
            ("patch_varint", "bytes[start..new_start]", "bytes[start..body_at]", "prefix_move_commit"),
            ("patch_varint", "&varint[..width]", "&varint[..reserved]", "prefix_move_commit"),
        )
        for owner, old, new, diagnostic in cases:
            with self.subTest(owner=owner, old=old, diagnostic=diagnostic):
                self.assert_rejected(GATE.validate_encoding, self.mutated(GATE.ENCODER, old, new, owner), "encoding." + diagnostic)

    def test_prefix_encoding_and_layout_are_bound_to_the_actual_helpers(self) -> None:
        for owner, old, new, diagnostic in (
            ("encode_varint", "value >>= 7;", "value >>= 8;", "prefix_canonical_varint"),
            ("encode_varint", "byte | 0x80", "byte", "prefix_canonical_varint"),
            ("note_compact_len", "state.active && !state.compact_len_used", "false", "prefix_layout_marker"),
            ("note_compact_len", "state.compact_len_used = true;", "", "prefix_layout_marker"),
        ):
            with self.subTest(owner=owner, old=old):
                self.assert_rejected(GATE.validate_encoding, self.mutated(GATE.CORE, old, new, owner), "encoding." + diagnostic)

    def test_scoped_runtime_contract_cannot_be_ignored(self) -> None:
        for name in GATE.RUNTIME_CONTRACTS[GATE.ENCODER_TESTS]:
            with self.subTest(test=name):
                sources = self.mutated(GATE.ENCODER_TESTS, f"#[test]\nfn {name}", f"#[test]\n#[ignore]\nfn {name}")
                self.assert_rejected(GATE.validate_runtime_registration, sources, f"runtime.disabled:{GATE.ENCODER_TESTS}::{name}")

    def test_lexer_ignores_literals_and_handles_array_return_types(self) -> None:
        source = 'fn frame() -> [u8; 16] { /* { nested /* } */ } */ let _ = r#"fn fake() { }"#; [0; 16] }'
        (frame,) = GATE.functions(source)
        self.assertEqual(frame.name, "frame")
        self.assertEqual(frame.signature, "fnframe()->[u8;16]")
        self.assertEqual(frame.code, "let_=;[0;16]")
        self.assertIn("fn fake()", frame.raw_body)
        self.assertEqual(GATE.compact('// fake guard\n"another guard"'), "")
        with self.assertRaises(GATE.ContractError) as raised:
            GATE.functions("fn broken() {")
        self.assertEqual(str(raised.exception), "source.unbalanced_body")

    def test_mask_preserves_lifetimes_and_offsets_across_literals_and_comments(self) -> None:
        source = r'''fn visit<'a>(row: &'a str) {
            let chars = ('}', '\'', '\x7b', '\u{7d}');
            /* /* } */ { */ let text = br##"fn ignored() { "# }"##;
            let more = b"\" /* }"; // fn hidden() {
            consume(row);
        }'''
        (item,) = GATE.functions(source)
        self.assertEqual(item.signature, "fnvisit<'a>(row:&'astr)")
        self.assertEqual(item.code, "letchars=(,,,);lettext=;letmore=;consume(row);")
        self.assertEqual(item.end, len(source) - 1)
        self.assertEqual(GATE._mask_non_code(source).splitlines()[-2], "            consume(row);")

    def test_lexer_rejects_unterminated_comments_and_strings(self) -> None:
        for token, kind in (('/* /* */', "block comment"), ('b"abc\\"', "string literal"), ('r##"abc"#', "raw string")):
            with self.subTest(token=token), self.assertRaisesRegex(GATE.ContractError, f"unterminated Rust {kind}"):
                GATE.functions("fn broken() { " + token)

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
