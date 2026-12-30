//! Original generated-local intent and fresh native discovery; no readiness or activation owner.

use super::*;
use crate::{
    localnet::{LocalnetServiceProfile, service_authorities::StreamTokenAuthorityRole},
    managed::{
        PreparedLocalnet,
        native_operation::{
            ManagedTransactionFinality, invalid, now_ms, read_selected_peers, require_deadline,
        },
        service_authority::{NetworkPurpose, ServiceAuthority},
        service_policies::GeneratedProviderPolicies,
        stream_token_custody::{
            DiscoveryCustody, ManagedStreamTokenCustody, RetainedCustodyEnrollment,
        },
    },
};
use iroha_data_model::sorafs::{
    capacity::ProviderId,
    provider_admission::discovery::account_read::VerifiedAccountReadProviderV1,
    stream_token_custody::proof::StreamTokenCustodyProofV1,
};
use iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock;
use iroha_storage_client::musubi_archive_fetch::GeneratedLocalProviderTransportV1;

pub(super) fn prepare(
    prepared: &PreparedLocalnet,
    deadline: Instant,
) -> Result<Option<(Config, PreparedMusubiArchiveFetchConfigV1)>> {
    require_deadline(deadline)?;
    if prepared.context.dataspace_id != 0
        || prepared.service_profile != LocalnetServiceProfile::StreamTokenAuthorities
    {
        return Ok(None);
    }
    let authority = ServiceAuthority::open_network(prepared, NetworkPurpose::BuildRegistry)?;
    let plans = authority.provider_plans()?;
    let config = authority.config.clone();
    let mut originals = Vec::with_capacity(3);
    for (slot, plan) in plans.iter().enumerate() {
        let inventory = authority.provider_inventory(plan.provider_id())?;
        if plan.network_id() != config.network_id
            || usize::from(plan.slot()) != slot
            || plan.peer_index() != slot
            || plan.reserve_terms().provider_account
                != inventory
                    .authority(StreamTokenAuthorityRole::IssuerOperator)?
                    .account
        {
            return Err(invalid("generated build registry original scope differs"));
        }
        originals.push(
            GeneratedLocalProviderTransportV1::select(
                plan.network_id(),
                config.chain.as_str(),
                plan.provider_id(),
                &plan.reserve_terms().provider_account,
                plan.admission_material(),
            )
            .map_err(|_| invalid("invalid original generated provider transport"))?,
        );
    }
    let originals = originals
        .try_into()
        .map_err(|_| invalid("generated transport count differs"))?;
    // This closure is retained by the prepared configuration and every client built from it.
    // The original operation.lock therefore cannot be released between discovery and use.
    let owner = Mutex::new(authority);
    let transport = PreparedMusubiArchiveFetchConfigV1::from_generated_local_build_registry(
        config.clone(),
        Arc::new(move |provider| {
            check_deadline(deadline)?;
            let mut owner = owner.try_lock().map_err(|error| match error {
                std::sync::TryLockError::WouldBlock => MusubiArchiveDiscoveryErrorV1::Unavailable,
                std::sync::TryLockError::Poisoned(_) => MusubiArchiveDiscoveryErrorV1::Rejected,
            })?;
            discover(&mut owner, provider, deadline).map(|(current, _)| current)
        }),
        originals,
        DISCOVERY_FRESHNESS,
        deadline,
    )
    .map_err(|_| invalid("cannot prepare generated build registry"))?;
    require_deadline(deadline)?;
    Ok(Some((config, transport)))
}

/// Timing from actual current native discovery, not an activation or signing capability.
/// Only the existing verifier below constructs this observation.
#[derive(Clone, Copy)]
pub(in crate::managed) struct GeneratedServiceObservation {
    original_slot: usize,
    certified_cut: (u64, iroha_crypto::Hash),
    valid_until_unix_ms: u64,
    advert_interval: (u64, u64),
}
impl GeneratedServiceObservation {
    pub(in crate::managed) fn valid_until_unix_ms(&self) -> u64 {
        self.valid_until_unix_ms
    }
    pub(in crate::managed) fn advert_interval(&self) -> (u64, u64) {
        self.advert_interval
    }
}

