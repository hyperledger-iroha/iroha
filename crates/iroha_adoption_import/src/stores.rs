//! Stores whose records the adoption import cannot carry by re-keying, with
//! the rule that `specs/account_id_commitment.md` gives for each (section
//! 9.3.4, and section 9.3.3, I10).
//!
//! Re-keying changes the bytes under every signature or digest that covers an
//! account. These records stop verifying, or no adoption-release reader can
//! verify them, so the import does not re-key them: adoption is refused while
//! the store holds a row, waits until the store is empty, or deletes the rows.
//! A rule whose remedy the spec leaves open (open items 16 and 17) refuses
//! until the owner decides, and a deletion the spec only proposes refuses
//! until the owner authorizes it, because the import never drops a value
//! silently (section 9.3.1, step 4).
//!
//! The list is the spec's, not an inventory of a chain: which stores are
//! non-empty at `H` is read from State by the adoption owner (open item 19).

/// What the import does with a store at `H`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoreRule {
    /// Any row at `H` refuses adoption.
    RefuseUnlessEmpty,
    /// Adoption waits until the store is empty: the rows drain on their own
    /// (windows aggregate, locks and orders expire, deadlines pass).
    WaitUntilEmpty,
    /// The import deletes the rows and carries nothing.
    DeleteAtImport,
    /// The records are not in State, so there is nothing to import.
    NotInState,
}

/// How settled a rule is in the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuleBasis {
    /// The spec states the rule or its consequence under today's code.
    Stated,
    /// The spec proposes the rule; the owner has not decided it.
    Proposed,
    /// The spec leaves the remedy open; the import refuses until it is
    /// decided.
    Open,
}

/// One store and its rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NonCarriedStore {
    /// The State table, prefix or parameter, as the spec names it.
    pub store: &'static str,
    /// What it records.
    pub records: &'static str,
    /// The rule.
    pub rule: StoreRule,
    /// How settled the rule is.
    pub basis: RuleBasis,
    /// Why the records cannot be carried, and where the spec says so.
    pub reason: &'static str,
}

