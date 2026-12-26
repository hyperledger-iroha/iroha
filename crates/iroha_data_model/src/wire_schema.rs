//! Compiled wire-schema identity shared by release manifests and `/status.build`.
//!
//! The identity hashes a canonical rendering of the compiled [`iroha_schema`]
//! descriptions of the covered wire roots, explicitly named native-format
//! descriptors, and the IVM ABI hash. Equality identifies these covered layouts
//! and ABI; it makes no claim about undescribed opaque byte domains or semantic
//! validation rules. This module renders and hashes the roots and supplies the
//! block wire root ([`crate::wire_schema::covered_wire_schema`], rooted at [`SignedBlock`]);
//! `iroha_core::release_identity::wire_schema_hash` adds the consensus wire root
//! (`iroha_sumeragi::message::WireMessage` and native `Evidence` frames), then the
//! canonical `ExecutionResultCommitment` payload root and the codec-owned
//! `certified_result::wire_identity` description of its native `X || body` framing.
//! Executables report that combined identity.
//! The rendering includes no target label or process-local `TypeId` values.
//! Explicit native descriptors bind actual compiled framing, including payload
//! alignment; equal identities across supported targets require equal covered
//! layouts. It also depends on enabled features: for example
//! `PublicKey`'s `Algorithm` lists its `bls`, `gost` and `sm` variants only when
//! those features are compiled in. Release tooling must read it from a build with
//! the release feature set.
//!
//! `ivm_abi` depends on this crate, so the IVM ABI hash is an explicit input
//! rather than computed here. Executables obtain it from
//! `ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1)`.

use std::io::{self, Write};

use iroha_schema::{IntoSchema, MetaMap, MetaMapEntry, Metadata};

use crate::block::SignedBlock;

/// Domain separator of the first-release wire-schema identity.
pub const WIRE_SCHEMA_HASH_DOMAIN_V1: &[u8] = b"iroha.wire_schema.v1\0";

/// Compiled schema of the block wire root: [`SignedBlock`] and every type it reaches.
#[must_use]
pub fn covered_wire_schema() -> MetaMap {
    <SignedBlock as IntoSchema>::schema()
}

/// Deterministic identity of compiled roots, explicit native formats and the IVM ABI.
///
/// `roots` holds the closed compiled schema of each covered wire root, in the
/// fixed order of the identity. Each root is rendered against its own types, so
/// two roots may describe different types under one schema identifier without
/// making a reference ambiguous. Within a root every type reference is rendered
/// through its schema identifier, and the rendered entries are ordered by
/// identifier and then by their complete rendering, which keeps the result
/// independent of process-local `TypeId` values and map iteration order even when
/// two entries share an identifier. The identity is meaningful only for roots for
/// which [`wire_root_defects`] reports nothing.
///
/// `native_formats` is an ordered list of `(name, descriptor)` pairs owned by
/// codecs whose framing is not represented by a Norito schema. Names and byte
/// descriptions are separately length-prefixed, and the list is separated from
/// the schema roots. Include every claimed native format explicitly; an empty
/// list asserts only the supplied Norito roots and ABI.
///
/// Pass the IVM ABI hash of the policy the binary executes
/// (`ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1)`).
#[must_use]
pub fn wire_schema_hash_of(
    roots: &[&MetaMap],
    native_formats: &[(&str, &[u8])],
    ivm_abi_hash: [u8; 32],
) -> [u8; 32] {
    iroha_crypto::Hash::new_from_writer(|writer| {
        write_wire_schema(writer, roots, native_formats, &ivm_abi_hash)
    })
    .expect("writing to the in-memory hash is infallible")
    .into()
}

/// All root, entry and field counts and byte lengths have the same fixed width.
pub(crate) fn count_bytes(count: usize) -> [u8; 8] {
    (count as u64).to_le_bytes()
}

