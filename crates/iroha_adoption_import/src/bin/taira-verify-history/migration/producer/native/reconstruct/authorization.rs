use super::*;

/// What the authenticated accounts of a source World determine.
pub(in crate::migration) struct Accounts {
    /// New identifier of every known account, by its old spelling.
    pub(in crate::migration) addresses: BTreeMap<String, String>,
    /// The contract lifecycle table under the new identifiers.
    pub(super) bindings: String,
}

/// Recompute the account map from the signed source. No caller can supply one.
pub(in crate::migration) fn source_accounts(world: &Parts<'_>) -> Checked<Accounts> {
    use iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY;
    let _network = super::super::ChainDiscriminantGuard::enter(super::super::TAIRA_DISCRIMINANT);
    let seed = super::super::genesis_escrow_seed().map_err(|_| 1340u32)?;
    let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    let (data, addresses) = account_projection(world, &escrow)?;
    let bindings = data
        .as_object()
        .and_then(|tables| tables.get("contract_subject_bindings"))
        .ok_or(1340u32)?;
    Ok(Accounts {
        bindings: both_images(bindings)?,
        addresses,
    })
}

/// A ratification request must reproduce the selection from the actual
/// five decisions and include every inactive publication of its parent.
pub(in crate::migration) fn runtime_draft(
    source: &str,
    height: u64,
    committee: &[iroha_crypto::PublicKey],
) -> Checked<(ChangeSetV1, String, String)> {
    let state = parts(source)?;
    let original = parts(state.get("world").ok_or(1286u32)?)?;
    let retained = super::super::runtime::historical::retained_journal(
        original.get("runtime_change_sets").ok_or(1286u32)?,
        original.get("runtime_selection").ok_or(1286u32)?,
        height,
        committee,
    )?;
    let (projection, draft) = projected_runtime(&original, height)?;
    super::super::runtime::boundary::review(&retained, &draft, height)?;
    Ok((draft, projection.root, projection.definitions))
}

/// Review just the affected stores in the exact retained donor. No published
/// State or signatures leave this process. The caller has already matched
/// both the entire source and the independently replayed public source cut.
pub(in crate::migration) fn review_cut(
    source: &str,
    height: u64,
    committee: &[iroha_crypto::PublicKey],
    snapshot: [u8; 32],
) -> Checked<String> {
    #[derive(norito::derive::JsonSerialize)]
    struct Report {
        height: u64,
        proposed_height: u64,
        source_sha256: String,
        proposed_change_sha256: String,
        journal_sha256: String,
        contracts: carry::Summary,
        reserved_ids: usize,
        executable: bool,
        authorized: bool,
    }
    let _network = super::super::ChainDiscriminantGuard::enter(super::super::TAIRA_DISCRIMINANT);
    let state = parts(source)?;
    let world = parts(state.get("world").ok_or(1355u32)?)?;
    let retained = super::super::runtime::historical::retained_journal(
        world.get("runtime_change_sets").ok_or(1356u32)?,
        world.get("runtime_selection").ok_or(1356u32)?,
        height,
        committee,
    )?;
    let (_, draft) = projected_runtime(&world, height)?;
    let proposed_change_sha256 =
        super::super::runtime::boundary::review(&retained, &draft, height)?;
    let accounts = source_accounts(&world)?;
    let (storage, evidence, _) = super::super::asset_state::custody(
        world.get("smart_contract_state").ok_or(1358u32)?,
        &accounts.addresses,
        &super::super::asset_state::Sources::read(&world)?,
        height,
        source_time(&state)?,
        snapshot,
    )?;
    super::super::asset_state::verify_reservations(&storage)?;
    evidence.recheck()?;
    // Nobody has decided anything yet. Keep every program and refuse every call.
    let contracts = carry_contracts(&world, &accounts.bindings, &accounts.addresses, None)
        .map_err(|refusal| {
            eprintln!("contracts_refused={refusal}");
            refusal.code
        })?
        .summary;
    let report = Report {
        height,
        proposed_height: draft.effective_height,
        source_sha256: hex::encode(snapshot),
        proposed_change_sha256,
        journal_sha256: hex::encode(hash(retained.as_bytes())),
        contracts,
        reserved_ids: evidence.reservation_count(),
        executable: false,
        authorized: false,
    };
    json::to_json_bounded(&report, REPORT_LIMIT).map_err(|_| 1359)
}
