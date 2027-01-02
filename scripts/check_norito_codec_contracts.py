#!/usr/bin/env python3
"""Check current Norito codec ownership contracts without historical source pins.

This stdlib source check recognizes scoped calls, guards, and protocol constants.
It is not a Rust parser or proof of behavior: source-sealed Rust runtime/codegen
suites, feature qualification, and build provenance remain required.
Private helper names, line counts, full-file digests and test ordering are not policy.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

CORE = "crates/norito/src/core.rs"
ENCODER = "crates/norito/src/core/encoder.rs"
FRAMES = "crates/norito/src/core/encode_frames.rs"
COLUMNAR = "crates/norito/src/columnar.rs"
DERIVE = "crates/norito_derive/src/lib.rs"
ENUM_INDEX = "crates/norito_derive_syntax/src/enum_index.rs"
JSON_WRITER = "crates/norito_derive/src/json_write_bounded.rs"
JSON_BOUNDED = "crates/norito/src/json/bounded.rs"
JSON_PARSER = "crates/norito/src/lib.rs"
IDENTITY = "crates/norito/src/schema/identity.rs"
IDENTITY_DERIVE = "crates/norito_derive/src/schema_identity.rs"
CODEGEN = "crates/norito_derive/src/tests/deserialize_codegen.rs"
COUNT_TESTS = "crates/norito/src/core/counting_tests.rs"
ENCODER_TESTS = "crates/norito/src/core/encoder_tests.rs"
OWNERS = (CORE, ENCODER, FRAMES, COLUMNAR, DERIVE, ENUM_INDEX, JSON_WRITER, JSON_BOUNDED, JSON_PARSER, IDENTITY, IDENTITY_DERIVE)
SOURCE_FILES = (*OWNERS, CODEGEN, COUNT_TESTS, ENCODER_TESTS)


class ContractError(AssertionError):
    """A current, scoped codec ownership contract is missing."""


def require(condition: bool, diagnostic: str) -> None:
    if not condition:
        raise ContractError(diagnostic)


def compact(source: str) -> str:
    return re.sub(r"\s+", "", _mask_non_code(source))


# Match complete line comments and character literals, or an opening delimiter
# for a block comment or string. A Rust lifetime has no closing apostrophe.
_NON_CODE = re.compile(
    r"""//[^\n]*|/\*|b?r(?P<hashes>#*)"|b?"|"""
    r"""'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.))'"""
)
_BLOCK_MARKER = re.compile(r"/\*|\*/")
_STRING_MARKER = re.compile(r'\\.|"', re.DOTALL)


def _literal_end(source: str, token: re.Match[str]) -> int:
    if token[0] == "/*":
        depth = 1
        for marker in _BLOCK_MARKER.finditer(source, token.end()):
            depth += 1 if marker[0] == "/*" else -1
            if depth == 0:
                return marker.end()
        raise ContractError("unterminated Rust block comment")
    if token["hashes"] is not None:
        terminator = '"' + token["hashes"]
        end = source.find(terminator, token.end())
        if end < 0:
            raise ContractError("unterminated Rust raw string")
        return end + len(terminator)
    if token[0] in ('"', 'b"'):
        for marker in _STRING_MARKER.finditer(source, token.end()):
            if marker[0] == '"':
                return marker.end()
        raise ContractError("unterminated Rust string literal")
    return token.end()


@lru_cache(maxsize=64)
def _mask_non_code(source: str) -> str:
    """Keep source offsets and newlines while hiding comments and literals."""
    masked = list(source)
    cursor = 0
    while token := _NON_CODE.search(source, cursor):
        end = _literal_end(source, token)
        masked[token.start():end] = ["\n" if c == "\n" else " " for c in source[token.start():end]]
        cursor = end
    return "".join(masked)


def closing_brace(masked: str, opening: int) -> int:
    depth = 0
    for index in range(opening, len(masked)):
        if masked[index] == "{":
            depth += 1
        elif masked[index] == "}":
            depth -= 1
            if depth == 0:
                return index
    raise ContractError("source.unbalanced_body")


@lru_cache(maxsize=48)
def production(source: str) -> str:
    """Exclude test-module bodies so a test cannot satisfy a production contract."""
    masked = _mask_non_code(source)
    result = list(source)
    pattern = r"(?m)^[ \t]*((?:#\[[^\n]*\]\s*)+)mod\s+\w+\s*\{"
    for match in re.finditer(pattern, source):
        if not re.search(r"\bcfg\b.*\btest\b", match.group(1)):
            continue
        opening = match.end() - 1
        if masked[opening] != "{":
            continue
        end = closing_brace(masked, opening)
        result[match.start():end + 1] = ["\n" if char == "\n" else " " for char in source[match.start():end + 1]]
    return "".join(result)


@dataclass(frozen=True)
class Function:
    """One lexical function region; offsets address its original source."""

    name: str
    start: int
    opening: int
    end: int
    source: str
    signature: str
    code: str

    @property
    def raw_body(self) -> str:
        return self.source[self.opening + 1:self.end]


@lru_cache(maxsize=48)
def functions(source: str) -> tuple[Function, ...]:
    masked = _mask_non_code(source)
    result = []
    for match in re.finditer(r"\bfn\s+([A-Za-z_]\w*)\s*(?:<|\()", masked):
        opening = -1
        brackets = 0
        parentheses = 0
        for index in range(match.end() - 1, len(masked)):
            char = masked[index]
            brackets += (char == "[") - (char == "]")
            parentheses += (char == "(") - (char == ")")
            if char == "{" and brackets == 0 and parentheses == 0:
                opening = index
                break
            if char == ";" and brackets == 0 and parentheses == 0:
                break  # Trait declarations have no executable body.
        if opening < 0:
            continue
        end = closing_brace(masked, opening)
        # Every predicate can reuse the same lexical pass over this source.
        signature = re.sub(r"\s+", "", masked[match.start():opening])
        code = re.sub(r"\s+", "", masked[opening + 1:end])
        result.append(Function(match.group(1), match.start(), opening, end, source, signature, code))
    return tuple(result)


def operation(sources: dict[str, str], path: str, name: str) -> Function:
    matches = [item for item in functions(production(sources[path])) if item.name == name]
    require(len(matches) == 1, f"owner.operation:{path}::{name}")
    return matches[0]


def role(sources: dict[str, str], path: str, predicate, diagnostic: str) -> Function:
    matches = [item for item in functions(production(sources[path])) if predicate(item)]
    require(len(matches) == 1, diagnostic)
    return matches[0]


