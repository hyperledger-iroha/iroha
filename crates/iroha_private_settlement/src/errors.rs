//! Redacted operational categories over surviving original failure owners.
use super::*;
use iroha::workflow::{WorkflowStorageError, WorkflowStorageErrorKind};
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::{
        AtomicPrivateSettlementProofErrorV1 as ProofError,
        AtomicPrivateSettlementRelationErrorV1 as RelationError,
        AtomicPrivateSettlementWalletErrorV1 as WalletError,
        audit::PrivateSettlementAuditCryptoErrorV1 as AuditError,
    },
    proof_managed_accumulator::ProofManagedAccumulatorErrorV1 as FrontierError,
};
use iroha_data_model::sumeragi::finality::NativeFinalityDecodeError;
use iroha_data_model::sumeragi_finality::GenesisReadError;

impl OneCallPrivateSettlementError {
    /// Classify this original operational failure without granting a ledger outcome.
    ///
    /// This is the same category used by the preparation driver's transient failure.
    /// It does not mark a round failed or persist diagnostics. Reopening the same durable
    /// operation rechecks its original custody and evidence; it never synthesizes success
    /// or rejection from a previous local error. Unknown provider or erased codec origins
    /// remain `EvidenceUnavailable`, including errors whose display mentions capacity.
    #[must_use]
    pub fn workflow_code(&self) -> WorkflowErrorCode {
        use OneCallPrivateSettlementError as E;
        match self {
            E::Binding => WorkflowErrorCode::BindingMismatch,
            E::RetentionPolicy => WorkflowErrorCode::InvalidInput,
            E::Capacity | E::Worker(_) | E::Storage(_) => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
            E::Pending => WorkflowErrorCode::EvidenceUnavailable,
            E::Workflow(error) => error.code,
            E::Finality(_) => WorkflowErrorCode::ProofInvalid,
            E::FinalityRead(error) => finality_read_code(error),
            E::Preparation(error) => preparation_code(error),
            E::Provider(error) => provider_code(error),
            E::WalletCustody(error) => wallet_custody_code(error),
            E::ReconciliationPending(error) => error.cause().workflow_code(),
            E::Encoding(error) => codec_code(error),
            E::Settlement(error) => settlement_code(error),
        }
    }
}

fn wallet_custody_code(error: &PrivateSettlementWalletStorageError) -> WorkflowErrorCode {
    use PrivateSettlementWalletStorageError as E;
    match error {
        E::Binding | E::InputReserved | E::Consumed | E::Aborted | E::Withdrawn => {
            WorkflowErrorCode::BindingMismatch
        }
        E::Missing | E::IncompleteHistory => WorkflowErrorCode::EvidenceUnavailable,
        E::Capacity | E::Busy | E::Io(_) | E::Encryption(_) => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
        E::Codec(error) => codec_code(error),
        E::Authorization(error) => preparation_code(error),
    }
}

