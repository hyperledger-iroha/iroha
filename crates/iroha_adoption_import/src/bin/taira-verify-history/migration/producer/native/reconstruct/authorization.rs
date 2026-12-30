use super::*;

fn source_addresses(world: &Parts<'_>, authority: &PublicKey) -> Checked<BTreeMap<String, String>> {
    use iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY;
    let _network = super::super::ChainDiscriminantGuard::enter(super::super::TAIRA_DISCRIMINANT);
    let seed = authority.to_string().into_bytes();
    let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    account_projection(world, &escrow, authority).map(|(_, addresses)| addresses)
}

/// Recompute the signed source and native callbacks before requesting any
/// author action. Do not trust an address map or an unsigned replacement
/// supplied by the party collecting endorsements.
pub(in crate::migration) fn author_review(
    source: &str,
    approvals: Option<&str>,
    target: Option<&Parts<'_>>,
    authority: &PublicKey,
) -> Checked<String> {
    let state = parts(source)?;
    let world = parts(state.get("world").ok_or(1340u32)?)?;
    let addresses = source_addresses(&world, authority)?;
    let expected = hex::decode("b605b1bd670e72fdefc1e6747db073d2031533dbdc571f86da52e7e107367540")
        .map_err(|_| 1340u32)?
        .try_into()
        .map_err(|_| 1340u32)?;
    use super::super::contracts::custody;
    if let Some(target) = target {
        return custody::verify_author_target(
            world.get("contract_code").ok_or(1270u32)?,
            world.get("contract_manifests").ok_or(1270u32)?,
            world.get("contract_instances").ok_or(1270u32)?,
            &addresses,
            expected,
            approvals.ok_or(1341u32)?,
            [
                target.get("contract_code").ok_or(1341u32)?,
                target.get("contract_manifests").ok_or(1341u32)?,
                target.get("contract_instances").ok_or(1341u32)?,
            ],
        );
    }
    custody::authors(
        world.get("contract_code").ok_or(1270u32)?,
        world.get("contract_manifests").ok_or(1270u32)?,
        world.get("contract_instances").ok_or(1270u32)?,
        &addresses,
        expected,
        approvals,
    )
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
    authority: &PublicKey,
) -> Checked<String> {
    #[derive(norito::derive::JsonSerialize)]
    struct Report {
        height: u64,
        proposed_height: u64,
        source_sha256: String,
        proposed_change_sha256: String,
        journal_sha256: String,
        author_requests_sha256: String,
        reserved_ids: usize,
        originals: usize,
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
    let tip = parts(state.get("native_execution_tip").ok_or(1357u32)?)?;
    let current = parts(tip.get("blocks").ok_or(1357u32)?)?;
    let time = json::from_str::<u64>(current.get("creation_time_ms").ok_or(1357u32)?)
        .map_err(|_| 1357u32)?;
    let addresses = source_addresses(&world, authority)?;
    let (storage, evidence) = super::super::asset_state::custody(
        world.get("smart_contract_state").ok_or(1358u32)?,
        &addresses,
        height,
        time,
        snapshot,
    )?;
    super::super::asset_state::verify_reservations(&storage)?;
    evidence.recheck()?;
    let requests = author_review(source, None, None, authority)?;
    let originals = parts(&requests)?.len();
    if originals != 13 {
        return Err(1359);
    }
    let report = Report {
        height,
        proposed_height: draft.effective_height,
        source_sha256: hex::encode(snapshot),
        proposed_change_sha256,
        journal_sha256: hex::encode(hash(retained.as_bytes())),
        author_requests_sha256: hex::encode(hash(requests.as_bytes())),
        reserved_ids: evidence.reservation_count(),
        originals,
        executable: false,
        authorized: false,
    };
    json::to_json_bounded(&report, 4096).map_err(|_| 1359)
}