def reachable(sources: dict[str, str], roots: tuple[str, ...]) -> tuple[Function, ...]:
    """Follow uniquely named local codegen helpers from public derive entry points."""
    available: dict[str, list[Function]] = {}
    for path in (DERIVE, JSON_WRITER):
        for item in functions(production(sources[path])):
            available.setdefault(item.name, []).append(item)
    pending = [operation(sources, DERIVE, name) for name in roots]
    seen: dict[tuple[str, int], Function] = {}
    while pending:
        item = pending.pop()
        key = (item.name, item.start)
        if key in seen:
            continue
        seen[key] = item
        code = _mask_non_code(item.raw_body)
        for match in re.finditer(r"(?<![\w:.])([A-Za-z_]\w*)\s*(?:::<[^;{}]*?>)?\s*\(", code):
            if code[max(0, match.start() - 3):match.start()].strip() == "fn":
                continue
            candidates = available.get(match.group(1), ())
            if len(candidates) == 1:
                pending.append(candidates[0])
    return tuple(seen.values())


def has_literal_syntax(source: str, attribute: str) -> bool:
    # Literal feature names matter, but comment/string lookalikes do not count.
    masked = _mask_non_code(source)
    pattern = r"\s*".join(re.escape(char) for char in attribute)
    expected = compact(attribute)
    return any(re.sub(r"\s+", "", masked[match.start():match.end()]) == expected for match in re.finditer(pattern, source))


def selects_complete_layout(item: Function) -> bool:
    """Find comparisons of complete layout sizes, including unwritten bodies."""
    size = r"(?:_len|\.len\(\))"
    return re.search(rf"ncb{size}[<>]=?aos{size}|aos{size}[<>]=?ncb{size}", item.code) is not None


def validate_columnar(sources: dict[str, str]) -> None:
    code = _mask_non_code(production(sources[COLUMNAR]))
    for name, expected in COLUMNAR_WIRE_VALUES.items():
        match = re.search(rf"\bconst\s+{name}\s*:\s*u8\s*=\s*(0x[0-9A-Fa-f]+|[0-9]+)(?:u8)?\s*;", code)
        require(match is not None and int(match.group(1), 0) == expected, f"columnar.wire_value:{name}")
    for name, expected in COLUMNAR_WIRE_TABLES.items():
        # A permutation changes which compression choices each byte advertises.
        entries = r"\s*,\s*".join(rf"(?:0x(?i:{byte:02x})|{byte})(?:u8)?" for byte in expected)
        pattern = rf"\bconst\s+{name}\s*:\s*(\w+)\s*=\s*\1\s*\(\s*&\s*\[\s*{entries}\s*,?\s*\]\s*\)\s*;"
        require(re.search(pattern, code) is not None, f"columnar.wire_table:{name}")
    selection = role(sources, COLUMNAR, selects_complete_layout, "columnar.selection_owner")
    require("lettag=ifncb_len<aos_len{ADAPTIVE_TAG_NCB}else{ADAPTIVE_TAG_AOS};" in selection.code,
            "columnar.aos_wins_equal_length")
    # Both candidates are measured first. Only the selected writer may emit the tag.
    before, _, branches = selection.code.partition("iftag==ADAPTIVE_TAG_NCB{")
    ncb, _, aos = branches.partition("}else{")
    require("letncb_len=ncb.len;" in before
            and re.search(r"ncb\.\w+\(Some\(tag\)\)", ncb) is not None
            and re.match(r"letaos=aos::\w+\(rows,flags,aos_len,Some\(tag\)\);", aos) is not None
            and selection.code.count("Some(tag)") == 2, "columnar.tag_matches_layout")
    require(has_literal_syntax(selection.raw_body, '#[cfg(feature="adaptive-telemetry")]') and has_literal_syntax(selection.raw_body, '#[cfg(feature="adaptive-telemetry-log")]'), "columnar.telemetry_feature_isolation")
    utf8 = role(sources, COLUMNAR, lambda item: "simdutf8::basic::from_utf8" in item.code, "columnar.utf8_owner")
    require(has_literal_syntax(utf8.raw_body, '#[cfg(feature="simdutf8-validate")]') and has_literal_syntax(utf8.raw_body, '#[cfg(not(feature="simdutf8-validate"))]') and "std::str::from_utf8(bytes).map_err(|_|Error::InvalidUtf8)" in utf8.code and "simdutf8::basic::from_utf8(bytes).map_err(|_|Error::InvalidUtf8)" in utf8.code, "columnar.utf8_deterministic_fallback")
    count = role(sources, COLUMNAR, lambda item: "u32::from_le_bytes(prefix)" in item.code and "enforce_decode_sequence_length" in item.code, "columnar.row_count_owner")
    require("bytes.len().saturating_sub(prefix.len())" in count.code and "Error::LengthMismatch" in count.code and "enforce_decode_sequence_length(u64::from(count))?" in count.code, "columnar.row_count_bounds")


def encoding_roles(sources: dict[str, str]) -> dict[str, Function]:
    """Find the current scoped encoder operations without pinning private names."""
    predicates = {
        "count_destination": lambda item: "length:usize)->Result<bool,Error>" in item.signature and "EncoderSink::Counting" in item.code,
        "count_kind": lambda item: "->bool" in item.signature and "EncoderSink::Counting" in item.code,
        "count_constructor": lambda item: "LengthCountingWriter" in item.signature and "->Self" in item.signature,
        "buffer_constructor": lambda item: "mutVec<u8>" in item.signature and "->Self" in item.signature,
        "byte_sink_constructor": lambda item: "mutByteSink" in item.signature and "->Self" in item.signature,
        "exact_scope": lambda item: "FnOnce(&mutSelf)->Result<(),Error>" in item.signature,
        "framed_child": lambda item: "prefix:super::LengthPrefix" in item.signature and "tls:&super::DecodeTls" in item.signature,
        "in_place_destination": lambda item: "(&self)->Option<&[u8]>" in item.signature,
        "frame_commit": lambda item: "payload_end:usize" in item.signature and "header:&super::Header" in item.signature,
    }
    return {name: role(sources, ENCODER, predicate, f"encoding.{name}_owner") for name, predicate in predicates.items()}


def validate_replayed_measurement(measure: Function, recording: re.Match | None) -> None:
    """A field measurement replays a recorded child length only while the table holds one.

    Destinations that do not stream an immutable source, and encoders without a table,
    measure the child themselves; otherwise the counting pass measures and records.
    """
    fallback = re.escape("returnsuper::encoded_payload_len(value);")
    streams = r"EncoderSink::(?:Writer|Scratch)\(_\)"
    require(
        recording is not None
        and re.match(rf"if!matches!\(self\.sink,(?:{streams}\|)*{streams}\)\{{{fallback}\}}letSome\(lengths\)=self\.lengths\.as_deref_mut\(\)else\{{{fallback}\}};", measure.code) is not None
        and f"letlength=super::{recording.group(1)}(value,Some(lengths))?;" in measure.code
        and measure.code.endswith("Ok(length)"),
        "encoding.measure_child_actual_fallback",
    )
    require(
        "iflengths.stream.is_some()&&(super::encode_work::thread_accounting_active()||super::decode_limits_active()){lengths.stream=None;}" in measure.code
        and "ifself.field_buffer.is_some()&&letSome(plan)=&mutlengths.stream&&letSome(next)=&mutplan.replay&&*next<plan.used{letlength=plan.entries[*next];*next+=1;returnOk(length);}" in measure.code
        and "letlength=iflengths.next<lengths.used{letlength=lengths.entries[lengths.next];lengths.next+=1;length}else{lengths.next=0;lengths.used=0;" in measure.code
        and "lengths.used=lengths.used.min(lengths.entries.len());length};" in measure.code
        and measure.code.count("lengths.entries[") == measure.code.count("returnOk(") == 1,
        "encoding.measure_child_replays_recorded_only",
    )


