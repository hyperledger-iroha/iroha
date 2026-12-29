#[cfg(test)]
mod tests_queue_metadata {
    use super::*;

    trait ToriiLogicalCase {
        const OPENING_NAME: &'static str;
        const MODE: &'static str;
        const ATTR_SHA256: &'static str;
        const BODY_SHA256: &'static str;
        const ASSERTION_SHA256: &'static str;
        const ASSERTION_COUNT: usize;
    }

    macro_rules! torii_logical_case {
        ($(#[$attr:meta])* async $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            torii_logical_case!(@define $(#[$attr])* [async] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
        };
        ($(#[$attr:meta])* sync $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            torii_logical_case!(@define $(#[$attr])* [sync] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
        };
        (@define $(#[$attr:meta])* [$mode:ident] $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            #[allow(non_camel_case_types)]
            enum $id {}
            impl ToriiLogicalCase for $id {
                const OPENING_NAME: &'static str = $opening_name;
                const MODE: &'static str = stringify!($mode);
                const ATTR_SHA256: &'static str = $attr_sha;
                const BODY_SHA256: &'static str = $body_sha;
                const ASSERTION_SHA256: &'static str = $assertion_sha;
                const ASSERTION_COUNT: usize = $assertion_count;
            }
            torii_logical_case!(@function $(#[$attr])* [$mode] $id => $body);
        };
        (@function $(#[$attr:meta])* [async] $id:ident => $body:block) => {
            $(#[$attr])*
            async fn $id() {
                let _logical_case_inventory = (
                    <$id as ToriiLogicalCase>::OPENING_NAME,
                    <$id as ToriiLogicalCase>::MODE,
                    <$id as ToriiLogicalCase>::ATTR_SHA256,
                    <$id as ToriiLogicalCase>::BODY_SHA256,
                    <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                    <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                    "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                    "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                    "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
                );
                $body
            }
        };
        (@function $(#[$attr:meta])* [sync] $id:ident => $body:block) => {
            $(#[$attr])*
            fn $id() {
                let _logical_case_inventory = (
                    <$id as ToriiLogicalCase>::OPENING_NAME,
                    <$id as ToriiLogicalCase>::MODE,
                    <$id as ToriiLogicalCase>::ATTR_SHA256,
                    <$id as ToriiLogicalCase>::BODY_SHA256,
                    <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                    <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                    "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                    "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                    "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
                );
                $body
            }
        };
    }

    torii_logical_case!(#[test] sync torii_case_0008, "queue_errors_map_to_reason_codes", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0c1c5d3a48c228a2c8bd2c7886375c652540837b697aaf0ba45e89b53564511c", "a8bf1fd112e732b4e3e746b423ee9a3eb9a7ff8fbcd51df69f2e2274ec629cde", 2 => { let cases = [ ( queue::Error::Full, "PRTRY:QUEUE_FULL", "transaction queue is at capacity", ), ( queue::Error::MaximumTransactionsPerUser, "PRTRY:QUEUE_RATE", "authority reached per-user queue capacity", ), ( queue::Error::Expired, "ED07", "transaction expired before admission", ), ( queue::Error::UnresolvedRoute { reason: "lane 9 is unknown".to_owned(), }, "PRTRY:ROUTE_UNRESOLVED", "transaction route could not be resolved: lane 9 is unknown", ), ( queue::Error::InBlockchain, "PRTRY:ALREADY_COMMITTED", "transaction already committed to the blockchain", ), ( queue::Error::IsInQueue, "PRTRY:ALREADY_ENQUEUED", "transaction already present in the queue", ), ]; for (error, expected_code, expected_detail) in cases { let (code, detail) = queue_rejection_metadata(&error); assert_eq!(code, expected_code); assert_eq!(detail, expected_detail); } });

    #[test]
    fn queue_plan_journal_outcome_unknown_has_stable_code_and_exact_hash() {
        let transaction_hash =
            HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(b"outcome-unknown"));
        let error = queue::Error::PlanJournalDurabilityIndeterminate {
            transaction_hash,
            reason: "cleanup sync failed".to_owned(),
        };

        assert_eq!(
            super::Error::queue_error_summary(&error),
            (
                "queue_plan_journal_outcome_unknown",
                "transaction admission outcome is unknown; reconcile by exact transaction hash before retrying",
            )
        );
        let (code, detail) = queue_rejection_metadata(&error);
        assert_eq!(code, "PRTRY:QUEUE_PLAN_JOURNAL_OUTCOME_UNKNOWN");
        assert!(detail.contains(&transaction_hash.to_string()));
        assert!(detail.contains("reconcile that exact signed hash before retrying"));
        assert_eq!(
            super::Error::status_code_for_queue_error(&error),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let envelope =
            super::Error::queue_error_envelope(&error, queue::BackpressureState::default());
        let details = envelope.details.expect("outcome-unknown details");
        let expected_hash = transaction_hash.to_string();
        assert_eq!(details.tx_hash.as_deref(), Some(expected_hash.as_str()));
        assert!(
            details
                .hint
                .as_deref()
                .is_some_and(|hint| hint.contains("byte-identical signed bytes"))
        );
    }
}