fn decode_code(error: &norito::core::DecodeAttemptError) -> WorkflowErrorCode {
    match error.kind() {
        norito::core::DecodeAttemptErrorKind::Invalid => WorkflowErrorCode::NonCanonicalEncoding,
        norito::core::DecodeAttemptErrorKind::Allocator
        | norito::core::DecodeAttemptErrorKind::EnclosingLimit => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
    }
}
fn codec_code(error: &norito::Error) -> WorkflowErrorCode {
    // A raw codec resource label does not prove which original attempt/scope refused.
    // In particular, a deterministic input ceiling is not local allocation pressure.
    if error.is_decode_resource_limit()
        || matches!(error, norito::Error::Message(_) | norito::Error::Io(_))
    {
        // Generic codec I/O may be an invalid/truncated reader, not local capacity.
        WorkflowErrorCode::EvidenceUnavailable
    } else {
        WorkflowErrorCode::NonCanonicalEncoding
    }
}
fn native_decode_code(error: &NativeFinalityDecodeError) -> WorkflowErrorCode {
    match error {
        NativeFinalityDecodeError::Resource(error) => decode_code(error),
        NativeFinalityDecodeError::Invalid(_) | NativeFinalityDecodeError::Malformed(_) => {
            WorkflowErrorCode::ProofInvalid
        }
    }
}
fn finality_read_code(error: &FinalityReadError) -> WorkflowErrorCode {
    match error {
        FinalityReadError::Invalid(_)
        | FinalityReadError::Genesis(
            GenesisReadError::Invalid(_)
            | GenesisReadError::MessageUnencoded(
                iroha_data_model::transaction::signed::EncodeRefusal::NoCanonicalEncoding,
            ),
        ) => WorkflowErrorCode::ProofInvalid,
        FinalityReadError::DecodeResource(error) => decode_code(error),
        // A genesis witness this build cannot parse or verify, or a signed genesis
        // message this node could not encode, is not proof rejection: a node with
        // that implementation and memory reads the same bytes.
        FinalityReadError::ScratchLimit(_)
        | FinalityReadError::Allocator(_)
        | FinalityReadError::Genesis(
            GenesisReadError::CryptoImplementationUnavailable(_)
            | GenesisReadError::MessageUnencoded(_),
        ) => WorkflowErrorCode::LocalResourceUnavailable,
        FinalityReadError::Genesis(GenesisReadError::Json(error)) => {
            if error.is_decode_resource_limit() {
                // JSON currently preserves its bound, but not classified original scope.
                WorkflowErrorCode::EvidenceUnavailable
            } else {
                WorkflowErrorCode::ProofInvalid
            }
        }
    }
}
fn provider_code(error: &eyre::Report) -> WorkflowErrorCode {
    if let Some(refusal) = error.downcast_ref::<iroha::client::PrivateSettlementAdmissionError>() {
        return refusal.workflow_code();
    }
    let http_code = |status| match status {
        401 | 403 => WorkflowErrorCode::AuthorizationDenied,
        404 | 405 | 501 => WorkflowErrorCode::UnsupportedOperation,
        _ => WorkflowErrorCode::EvidenceUnavailable,
    };
    if let Some(error) = error.downcast_ref::<iroha::Error>() {
        return match error {
            iroha::Error::Api { error, .. } => http_code(error.status()),
            iroha::Error::Http { status, .. } => http_code(*status),
            iroha::Error::RequestSigning { .. } | iroha::Error::TransactionSigning(_) => {
                WorkflowErrorCode::AuthorizationDenied
            }
            iroha::Error::Context(_) | iroha::Error::ResponseBinding { .. } => {
                WorkflowErrorCode::BindingMismatch
            }
            iroha::Error::InvalidRequest { .. } => WorkflowErrorCode::InvalidInput,
            iroha::Error::Decode { .. } => WorkflowErrorCode::ProofInvalid,
            iroha::Error::ResponseTooLarge { .. } => WorkflowErrorCode::ResourceLimitExceeded,
            iroha::Error::CanonicalDecode(error) => decode_code(&error.source),
            iroha::Error::NativeFinalityDecode(error) => native_decode_code(&error.source),
            _ => WorkflowErrorCode::EvidenceUnavailable,
        };
    }
    if let Some(error) = error.downcast_ref::<FinalityReadError>() {
        return finality_read_code(error);
    }
    if error.downcast_ref::<FinalityError>().is_some() {
        return WorkflowErrorCode::ProofInvalid;
    }
    if let Some(error) = error.downcast_ref::<NativeFinalityDecodeError>() {
        return native_decode_code(error);
    }
    if let Some(error) = error.downcast_ref::<norito::Error>() {
        return codec_code(error);
    }
    if let Some(error) = error.downcast_ref::<WorkflowStorageError>() {
        return match error.kind {
            WorkflowStorageErrorKind::Conflict => WorkflowErrorCode::JournalConflict,
            WorkflowStorageErrorKind::Oversized => WorkflowErrorCode::StorageCorrupted,
            WorkflowStorageErrorKind::Busy
            | WorkflowStorageErrorKind::Unavailable
            | WorkflowStorageErrorKind::WriteUncertain => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
        };
    }
    WorkflowErrorCode::EvidenceUnavailable
}
fn proof_code(error: ProofError) -> WorkflowErrorCode {
    match error {
        ProofError::Relation(error) => relation_code(error),
        ProofError::ResourceLimit => WorkflowErrorCode::ResourceLimitExceeded,
        ProofError::RandomnessUnavailable | ProofError::UnhealthyRandomness => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
        ProofError::InvalidProof | ProofError::SelfVerification | ProofError::ProverInvariant => {
            WorkflowErrorCode::ProofInvalid
        }
    }
}
fn relation_code(error: RelationError) -> WorkflowErrorCode {
    match error {
        RelationError::CanonicalEncoding => WorkflowErrorCode::EvidenceUnavailable,
        RelationError::InvalidNetworkBinding => WorkflowErrorCode::BindingMismatch,
        _ => WorkflowErrorCode::ProofInvalid,
    }
}
fn preparation_code(error: &AtomicPrivateSettlementPreparationErrorV1) -> WorkflowErrorCode {
    use AtomicPrivateSettlementPreparationErrorV1 as E;
    match error {
        E::Binding => WorkflowErrorCode::BindingMismatch,
        // A leg's exact plaintext exceeds its governed class: a deterministic resource limit,
        // not a transient local shortage. A first-pass fit refusal maps to
        // ResourceLimitExceeded for the caller. It writes no failure code or byte count to the
        // journal.
        E::CapsuleFit(_) => WorkflowErrorCode::ResourceLimitExceeded,
        // These producer variants erase the original codec cause; do not guess its origin.
        E::Encoding => WorkflowErrorCode::EvidenceUnavailable,
        E::Wallet(error) => match error {
            WalletError::InvalidBundle => WorkflowErrorCode::NonCanonicalEncoding,
            WalletError::WalletBinding | WalletError::PublicBinding => {
                WorkflowErrorCode::BindingMismatch
            }
            WalletError::SecretMaterial => WorkflowErrorCode::AuthorizationDenied,
            WalletError::Proof(error) => proof_code(*error),
        },
        E::Frontier(error) => match error {
            FrontierError::NamespaceEncoding => WorkflowErrorCode::EvidenceUnavailable,
            FrontierError::TreeFull => WorkflowErrorCode::ResourceLimitExceeded,
            _ => WorkflowErrorCode::ProofInvalid,
        },
        E::Relation(error) => relation_code(*error),
        E::Audit(error) => match error {
            AuditError::CanonicalEncoding | AuditError::CryptographicFailure => {
                WorkflowErrorCode::EvidenceUnavailable
            }
            AuditError::InvalidPlaintextFrame => WorkflowErrorCode::NonCanonicalEncoding,
            AuditError::InvalidPlaintextSize => WorkflowErrorCode::ResourceLimitExceeded,
            AuditError::PlaintextCommitmentMismatch | AuditError::RecipientKeyMismatch => {
                WorkflowErrorCode::BindingMismatch
            }
            AuditError::UnknownAuditor => WorkflowErrorCode::AuthorizationDenied,
            AuditError::InvalidWire(_) => WorkflowErrorCode::ProofInvalid,
            AuditError::RandomnessUnavailable => WorkflowErrorCode::LocalResourceUnavailable,
        },
        E::Randomness(_) => WorkflowErrorCode::LocalResourceUnavailable,
        E::Proof(error) => proof_code(*error),
    }
}
fn settlement_code(error: &PrivateSettlementError) -> WorkflowErrorCode {
    match error {
        PrivateSettlementError::Admission(refusal) => refusal.workflow_code(),
        PrivateSettlementError::Binding => WorkflowErrorCode::BindingMismatch,
        PrivateSettlementError::CarrierConflict => WorkflowErrorCode::JournalConflict,
        PrivateSettlementError::Workflow(error) => error.code,
        PrivateSettlementError::Custody(error) => match error.kind {
            WorkflowStorageErrorKind::Conflict => WorkflowErrorCode::JournalConflict,
            WorkflowStorageErrorKind::Oversized => WorkflowErrorCode::StorageCorrupted,
            WorkflowStorageErrorKind::Busy
            | WorkflowStorageErrorKind::Unavailable
            | WorkflowStorageErrorKind::WriteUncertain => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
        },
        PrivateSettlementError::FinalityStorage(error) => {
            use iroha::client::PrivateSettlementFinalityStorageError as E;
            match error {
                E::Binding => WorkflowErrorCode::BindingMismatch,
                E::Capacity | E::Busy | E::Io(_) | E::Encryption(_) => {
                    WorkflowErrorCode::LocalResourceUnavailable
                }
                E::Conflict => WorkflowErrorCode::JournalConflict,
                E::Codec(error) => codec_code(error),
                E::Finality(error) => finality_read_code(error),
                E::Execution(_) => WorkflowErrorCode::ProofInvalid,
            }
        }
        PrivateSettlementError::Protocol(error) => provider_code(error),
        PrivateSettlementError::Codec(error) => codec_code(error),
        PrivateSettlementError::Finality(error) => finality_read_code(error),
        PrivateSettlementError::Execution(_) | PrivateSettlementError::Receipt(_) => {
            WorkflowErrorCode::ProofInvalid
        }
        PrivateSettlementError::ReadBudget
        | PrivateSettlementError::Worker(_)
        | PrivateSettlementError::Capacity
        | PrivateSettlementError::Synchronization => WorkflowErrorCode::LocalResourceUnavailable,
        PrivateSettlementError::Unresolved => WorkflowErrorCode::EvidenceUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposing_terminal_carrier_is_a_journal_conflict() {
        let error = OneCallPrivateSettlementError::from(PrivateSettlementError::CarrierConflict);
        assert_eq!(error.workflow_code(), WorkflowErrorCode::JournalConflict);
    }

    #[test]
    fn native_worker_lifecycle_is_a_direct_local_failure_owner() {
        for failure in [
            NativeWorkerError::RuntimeUnavailable,
            NativeWorkerError::ThreadCreation(std::io::Error::other("original worker creation")),
            NativeWorkerError::Panicked,
            NativeWorkerError::CompletionUnavailable,
        ] {
            let failure = OneCallPrivateSettlementError::from(failure);
            assert!(matches!(failure, OneCallPrivateSettlementError::Worker(_)));
            assert_eq!(
                failure.workflow_code(),
                WorkflowErrorCode::LocalResourceUnavailable
            );
        }
        for failure in [
            PrivateSettlementError::Capacity,
            PrivateSettlementError::Synchronization,
        ] {
            assert_eq!(
                settlement_code(&failure),
                WorkflowErrorCode::LocalResourceUnavailable
            );
        }
    }

    #[test]
    fn original_wallet_custody_failure_keeps_its_category() {
        use PrivateSettlementWalletStorageError as E;
        for (original, expected) in [
            (E::Binding, WorkflowErrorCode::BindingMismatch),
            (E::InputReserved, WorkflowErrorCode::BindingMismatch),
            (E::Consumed, WorkflowErrorCode::BindingMismatch),
            (E::Aborted, WorkflowErrorCode::BindingMismatch),
            (E::Withdrawn, WorkflowErrorCode::BindingMismatch),
            (E::Missing, WorkflowErrorCode::EvidenceUnavailable),
            (E::IncompleteHistory, WorkflowErrorCode::EvidenceUnavailable),
            (E::Capacity, WorkflowErrorCode::LocalResourceUnavailable),
            (E::Busy, WorkflowErrorCode::LocalResourceUnavailable),
            (
                E::Io(std::io::Error::other("original wallet publication")),
                WorkflowErrorCode::LocalResourceUnavailable,
            ),
            (
                E::Codec(norito::Error::InvalidMagic),
                WorkflowErrorCode::NonCanonicalEncoding,
            ),
            (
                E::Authorization(AtomicPrivateSettlementPreparationErrorV1::Wallet(
                    WalletError::SecretMaterial,
                )),
                WorkflowErrorCode::AuthorizationDenied,
            ),
        ] {
            assert_eq!(
                OneCallPrivateSettlementError::WalletCustody(original).workflow_code(),
                expected
            );
        }
    }

    /// A governed-class fit refusal is the deterministic `ResourceLimitExceeded`, directly and
    /// through wallet custody, while a transient local shortage stays
    /// `LocalResourceUnavailable`. Its Display and Debug, the only text a caller could forward,
    /// carry the leg and class but never the private plaintext length.
    #[test]
    fn capsule_fit_refusal_is_a_resource_limit_distinct_from_transient_capacity() {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::check_atomic_private_settlement_capsule_fit_v1;
        use iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1;

        let fit = check_atomic_private_settlement_capsule_fit_v1(
            2,
            PrivateSettlementCapsulePaddingV1::KiB4,
            4_313,
        )
        .expect_err("4,313 bytes exceed the 4 KiB class");
        assert_eq!(fit.plaintext_bytes(), 4_313);
        let direct = OneCallPrivateSettlementError::Preparation(
            AtomicPrivateSettlementPreparationErrorV1::CapsuleFit(fit),
        );
        let custody = OneCallPrivateSettlementError::WalletCustody(
            PrivateSettlementWalletStorageError::Authorization(
                AtomicPrivateSettlementPreparationErrorV1::CapsuleFit(fit),
            ),
        );
        for error in [&direct, &custody] {
            assert_eq!(
                error.workflow_code(),
                WorkflowErrorCode::ResourceLimitExceeded
            );
        }
        for text in [
            format!("{direct}"),
            format!("{direct:?}"),
            format!("{direct:#?}"),
            format!("{custody}"),
            format!("{custody:?}"),
        ] {
            assert!(
                !text.contains("4313") && !text.contains("4_313") && !text.contains("4,313"),
                "{text}"
            );
        }
        assert!(format!("{direct:?}").contains("KiB4"));
        for transient in [
            OneCallPrivateSettlementError::Capacity,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Capacity,
            ),
        ] {
            assert_eq!(
                transient.workflow_code(),
                WorkflowErrorCode::LocalResourceUnavailable
            );
        }
    }

    #[test]
    fn original_pending_finality_failure_keeps_its_classification() {
        use iroha::client::PrivateSettlementFinalityStorageError as E;
        for (original, expected) in [
            (E::Binding, WorkflowErrorCode::BindingMismatch),
            (E::Capacity, WorkflowErrorCode::LocalResourceUnavailable),
            (E::Busy, WorkflowErrorCode::LocalResourceUnavailable),
            (
                E::Io(std::io::Error::other("original custody I/O")),
                WorkflowErrorCode::LocalResourceUnavailable,
            ),
            (E::Conflict, WorkflowErrorCode::JournalConflict),
            (
                E::Codec(norito::Error::InvalidMagic),
                WorkflowErrorCode::NonCanonicalEncoding,
            ),
            (
                E::Execution(FinalityError("invalid checkpoint".into())),
                WorkflowErrorCode::ProofInvalid,
            ),
        ] {
            let error = OneCallPrivateSettlementError::Settlement(
                PrivateSettlementError::FinalityStorage(original),
            );
            assert_eq!(error.workflow_code(), expected);
        }
    }

    #[test]
    fn original_phase_custody_failure_keeps_its_local_classification() {
        for (kind, expected) in [
            (
                WorkflowStorageErrorKind::Busy,
                WorkflowErrorCode::LocalResourceUnavailable,
            ),
            (
                WorkflowStorageErrorKind::Unavailable,
                WorkflowErrorCode::LocalResourceUnavailable,
            ),
            (
                WorkflowStorageErrorKind::WriteUncertain,
                WorkflowErrorCode::LocalResourceUnavailable,
            ),
            (
                WorkflowStorageErrorKind::Conflict,
                WorkflowErrorCode::JournalConflict,
            ),
            (
                WorkflowStorageErrorKind::Oversized,
                WorkflowErrorCode::StorageCorrupted,
            ),
        ] {
            let error = OneCallPrivateSettlementError::Settlement(PrivateSettlementError::Custody(
                WorkflowStorageError::new(kind, "original local custody refusal"),
            ));
            assert_eq!(error.workflow_code(), expected);
        }
    }

    #[test]
    fn original_operational_categories_do_not_infer_capacity_from_text_or_codec_labels() {
        use WorkflowErrorCode as C;
        let cases = [
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Relation(
                        RelationError::CanonicalEncoding,
                    ),
                ),
                C::EvidenceUnavailable,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Relation(
                        RelationError::InvalidNetworkBinding,
                    ),
                ),
                C::BindingMismatch,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Audit(
                        AuditError::CryptographicFailure,
                    ),
                ),
                C::EvidenceUnavailable,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Audit(
                        AuditError::RecipientKeyMismatch,
                    ),
                ),
                C::BindingMismatch,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Audit(
                        AuditError::InvalidPlaintextFrame,
                    ),
                ),
                C::NonCanonicalEncoding,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Frontier(FrontierError::TreeFull),
                ),
                C::ResourceLimitExceeded,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Wallet(WalletError::SecretMaterial),
                ),
                C::AuthorizationDenied,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Proof(ProofError::SelfVerification),
                ),
                C::ProofInvalid,
            ),
            (
                OneCallPrivateSettlementError::Preparation(
                    AtomicPrivateSettlementPreparationErrorV1::Proof(
                        ProofError::RandomnessUnavailable,
                    ),
                ),
                C::LocalResourceUnavailable,
            ),
            (
                OneCallPrivateSettlementError::Encoding(norito::Error::Message(
                    "allocation limit or permission denied".into(),
                )),
                C::EvidenceUnavailable,
            ),
            (
                OneCallPrivateSettlementError::Encoding(norito::Error::ArchiveLengthExceeded {
                    length: 2,
                    limit: 1,
                }),
                C::EvidenceUnavailable,
            ),
            (
                OneCallPrivateSettlementError::Settlement(PrivateSettlementError::Codec(
                    norito::Error::InvalidMagic,
                )),
                C::NonCanonicalEncoding,
            ),
            (
                OneCallPrivateSettlementError::Settlement(PrivateSettlementError::Execution(
                    FinalityError("completed check failed".into()),
                )),
                C::ProofInvalid,
            ),
            (
                OneCallPrivateSettlementError::Provider(eyre::Report::new(
                    WorkflowStorageError::new(
                        WorkflowStorageErrorKind::Oversized,
                        "original oversized journal",
                    ),
                )),
                C::StorageCorrupted,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.workflow_code(), expected, "{error:?}");
        }
        for kind in [
            std::io::ErrorKind::InvalidData,
            std::io::ErrorKind::UnexpectedEof,
        ] {
            let error = OneCallPrivateSettlementError::Encoding(norito::Error::Io(
                std::io::Error::new(kind, "erased reader or writer owner"),
            ));
            assert_eq!(error.workflow_code(), C::EvidenceUnavailable);
        }
    }

    #[test]
    fn original_finality_scratch_refusal_stays_local_through_direct_and_provider_errors() {
        for provider in [false, true] {
            // Obtain a typed demand refusal without attempting a physical allocation.
            let refusal = iroha_data_model::block::BlockSignatures::backing_layouts(usize::MAX)
                .expect_err("an unrepresentable signature count must refuse its layout");
            let original = FinalityReadError::ScratchLimit(refusal);
            let error = if provider {
                OneCallPrivateSettlementError::Provider(eyre::Report::new(original))
            } else {
                OneCallPrivateSettlementError::FinalityRead(original)
            };
            assert_eq!(
                error.workflow_code(),
                WorkflowErrorCode::LocalResourceUnavailable
            );
        }
    }

    #[test]
    fn a_missing_genesis_crypto_implementation_stays_local_through_direct_and_provider_errors() {
        for provider in [false, true] {
            let original =
                FinalityReadError::Genesis(GenesisReadError::CryptoImplementationUnavailable(
                    iroha_crypto::UnsupportedImplementation {
                        algorithm: iroha_crypto::Algorithm::MlDsa,
                        operation: iroha_crypto::CryptoOperation::VerifySignature,
                    },
                ));
            let error = if provider {
                OneCallPrivateSettlementError::Provider(eyre::Report::new(original))
            } else {
                OneCallPrivateSettlementError::FinalityRead(original)
            };
            assert_eq!(
                error.workflow_code(),
                WorkflowErrorCode::LocalResourceUnavailable,
                "a build without the verifier defers; it does not reject the proof"
            );
        }
    }

    #[test]
    fn a_genesis_message_this_node_cannot_encode_stays_local() {
        let completed = OneCallPrivateSettlementError::FinalityRead(FinalityReadError::Genesis(
            GenesisReadError::MessageUnencoded(
                iroha_data_model::transaction::signed::EncodeRefusal::NoCanonicalEncoding,
            ),
        ));
        assert_eq!(completed.workflow_code(), WorkflowErrorCode::ProofInvalid);
        for refusal in [
            iroha_data_model::transaction::signed::EncodeRefusal::Allocation,
            iroha_data_model::transaction::signed::EncodeRefusal::EncodeWork,
        ] {
            let error = OneCallPrivateSettlementError::FinalityRead(FinalityReadError::Genesis(
                GenesisReadError::MessageUnencoded(refusal),
            ));
            assert_eq!(
                error.workflow_code(),
                WorkflowErrorCode::LocalResourceUnavailable,
                "a node that could not encode the signed genesis defers; it does not reject the proof"
            );
        }
    }

    #[test]
    fn typed_native_decode_and_json_refusals_preserve_their_surviving_origin() {
        let malformed = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<Vec<u8>>(b"not a canonical frame")
        })
        .unwrap_err();
        let error = OneCallPrivateSettlementError::Provider(eyre::Report::new(
            NativeFinalityDecodeError::Malformed(malformed),
        ));
        assert_eq!(error.workflow_code(), WorkflowErrorCode::ProofInvalid);
        let json = norito::json::from_str::<Vec<u8>>("not json").unwrap_err();
        let error = OneCallPrivateSettlementError::FinalityRead(FinalityReadError::Genesis(
            GenesisReadError::Json(json),
        ));
        assert_eq!(error.workflow_code(), WorkflowErrorCode::ProofInvalid);
        let error = OneCallPrivateSettlementError::FinalityRead(FinalityReadError::Genesis(
            GenesisReadError::Json(norito::json::Error::DecodeResourceLimit),
        ));
        assert_eq!(
            error.workflow_code(),
            WorkflowErrorCode::EvidenceUnavailable,
            "a JSON resource label is not an original classified attempt"
        );
    }
}