/// Stream the outer framing and ordered rows without retaining a second copy of the roots.
fn write_wire_schema(
    writer: &mut dyn Write,
    roots: &[&MetaMap],
    native_formats: &[(&str, &[u8])],
    ivm_abi_hash: &[u8; 32],
) -> io::Result<()> {
    write_sized(writer, WIRE_SCHEMA_HASH_DOMAIN_V1)?;
    write_sized(writer, ivm_abi_hash)?;
    writer.write_all(&count_bytes(roots.len()))?;
    let mut scratch = Vec::new();
    for root in roots {
        let mut entries: Vec<_> = root.iter().map(|(_, entry)| entry).collect();
        writer.write_all(&count_bytes(entries.len()))?;
        for group in identifier_groups(&mut entries) {
            for row in render_group(root, group, &mut scratch) {
                writer.write_all(&row.bytes)?;
            }
        }
    }
    write_sized(writer, b"native-wire-formats")?;
    write_named_bytes(writer, native_formats)
}

fn write_sized(writer: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    writer.write_all(&count_bytes(bytes.len()))?;
    writer.write_all(bytes)
}

/// Native formats and the fields of the certified result descriptor use the same
/// ordered list of length-prefixed name and value pairs.
pub(crate) fn write_named_bytes(
    writer: &mut dyn Write,
    entries: &[(&str, impl AsRef<[u8]>)],
) -> io::Result<()> {
    writer.write_all(&count_bytes(entries.len()))?;
    for (name, value) in entries {
        write_sized(writer, name.as_bytes())?;
        write_sized(writer, value.as_ref())?;
    }
    Ok(())
}

/// Why [`wire_schema_hash_of`] cannot identify one compiled root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum WireRootDefect {
    /// The entry with this schema identifier references a type the root does not describe.
    UnregisteredReference(String),
    /// Entries with different descriptions share this schema identifier.
    AmbiguousIdentifier(String),
}

/// Every defect of one compiled wire root, ordered and without duplicates.
///
/// A root must describe every type its entries reference, and entries that share
/// a schema identifier must render identically. References are rendered through
/// identifiers, so an unregistered reference hashes deterministically but never
/// equals a closed schema, and an ambiguous identifier cannot tell which of its
/// types a reference names.
#[must_use]
pub fn wire_root_defects(schema: &MetaMap) -> Vec<WireRootDefect> {
    let mut entries: Vec<_> = schema.iter().map(|(_, entry)| entry).collect();
    let mut defects = Vec::new();
    let mut scratch = Vec::new();
    for group in identifier_groups(&mut entries) {
        let rows = render_group(schema, group, &mut scratch);
        let id = &group[0].type_id;
        if rows.iter().any(|row| row.missing_reference) {
            defects.push(WireRootDefect::UnregisteredReference(id.clone()));
        }
        if rows.windows(2).any(|pair| pair[0].bytes != pair[1].bytes) {
            defects.push(WireRootDefect::AmbiguousIdentifier(id.clone()));
        }
    }
    defects.sort_unstable();
    defects
}

/// Sort by the identifier itself, before its length prefix enters the rendering.
fn identifier_groups<'a>(
    entries: &'a mut [&'a MetaMapEntry],
) -> impl Iterator<Item = &'a [&'a MetaMapEntry]> {
    entries.sort_unstable_by_key(|entry| entry.type_id.as_str());
    entries.chunk_by(|a, b| a.type_id == b.type_id)
}

/// Only entries with the same identifier need to coexist for the bytewise tie-break.
/// Reuse their buffers for the next group and retain even byte-identical duplicates.
fn render_group<'a>(
    schema: &MetaMap,
    entries: &[&MetaMapEntry],
    scratch: &'a mut Vec<RenderedEntry>,
) -> &'a [RenderedEntry] {
    if scratch.len() < entries.len() {
        scratch.resize_with(entries.len(), RenderedEntry::default);
    }
    let rows = &mut scratch[..entries.len()];
    for (row, entry) in rows.iter_mut().zip(entries) {
        row.render(schema, entry);
    }
    rows.sort_unstable_by(|a, b| a.bytes.cmp(&b.bytes));
    rows
}