def validate_unrecorded_child(sources: dict[str, str], child: Function) -> None:
    """A full preorder table may use scratch only inside an existing measured bound."""
    require(child.code.startswith(
        "ifself.field_buffer.is_none()||self.limit.is_none()||self.rejected_write||!self.lengths.as_ref().is_some_and(|table|table.next==table.entries.len())"
        "||super::encode_work::thread_accounting_active()||super::decode_limits_active(){returnOk(false);}"
    ), "encoding.unrecorded_child_declines_untrusted")
    stage = re.search(r"letSome\(used\)=Encoder::(\w+)\(value,scratch\)\?else\{returnOk\(false\);\};", child.code)
    require(stage is not None and "letlength=u64::try_from(used)" in child.code
            and "self.write_all(&scratch[..used])?;Ok(true)" in child.code
            and child.code.count("Ok(true)") == 1, "encoding.unrecorded_child_actual_bytes")
    staged = operation(sources, ENCODER, stage.group(1))
    require(staged.code.count("value.serialize(&mutencoder)") == 1
            and "letEncoderSink::Scratch(field)=encoder.sinkelse{returnErr(Error::LengthMismatch);};" in staged.code
            and staged.code.endswith("iffield.used==usize::MAX{returnOk(None);}result?;ifencoder.rejected_write{returnErr(Error::LengthMismatch);}Ok(Some(field.used))"),
            "encoding.unrecorded_child_exact_fill")


def validate_staged_child(staged: Function) -> None:
    """A staged field fills exactly its measured length before it reaches the destination."""
    require(staged.code.startswith("ifself.field_buffer.is_none()||super::encode_work::thread_accounting_active()||super::decode_limits_active(){returnOk(false);}"), "encoding.staged_child_declines_untrusted")
    require(
        "take_if(|bytes|measured<=bytes.len())" in staged.code
        and "bytes:&mutscratch[..measured]" in staged.code
        and staged.code.count("value.serialize(") == 1
        and "self.rejected_write|=child.rejected_write||used==usize::MAX;" in staged.code
        and "letresult=ifself.rejected_write{Err(Error::LengthMismatch)}" in staged.code
        and "ifused!=measured{returnErr(Error::LengthMismatch);}" in staged.code
        and staged.code.count("self.write_all(") == 1
        and "self.write_all(&scratch[..measured])" in staged.code,
        "encoding.staged_child_exact_fill",
    )


def validate_immutable_payload(sources: dict[str, str]) -> None:
    """Length tables and field buffers exist only for an unbounded stream of an immutable source."""
    entries = [item for item in functions(production(sources[ENCODER])) if "ChildLengths{" in item.code]
    require(len(entries) == 1, "encoding.immutable_payload_owner")
    entry = entries[0]
    require(entry.code.startswith(
        "letsaved=pair.and_then(std::cell::Cell::take).filter(|plan|plan.layout==super::effective_layout_flags());"
        "ifself.limit.is_some()||self.rejected_write||self.lengths.is_some()||super::encode_work::thread_accounting_active()||super::decode_limits_active(){returnvalue.serialize(self);}"
        "letEncoderSink::Writer(destination)=&mutself.sinkelse{returnvalue.serialize(self);};"
    ), "encoding.immutable_payload_declines_bounds")
    # Both the preorder table and any saved stream plan must be consumed exactly.
    emission = re.search(r"letresult=value\.serialize\(&mut(\w+)\);self\.rejected_write=\1\.rejected_write;result\?;ifself\.rejected_write\|\|lengths\.next!=lengths\.used\{returnErr\(Error::LengthMismatch\);\}", entry.code)
    require(emission is not None and entry.code.count("value.serialize(") == 3
            and "iflet(Some(pair),Some(mutplan))=(pair,lengths.stream){matchplan.replay{" in entry.code
            and entry.code.endswith("Some(consumed)ifconsumed!=plan.used=>returnErr(Error::LengthMismatch),Some(_)=>{}}}Ok(())"),
            "encoding.immutable_payload_consumes_every_length")


def validate_prefix_budget(sources: dict[str, str], factory: str, buffer: str, byte_sink: Function) -> None:
    """Only a framed sink with enough remaining capacity can speculate on compact width."""
    code = compact(production(sources[ENCODER]))
    for name, value in (
        ("FIXED_PREFIX_LEN", "usize=8"), ("WIDE_PREFIX_LEN", "usize=3"),
        ("WIDE_BODY_MIN", "usize=1<<14"), ("WIDE_PREFIX_BUDGET", "u8=16"),
    ):
        require(re.findall(rf"const{name}:([^;]+);", code) == [value], f"encoding.prefix_constant:{name}")
    initial = operation(sources, ENCODER, factory)
    require(initial.code.startswith("Self{sink,") and initial.code.endswith("}")
            and initial.code.count("wide_prefixes_left:") == 1 and "wide_prefixes_left:0," in initial.code,
            "encoding.prefix_budget_starts_empty")
    require(byte_sink.code == (
        "letpreallocated=sink.headroom>=super::Header::SIZE"
        "&&sink.buf.capacity()-sink.buf.len()>=WIDE_BODY_MIN+WIDE_PREFIX_LEN;"
        f"letmutencoder=Self::{buffer}(&mutsink.buf);"
        "ifpreallocated{encoder.wide_prefixes_left=WIDE_PREFIX_BUDGET;}encoder"
    ), "encoding.byte_sink_uses_buffer")