/// Read-only startup postcondition, reusing exactly the cold registry's native verifier.
/// The minimum is only a rejection bound; it cannot create authenticated state.
fn observe_generated_service(
    prepared: &PreparedLocalnet,
    provider: ProviderId,
    enrollment: &RetainedCustodyEnrollment,
    required: ManagedTransactionFinality,
    deadline: Instant,
) -> Result<GeneratedServiceObservation> {
    let request = ServiceRead {
        provider,
        enrollment,
        required,
    };
    request.validate(prepared, deadline)?;
    let parent = crate::managed::service_bootstrap::ManagedServiceBootstrap::open(prepared)?;
    let policies = parent.selected_policies()?;
    drop(parent);
    let policies = policies.provider(provider)?;
    request.require_policy(policies)?;
    let mut owner = ServiceAuthority::open_network(prepared, NetworkPurpose::ServiceObservation)?;
    let (current, block) = discover(&mut owner, provider, deadline)
        .map_err(|_| invalid("fresh native generated provider discovery is unavailable"))?;
    request
        .verify_custody(
            &open_observation_custody(&owner, provider)?,
            policies,
            &block,
            deadline,
        )?
        .ok_or_else(|| invalid("current generated provider custody is unavailable"))?;
    request.bind(&owner, policies, current, &block, deadline)
}

#[derive(Clone, Copy)]
pub(in crate::managed) struct ServiceRead<'a> {
    pub(in crate::managed) provider: ProviderId,
    pub(in crate::managed) enrollment: &'a RetainedCustodyEnrollment,
    pub(in crate::managed) required: ManagedTransactionFinality,
}

impl ServiceRead<'_> {
    fn validate(&self, prepared: &PreparedLocalnet, deadline: Instant) -> Result<()> {
        require_deadline(deadline)?;
        if self.required.height < self.enrollment.finalized().height
            || (self.required.height == self.enrollment.finalized().height
                && &self.required != self.enrollment.finalized())
            || self.required.height == 0
            || *self.required.block_hash.as_ref() == [0; 32]
            || prepared.context.dataspace_id != 0
            || prepared.service_profile != LocalnetServiceProfile::StreamTokenAuthorities
        {
            return Err(invalid("generated activation discovery scope differs"));
        }
        Ok(())
    }

    fn require_policy(&self, policies: &GeneratedProviderPolicies) -> Result<()> {
        if self.enrollment.statement().binding != policies.custody.binding {
            return Err(invalid(
                "selected enrollment differs from original custody policy",
            ));
        }
        Ok(())
    }

    fn verify_custody(
        self,
        custody: &ManagedStreamTokenCustody,
        policies: &GeneratedProviderPolicies,
        block: &VerifiedSumeragiBlock,
        deadline: Instant,
    ) -> Result<Option<()>> {
        // Only the custody owner qualifies the retained enrollment at the certified Global cut.
        custody.verify_current_enrollment_at(
            self.enrollment,
            &policies.custody,
            self.required.height,
            *self.required.block_hash.as_ref(),
            block,
            deadline,
        )
    }

    fn read_discovery_and_custody(
        self,
        owner: &ServiceAuthority,
        custody: &DiscoveryCustody<'_>,
        block: &VerifiedSumeragiBlock,
        deadline: Instant,
    ) -> Result<Option<VerifiedAccountReadProviderV1>> {
        custody.verify_enrollment(
            self.enrollment,
            crate::managed::stream_token_custody::EnrollmentFloor {
                height: self.required.height,
                block_hash: *self.required.block_hash.as_ref(),
            },
            block,
            deadline,
            || {
                read_discovery_at(owner, self.provider, block, deadline).map_err(|_| {
                    invalid("fresh native generated provider discovery is unavailable")
                })
            },
        )
    }

    fn bind(
        self,
        owner: &ServiceAuthority,
        policies: &GeneratedProviderPolicies,
        current: VerifiedAccountReadProviderV1,
        block: &VerifiedSumeragiBlock,
        deadline: Instant,
    ) -> Result<GeneratedServiceObservation> {
        let Self {
            provider,
            enrollment,
            required,
        } = self;
        if current.discovery().height() < required.height
            || current.token_public_key() != &policies.custody.binding.public_key
            || u64::from(current.token_key_revision()) != policies.custody.binding.key_revision
            || current.enrollment_expires_at_unix_ms() != enrollment.statement().expires_at_unix_ms
        {
            return Err(invalid(
                "current native provider signer differs from original activation",
            ));
        }
        let (original_slot, plan) = owner
            .provider_plans()?
            .iter()
            .enumerate()
            .find(|(_, plan)| plan.provider_id() == provider)
            .ok_or_else(|| invalid("original generated provider plan is absent"))?;
        GeneratedLocalProviderTransportV1::select(
            plan.network_id(),
            owner.config.chain.as_str(),
            plan.provider_id(),
            &plan.reserve_terms().provider_account,
            plan.admission_material(),
        )
        .and_then(|original| original.authenticate_current(&current))
        .map_err(|_| {
            invalid("current native provider differs from original generated transport")
        })?;
        let valid_until = current
            .enrollment_expires_at_unix_ms()
            .min(policies.custody.active_until_unix_ms)
            .min(policies.gateway.valid_until_unix_ms)
            .min(
                current
                    .discovery()
                    .admission()
                    .envelope()
                    .retention_epoch
                    .checked_mul(1_000)
                    .ok_or_else(|| invalid("provider admission interval overflow"))?,
            )
            .min(
                current
                    .discovery()
                    .advert()
                    .expires_at
                    .checked_mul(1_000)
                    .ok_or_else(|| invalid("provider advertisement interval overflow"))?,
            );
        owner.validate_profile()?;
        require_deadline(deadline)?;
        if now_ms()? >= valid_until {
            return Err(invalid("native generated provider observation expired"));
        }
        Ok(GeneratedServiceObservation {
            original_slot,
            certified_cut: (block.height(), block.context_id()),
            valid_until_unix_ms: valid_until,
            advert_interval: (
                current
                    .discovery()
                    .advert()
                    .issued_at
                    .checked_mul(1_000)
                    .ok_or_else(|| invalid("provider advertisement interval overflow"))?,
                current
                    .discovery()
                    .advert()
                    .expires_at
                    .checked_mul(1_000)
                    .ok_or_else(|| invalid("provider advertisement interval overflow"))?,
            ),
        })
    }
}

