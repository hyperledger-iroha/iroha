//! Borrowed hashing and allocation-free validation for canonical Musubi encodings.
use super::*;
pub(super) fn canonical_frame_len<T: norito::core::NoritoSerialize>(
    value: &T,
) -> Result<usize, norito::core::Error> {
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::encoded_frame_len(value)
}
pub(super) fn validate_semantic_release_fields(
    release: &MusubiReleaseIdV1,
    abi: &MusubiAbiBindingV1,
    dependencies: &[MusubiDependencyReqV1],
    exports: &[Name],
    interface_digest: MusubiContentDigestV1,
    metadata: &MusubiReleaseMetadataV1,
    verification_lock_digest: MusubiVerificationLockDigestV1,
) -> Result<(), ParseError> {
    release.validate()?;
    abi.validate()?;
    metadata.validate()?;
    if dependencies.len() > MUSUBI_MAX_DEPENDENCIES_V1
        || exports.len() > MUSUBI_MAX_EXPORTS_V1
        || dependencies.windows(2).any(|pair| pair[0] >= pair[1])
        || dependencies
            .windows(2)
            .any(|pair| pair[0].alias >= pair[1].alias)
        || exports.windows(2).any(|pair| pair[0] >= pair[1])
        || interface_digest.is_zero()
        || verification_lock_digest.is_zero()
    {
        return Err(ParseError::new(
            "Musubi semantic release manifest is invalid or noncanonical",
        ));
    }
    for dependency in dependencies {
        dependency.validate()?;
        if dependency.package == release.package {
            return Err(ParseError::new(
                "Musubi release cannot depend on its own package",
            ));
        }
    }
    Ok(())
}
pub(super) fn validate_semantic_release_lock(
    release: &MusubiReleaseIdV1,
    abi: &MusubiAbiBindingV1,
    dependencies: &[MusubiDependencyReqV1],
    exports: &[Name],
    metadata: &MusubiReleaseMetadataV1,
    digests: (MusubiContentDigestV1, MusubiVerificationLockDigestV1),
    verification_lock: &MusubiVerificationLockV1,
) -> Result<(), ParseError> {
    let (interface_digest, verification_lock_digest) = digests;
    validate_semantic_release_fields(
        release,
        abi,
        dependencies,
        exports,
        interface_digest,
        metadata,
        verification_lock_digest,
    )?;
    verification_lock.validate()?;
    if &verification_lock.root != release || verification_lock.digest() != verification_lock_digest
    {
        return Err(ParseError::new(
            "Musubi semantic release and verification lock do not bind the same root",
        ));
    }
    if dependencies.len() != verification_lock.root_dependencies.len() {
        return Err(ParseError::new(
            "Musubi semantic release and verification lock dependency counts differ",
        ));
    }
    for (requirement, exact) in dependencies
        .iter()
        .zip(&verification_lock.root_dependencies)
    {
        if exact.kind != MusubiDependencyKindV1::Normal
            || exact.alias != requirement.alias
            || exact.package != requirement.package
            || exact.requirement != requirement.requirement
        {
            return Err(ParseError::new(
                "Musubi semantic release does not exactly bind a verification-lock dependency",
            ));
        }
    }
    Ok(())
}
struct SemanticReleaseSource<'a>(&'a MusubiReleaseManifestV1);

impl norito::core::SerializePayload for SemanticReleaseSource<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        let fields: [&dyn norito::core::SerializePayload; 8] = [
            &self.0.release,
            &self.0.edition,
            &self.0.abi,
            &self.0.dependencies,
            &self.0.exports,
            &self.0.interface_digest,
            &self.0.metadata,
            &self.0.verification_lock_digest,
        ];
        for field in fields {
            norito::core::write_len_prefixed(writer, field)?;
        }
        Ok(())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        let fields: [&dyn norito::core::SerializePayload; 8] = [
            &self.0.release,
            &self.0.edition,
            &self.0.abi,
            &self.0.dependencies,
            &self.0.exports,
            &self.0.interface_digest,
            &self.0.metadata,
            &self.0.verification_lock_digest,
        ];
        fields.into_iter().try_fold(0_usize, |total, field| {
            let field_len = field.encoded_len_exact()?;
            total
                .checked_add(norito::core::len_prefix_len(field_len))?
                .checked_add(field_len)
        })
    }
}
pub(super) fn semantic_release_digest(
    manifest: &MusubiReleaseManifestV1,
) -> MusubiSemanticReleaseDigestV1 {
    MusubiSemanticReleaseDigestV1(domain_hash_value(
        MUSUBI_SEMANTIC_RELEASE_DIGEST_DOMAIN_V1,
        &SemanticReleaseSource(manifest),
    ))
}

