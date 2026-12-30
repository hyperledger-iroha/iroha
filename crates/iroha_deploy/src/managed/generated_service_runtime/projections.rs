//! Fresh original gateway projections and existing Bootstrap admission from the retained renderer.

use super::*;

impl GeneratedServiceRuntime {
    /// Only fresh catalog activation may overlap independent provider operations. Existing
    /// purposes, including empty prefixes, retain serial recovery. Under active codec limits
    /// even the scheduling census is omitted so the caller keeps its original decode recipe.
    pub(in crate::managed) fn fresh_catalog_round(&self) -> Result<bool> {
        if norito::core::decode_limits_active() {
            return Ok(false);
        }
        let parent = self.open_original_bootstrap(&self.authority.prepared)?;
        parent.gateway_catalog_purposes_absent()
    }

    /// Reopen the already-created Bootstrap purpose from this exact renderer generation.
    /// This grants no signing authority or current-state verdict; each child keeps its own
    /// fresh native lock and profile admission. Active decode limits and owned profiles
    /// retain the standalone full-capture path in the existing-only constructor.
    pub(in crate::managed) fn open_original_bootstrap(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<ManagedServiceBootstrap> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime bootstrap belongs to another prepared generation",
            ));
        }
        self.authority.validate_profile()?;
        let result = ManagedServiceBootstrap::open_existing_from_original(&self.authority);
        // Keep a successful child's native owner live while closing the renderer on every
        // ordinary result, including active/owned fallback and initial purpose absence.
        self.authority.validate_profile()?;
        result?.ok_or_else(|| invalid("original service bootstrap purpose is absent"))
    }

    /// Read the original bootstrap policy under its own purpose lock before native discovery.
    /// The outer renderer checks the immutable image on entry and on every ordinary exit.
    pub(in crate::managed) fn selected_observation_policies(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<GeneratedServicePolicies> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime bootstrap belongs to another prepared generation",
            ));
        }
        let Some(intent) = self.authority.original_intent_if_shared()? else {
            return self.open_original_bootstrap(prepared)?.selected_policies();
        };
        let result = (|| {
            let Some(read) = intent.runtime_read() else {
                return self.open_original_bootstrap(prepared)?.selected_policies();
            };
            let parent = ManagedServiceBootstrap::open_existing_in_runtime(&self.authority, &read);
            // Keep the renderer's original closing custody check before reading the child journal.
            self.authority.validate_profile_with_runtime(Some(&read))?;
            let parent =
                parent?.ok_or_else(|| invalid("original service bootstrap purpose is absent"))?;
            parent.selected_policies_in_runtime(&read)
        })();
        intent.finish()?;
        result
    }

    pub(in crate::managed) fn open_catalog_writer(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<crate::managed::gateway_compliance::ManagedGatewayCompliance> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "catalog writer belongs to another prepared generation",
            ));
        }
        crate::managed::gateway_compliance::ManagedGatewayCompliance::open_from_original(
            &self.authority,
            provider,
        )
    }

    pub(in crate::managed) fn open_provider_advert(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<crate::managed::ManagedProviderAdvertisement> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "advertisement publisher belongs to another prepared generation",
            ));
        }
        crate::managed::ManagedProviderAdvertisement::open_from_original(&self.authority, provider)
    }

    pub(in crate::managed) fn open_custody(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<ManagedStreamTokenCustody> {
        if prepared != &self.authority.prepared {
            return Err(invalid("custody belongs to another prepared generation"));
        }
        ManagedStreamTokenCustody::open_from_original(&self.authority, provider)
    }

    /// Reopen this provider's independent catalog scope from its renderer's immutable image.
    pub(in crate::managed) fn open_catalog_reader(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<crate::managed::gateway_compliance::ManagedGatewayCompliance> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "catalog reader belongs to another prepared generation",
            ));
        }
        crate::managed::gateway_compliance::ManagedGatewayCompliance::read_from_original(
            &self.authority,
            provider,
        )
    }

    /// Acquire the exclusive native finality cursor for this exact generated network.
    pub(in crate::managed) fn open_observation(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<ServiceAuthority> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "service observation belongs to another prepared generation",
            ));
        }
        ServiceAuthority::open_network_from_original(
            &self.authority,
            NetworkPurpose::ServiceObservation,
        )
    }

    pub(in crate::managed) fn original_provider_plan(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<Option<RetainedProviderServicePlan>> {
        // A retained renderer projects only its own exact prepared generation.
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime projection belongs to another prepared generation",
            ));
        }
        let Some(intent) = self.authority.original_intent_if_shared()? else {
            return prepared.provider_service_plan(provider);
        };
        let result = intent
            .provider_plan(provider)
            .map(Some)
            .map_err(|_| invalid("retained generated provider plan differs"));
        // A closing original-image/operation-lock failure supersedes every projection result.
        intent.finish()?;
        result
    }

    pub(in crate::managed) fn original_provider_plans(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<Option<[RetainedProviderServicePlan; 3]>> {
        if let Some(plans) = self.shared_provider_plans(prepared)? {
            return Ok(Some(plans));
        }
        prepared.provider_service_plans()
    }

    /// Project the three provider slots together only from an independently revalidated shared
    /// original. A standalone profile or an active decoder keeps its full per-provider recipe.
    pub(in crate::managed) fn shared_provider_plans(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<Option<[RetainedProviderServicePlan; 3]>> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime projection belongs to another prepared generation",
            ));
        }
        let Some(intent) = self.authority.original_intent_if_shared()? else {
            return Ok(None);
        };
        let result = intent.provider_plans().map(|plans| Some(plans.clone()));
        intent.finish()?;
        result
    }

    /// The owned gateway round alone uses this pair inside its full aggregate entry/exit.
    /// The first projection and intervening direct-child checks keep their original order.
    /// Both bounded template decodes and all operation-lock/scope observations remain real;
    /// only the second immutable image pair shares the enclosing aggregate observations.
    /// A persistent image change still fails the unconditional aggregate exit, including
    /// after an ordinary child error. Detection may move to that exit, and an intermediate
    /// changed-and-restored image can be unseen. This is not an atomic snapshot or authority.
    /// No intent, plan or cached validation verdict survives this call.
    pub(in crate::managed) fn validate_gateway_compliance_pair(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
        before_binding: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime projection belongs to another prepared generation",
            ));
        }
        let intent = self.authority.original_intent_if_shared()?;
        let plan = match &intent {
            Some(intent) => {
                let result = intent
                    .gateway_compliance_plan(provider)
                    .map_err(|_| invalid("retained generated compliance plan differs"));
                // Exactly the first projection's full finish, keeping the immutable borrow
                // local for the second projection. Exit refusal still wins its decode error.
                self.authority.validate_profile()?;
                result?
            }
            None => self
                .original_gateway_compliance_plan(prepared, provider)?
                .ok_or_else(|| invalid("generated gateway plan absent"))?,
        };
        before_binding()?;
        let shared = intent
            .as_ref()
            .filter(|_| !norito::core::decode_limits_active());
        #[cfg(test)]
        let shared = shared.filter(|_| !full_gateway_pair_for_test());
        let expected = match shared {
            Some(intent) => {
                // Preserve the second projection's exact native entry and ordinary-result
                // exit. Its mutable custody is never covered by the earlier image read.
                intent.validate_policy_custody()?;
                let result = intent
                    .gateway_compliance_plan(provider)
                    .map_err(|_| invalid("retained generated compliance plan differs"));
                intent.validate_policy_custody()?;
                result?
            }
            None => self
                .original_gateway_compliance_plan(prepared, provider)?
                .ok_or_else(|| invalid("original gateway plan absent"))?,
        };
        Self::require_gateway_binding(&expected, &plan)
    }

    pub(in crate::managed) fn require_gateway_binding(
        expected: &RetainedGatewayCompliancePlan,
        plan: &RetainedGatewayCompliancePlan,
    ) -> Result<()> {
        if expected.network_id() != plan.network_id()
            || expected.original_commitment() != plan.original_commitment()
            || expected.trust_policy() != plan.trust_policy()
            || expected.gateway_id() != plan.gateway_id()
        {
            return Err(invalid("the observed gateway compliance binding differs"));
        }
        Ok(())
    }

    /// Bind the three independently admitted catalog readers within one immutable
    /// renderer image. Every slot keeps its bounded template decode and both native
    /// lock checks on entry and exit. Only the first entry and last exit walk the
    /// whole image. An image change restored inside this read can go unseen.
    pub(in crate::managed) fn validate_catalog_bindings(
        &self,
        prepared: &PreparedLocalnet,
        providers: [ProviderId; 3],
        plans: [&RetainedGatewayCompliancePlan; 3],
    ) -> Result<()> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime projection belongs to another prepared generation",
            ));
        }
        let Some(intent) = self.authority.original_intent_if_shared()? else {
            // Owned profiles and active decoder limits keep their original serial
            // admission, error order and short circuit at the first refusal.
            for (provider, plan) in providers.into_iter().zip(plans) {
                let expected = self
                    .original_gateway_compliance_plan(prepared, provider)?
                    .ok_or_else(|| invalid("original gateway plan absent"))?;
                Self::require_gateway_binding(&expected, plan)?;
            }
            return Ok(());
        };
        // As with the independent joined projections, complete every slot before
        // selecting the first refusal in provider order. No callback or I/O effect
        // other than native custody checks takes place within this projection.
        let checked = [0, 1, 2].map(|index| {
            if index != 0 {
                intent.validate_policy_custody()?;
            }
            let expected = intent
                .gateway_compliance_plan(providers[index])
                .map_err(|_| invalid("retained generated compliance plan differs"));
            if index + 1 < providers.len() {
                intent.validate_policy_custody()?;
            }
            Self::require_gateway_binding(&expected?, plans[index])
        });
        // A changed original overrides even a rejected binding.
        #[cfg(all(test, unix))]
        Self::before_catalog_binding_exit_for_test(&checked);
        intent.finish()?;
        checked.into_iter().collect()
    }

    pub(in crate::managed) fn original_gateway_compliance_plan(
        &self,
        prepared: &PreparedLocalnet,
        provider: ProviderId,
    ) -> Result<Option<RetainedGatewayCompliancePlan>> {
        if prepared != &self.authority.prepared {
            return Err(invalid(
                "generated runtime projection belongs to another prepared generation",
            ));
        }
        let Some(intent) = self.authority.original_intent_if_shared()? else {
            return prepared.gateway_compliance_plan(provider);
        };
        // Compliance still runs its ordinary bounded canonical template decode.
        let result = intent
            .gateway_compliance_plan(provider)
            .map(Some)
            .map_err(|_| invalid("retained generated compliance plan differs"));
        intent.finish()?;
        result
    }
}

#[cfg(test)]
std::thread_local! {
    static FULL_GATEWAY_PAIR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
fn full_gateway_pair_for_test() -> bool {
    FULL_GATEWAY_PAIR.with(std::cell::Cell::get)
}
#[cfg(test)]
impl GeneratedServiceRuntime {
    pub(in crate::managed) fn test_full_gateway_pair<T>(read: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                FULL_GATEWAY_PAIR.with(|value| value.set(self.0));
            }
        }
        let _restore = Restore(FULL_GATEWAY_PAIR.with(|value| value.replace(true)));
        read()
    }
}

#[cfg(test)]
mod tests;
