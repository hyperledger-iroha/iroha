//! `iroha sccp deploy --network solana-mainnet` and its review.
//!
//! The program itself is uploaded and made final beforehand with Solana's own tools. This command
//! only opens a route of it: one transaction that creates the route account and its token.

use iroha::data_model::{
    bridge::SccpNetworkV1,
    prelude::Numeric,
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1},
        governance::{SccpGovernanceActionV1, SccpRegisterRouteActionV1},
    },
};
use iroha_sccp::v1::{
    amount::taira_units, committee::KEY_LEN, destination::init_until_ms_is_valid,
};
use iroha_sccp_rpc::solana::code_hash;
use iroha_sccp_wallet::{flow::SccpFlowActionV1 as Action, pure::solana::transaction::SolanaKeyV1};

use super::{super::DeployArgs, *};
use crate::RunContext;

/// Longest program file that is read.
const MAX_PROGRAM_BYTES: u64 = 10 * 1024 * 1024;

/// The supply cap of a route. Solana's token program counts in `u64`.
fn supply_cap(text: &str) -> Result<u64> {
    let supply: Numeric = text
        .parse()
        .map_err(|_| eyre!("max supply `{text}` is not a decimal amount"))?;
    let units = taira_units(&supply).map_err(|error| eyre!("max supply: {error}"))?;
    u64::try_from(units).map_err(|_| eyre!("a Solana supply cap must be below 2^64 units"))
}

/// The code hash of a program file that the caller built from `contracts/solana/sccp`.
pub(in crate::sccp) fn built_code_hash(path: Option<&std::path::Path>) -> Result<[u8; 32]> {
    use std::io::Read as _;
    let path = path.ok_or_else(|| {
        eyre!("Solana needs `--solana-program-file`, your own build of contracts/solana/sccp")
    })?;
    let mut code = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_PROGRAM_BYTES + 1)
        .read_to_end(&mut code)?;
    ensure!(
        code.starts_with(b"\x7fELF") && code.len() as u64 <= MAX_PROGRAM_BYTES,
        "{} is no Solana program",
        path.display()
    );
    Ok(code_hash(&code))
}

/// Require that `program` runs exactly the code with this hash and that nobody can replace it.
pub(in crate::sccp) fn require_final_program(
    client: &SolanaClient,
    program: &[u8; 32],
    expected: [u8; 32],
) -> Result<()> {
    let code = client
        .final_program(program)?
        .ok_or_else(|| eyre!("there is no program at {}", address::encode(program)))??;
    ensure!(
        code == expected,
        "the program at {} runs other code than your build",
        address::encode(program)
    );
    Ok(())
}

/// What a route that nobody used yet must hold. Its address commits to the parameters, so a
/// difference in them already gives another address.
pub(in crate::sccp) fn require_pristine(
    route: &SolanaRouteV1,
    params: &[u8; iroha_sccp::solana::route::PARAMS_LEN],
    supply: u64,
) -> Result<()> {
    ensure!(
        route.params == *params,
        "the route has other parameters than the proposal"
    );
    ensure!(
        !route.parliament_paused
            && route.fast_pause_until_ms == 0
            && route.control_nonce == 0
            && !route.committee.equivocated,
        "the route was paused, controlled or latched already"
    );
    ensure!(supply == 0, "the route's token has a supply already");
    Ok(())
}

/// Units of the token that exist.
fn minted(client: &SolanaClient, mint: &[u8; 32]) -> Result<u64> {
    let account = client
        .account(mint)?
        .filter(|account| account.owner == addresses::TOKEN_PROGRAM)
        .ok_or_else(|| eyre!("the route has no token"))?;
    // Mint accounts hold the authority (4 + 32 bytes) before the supply.
    account
        .data
        .get(36..44)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| eyre!("the token account of the route is malformed"))
}