fn open_observation_custody(
    owner: &ServiceAuthority,
    provider: ProviderId,
) -> Result<ManagedStreamTokenCustody> {
    ManagedStreamTokenCustody::open_existing_from_original(owner, provider, None)?
        .ok_or_else(|| invalid("original provider custody is absent"))
}

/// Start one freshness interval after original policy and cursor preparation. The
/// enclosing operation deadline still covers preparation, every retry and final checks.
fn measure_discovery<T>(
    deadline: Instant,
    read: impl FnOnce() -> Result<T>,
) -> Result<(T, Instant, u64)> {
    require_deadline(deadline)?;
    let observed_at = Instant::now();
    let observed_utc = now_ms()?;
    let rows = read()?;
    require_deadline(deadline)?;
    Ok((rows, observed_at, observed_utc))
}

/// The original three storage seats read the same freshly authenticated Global block. Each
/// worker still verifies the complete provider row and signer custody independently. The
/// network journal has one owner, and all workers join before its final source check.
pub(in crate::managed) fn observe_generated_service_set(
    prepared: &PreparedLocalnet,
    renderer: Option<&crate::managed::generated_service_runtime::GeneratedServiceRuntime>,
    requests: [ServiceRead<'_>; 3],
    deadline: Instant,
) -> Result<([GeneratedServiceObservation; 3], Instant, u64)> {
    for request in &requests {
        request.validate(prepared, deadline)?;
    }
    let [first, second, third] = requests.map(|request| request.provider);
    if first == second || first == third || second == third {
        return Err(invalid(
            "generated observation repeated an original provider",
        ));
    }
    if norito::core::decode_limits_active() {
        // Keep each original finality acquisition and its codec charges in the caller.
        // Even separately checked witnesses must name one identical certified decision.
        let read = |request: ServiceRead<'_>| {
            observe_generated_service(
                prepared,
                request.provider,
                request.enrollment,
                request.required,
                deadline,
            )
        };
        let [first, second, third] = requests;
        return measure_discovery(deadline, || {
            let rows = [read(first)?, read(second)?, read(third)?];
            if rows.map(|row| row.original_slot) != [0, 1, 2] {
                return Err(invalid("generated observation provider order differs"));
            }
            consistent_cuts(rows.map(|observation| observation.certified_cut))?;
            Ok(rows)
        });
    }
    let policies = match renderer {
        Some(renderer) => renderer.selected_observation_policies(prepared)?,
        None => crate::managed::service_bootstrap::ManagedServiceBootstrap::open(prepared)?
            .selected_policies()?,
    };
    for (request, original) in requests.iter().zip(&policies.providers) {
        if request.provider != original.provider_id {
            return Err(invalid("generated observation provider order differs"));
        }
        request.require_policy(original)?;
    }
    let mut owner = match renderer {
        Some(renderer) => renderer.open_observation(prepared)?,
        None => ServiceAuthority::open_network(prepared, NetworkPurpose::ServiceObservation)?,
    };
    let result = measure_discovery(deadline, || {
        read_current_service_rows(
            &mut owner,
            deadline,
            |owner| {
                // Validate the common network profile once per round and open all three original
                // custody locks before choosing the live height. Successful rows recheck the profile
                // and their independent custody owners before the final joined revalidation.
                owner.validate_profile()?;
                crate::managed::provider_round::run(
                    [0, 1, 2],
                    true,
                    |slot| {
                        let provider = requests[slot].provider;
                        owner.provider_inventory(provider)?;
                        let custody = open_observation_custody(owner, provider)?
                            .prepare_discovery(&policies.providers[slot].custody, deadline)?;
                        Ok((slot, custody))
                    },
                    || invalid("generated provider custody worker failed"),
                )
            },
            |owner| {
                discovery_cut(owner, deadline).map_err(|_| {
                    invalid("fresh native generated provider discovery is unavailable")
                })
            },
            |owner, block, custody| {
                let read = |(slot, custody): (usize, DiscoveryCustody<'_>)| {
                    let request = requests[slot];
                    let policies = &policies.providers[slot];
                    let current =
                        request.read_discovery_and_custody(owner, &custody, block, deadline)?;
                    current
                        .map(|value| request.bind(owner, policies, value, block, deadline))
                        .transpose()
                };
                crate::managed::provider_round::run(custody, true, read, || {
                    invalid("generated provider proof worker failed")
                })
            },
        )
    });
    owner.validate_profile()?;
    require_deadline(deadline)?;
    result
}