def validate_prefix_reservation(sources: dict[str, str], child: Function, scratch: str) -> tuple[str, str]:
    """Follow the buffer reservation and the scratch prefix writer to their actual owners."""
    reservation = re.search(
        r"let\(body_at,reserved\)=match&mutself\.sink\{EncoderSink::Buffer\(buffer\)=>\{"
        r"letreserved=(\w+)\(buffer,compact,&mutself\.wide_prefixes_left\);"
        r"\(buffer\.len\(\),reserved\)\}EncoderSink::Scratch\(field\)=>", child.code)
    require(reservation is not None, "encoding.prefix_reservation_binding")
    reserve = operation(sources, ENCODER, reservation.group(1))
    # A previous field may have consumed the free space. Recheck before each wide reservation.
    require(reserve.code == (
        "if!compact{buffer.extend_from_slice(&[0;FIXED_PREFIX_LEN]);FIXED_PREFIX_LEN}"
        "elseif*wide_left!=0&&buffer.capacity()-buffer.len()>=WIDE_BODY_MIN+WIDE_PREFIX_LEN{"
        "*wide_left-=1;buffer.extend_from_slice(&[0;WIDE_PREFIX_LEN]);WIDE_PREFIX_LEN}"
        "else{buffer.push(0);1}"
    ), "encoding.prefix_reserves_actual_width")
    begin = re.search(r"field\.(\w+)\(compact,measured\)\?;letstart=field\.used;", scratch)
    require(begin is not None, "encoding.scratch_child_exact_fill")
    # A measured child gets its final prefix. An unmeasured one starts with zero.
    writer = operation(sources, ENCODER, begin.group(1))
    append = re.fullmatch(
        r"letlen=measured\.unwrap_or_default\(\);"
        r"if!compact\{returnself\.(\w+)\(&\(lenasu64\)\.to_le_bytes\(\)\);\}"
        r"iflen<128\{returnself\.\1\(&\[lenasu8\]\);\}"
        r"letmutprefix=\[0;super::MAX_VARINT_BYTES\];"
        r"letwidth=super::(\w+)\(lenasu64,&mutprefix\);self\.\1\(&prefix\[\.\.width\]\)", writer.code)
    require(append is not None, "encoding.scratch_prefix_width")
    bound = re.fullmatch(
        r"letend=self\.(\w+)\(bytes\.len\(\)\)\.map_err\(\|_\|io::ErrorKind::InvalidData\)\?;"
        r"self\.bytes\[self\.used\.\.end\]\.copy_from_slice\(bytes\);self\.used=end;Ok\(\(\)\)",
        operation(sources, ENCODER, append.group(1)).code)
    require(bound is not None, "encoding.scratch_prefix_capacity")
    varint = operation(sources, CORE, append.group(2))
    require(varint.code == (
        "letmuti=0;loop{letbyte=(value&0x7f)asu8;value>>=7;"
        "ifvalue==0{out[i]=byte;i+=1;break;}else{out[i]=byte|0x80;i+=1;}}i"
    ), "encoding.prefix_canonical_varint")
    return bound.group(1), varint.name


def validate_prefix_patch(sources: dict[str, str], patch: Function, bound: str, varint: str) -> None:
    """Require the observed extent, canonical width, overlap-safe moves and final truncation."""
    extent = (
        "letbytes=match&mutself.sink{EncoderSink::Buffer(buffer)=>buffer.as_mut_slice(),"
        "EncoderSink::Scratch(field)=>&mutfield.bytes[..field.used],_=>returnErr(Error::LengthMismatch),};"
        "letlength=bytes.len().checked_sub(body_at).ok_or(Error::LengthMismatch)?;"
    )
    require(patch.code.startswith(extent), "encoding.prefix_patch_uses_written_length")
    dispatch = re.fullmatch(
        r"ifreserved==FIXED_PREFIX_LEN\{bytes\[body_at-FIXED_PREFIX_LEN\.\.body_at\]"
        r"\.copy_from_slice\(&\(lengthasu64\)\.to_le_bytes\(\)\);\}"
        r"elseifreserved==1&&length<128\{bytes\[body_at-1\]=lengthasu8;\}"
        r"else\{self\.(\w+)\(body_at,length,reserved\)\?;\}Ok\(\(\)\)", patch.code[len(extent):])
    require(dispatch is not None, "encoding.prefix_patch_dispatch")
    moves = operation(sources, ENCODER, dispatch.group(1))
    geometry = (
        f"letmutvarint=[0;super::MAX_VARINT_BYTES];letwidth=super::{varint}(lengthasu64,&mutvarint);"
        "letstart=body_at-reserved;letbody_end=body_at+length;"
        "letnew_start=start+width;letnew_end=new_start+length;letbytes=match&mutself.sink{"
    )
    require(moves.code.startswith(geometry), "encoding.prefix_move_extent")
    # Grow first. On shrink the end of the old body must survive until after the move.
    buffer = (
        "EncoderSink::Buffer(buffer)=>{ifwidth>reserved{buffer.resize(new_end,0);}"
        "ifwidth!=reserved{buffer.copy_within(body_at..body_end,new_start);buffer.truncate(new_end);}"
        "buffer.as_mut_slice()}"
    )
    require(moves.code[len(geometry):].startswith(buffer), "encoding.prefix_move_buffer")
    # Scratch always reserved one compact byte. Both scratch operations must use the
    # same checked extent helper as the frame commit.
    scratch = (
        "EncoderSink::Scratch(field)=>{"
        f"field.used=field.{bound}(width-1)?;"
        "field.bytes.copy_within(body_at..body_end,new_start);&mutfield.bytes[..field.used]}"
        "_=>returnErr(Error::LengthMismatch),};"
    )
    remaining = moves.code[len(geometry) + len(buffer):]
    require(remaining.startswith(scratch), "encoding.prefix_move_scratch")
    require(remaining[len(scratch):] == "bytes[start..new_start].copy_from_slice(&varint[..width]);Ok(())",
            "encoding.prefix_move_commit")