/// Open the route that the arguments and the authenticated pin describe, and print its
/// `RegisterRoute` action.
pub(in crate::sccp) fn run<C: RunContext>(context: &mut C, args: &DeployArgs) -> Result<()> {
    use super::super::deployment::{open_flow, require_retained_pin, retained_pin};
    const NETWORK: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;
    let program = parse_address(
        args.solana_program
            .as_deref()
            .ok_or_else(|| eyre!("Solana deployments need `--solana-program`"))?,
    )?;
    let program_hash = built_code_hash(args.solana_program_file.as_deref())?;
    let cap = supply_cap(&args.max_supply)?;
    let flow = open_flow(
        context,
        args,
        NETWORK,
        u128::from(cap),
        &[program, program_hash],
    )?;
    let retained = retained_pin(&flow)?;
    let client = super::super::blocking(context)?;
    let original = origin::authenticate(
        context,
        &client,
        &args.origin,
        retained.map(|pin| pin.generation).or(args.generation),
    )?;
    ensure!(
        retained.is_none_or(|pin| pin == original.pin),
        "original deployment pin changed"
    );
    let params = address::route_params(
        &original.network,
        &original.instance,
        args.revision,
        cap,
        &original.pin,
    );
    let route = address::route(&program, &params).ok_or(SolanaError::NoAddress)?;
    let deployment = SccpSolanaDeploymentV1 {
        program,
        route,
        program_hash,
    };
    let destination = SolanaDestination::connect(
        &context.sccp_config()?,
        &args.rpc_url,
        &deployment,
        DestinationV1 {
            network: NETWORK,
            route_revision: args.revision,
            destination_word: route,
        },
    )?;
    let recovering = flows::recover_solana(context, (&flow, Action::Deploy), &destination, || {
        require_final_program(destination.client(), &program, program_hash)
    })?;
    if !recovering {
        require_final_program(destination.client(), &program, program_hash)?;
        let now_ms = destination.client().clock_seconds()?.saturating_mul(1_000);
        ensure!(
            init_until_ms_is_valid(now_ms, original.pin.until_ms),
            "the authenticated pin is outside the current initialization window"
        );
        let key = SolanaKeyV1::load(&args.key_file)?;
        let call = open_call(&destination, &key, &params, &original.keys)?;
        let items = vec![flows::evidence("deployment.committee_pin", &original.pin)?];
        flows::solana(
            context,
            (&flow, Action::Deploy),
            &destination,
            &key,
            &call,
            items,
        )?;
    }
    context.println(format!("route {}", address::encode(&route)))?;
    if !matches!(
        destination.seen(&SolanaEffect::Opened { route })?,
        Seen::Applied(_)
    ) {
        return Ok(());
    }
    if flow.latest(Action::Deploy)?.is_some() {
        require_retained_pin(&flow, &original.pin)?;
    }
    context.print_data(&vec![SccpGovernanceActionV1::RegisterRoute(
        SccpRegisterRouteActionV1 {
            network: NETWORK,
            revision: args.revision,
            deployment: SccpDeploymentV1::Solana(deployment),
            max_wrapped_supply: u128::from(cap),
            initial_committee: original.pin,
        },
    )])
}

fn open_call(
    destination: &SolanaDestination,
    key: &SolanaKeyV1,
    params: &[u8; iroha_sccp::solana::route::PARAMS_LEN],
    keys: &[[u8; KEY_LEN]],
) -> Result<Call> {
    Ok(Call {
        instruction: destination
            .deployment
            .init(key.public_key(), params, keys)?,
        effect: SolanaEffect::Opened {
            route: destination.deployment.route(),
        },
    })
}

/// Review a proposed or registered route: its program, its parameters, its untouched state and its
/// committee. Returns the committee and the header ids at `heights` for the native comparison.
pub(in crate::sccp) fn review(
    config: &SccpClientConfig,
    rpc_url: &str,
    program_file: Option<&std::path::Path>,
    original: &origin::AuthenticatedOrigin,
    registration: &SccpRegisterRouteActionV1,
    heights: &[u64],
) -> Result<monitor::Observation> {
    let SccpDeploymentV1::Solana(deployment) = registration.deployment else {
        return Err(eyre!("not Solana"));
    };
    let cap = u64::try_from(registration.max_wrapped_supply)
        .map_err(|_| eyre!("the supply cap exceeds Solana's token program"))?;
    let pin: &SccpCommitteePinV1 = &registration.initial_committee;
    let params = address::route_params(
        &original.network,
        &original.instance,
        registration.revision,
        cap,
        pin,
    );
    ensure!(
        address::route(&deployment.program, &params) == Some(deployment.route),
        "the proposed route address does not follow from the program and the parameters"
    );
    ensure!(
        built_code_hash(program_file)? == deployment.program_hash,
        "the proposed program hash differs from your build"
    );
    let destination = SolanaDestination::connect(
        config,
        rpc_url,
        &deployment,
        DestinationV1 {
            network: registration.network,
            route_revision: registration.revision,
            destination_word: deployment.route,
        },
    )?;
    let client = destination.client();
    require_final_program(client, &deployment.program, deployment.program_hash)?;
    let route = destination.observe([])?.route;
    require_pristine(&route, &params, minted(client, &route.mint)?)?;
    let mut observed = destination.monitor_observe(Some(pin.generation))?;
    for &height in heights {
        let (id, _) = destination
            .checkpoint(height)?
            .ok_or_else(|| eyre!("requested checkpoint is not stored"))?;
        observed.checkpoints.insert(height, id);
    }
    Ok(observed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_supply_cap_fits_the_token_program() {
        assert_eq!(supply_cap("10").unwrap(), 10_000_000_000);
        assert_eq!(supply_cap("18446744073.709551615").unwrap(), u64::MAX);
        for wrong in ["18446744073.709551616", "0", "-1", "0.0000000001", "x"] {
            assert!(supply_cap(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_program_file_is_an_elf_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("program.so");
        std::fs::write(&path, b"\x7fELF code\0\0").unwrap();
        assert_eq!(
            built_code_hash(Some(&path)).unwrap(),
            code_hash(b"\x7fELF code")
        );
        std::fs::write(&path, b"code").unwrap();
        assert!(built_code_hash(Some(&path)).is_err());
        assert!(built_code_hash(None).is_err());
    }
}