// Each fresh quorum may select the same decision while a validator catches up or a
// snapshot becomes available. Discard all partial rows before retrying that decision.
fn read_current_service_rows<T, C>(
    owner: &mut ServiceAuthority,
    deadline: Instant,
    mut prepare_custody: impl FnMut(&ServiceAuthority) -> Result<C>,
    mut cut: impl FnMut(&mut ServiceAuthority) -> Result<VerifiedSumeragiBlock>,
    mut read: impl FnMut(&ServiceAuthority, &VerifiedSumeragiBlock, C) -> Result<[Option<T>; 3]>,
) -> Result<[T; 3]> {
    use std::io::Write as _;

    const MAX_ROUNDS: usize = 4;
    let mut previous = None;
    for _ in 0..MAX_ROUNDS {
        require_deadline(deadline)?;
        let custody_started = Instant::now();
        let custody = prepare_custody(owner)?;
        require_deadline(deadline)?;
        let started = Instant::now();
        let block = cut(owner)?;
        let height = block.height();
        let decision = (height, block.header().hash(), block.context_id());
        if let Some((last_height, _, _)) = previous
            && (height < last_height || (height == last_height && Some(decision) != previous))
        {
            break;
        }
        require_deadline(deadline)?;
        let rows_started = Instant::now();
        let rows = read(owner, &block, custody)?;
        require_deadline(deadline)?;
        if let [Some(a), Some(b), Some(c)] = rows {
            return Ok([a, b, c]);
        }
        let _ = writeln!(
            std::io::stderr().lock(),
            "generated discovery current rows unavailable height={} cut_ms={} rows_ms={} custody_ms={}",
            height,
            rows_started.duration_since(started).as_millis(),
            rows_started.elapsed().as_millis(),
            started.duration_since(custody_started).as_millis(),
        );
        previous = Some(decision);
    }
    Err(invalid(
        "fresh native generated provider discovery is unavailable",
    ))
}