def validate_framed_child(sources: dict[str, str], child: Function) -> Function:
    """Follow each destination arm to the owner that accounts for the child it writes."""
    fallback = re.match(
        r"letcompact=matchprefix\{super::LengthPrefix::Layout\(flags\)=>\{super::validate_layout_code\(flags\)\?;super::compact_len_enabled_for_flags\(flags\)\}"
        r"super::LengthPrefix::Fixed=>\{super::validate_layout_code\(tls\.effective_flags\(\)\.unwrap_or_else\(super::default_encode_flags\),\)\?;false\}\};"
        r"ifself\.rejected_write\|\|super::encode_work::thread_accounting_active\(\)\{returnsuper::(\w+)\(self,value,prefix\);\}", child.code)
    require(fallback is not None, "encoding.framed_child_declines_untrusted")
    measured = operation(sources, CORE, fallback.group(1))
    decline = f"{{returnsuper::{measured.name}(self,value,prefix);}}"
    compare = re.match(r"ifmatches!\(self\.sink,EncoderSink::Compare\(_\)\)\{returnself\.(\w+)\(value,compact,tls\);\}", child.code[fallback.end():])
    require(compare is not None and "EncoderSink::Writer(_)|EncoderSink::Compare(_)=>" + decline in child.code,
            "encoding.framed_child_declines_streams")
    require(child.code[fallback.end() + compare.end():].startswith(
        "ifself.limit.is_some()||(matches!(self.sink,EncoderSink::Scratch(_))&&!tls.budget.get().is_null()&&super::decode_limits_active())" + decline
    ), "encoding.framed_child_declines_bounds")
    comparison = operation(sources, ENCODER, compare.group(1)).code
    require("letend=matchself.written.checked_add(length){Some(end)ifprevious_limit.is_none_or(|limit|end<=limit)=>end," in comparison
            and "self.limit=Some(end);" in comparison and comparison.count("value.serialize(scope.encoder)") == 1
            and "ifscope.encoder.rejected_write{returnErr(Error::LengthMismatch);}result?;ifscope.encoder.written!=end{" in comparison
            and comparison.endswith("returnErr(Error::NonCanonicalEncoding);}Ok(())"), "encoding.compared_child_exact_fill")
    # Scratch returns before the buffer emission. Neither path may visit the child twice.
    scratch = child.code.partition("EncoderSink::Scratch(field)=>{")[2].partition("EncoderSink::Counting(counter)=>{")[0]
    require(child.code.count("value.serialize(") == child.code.count("value.serialize(self)?;") == 2
            and scratch.count("value.serialize(self)?;") == 1 and scratch.endswith("returnOk(());}"),
            "encoding.framed_child_single_emission")
    require("iflengths.next>=lengths.used{returnNone;}letlen=lengths.entries[lengths.next];lengths.next+=1;Some(len)" in scratch
            and "ifself.rejected_write||field.used==usize::MAX||measured.is_some_and(|len|field.used.checked_sub(start)!=Some(len)){self.rejected_write=true;returnErr(Error::LengthMismatch);}" in scratch
            and re.search(r"field\.\w+\(compact,measured\)\?;letstart=field\.used;value\.serialize\(self\)\?;", scratch) is not None
            and "letEncoderSink::Scratch(field)=&self.sinkelse{returnErr(Error::LengthMismatch);};" in scratch,
            "encoding.scratch_child_exact_fill")
    after_child = child.code.rsplit("value.serialize(self)?;", 1)[1]
    require(after_child.startswith("ifself.rejected_write{returnErr(Error::LengthMismatch);}"), "encoding.framed_child_rejects_overrun")
    bound, varint = validate_prefix_reservation(sources, child, scratch)
    marker = re.fullmatch(r"DECODE\.with\(DecodeTls::(\w+)\);", operation(sources, CORE, "note_compact_len_emitted").code)
    require(marker is not None and operation(sources, CORE, marker.group(1)).code.startswith(
        "letmutstate=self.encode.get();ifstate.active&&!state.compact_len_used{"
        "state.compact_len_used=true;self.encode.set(state);}"
    ), "encoding.prefix_layout_marker")
    note = "ifcompact{tls." + marker.group(1) + "();}"
    # Only unmeasured scratch children need patching. A buffer may have reserved
    # one, three or eight bytes, so it must forward the actual reservation.
    patch_call = re.fullmatch(
        r"ifself\.rejected_write\{returnErr\(Error::LengthMismatch\);\}"
        r"if!matches!\(self\.sink,EncoderSink::Buffer\(_\)\)\{returnErr\(Error::LengthMismatch\);\}"
        r"self\.(\w+)\(body_at,reserved\)\?;" + re.escape(note) + r"Ok\(\(\)\)", after_child)
    require(patch_call is not None and scratch.endswith(
        "ifmeasured.is_none(){self." + patch_call.group(1) + "(start,ifcompact{1}else{FIXED_PREFIX_LEN})?;}"
        + note + "returnOk(());}"
    ), "encoding.framed_child_patches_written_length")
    validate_prefix_patch(sources, operation(sources, ENCODER, patch_call.group(1)), bound, varint)
    commit = encoding_roles(sources)["frame_commit"]
    require(f"letend=field.{bound}(super::Header::SIZE.saturating_add(padding))?;" in commit.code,
            "encoding.scratch_prefix_capacity")
    count = re.search(r"EncoderSink::Counting\(counter\)=>\{letstart=counter\.len;self\.(\w+)\(value,start,compact\)\?;" + re.escape(note + "returnOk(());}"), child.code)
    require(count is not None, "encoding.framed_child_counts_counted_length")
    counted = operation(sources, ENCODER, count.group(1)).code
    require(counted.count("value.serialize(self)?;") == 1 and "ifself.rejected_write{returnErr(Error::LengthMismatch);}letlength=counter.len.checked_sub(start)" in counted
            and "letprefix=ifcompact{super::varint_encoded_len(u64::try_from(length)" in counted
            and "else{FIXED_PREFIX_LEN};counter.add(prefix)?;" in counted, "encoding.framed_child_counts_counted_length")
    return measured


