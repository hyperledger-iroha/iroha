#[cfg(test)]
pub(crate) mod tests_runtime_handlers {
    // Textual chunks remain in this module, preserving every item namespace.
    include!("lib_runtime_handlers/part_1.rs");
    include!("lib_runtime_handlers/part_2.rs");
    include!("lib_runtime_handlers/part_3.rs");
    include!("lib_runtime_handlers/part_4.rs");
    include!("lib_runtime_handlers/part_5.rs");
    include!("lib_runtime_handlers/part_6.rs");
    include!("lib_runtime_handlers/part_7.rs");
    include!("lib_runtime_handlers/part_8.rs");
    include!("lib_runtime_handlers/part_9.rs");
    mod hosted_http_gateway {
        include!("lib_runtime_handlers/hosted_http.rs");
    }
    include!("lib_runtime_handlers/da_query_auth.rs");
    include!("lib_runtime_handlers/da_ingest_http.rs");
    include!("lib_runtime_handlers/account_asset_visibility.rs");
    include!("lib_runtime_handlers/part_10.rs");
    include!("lib_runtime_handlers/part_11_canonical_history.rs");
    include!("lib_runtime_handlers/validator_committee.rs");
    include!("lib_runtime_handlers/current_transaction_admission.rs");
    include!("lib_runtime_handlers/anonymous_ballot_http.rs");
    include!("lib_runtime_handlers/ledger_state_rows_http.rs");
    include!("lib_runtime_handlers/kaigi_membership_http.rs");
    include!("lib_runtime_handlers/governance_account_reads_http.rs");
    include!("lib_runtime_handlers/game_session_proof.rs");
    include!("lib_runtime_handlers/simultaneous_state_readers.rs");
    include!("lib_runtime_handlers/iso_payment_outcome.rs");
    include!("lib_runtime_handlers/signed_attachment_refusal.rs");
    include!("lib_runtime_handlers/iso_payment_outcome_past_fetch_budget.rs");
    include!("lib_runtime_handlers/asset_home_iterable_routes.rs");
    include!("lib_runtime_handlers/stored_continuation_routes.rs");
    include!("lib_runtime_handlers/adopted_history_http.rs");
    include!("lib_runtime_handlers/visibility_http.rs");
    include!("lib_runtime_handlers/subscription_visibility_http.rs");
    include!("lib_runtime_handlers/asset_record_visibility_http.rs");
}