struct JsonCountingSink {
    bytes: usize,
    maximum: usize,
    depth: usize,
}

impl JsonCountingSink {
    const fn new(maximum: usize) -> Self {
        Self {
            bytes: 0,
            maximum,
            depth: 0,
        }
    }
    fn add(&mut self, bytes: usize) -> Result<(), norito::json::BoundedJsonError> {
        let next = self
            .bytes
            .checked_add(bytes)
            .ok_or(norito::json::BoundedJsonError::BodyTooLarge)?;
        if next > self.maximum {
            return Err(norito::json::BoundedJsonError::BodyTooLarge);
        }
        self.bytes = next;
        Ok(())
    }
}

impl norito::json::JsonWriteSink for JsonCountingSink {
    fn push(&mut self, value: char) -> Result<(), norito::json::BoundedJsonError> {
        self.add(value.len_utf8())
    }
    fn push_str(&mut self, value: &str) -> Result<(), norito::json::BoundedJsonError> {
        self.add(value.len())
    }
    fn begin_container(&mut self) -> Result<(), norito::json::BoundedJsonError> {
        let next = self
            .depth
            .checked_add(1)
            .ok_or(norito::json::BoundedJsonError::Unsupported)?;
        if next >= 64 {
            return Err(norito::json::BoundedJsonError::Unsupported);
        }
        self.depth = next;
        Ok(())
    }
    fn end_container(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

fn json_field<T: norito::json::JsonSerialize + ?Sized>(
    counter: &mut JsonCountingSink,
    name: &str,
    value: &T,
    first: bool,
) -> Result<(), norito::json::BoundedJsonError> {
    counter.add(usize::from(!first))?;
    counter.add(name.len().saturating_add(3))?;
    value.json_serialize_to(counter)
}

fn resolver_row_json(
    counter: &mut JsonCountingSink,
    row: &MusubiResolverReleaseRowV1,
) -> Result<(), norito::json::BoundedJsonError> {
    norito::json::JsonWriteSink::begin_container(counter)?;
    counter.add(1)?;
    json_field(counter, "release", &row.release, true)?;
    json_field(counter, "release_digest", &row.release_digest, false)?;
    json_field(counter, "archive_id", &row.archive_id, false)?;
    json_field(counter, "source_digest", &row.source_digest, false)?;
    json_field(counter, "interface_digest", &row.interface_digest, false)?;
    json_field(counter, "abi", &row.abi, false)?;
    json_field(counter, "dependencies", &row.dependencies, false)?;
    counter.add("\"selection\":".len() + 1)?;
    norito::json::JsonWriteSink::begin_container(counter)?;
    counter.add(1)?;
    counter.add("\"yank\":".len())?;
    norito::json::JsonWriteSink::begin_container(counter)?;
    counter.add(1)?;
    json_field(counter, "release", &row.selection.yank.release, true)?;
    json_field(counter, "yanked", &row.selection.yank.yanked, false)?;
    json_field(counter, "reason", &row.selection.yank.reason, false)?;
    counter.add(",\"changed_by\":".len())?;
    account_i105_json::serialize_bounded(&row.selection.yank.changed_by, counter)?;
    json_field(
        counter,
        "changed_at_height",
        &row.selection.yank.changed_at_height,
        false,
    )?;
    json_field(counter, "revision", &row.selection.yank.revision, false)?;
    counter.add(1)?;
    norito::json::JsonWriteSink::end_container(counter);
    json_field(counter, "storage", &row.selection.storage, false)?;
    json_field(counter, "governance", &row.selection.governance, false)?;
    counter.add(1)?;
    norito::json::JsonWriteSink::end_container(counter);
    json_field(counter, "index_revision", &row.index_revision, false)?;
    counter.add(1)?;
    norito::json::JsonWriteSink::end_container(counter);
    Ok(())
}

pub(super) fn musubi_resolver_row_json_len_bounded(
    row: &MusubiResolverReleaseRowV1,
    maximum: usize,
) -> Result<usize, norito::json::BoundedJsonError> {
    let mut counter = JsonCountingSink::new(maximum);
    resolver_row_json(&mut counter, row)?;
    Ok(counter.bytes)
}

pub(super) fn musubi_json_len_bounded(
    page: &MusubiResolverIndexPageV1,
    maximum: usize,
) -> Result<usize, norito::json::BoundedJsonError> {
    let mut counter = JsonCountingSink::new(maximum);
    norito::json::JsonWriteSink::begin_container(&mut counter)?;
    counter.add(1)?;
    json_field(&mut counter, "query", &page.query, true)?;
    json_field(&mut counter, "network_id", &page.network_id, false)?;
    counter.add(",\"items\":[".len())?;
    norito::json::JsonWriteSink::begin_container(&mut counter)?;
    for (index, row) in page.items.iter().enumerate() {
        counter.add(usize::from(index != 0))?;
        resolver_row_json(&mut counter, row)?;
    }
    counter.add(1)?;
    norito::json::JsonWriteSink::end_container(&mut counter);
    json_field(&mut counter, "next_cursor", &page.next_cursor, false)?;
    json_field(&mut counter, "snapshot", &page.snapshot, false)?;
    counter.add(1)?;
    norito::json::JsonWriteSink::end_container(&mut counter);
    Ok(counter.bytes)
}

/// Write the canonical I105 JSON string of `account`'s 50 ID bytes
/// (`specs/account_id_commitment.md` section 2.4) without staging it.
fn write_account_i105_json(
    account: &AccountId,
    out: &mut dyn norito::json::JsonWriteSink,
) -> Result<(), norito::json::BoundedJsonError> {
    out.push('"')?;
    account
        .id_bytes()
        .visit_i105(crate::account::address::chain_discriminant(), |piece| {
            out.push_str(piece)
        })?;
    out.push('"')
}

pub(super) mod account_i105_json {
    use super::*;
    pub fn serialize(account: &AccountId, out: &mut String) {
        let literal = account
            .canonical_i105()
            .expect("AccountId JSON serialization requires canonical I105 encoding");
        norito::json::JsonSerialize::json_serialize(&literal, out);
    }
    pub fn serialize_bounded(
        account: &AccountId,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        write_account_i105_json(account, out)
    }
    pub fn deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<AccountId, norito::json::Error> {
        <AccountId as norito::json::JsonDeserialize>::json_deserialize(parser)
    }
}

// Borrowing is an implementation detail of the existing preimage identity;
// unlike a generic wire parameter, its lifetime must not enter the schema name.
impl norito::NoritoSchema for MusubiProviderBundleAttestationSetPreimageV1<'_> {
    fn nominal_name() -> String {
        "iroha_data_model::musubi::MusubiProviderBundleAttestationSetPreimageV1".to_owned()
    }
}

// This payload is private to the fixed-layout canonical digest.
impl norito::core::SerializePayload for MusubiProviderBundleAttestationSetPreimageV1<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::write_len_prefixed(writer, &self.archive_id)?;
        norito::core::write_len_prefixed(writer, &self.replication_order)?;
        norito::core::write_len_prefixed(writer, &AttestationReferences(self.references))
    }
}

struct AttestationReferences<'a>(&'a [MusubiProviderBundleAttestationRefV1]);

impl norito::core::SerializePayload for AttestationReferences<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        // The codec streams these borrowed rows without allocating row copies.
        norito::core::write_element_sequence::<MusubiProviderBundleAttestationRefV1, _>(
            writer,
            self.0.iter(),
        )
    }
}