def validate_encoding(sources: dict[str, str]) -> None:
    owners = encoding_roles(sources)
    skip, kind, constructor = (owners[key] for key in ("count_destination", "count_kind", "count_constructor"))
    # The work charge refuses before touching any destination, so it may precede the isolation.
    require(kind.code == "matches!(self.sink,EncoderSink::Counting(_))" and re.match(rf"super::encode_work::\w+\(0\)\?;if!self\.{kind.name}\(\)\{{returnOk\(false\);\}}", skip.code) is not None, "encoding.count_destination_isolation")
    factory_call = re.fullmatch(r"Self::(\w+)\(EncoderSink::Counting\(counter\)\)", constructor.code)
    require(factory_call is not None, "encoding.count_constructor_destination")
    # Bare and framed payloads must reach the same buffer arm that patches the prefix.
    buffer = owners["buffer_constructor"]
    require(buffer.code == f"Self::{factory_call.group(1)}(EncoderSink::Buffer(buffer))", "encoding.buffer_constructor_destination")
    validate_prefix_budget(sources, factory_call.group(1), buffer.name, owners["byte_sink_constructor"])
    child = owners["framed_child"]
    measured = validate_framed_child(sources, child)
    in_place = owners["in_place_destination"]
    # Only a buffer or unmetered scratch without a replay table can be rotated.
    require(in_place.code == (
        "ifself.limit.is_some()||self.rejected_write||super::encode_work::thread_accounting_active(){returnNone;}"
        "match&self.sink{EncoderSink::Buffer(buffer)=>Some(buffer),"
        "EncoderSink::Scratch(field)ifself.lengths.is_none()&&!super::decode_limits_active()=>{field.bytes.get(..field.used)}_=>None,}"
    ), "encoding.in_place_declines_untrusted")
    # The public measurement either counts itself or delegates, without a length table, to
    # the counting pass that can also record child lengths.
    counter = operation(sources, CORE, "encoded_payload_len")
    delegate = re.fullmatch(r"(\w+)\(value,None\)", counter.code)
    measurement = operation(sources, CORE, delegate.group(1)) if delegate else counter
    require(f"Encoder::{constructor.name}(" in measurement.code and "value.serialize(&mutencoder)?" in measurement.code and ".finish()?" in measurement.code and "validate_layout_code(flags)?" in measurement.code, "encoding.actual_measurement")
    owned = role(sources, CORE, lambda item: f".{skip.name}(" in item.code, "encoding.measured_emission_owner")
    require(re.fullmatch(rf"ifwriter\.{skip.name}\(measured_len\)\?\{{Ok\(\(\)\)\}}else\{{writer\.{owners['exact_scope'].name}\(measured_len,\|writer\|\{{let\w+=encode_work::\w+::enter\(\)\?;value\.serialize\(writer\)\}}\)\}}", owned.code) is not None, "encoding.measured_emission_uses_scope")
    preceding = owned.source[max(0, owned.start - 20):owned.start]
    require(not re.search(r"\bpub(?:\([^)]*\))?\s*$", preceding), "encoding.measured_emission_private")
    # Both length-prefix rules delegate to the same destination dispatch.
    field = operation(sources, CORE, "write_len_prefixed")
    require(field.code == "DECODE.with(|tls|{letflags=tls.effective_flags().unwrap_or_else(default_encode_flags);"
            + f"writer.{child.name}(value,LengthPrefix::Layout(flags),tls)}})", "encoding.field_uses_owned_measurement")
    fixed = operation(sources, CORE, "write_fixed_len_prefixed")
    framed = role(sources, CORE, lambda item: f".{child.name}(value,prefix,tls)" in item.code, "encoding.framed_payload_owner")
    require(fixed.code == f"{framed.name}(writer,value,LengthPrefix::Fixed)"
            and framed.code == f"DECODE.with(|tls|writer.{child.name}(value,prefix,tls))", "encoding.field_uses_owned_measurement")
    path = re.fullmatch(
        r"ifwriter\.(\w+)\(value,prefix\)\?\{returnOk\(\(\)\);\}letmeasured_len=writer\.(\w+)\(value\)\?;"
        r"letlength=u64::try_from\(measured_len\)\.map_err\(\|_\|Error::LengthMismatch\)\?;matchprefix\{"
        r"LengthPrefix::Layout\(flags\)=>write_len_with_flags\(writer,length,flags\)\?,LengthPrefix::Fixed=>writer\.write_all\(&length\.to_le_bytes\(\)\)\?,\}"
        rf"ifwriter\.(\w+)\(value,measured_len\)\?\{{returnOk\(\(\)\);\}}{owned.name}\(value,writer,measured_len\)", measured.code)
    require(path is not None, "encoding.framed_payload_measured_fallback")
    unrecorded, measure, staged = (operation(sources, ENCODER, name) for name in path.groups())
    validate_unrecorded_child(sources, unrecorded)
    validate_replayed_measurement(measure, delegate)
    validate_staged_child(staged)
    validate_immutable_payload(sources)
    exact = operation(sources, CORE, "serialize_to_writer_exact")
    # Keep the caller-supplied bound on the writer encoder while the child emits bytes.
    scope = owners["exact_scope"]
    destination = role(sources, ENCODER, lambda item: item.name == "new" and "mutdynWrite" in item.signature, "encoding.public_writer_owner")
    require(
        destination.code == f"Self::{factory_call.group(1)}(EncoderSink::Writer(writer))"
        and exact.code == f"Encoder::new(writer).{scope.name}(expected_len,|encoder|value.serialize(encoder))",
        "encoding.public_exact_checks_output",
    )
    # Check refusal before and after serialization, the nested ceiling, error
    # propagation and the final byte count in their execution order.
    binding = re.search(r"let(\w+)=\w+\{encoder:self,previous_limit,\};", scope.code)
    require(binding is not None, "encoding.public_exact_checks_output")
    guard = binding.group(1)
    require(
        scope.code == (
            "ifself.rejected_write{returnErr(Error::LengthMismatch);}"
            "letprevious_limit=self.limit;ifprevious_limit.is_none(){self.written=0;}"
            "letSome(expected_end)=self.written.checked_add(expected_len)else{"
            "self.rejected_write=true;returnErr(Error::LengthMismatch);};"
            "self.limit=Some(previous_limit.map_or(expected_end,|limit|limit.min(expected_end)));"
            f"{binding.group(0)}letresult=serialize({guard}.encoder);"
            f"if{guard}.encoder.rejected_write{{returnErr(Error::LengthMismatch);}}result?;"
            f"({guard}.encoder.written==expected_end).then_some(()).ok_or_else(||Error::LengthMismatch)"
        ),
        "encoding.public_exact_checks_output",
    )
    frame = operation(sources, FRAMES, "write_frame_with_prefix")
    require("encoded_frame_len(value)?" in frame.code and "prefix(writer,frame_len)?" in frame.code and f".{skip.name}(frame_len)?" in frame.code and ".ok_or_else(||Error::NonCanonicalEncoding)" in frame.code, "encoding.frame_owned_measurement")
    # An in-place frame takes its length and checksum from the bytes it actually wrote.
    appended = role(sources, FRAMES, lambda item: "letpayload=buffer.get(start..)" in item.code and "Header::new(" in item.code, "encoding.frame_in_place_owner")
    require(f"ifwriter.{in_place.name}().is_some(){{return{appended.name}(value,writer,flags,prefix);}}" in frame.code, "encoding.frame_in_place_only_for_buffers")
    require(appended.code.count("value.serialize(writer)?;") == 1 and "letpayload_len=payload.len();letchecksum=crc64(payload);" in appended.code
            and "u64::try_from(payload_len)" in appended.code and ",checksum,);" in appended.code, "encoding.frame_in_place_actual_bytes")
    # Reacquire the payload after serialization and recheck its end after the prefix callback.
    commit = owners["frame_commit"]
    require(appended.code.count(f"writer.{in_place.name}().ok_or_else(||Error::LengthMismatch)?") == 2
            and "letpayload_end=buffer.len();prefix(writer,frame_len)?;" in appended.code
            and appended.code.endswith(f"writer.{commit.name}(start,payload_end,&header,padding)")
            and commit.code.startswith(f"ifself.{in_place.name}().is_none_or(|bytes|bytes.len()<payload_end){{returnErr(Error::NonCanonicalEncoding);}}"),
            "encoding.frame_in_place_rechecks_destination")
    capacity = re.search(r"letend=field\.(\w+)\(super::Header::SIZE\.saturating_add\(padding\)\)\?;", commit.code)
    require(capacity is not None, "encoding.frame_in_place_commits_written_extent")
    bounds = operation(sources, ENCODER, capacity.group(1)).code
    require("self.used.checked_add(additional).filter(|&end|end<=self.bytes.len())else{self.used=usize::MAX;returnErr(Error::LengthMismatch);}" in bounds
            and "header.write(head)?;zeros.fill(0);field.used=end;" in commit.code
            and "EncoderSink::Buffer(buffer)=>&mut**buffer,_=>returnErr(Error::NonCanonicalEncoding)," in commit.code
            and "header.write(&mut*buffer)?;" in commit.code
            and commit.code.endswith("lethead_len=bytes.len()-payload_end;bytes[start..].rotate_right(head_len);Ok(())"),
            "encoding.frame_in_place_commits_written_extent")
    emission = role(sources, FRAMES, lambda item: "ExactLengthWriter::new(" in item.code and "FramedPayloadWriter" in item.code, "encoding.frame_emission_owner")
    for error in ("LengthMismatch", "ChecksumMismatch", "NonCanonicalEncoding"):
        require(f"returnErr(Error::{error});" in emission.code, f"encoding.frame_rejects:{error}")
    require("serialize_result?;" in emission.code, "encoding.frame_preserves_child_error")