fn consistent_cuts(cuts: [(u64, iroha_crypto::Hash); 3]) -> Result<()> {
    if cuts[1..].iter().any(|cut| *cut != cuts[0]) {
        return Err(invalid(
            "generated observations name different certified blocks",
        ));
    }
    Ok(())
}

fn discover(
    owner: &mut ServiceAuthority,
    provider: ProviderId,
    deadline: Instant,
) -> std::result::Result<
    (VerifiedAccountReadProviderV1, VerifiedSumeragiBlock),
    MusubiArchiveDiscoveryErrorV1,
> {
    check_deadline(deadline)?;
    owner
        .provider_inventory(provider)
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    owner
        .validate_profile()
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    let block = discovery_cut(owner, deadline)?;
    let (verified, _) = read_discovery_at(owner, provider, &block, deadline)?
        .ok_or(MusubiArchiveDiscoveryErrorV1::Unavailable)?;
    Ok((verified, block))
}

fn discovery_cut(
    owner: &mut ServiceAuthority,
    deadline: Instant,
) -> std::result::Result<VerifiedSumeragiBlock, MusubiArchiveDiscoveryErrorV1> {
    let finality = owner.observe_finality_with_source(deadline, |height, deadline| {
        owner
            .source(height, deadline)
            .map(|source| source.at_durable_tip())
    });
    check_deadline(deadline)?;
    let finality = finality.map_err(|_| MusubiArchiveDiscoveryErrorV1::Unavailable)?;
    let block = finality
        .0
        .verified_tip()
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    block
        .verify_global_scope(owner.config.network_id, owner.config.chain.as_str())
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    Ok(block)
}

fn read_discovery_at(
    owner: &ServiceAuthority,
    provider: ProviderId,
    block: &VerifiedSumeragiBlock,
    deadline: Instant,
) -> std::result::Result<
    Option<(VerifiedAccountReadProviderV1, StreamTokenCustodyProofV1)>,
    MusubiArchiveDiscoveryErrorV1,
> {
    check_deadline(deadline)?;
    let schema = iroha_core::state::State::native_world_schema_hashes_v1()
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Unavailable)?;
    let inventory = owner
        .provider_inventory(provider)
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    // Spread simultaneous proofs across their original validators. Each proof can still
    // fall back to every other selected validator at the same independently certified cut.
    let peers = owner
        .peers
        .iter()
        .cycle()
        .skip(usize::from(inventory.slot))
        .take(owner.peers.len());
    let mut only_current_unavailable = !owner.peers.is_empty();
    let result = read_selected_peers(peers, deadline, |client, selected_deadline| {
        let now = now_ms().inspect_err(|_| only_current_unavailable = false)?;
        client
            .with_request_deadline(selected_deadline)
            .get_account_read_provider_discovery_with_custody_originals(
                provider,
                schema.as_slice(),
                block,
                now,
            )
            .map_err(|error| {
                only_current_unavailable &= error
                    .downcast_ref::<iroha::client::ProviderDiscoveryUnavailable>()
                    .is_some();
                invalid("generated native provider discovery unavailable or invalid")
            })
    });
    check_deadline(deadline)?;
    let (verified, originals) = match result {
        Ok(verified) => verified,
        Err(_) if only_current_unavailable => return Ok(None),
        Err(_) => return Err(MusubiArchiveDiscoveryErrorV1::Unavailable),
    };
    let discovery = verified.discovery();
    if verified.chain_id() != owner.config.chain.as_str()
        || discovery.network_id() != owner.config.network_id
        || discovery.height() != block.height()
        || discovery.context_id() != block.context_id()
        || discovery.owner()
            != &inventory
                .authority(StreamTokenAuthorityRole::IssuerOperator)
                .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?
                .account
    {
        return Err(MusubiArchiveDiscoveryErrorV1::Rejected);
    }
    owner
        .validate_profile()
        .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)?;
    check_deadline(deadline)?;
    Ok(Some((verified, originals)))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod activation_tests;

#[cfg(test)]
mod readback_origin_tests;