/// Every store of section 9.3.4 (and I10) that re-keying cannot carry.
pub const NON_CARRIED_STORES: &[NonCarriedStore] = &[
    NonCarriedStore {
        store: "vpn_leases",
        records: "VpnLeaseRecordV1 with its stored VpnSignedQuoteV1",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Stated,
        reason: "the operator signature covers client_account_id and operator_account_id, and \
                 lease_id and session_id hash the client's ID; put_vpn_lease and snapshot load \
                 re-check them and no production path removes a lease, so any lease at H blocks \
                 adoption (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "oracle_observations",
        records: "open oracle observation windows",
        rule: StoreRule::WaitUntilEmpty,
        basis: RuleBasis::Stated,
        reason: "ObservationBody.provider_id is under the provider's signature; adoption waits \
                 until every window has aggregated (9.3.4)",
    },
    NonCarriedStore {
        store: "smart_contract_state Oracle/ rows",
        records: "retained oracle reference observations",
        rule: StoreRule::DeleteAtImport,
        basis: RuleBasis::Proposed,
        reason: "every later conversion attempt and allocation copies them and \
                 FeeEvidenceWindowProofV1::verify re-checks each copy's signature, so a re-keyed \
                 copy makes the window unprovable; reference_minimum yields no minimum until \
                 providers resubmit (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "AliasStorage",
        records: "alias attestations",
        rule: StoreRule::NotInState,
        basis: RuleBasis::Stated,
        reason: "in memory only and constructed only by tests; alias bindings map under I4 \
                 (9.3.4)",
    },
    NonCarriedStore {
        store: "streaming ticket routes",
        records: "TicketEnvelopeV1 stream tickets",
        rule: StoreRule::NotInState,
        basis: RuleBasis::Stated,
        reason: "held by the node-local streaming handle and checked only for their commitment; \
                 no production code verifies the ticket signature (series 3a review F4)",
    },
    NonCarriedStore {
        store: "musubi_provider_bundle_attestations",
        records: "Musubi provider-bundle attestations",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "immutable; snapshot load recomputes the digest and its live phase verifies the \
                 signature over completed_by, provider_owner and completion_signer; proposed: \
                 predecessor evidence in its own storage definition (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "private_settlement_staged_locks",
        records: "staged private-settlement bundles",
        rule: StoreRule::WaitUntilEmpty,
        basis: RuleBasis::Stated,
        reason: "bundle_id hashes the sponsor; adoption waits until the staged locks are empty \
                 (9.3.4)",
    },
    NonCarriedStore {
        store: "private_settlement_receipts",
        records: "finalized private-settlement receipts",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "permanent; snapshot load verifies each receipt and the references that \
                 nullifiers, outputs and the recipient index hold, so predecessor evidence does \
                 not work (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "kagemusha_wallet_ledger",
        records: "KAGEMUSHA wallet ledger rows",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Stated,
        reason: "snapshot load recomputes each row's account digests against the signed bodies \
                 and no production path removes rows, so any row at H blocks adoption (9.3.4, \
                 open item 16)",
    },
    NonCarriedStore {
        store: "sccp_outbound_messages, sccp_block_leaves, sccp_block_commitments, sccp_history, \
                sccp_history_leaves",
        records: "SCCP outbound records and history",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Stated,
        reason: "the sender's account bytes reach the signed history root; refused unless the \
                 outbound and leaf tables are empty and the history is at its initial value \
                 (9.3.4)",
    },
    NonCarriedStore {
        store: "Parliament anonymous-ballot tables",
        records: "assignments, roster and board records, credentials",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Stated,
        reason: "AssignmentId and the roster root hash members, and the credential's auth needs \
                 the member's secret key (9.3.4)",
    },
    NonCarriedStore {
        store: "iroha:validation_fee_policy_registry_v1",
        records: "validation-fee policy registry entries",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "snapshot load re-checks every Parliament proposal fingerprint, which hashes \
                 accounts (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "smart_contract_state retail_day_ rows",
        records: "retail DAY identity attestations",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "snapshot load verifies each issuer-signed attestation, whose body names the \
                 account (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "SoraFS orderbook orders",
        records: "owner-signed orders",
        rule: StoreRule::WaitUntilEmpty,
        basis: RuleBasis::Proposed,
        reason: "read_order verifies the signature over the owner's literal; orders expire \
                 (9.3.4, open item 16)",
    },
    NonCarriedStore {
        store: "smart_contract_state sorafs/repair/certificate",
        records: "SoraFS repair certificate",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "four committee signatures over a plan that names compliance_operators (9.3.4, \
                 open item 16)",
    },
    NonCarriedStore {
        store: "smart_contract_state sealed_tx_commitment_",
        records: "pending sealed transaction commitments",
        rule: StoreRule::WaitUntilEmpty,
        basis: RuleBasis::Proposed,
        reason: "the reveal is a transaction signed before adoption, which decode refuses; \
                 adoption waits until every reveal_deadline_height has passed (9.3.4, open item \
                 16)",
    },
    NonCarriedStore {
        store: "final-promotion and stream-token source rows",
        records: "rows checked against transactions of blocks at or below H",
        rule: StoreRule::WaitUntilEmpty,
        basis: RuleBasis::Open,
        reason: "the adoption release does not decode predecessor blocks; proposed: adoption \
                 waits until no row references a block at or below H (9.3.4, open item 17)",
    },
    NonCarriedStore {
        store: "contract instances and their subject accounts",
        records: "contract code, manifests, instances, balances and contract state",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Stated,
        reason: "contracts are redeployed; adoption is refused while an instance or its subject \
                 holds a balance or non-empty state (9.3.3, I10; open item 19)",
    },
    NonCarriedStore {
        store: "records reported and not yet re-read",
        records: "retail fee receipts, FI receipts, SoraFS moderation commitments and PoP \
                  bindings, multisig terminal-execution and approval-outcome keys, fee-sponsor \
                  allocations, reward exposure archives and journals",
        rule: StoreRule::RefuseUnlessEmpty,
        basis: RuleBasis::Open,
        reason: "reported to hash account bytes and unconfirmed (9.3.4, open item 16); \
                 refused until each is re-read and given a rule",
    },
];

/// The import's verdict over [`NON_CARRIED_STORES`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreVerdict {
    /// Non-empty stores that refuse adoption, including stores whose proposed
    /// deletion the owner has not authorized.
    pub refused: Vec<&'static str>,
    /// Non-empty stores that adoption waits on.
    pub waiting: Vec<&'static str>,
    /// Stores whose rows the import deletes.
    pub deleted: Vec<&'static str>,
}

impl StoreVerdict {
    /// Whether the import may proceed: nothing refuses and nothing is waited on.
    #[must_use]
    pub fn proceeds(&self) -> bool {
        self.refused.is_empty() && self.waiting.is_empty()
    }
}