def validate_codegen(sources: dict[str, str]) -> None:
    binary = reachable(sources, ("derive_norito_serialize",))
    code = "".join(item.code for item in binary)
    require("norito::core::write_len_prefixed(" in code, "codegen.canonical_field_owners")
    generated = [child for item in binary for child in functions(item.raw_body) if child.name == "serialize"]
    require(bool(generated), "codegen.serializer_bodies")
    require(all("EncodeValueDepthGuard::enter()?;" in item.code for item in generated), "codegen.binary_depth_guard")
    require(all("try_reserve_exact(" not in item.code and "Vec::with_capacity(" not in item.code for item in generated), "codegen.runtime_allocation_owner")
    classification = [item for item in binary if has_literal_syntax(item.raw_body, 'path.path.is_ident("u8")') and "syn::Type::Array" in item.code]
    require(bool(classification), "codegen.raw_array_is_u8_only")
    enum_index = role(sources, ENUM_INDEX, lambda item: "assigned.insert(index," in item.code, "codegen.enum_index_owner")
    require("rust_discriminant.checked_add(1)" in enum_index.code and "explicit!=codec_index" in enum_index.code, "codegen.explicit_enum_indices")

    json_roots = reachable(sources, ("derive_fast_json", "derive_json_deserialize"))
    parses = [child for item in json_roots for child in functions(item.raw_body) if child.name == "parse"]
    typed_read = operation(sources, JSON_PARSER, "deserialize_value")
    require(typed_read.code.startswith("self.ensure_document_depth()?;"), "codegen.json_document_depth")
    require(bool(parses) and all(
        item.code.startswith("w.ensure_document_depth()?;") or item.code == "w.deserialize_value()"
        for item in parses
    ), "codegen.json_document_depth")
    strict_blocks = []
    for item in json_roots:
        masked = _mask_non_code(item.raw_body)
        for match in re.finditer(r"if\s+\w+\.deny_unknown_fields\s*\{", masked):
            end = closing_brace(masked, match.end() - 1)
            strict_blocks.append(compact(item.raw_body[match.end():end]))
    require(bool(strict_blocks) and all("norito::json::Error::unknown_field(" in block for block in strict_blocks), "codegen.strict_json_rejection")
    indexed = operation(sources, JSON_PARSER, "visit_indexed_object_fields")
    require(
        any("letdeny_unknown_fields=container_attrs.deny_unknown_fields;" in item.code
            and ".visit_indexed_object_fields(#names,&[#(#entries),*],#deny_unknown_fields," in item.code
            for item in json_roots)
        and "Err(_)ifdeny_unknown_fields=>returnErr(Error::unknown_field(key))" in indexed.code,
        "codegen.strict_indexed_fields",
    )
    envelope = operation(sources, JSON_PARSER, "parse_tagged_fields")
    require(
        any(".parse_tagged_fields(#tag_lit,#content_lit,#deny_unknown_fields)?" in item.code for item in json_roots)
        and "ifdeny_unknown_fields{returnErr(Error::unknown_field(" in envelope.code,
        "codegen.strict_enum_envelope",
    )
    required = operation(sources, JSON_PARSER, "required_field")
    require(
        any("norito::json::required_field(" in item.code for item in json_roots)
        and "slot.ok_or_else(||Error::missing_field(key))" in required.code,
        "codegen.structured_missing_fields",
    )
    bounded = reachable(sources, ("derive_fast_json_write",))
    writers = [child for item in bounded for child in functions(item.raw_body) if child.name == "write_json_to"]
    require(bool(writers) and all("JsonWriteSink" in item.signature and "BoundedJsonError" in item.signature for item in writers), "codegen.bounded_json_sink")
    helper = role(sources, JSON_WRITER, lambda item: "JsonWriteSink::unbounded_output(" in item.code, "codegen.json_helper_owner")
    require("BoundedJsonError::Unsupported" in helper.code, "codegen.bounded_json_helper_rejection")
    field = operation(sources, JSON_BOUNDED, "write_json_field_value")
    named = operation(sources, JSON_BOUNDED, "write_json_named_field")
    named_writer = operation(sources, JSON_WRITER, "named_field_writer")
    struct_writer = operation(sources, DERIVE, "named_struct_writer")
    enum_writer = operation(sources, DERIVE, "enum_writer")
    require(
        "write_json_field_value(#value,#out)" in helper.code
        and "named_field_writer(&attrs,&key,quote!(&self.#name))" in struct_writer.code
        and "named_field_writer(&attrs,&key,quote!(#binding))" in enum_writer.code
        and "write_json_named_field(out,&mut__norito_first,#key,#value)" in named_writer.code
        and "write_json_field_prefix(output,first,key)?;write_json_field_value(value,output)" in named.code
        and "output.unbounded_output()" in field.code
        and "value.json_serialize_to(output)" in field.code,
        "codegen.bounded_json_field_dispatch",
    )


def validate_identity(sources: dict[str, str]) -> None:
    frame_hash = operation(sources, IDENTITY, "frame_hash")
    memoized = re.fullmatch(r"\w+::\w+\((\w+)::<T>\)", frame_hash.code)
    require(memoized is not None, "identity.frame_hash_uses_declared_name")
    computed = operation(sources, IDENTITY, memoized.group(1))
    require("schema_hash_for_name(&T::frame_name())" in computed.code, "identity.frame_hash_uses_declared_name")
    entry = operation(sources, DERIVE, "derive_norito_schema")
    call = re.search(r"schema_identity::(\w+)\(", entry.code)
    require(call is not None, "identity.derive_owner")
    expansion = operation(sources, IDENTITY_DERIVE, call.group(1))
    require("input.generics.params" in expansion.code and "::norito::NoritoSchema>::nominal_name()" in expansion.code, "identity.generic_nominal_arguments")
    require("IntoSchema" not in expansion.code and "NoritoSerialize" not in expansion.code, "identity.no_structural_marker_expansion")