/// Only the bytes enter the identity. Missing references are reported separately.
#[derive(Default)]
struct RenderedEntry {
    bytes: Vec<u8>,
    missing_reference: bool,
}

impl RenderedEntry {
    fn render(&mut self, schema: &MetaMap, entry: &MetaMapEntry) {
        self.bytes.clear();
        self.missing_reference = false;
        self.text(&entry.type_id);
        self.text(&entry.type_name);
        render_metadata(self, schema, &entry.metadata);
    }

    fn count(&mut self, value: usize) {
        self.bytes.extend_from_slice(&count_bytes(value));
    }
    fn sized_bytes(&mut self, value: &[u8]) {
        self.count(value.len());
        self.bytes.extend_from_slice(value);
    }
    fn text(&mut self, value: &str) {
        self.sized_bytes(value.as_bytes());
    }
    fn reference(&mut self, schema: &MetaMap, id: core::any::TypeId) {
        match schema.get_entry(id) {
            Some(entry) => self.text(&entry.type_id),
            None => {
                // Record the defect at the same point that emits its deterministic marker.
                self.missing_reference = true;
                self.text("\0unregistered");
            }
        }
    }
}

fn render_metadata(out: &mut RenderedEntry, schema: &MetaMap, metadata: &Metadata) {
    match metadata {
        Metadata::Struct(fields) => {
            out.text("struct");
            out.count(fields.declarations.len());
            for field in &fields.declarations {
                out.text(&field.name);
                out.reference(schema, field.ty);
            }
        }
        Metadata::Tuple(fields) => {
            out.text("tuple");
            out.count(fields.types.len());
            for ty in &fields.types {
                out.reference(schema, *ty);
            }
        }
        Metadata::Enum(variants) => {
            out.text("enum");
            out.count(variants.variants.len());
            for variant in &variants.variants {
                out.text(&variant.tag);
                out.sized_bytes(&variant.discriminant.to_le_bytes());
                match variant.ty {
                    Some(ty) => {
                        out.text("some");
                        out.reference(schema, ty);
                    }
                    None => out.text("none"),
                }
            }
        }
        Metadata::Int(mode) => out.text(match mode {
            iroha_schema::IntMode::FixedWidth => "int:fixed",
            iroha_schema::IntMode::Compact => "int:compact",
        }),
        Metadata::Float(mode) => out.text(match mode {
            iroha_schema::FloatMode::Binary32 => "float:32",
            iroha_schema::FloatMode::Binary64 => "float:64",
        }),
        Metadata::String => out.text("string"),
        Metadata::Bool => out.text("bool"),
        Metadata::FixedPoint(fixed) => {
            out.text("fixed");
            out.reference(schema, fixed.base);
            out.sized_bytes(&fixed.decimal_places.to_le_bytes());
        }
        Metadata::Array(array) => {
            out.text("array");
            out.reference(schema, array.ty);
            out.sized_bytes(&array.len.to_le_bytes());
        }
        Metadata::Vec(vector) => {
            out.text("vec");
            out.reference(schema, vector.ty);
        }
        Metadata::Map(map) => {
            out.text("map");
            out.reference(schema, map.key);
            out.reference(schema, map.value);
        }
        Metadata::Option(inner) => {
            out.text("option");
            out.reference(schema, *inner);
        }
        Metadata::Result(result) => {
            out.text("result");
            out.reference(schema, result.ok);
            out.reference(schema, result.err);
        }
        Metadata::Bitmap(bitmap) => {
            out.text("bitmap");
            out.reference(schema, bitmap.repr);
            out.count(bitmap.masks.len());
            for mask in &bitmap.masks {
                out.text(&mask.name);
                out.sized_bytes(&mask.mask.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use iroha_schema::{Declaration, VecMeta};

    use super::*;
    use crate::{block::BlockHeader, sumeragi::SumeragiStatus};

    const ABI: [u8; 32] = [0xA1; 32];

    fn block_hash(ivm_abi_hash: [u8; 32]) -> [u8; 32] {
        wire_schema_hash_of(&[&covered_wire_schema()], &[], ivm_abi_hash)
    }

    /// Two closed roots that describe different types under the schema identifier
    /// `String`: `Box<str>` shares `String`'s identifier, and the second root gives it a
    /// different description.
    fn roots_sharing_an_identifier() -> (MetaMap, MetaMap) {
        let first = <Option<String> as IntoSchema>::schema();
        let mut second = MetaMap::new();
        second.insert::<Box<str>>(Metadata::Bool);
        second.insert::<Option<Box<str>>>(Metadata::Option(core::any::TypeId::of::<Box<str>>()));
        (first, second)
    }

    #[test]
    fn wire_schema_hash_is_stable_across_calls_and_schema_rebuilds() {
        let schema = covered_wire_schema();
        let first = wire_schema_hash_of(&[&schema], &[], ABI);
        assert_eq!(first, wire_schema_hash_of(&[&schema], &[], ABI));
        assert_eq!(
            first,
            block_hash(ABI),
            "a rebuilt schema hashes identically"
        );
        assert_ne!(first, [0; 32]);
    }

    /// The block root is closed, and no two of its entries share a schema identifier with
    /// different content, so nothing in the identity relies on the tie-break today.
    #[test]
    fn covered_schema_is_a_closed_unambiguous_block_root() {
        let schema = covered_wire_schema();
        assert!(schema.contains_key::<SignedBlock>());
        assert!(schema.contains_key::<BlockHeader>());
        let defects = wire_root_defects(&schema);
        assert!(defects.is_empty(), "{defects:?}");
    }

    #[test]
    fn wire_root_defects_report_open_references_and_ambiguous_identifiers() {
        let mut open = MetaMap::new();
        open.insert::<Vec<u8>>(Metadata::Vec(VecMeta {
            ty: core::any::TypeId::of::<u8>(),
        }));
        assert_eq!(
            wire_root_defects(&open),
            [WireRootDefect::UnregisteredReference("Vec<u8>".to_owned())]
        );
        <u8 as IntoSchema>::update_schema_map(&mut open);
        assert!(
            wire_root_defects(&open).is_empty(),
            "registering the target closes the root"
        );

        let (first, second) = roots_sharing_an_identifier();
        assert!(wire_root_defects(&first).is_empty());
        assert!(wire_root_defects(&second).is_empty());
        let mut merged = first;
        <Option<Box<str>> as IntoSchema>::update_schema_map(&mut merged);
        assert!(
            wire_root_defects(&merged).is_empty(),
            "entries that share an identifier with one rendering are not ambiguous"
        );
        merged.insert::<Box<str>>(Metadata::Bool);
        assert_eq!(
            wire_root_defects(&merged),
            [WireRootDefect::AmbiguousIdentifier("String".to_owned())]
        );
    }

    #[test]
    fn missing_edges_are_reported_once_per_entry_and_each_affects_the_rendering() {
        let mut schema = Result::<u8, u16>::schema();
        let expected = [WireRootDefect::UnregisteredReference(
            "Result<u8, u16>".to_owned(),
        )];
        let render = |schema: &MetaMap| {
            let entry = schema
                .get_entry(core::any::TypeId::of::<Result<u8, u16>>())
                .unwrap();
            let mut row = RenderedEntry::default();
            row.render(schema, entry);
            row.bytes
        };
        let complete = render(&schema);
        schema.remove::<u16>();
        assert_eq!(wire_root_defects(&schema), expected);
        let missing_err = render(&schema);
        assert_ne!(missing_err, complete);
        schema.remove::<u8>();
        assert_eq!(wire_root_defects(&schema), expected);
        assert_ne!(render(&schema), missing_err);
    }

    #[test]
    fn missing_and_conflicting_entries_are_reported_once_in_defect_order() {
        let mut schema = MetaMap::new();
        let missing = core::any::TypeId::of::<u8>();
        schema.insert::<String>(Metadata::Option(missing));
        schema.insert::<Box<str>>(Metadata::Vec(VecMeta { ty: missing }));
        schema.insert::<Vec<u8>>(Metadata::Vec(VecMeta { ty: missing }));
        u16::update_schema_map(&mut schema);
        let expected = [
            WireRootDefect::UnregisteredReference("String".into()),
            WireRootDefect::UnregisteredReference("Vec<u8>".into()),
            WireRootDefect::AmbiguousIdentifier("String".into()),
        ];
        assert_eq!(wire_root_defects(&schema), expected);
        // One open reference in the group is enough, even if the other row is closed.
        schema.insert::<String>(Metadata::Bool);
        assert_eq!(wire_root_defects(&schema), expected);
        u8::update_schema_map(&mut schema);
        assert_eq!(
            wire_root_defects(&schema),
            [WireRootDefect::AmbiguousIdentifier("String".into())]
        );
    }

    #[test]
    fn shared_identifiers_are_ordered_by_rendering_not_type_id() {
        let paired = |first, second| {
            let mut map = MetaMap::new();
            map.insert::<String>(first);
            map.insert::<Box<str>>(second);
            map
        };
        let forward = paired(Metadata::Bool, Metadata::String);
        let reverse = paired(Metadata::String, Metadata::Bool);
        let identical = paired(Metadata::String, Metadata::String);
        let single = String::schema();
        let hash = |roots: &[&MetaMap]| wire_schema_hash_of(roots, &[], ABI);
        assert_eq!(hash(&[&forward]), hash(&[&reverse]));
        assert_ne!(hash(&[&forward]), hash(&[&identical]));
        assert_ne!(
            hash(&[&identical]),
            hash(&[&single]),
            "each duplicate counts"
        );
        assert_ne!(
            hash(&[&identical]),
            hash(&[&single, &single]),
            "root boundaries count"
        );
    }

    #[test]
    fn wire_identity_binds_the_public_name_even_when_the_identifier_is_unchanged() {
        let schema = MetaMap::new();
        let mut entry = MetaMapEntry {
            type_id: "Shared".into(),
            type_name: "First".into(),
            metadata: Metadata::Bool,
        };
        let mut row = RenderedEntry::default();
        row.render(&schema, &entry);
        let original = row.bytes.clone();
        entry.type_name.push_str("<0..=1>");
        row.render(&schema, &entry);
        assert_ne!(original, row.bytes);
    }

    #[test]
    fn streamed_identity_preserves_the_first_release_framing() {
        // The raw identifier order puts u16 before u8. The first root also has a
        // tie on String, while the second retains both identical String rows.
        let mut first = Box::<str>::schema();
        first.insert::<Box<str>>(Metadata::Bool);
        u16::update_schema_map(&mut first);
        u8::update_schema_map(&mut first);
        let second = Option::<Box<str>>::schema();
        let roots = [&first, &second];
        let formats = [("a", b"bc".as_slice()), ("def", b"".as_slice())];
        let digest = wire_schema_hash_of(&roots, &formats, ABI);
        assert_eq!(
            hex::encode(digest),
            "cdd281a6d2d66d6265ea135fff30ddaa19b9ba2a79f686bab7b06e74bcdcbde3"
        );
        let mut buf = Vec::new();
        write_wire_schema(&mut buf, &roots, &formats, &ABI).unwrap();
        assert_eq!(<[u8; 32]>::from(iroha_crypto::Hash::new(&buf)), digest);
        let mut short = &mut buf[..3];
        assert_eq!(
            write_wire_schema(&mut short, &roots, &formats, &ABI)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WriteZero
        );
    }

    /// Roots that describe different types under one identifier stay distinguishable, the
    /// order of the roots is bound, and every root counts.
    #[test]
    fn roots_are_rendered_against_their_own_types() {
        let (first, second) = roots_sharing_an_identifier();
        let both = wire_schema_hash_of(&[&first, &second], &[], ABI);
        assert_eq!(both, wire_schema_hash_of(&[&first, &second], &[], ABI));
        assert_ne!(both, wire_schema_hash_of(&[&second, &first], &[], ABI));
        assert_ne!(both, wire_schema_hash_of(&[&first], &[], ABI));
        assert_ne!(both, wire_schema_hash_of(&[&first, &first], &[], ABI));
        assert_ne!(
            wire_schema_hash_of(&[], &[], ABI),
            wire_schema_hash_of(&[&MetaMap::new()], &[], ABI),
            "an empty root still counts"
        );
    }

    #[test]
    fn wire_schema_hash_binds_the_ivm_abi_hash() {
        let mut other = ABI;
        other[31] ^= 1;
        assert_ne!(block_hash(ABI), block_hash(other));
    }

    #[test]
    fn named_values_prefix_utf8_byte_lengths_and_keep_empty_values() {
        let mut bytes = Vec::new();
        write_named_bytes(&mut bytes, &[("é", Vec::<u8>::new())]).unwrap();
        let mut expected = 1_u64.to_le_bytes().to_vec();
        expected.extend_from_slice(&2_u64.to_le_bytes());
        expected.extend_from_slice("é".as_bytes());
        expected.extend_from_slice(&0_u64.to_le_bytes());
        assert_eq!(bytes, expected);
    }

    #[test]
    fn native_formats_bind_names_bytes_order_and_unambiguous_boundaries() {
        let hash = |formats: &[(&str, &[u8])]| wire_schema_hash_of(&[], formats, ABI);
        let first = [("a", b"bc".as_slice())];
        let expected = hash(&first);
        assert_eq!(expected, hash(&first));
        for other in [
            vec![],
            vec![("ab", b"c".as_slice())],
            vec![("a", b"bd".as_slice())],
            vec![("a", b"bc".as_slice()), ("a", b"bc".as_slice())],
        ] {
            assert_ne!(expected, hash(&other));
        }
        assert_ne!(
            hash(&[("a", b"1"), ("b", b"2")]),
            hash(&[("b", b"2"), ("a", b"1")])
        );
    }

    #[test]
    fn wire_schema_hash_changes_when_a_covered_type_changes() {
        let baseline = covered_wire_schema();
        let expected = wire_schema_hash_of(&[&baseline], &[], ABI);

        let Some(Metadata::Struct(fields)) = baseline.get::<BlockHeader>() else {
            panic!("BlockHeader is a named-field structure");
        };
        let changed_header = |edit: fn(&mut Vec<Declaration>)| {
            let mut schema = baseline.clone();
            let mut header = fields.clone();
            edit(&mut header.declarations);
            schema.insert::<BlockHeader>(Metadata::Struct(header));
            wire_schema_hash_of(&[&schema], &[], ABI)
        };
        assert_ne!(
            changed_header(|fields| fields.push(Declaration {
                name: "hypothetical_field".to_owned(),
                ty: core::any::TypeId::of::<u64>(),
            })),
            expected,
            "adding a field changes the identity"
        );
        assert_ne!(
            changed_header(|fields| fields[0].name.push('_')),
            expected,
            "renaming a field changes the identity"
        );
        assert_ne!(
            changed_header(|fields| fields.swap(0, 1)),
            expected,
            "reordering fields changes the identity"
        );

        let mut extended = baseline;
        <SumeragiStatus as IntoSchema>::update_schema_map(&mut extended);
        assert_ne!(
            wire_schema_hash_of(&[&extended], &[], ABI),
            expected,
            "the identity covers exactly the supplied compiled schema"
        );
        assert_eq!(
            block_hash(ABI),
            expected,
            "the block root does not include diagnostics-only types"
        );
    }
}