/// The verdict at `H`, given which stores of [`NON_CARRIED_STORES`] hold rows
/// and which deletions the owner has authorized. A store that is not in State
/// never holds rows; an open rule refuses. A store whose rows the import would
/// delete is deleted only when its rule is stated or the owner has authorized
/// the deletion (`deletion_authorized`); otherwise it refuses, because a
/// proposed deletion is still an owner decision (retained `Oracle/` rows: open
/// item 16).
#[must_use]
pub fn store_verdict(
    holds_rows: impl Fn(&NonCarriedStore) -> bool,
    deletion_authorized: impl Fn(&NonCarriedStore) -> bool,
) -> StoreVerdict {
    let mut verdict = StoreVerdict::default();
    for store in NON_CARRIED_STORES {
        if store.rule == StoreRule::NotInState || !holds_rows(store) {
            continue;
        }
        match store.rule {
            StoreRule::RefuseUnlessEmpty => verdict.refused.push(store.store),
            StoreRule::WaitUntilEmpty => verdict.waiting.push(store.store),
            StoreRule::DeleteAtImport
                if store.basis == RuleBasis::Stated || deletion_authorized(store) =>
            {
                verdict.deleted.push(store.store);
            }
            StoreRule::DeleteAtImport => verdict.refused.push(store.store),
            StoreRule::NotInState => {}
        }
    }
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_of(store: &str) -> (StoreRule, RuleBasis) {
        let entry = NON_CARRIED_STORES
            .iter()
            .find(|entry| entry.store == store)
            .unwrap_or_else(|| panic!("{store} is listed"));
        (entry.rule, entry.basis)
    }

    #[test]
    fn review_findings_f2_to_f4_have_the_spec_rules() {
        // F2: any lease at H blocks adoption under today's load validation;
        // a remedy is open item 16.
        assert_eq!(
            rule_of("vpn_leases"),
            (StoreRule::RefuseUnlessEmpty, RuleBasis::Stated)
        );
        // F3: retained reference observations are deleted (proposed); open
        // windows drain first.
        assert_eq!(
            rule_of("smart_contract_state Oracle/ rows"),
            (StoreRule::DeleteAtImport, RuleBasis::Proposed)
        );
        assert_eq!(
            rule_of("oracle_observations"),
            (StoreRule::WaitUntilEmpty, RuleBasis::Stated)
        );
        // F4: alias attestations and stream tickets are not in State.
        assert_eq!(
            rule_of("AliasStorage"),
            (StoreRule::NotInState, RuleBasis::Stated)
        );
        assert_eq!(
            rule_of("streaming ticket routes"),
            (StoreRule::NotInState, RuleBasis::Stated)
        );
    }

    #[test]
    fn store_names_are_distinct_and_open_rules_never_drop_rows() {
        let mut names: Vec<_> = NON_CARRIED_STORES.iter().map(|entry| entry.store).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), NON_CARRIED_STORES.len());
        for entry in NON_CARRIED_STORES {
            if entry.basis == RuleBasis::Open {
                assert_ne!(entry.rule, StoreRule::DeleteAtImport, "{}", entry.store);
                assert_ne!(entry.rule, StoreRule::NotInState, "{}", entry.store);
            }
        }
    }

    #[test]
    fn the_verdict_refuses_waits_and_deletes_by_rule() {
        let empty = store_verdict(|_| false, |_| false);
        assert_eq!(empty, StoreVerdict::default());
        assert!(empty.proceeds());

        let all = store_verdict(|_| true, |_| true);
        assert!(all.refused.contains(&"vpn_leases"));
        assert!(all.refused.contains(&"kagemusha_wallet_ledger"));
        assert!(all.waiting.contains(&"oracle_observations"));
        assert_eq!(all.deleted, ["smart_contract_state Oracle/ rows"]);
        assert!(!all.refused.contains(&"AliasStorage"));
        assert!(!all.waiting.contains(&"streaming ticket routes"));
        assert!(!all.proceeds());
    }

    /// Review finding 8: open item 16 leaves the deletion of the retained
    /// oracle reference observations to the owner, so a checkpoint that holds
    /// them refuses until the owner authorizes it; then the rows are deleted
    /// and adoption proceeds.
    #[test]
    fn retained_oracle_rows_refuse_until_the_owner_authorizes_their_deletion() {
        const ORACLE: &str = "smart_contract_state Oracle/ rows";
        let held = |entry: &NonCarriedStore| entry.store == ORACLE;
        let unauthorized = store_verdict(held, |_| false);
        assert_eq!(unauthorized.refused, [ORACLE]);
        assert!(unauthorized.deleted.is_empty());
        assert!(!unauthorized.proceeds());
        // Authorizing another store's deletion does not authorize this one.
        let elsewhere = store_verdict(held, |entry| entry.store != ORACLE);
        assert_eq!(elsewhere, unauthorized);
        let authorized = store_verdict(held, |entry| entry.store == ORACLE);
        assert_eq!(authorized.deleted, [ORACLE]);
        assert!(authorized.refused.is_empty());
        assert!(authorized.proceeds());
        // Every deletion the spec only proposes needs the owner.
        for entry in NON_CARRIED_STORES {
            if entry.rule == StoreRule::DeleteAtImport && entry.basis != RuleBasis::Stated {
                let verdict = store_verdict(|other| other.store == entry.store, |_| false);
                assert_eq!(verdict.refused, [entry.store]);
            }
        }
    }
}