RUNTIME_CONTRACTS = {
    ENCODER_TESTS: (
        "smallest_enclosing_bound_wins_and_overrun_stays_sticky",
        "panic_restores_bound_and_keeps_successfully_written_prefix",
        "partial_writes_and_interrupted_retry_count_only_actual_bytes",
        "trusted_counting_measured_bytes_still_respect_an_active_bound",
        "actual_nested_frame_still_rejects_same_length_checksum_drift",
        "immutable_field_scratch_backpatches_after_the_preorder_table_is_full",
        "nested_prefixes_use_the_written_length_in_buffers_and_scratch",
        "preallocated_prefixes_preserve_bytes_and_capacity_across_width_changes",
        "shrinking_nested_prefixes_use_the_final_child_size",
        "compact_preallocation_is_bounded_and_visits_each_child_once",
        "preallocated_nested_frames_roundtrip_with_outer_prefix_and_reused_storage",
        "immutable_stream_stages_unrecorded_siblings_and_retries_large_values",
        "repeated_immutable_stream_checks_nested_and_spilled_lengths",
        "repeated_immutable_stream_declines_a_warm_plan_under_bounded_work",
        "counted_array_children_match_backpatched_bytes_and_retain_limits",
    ),
    COUNT_TESTS: (
        "nested_counting_visits_each_leaf_once_in_every_layout",
        "counting_never_trusts_public_exact_writer_lengths",
        "nested_buffer_and_checksum_writers_still_receive_real_bytes",
        "count_overflow_is_sticky_even_if_a_serializer_ignores_it",
    ),
    FRAMES: (
        "nested_prefixed_frames_measure_each_leaf_once_and_preserve_wire_bytes",
        "prefixed_frame_rejects_length_checksum_and_flag_drift_with_bounded_output",
        "scratch_frames_visit_once_without_consuming_immutable_stream_slots",
        "buffer_frame_rejects_prefix_destination_replacement",
    ),
    CODEGEN: ("generated_serializers_use_two_argument_field_writers_without_scratch_buffers", "binary_default_attributes_do_not_generate_missing_field_fallbacks"),
}


def validate_runtime_registration(sources: dict[str, str]) -> None:
    for path, names in RUNTIME_CONTRACTS.items():
        for name in names:
            matches = [item for item in functions(sources[path]) if item.name == name]
            require(len(matches) == 1, f"runtime.missing:{path}::{name}")
            item = matches[0]
            prefix = sources[path][:item.start]
            attrs = re.search(r"((?:\s*#\[[^\n]*\])+\s*)$", prefix)
            require(attrs is not None and "#[test]" in attrs.group(1) and "ignore" not in attrs.group(1), f"runtime.disabled:{path}::{name}")
            require("assert" in item.code, f"runtime.no_assertion:{path}::{name}")


VALIDATORS = (validate_columnar, validate_encoding, validate_codegen, validate_identity, validate_runtime_registration)


def read_sources(root: Path) -> dict[str, str]:
    sources = {}
    for relative in SOURCE_FILES:
        path = root / relative
        require(path.is_file() and not path.is_symlink(), f"owner.file:{relative}")
        require(path.resolve().is_relative_to(root.resolve()), f"owner.escape:{relative}")
        sources[relative] = path.read_text(encoding="utf-8")
    return sources


def validate(sources: dict[str, str]) -> None:
    for path in SOURCE_FILES:
        require(path in sources, f"owner.file:{path}")
    for validator in VALIDATORS:
        validator(sources)


def verify_history(record: dict, read_blob) -> list[dict]:
    """Authenticate supplied historical IDs only; never invent missing postimages."""
    require(isinstance(record.get("images"), list) and bool(record["images"]), "history.images_missing")
    rows = []
    for image in record["images"]:
        blob = image.get("git_blob")
        row = {"owner": image["owner"], "role": image["role"], "git_blob": blob}
        payload = read_blob(blob) if blob is not None else None
        if payload is None:
            row["status"] = "unverified"
        elif hashlib.sha256(payload).hexdigest() != image["sha256"] or (image.get("recorded_lines") is not None and len(payload.splitlines()) != image["recorded_lines"]):
            row["status"] = "mismatch"
        else:
            row["status"] = "verified"
        rows.append(row)
    return rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--history", type=Path, help="Verify historical evidence separately; missing images exit 3.")
    args = parser.parse_args()
    if args.history:
        def read_blob(blob: str) -> bytes | None:
            result = subprocess.run(["git", "cat-file", "blob", blob], cwd=args.root, capture_output=True)
            return result.stdout if result.returncode == 0 else None
        rows = verify_history(json.loads(args.history.read_text()), read_blob)
        print(json.dumps({"historical_images": rows}, indent=2))
        return 1 if any(row["status"] == "mismatch" for row in rows) else (3 if any(row["status"] == "unverified" for row in rows) else 0)
    try:
        validate(read_sources(args.root))
    except (ContractError, OSError) as error:
        print(f"Norito codec source contract failed: {error}")
        return 1
    print("Current Norito source ownership contracts pass; Rust behavior, size and provenance require separate qualification.")
    return 0



# Explicit on-wire descriptor and adaptive tag values, independent of helper layout.
COLUMNAR_WIRE_VALUES = {
    'DESC_U64_STR_BOOL': 19,
    'DESC_U64_DICT_STR_BOOL': 147,
    'DESC_U64_DELTA_STR_BOOL': 83,
    'DESC_U64_OPTSTR_BOOL': 27,
    'DESC_U64_DELTA_OPTSTR_BOOL': 91,
    'DESC_U64_OPTU32_BOOL': 28,
    'DESC_U64_DELTA_OPTU32_BOOL': 92,
    'DESC_U64_BYTES_BOOL': 20,
    'DESC_U64_DELTA_BYTES_BOOL': 84,
    'ADAPTIVE_TAG_AOS': 0,
    'ADAPTIVE_TAG_NCB': 1,
    'ADAPTIVE_ENUM_TAG_AOS': 0,
    'ADAPTIVE_ENUM_TAG_NCB': 1,
}


COLUMNAR_WIRE_TABLES = {
    'U32_DESCRIPTORS': (0x21, 0x23, 0x25, 0x27),
    'ENUM_DESCRIPTORS': (0x61, 0x63, 0x65, 0x67, 0xE1, 0xE3, 0xE5, 0xE7),
    'STR_U32_DESCRIPTORS': (0x33, 0x73, 0x37, 0x77, 0xB3, 0xF3, 0xB7, 0xF7),
    'BYTES_U32_DESCRIPTORS': (0x34, 0x74, 0x38, 0x78),
}


if __name__ == "__main__":
    raise SystemExit(main())
