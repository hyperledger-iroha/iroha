//! Canonical `SoraNet` transport, anonymity, and rollout policies.

/// Transport policy applied when selecting providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportPolicy {
    /// Prefer relays that advertise `SoraNet` support while keeping direct transports as a fallback.
    /// Multi-source adopters now use this policy by default.
    #[default]
    SoranetPreferred,
    /// Require `SoraNet` transport and fail instead of falling back to direct providers.
    SoranetStrict,
    /// Enforce direct mode by restricting selection to providers that expose Torii/QUIC transports.
    /// Use this explicit downgrade when relays are unhealthy or compliance mandates direct fetches.
    DirectOnly,
}
impl TransportPolicy {
    /// Whether all metadata, payload and retry requests must use an established SoraNet route.
    ///
    /// A direct transport override cannot relax an explicit strict requirement. An upload
    /// requiring PQ-only transport imposes the same restriction even on a direct-only client.
    #[must_use]
    pub const fn requires_established_route(
        self,
        override_policy: Option<Self>,
        write_mode: WriteModeHint,
    ) -> bool {
        matches!(self, Self::SoranetStrict)
            || matches!(override_policy, Some(Self::SoranetStrict))
            || write_mode.enforces_pq_only()
    }

    /// Return the canonical policy label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SoranetPreferred => "soranet-first",
            Self::SoranetStrict => "soranet-strict",
            Self::DirectOnly => "direct-only",
        }
    }
    /// Parse a [`TransportPolicy`] from its exact canonical V1 label.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "soranet-first" => Some(Self::SoranetPreferred),
            "soranet-strict" => Some(Self::SoranetStrict),
            "direct-only" => Some(Self::DirectOnly),
            _ => None,
        }
    }
}
/// Staged preferences over advertised PQ capabilities during provider selection.
///
/// These labels establish neither anonymity nor a negotiated route. Every usable
/// SoraNet hop must complete an authenticated hybrid handshake in every stage.
/// Use [`TransportPolicy::SoranetStrict`] to prohibit direct transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::enum_variant_names)]
pub enum AnonymityPolicy {
    /// Stage A (default) targets at least one provider advertising guard PQ support.
    #[default]
    GuardPq,
    /// Stage B targets majority PQ support from at least two thirds of selected SoraNet providers.
    MajorityPq,
    /// Stage C targets providers advertising strict PQ support. Transport policy controls fallback.
    StrictPq,
}
impl AnonymityPolicy {
    /// Return the canonical policy label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::GuardPq => "anon-guard-pq",
            Self::MajorityPq => "anon-majority-pq",
            Self::StrictPq => "anon-strict-pq",
        }
    }
    /// Parse an [`AnonymityPolicy`] from its exact canonical V1 label.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "anon-guard-pq" => Some(Self::GuardPq),
            "anon-majority-pq" => Some(Self::MajorityPq),
            "anon-strict-pq" => Some(Self::StrictPq),
            _ => None,
        }
    }
    /// Returns the next less strict policy, if any.
    #[must_use]
    pub const fn fallback(self) -> Option<Self> {
        match self {
            Self::StrictPq => Some(Self::MajorityPq),
            Self::MajorityPq => Some(Self::GuardPq),
            Self::GuardPq => None,
        }
    }
}
/// Rollout phase controlling the default provider advertisement preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RolloutPhase {
    /// Canary wave uses the guard PQ preference (Stage A).
    #[default]
    Canary,
    /// Ramp wave uses the majority PQ preference (Stage B).
    Ramp,
    /// General availability uses the strict PQ preference (Stage C).
    Default,
}
impl RolloutPhase {
    /// Stable string label used in config/CLI bindings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Canary => "canary",
            Self::Ramp => "ramp",
            Self::Default => "default",
        }
    }
    /// Parse a rollout phase from its exact canonical V1 label.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "canary" => Some(Self::Canary),
            "ramp" => Some(Self::Ramp),
            "default" => Some(Self::Default),
            _ => None,
        }
    }
    /// Map the rollout phase to the default anonymity policy.
    #[must_use]
    pub const fn default_anonymity_policy(self) -> AnonymityPolicy {
        match self {
            Self::Canary => AnonymityPolicy::GuardPq,
            Self::Ramp => AnonymityPolicy::MajorityPq,
            Self::Default => AnonymityPolicy::StrictPq,
        }
    }
}
/// Write-mode hint forwarded by SDKs to tighten PQ expectations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WriteModeHint {
    /// Default behaviour for read/replication workloads.
    #[default]
    ReadOnly,
    /// Upload workloads that require PQ-only paths end-to-end.
    UploadPqOnly,
}
impl WriteModeHint {
    /// Stable canonical V1 label used in JSON, logs, and metrics.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::UploadPqOnly => "upload-pq-only",
        }
    }
    /// Parse a [`WriteModeHint`] from its exact canonical V1 label.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "read-only" => Some(Self::ReadOnly),
            "upload-pq-only" => Some(Self::UploadPqOnly),
            _ => None,
        }
    }
    /// Returns `true` when the hint mandates PQ-only transport.
    #[must_use]
    pub const fn enforces_pq_only(self) -> bool {
        matches!(self, Self::UploadPqOnly)
    }
    /// Apply the hint to derive effective transport/anonymity policies.
    #[must_use]
    pub const fn apply(
        self,
        transport_policy: TransportPolicy,
        anonymity_policy: AnonymityPolicy,
    ) -> (TransportPolicy, AnonymityPolicy) {
        match self {
            Self::ReadOnly => (transport_policy, anonymity_policy),
            Self::UploadPqOnly => (TransportPolicy::SoranetStrict, AnonymityPolicy::StrictPq),
        }
    }
}

impl std::fmt::Display for TransportPolicy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label())
    }
}
impl std::fmt::Display for AnonymityPolicy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_transport_requirement_cannot_be_relaxed_by_overrides() {
        use TransportPolicy::{DirectOnly, SoranetPreferred, SoranetStrict};
        for base in [DirectOnly, SoranetPreferred, SoranetStrict] {
            for requested in [
                None,
                Some(DirectOnly),
                Some(SoranetPreferred),
                Some(SoranetStrict),
            ] {
                assert_eq!(
                    base.requires_established_route(requested, WriteModeHint::ReadOnly),
                    base == SoranetStrict || requested == Some(SoranetStrict)
                );
                assert!(base.requires_established_route(requested, WriteModeHint::UploadPqOnly));
            }
        }
    }

    #[test]
    fn canonical_labels_roundtrip_and_display() {
        for policy in [
            TransportPolicy::SoranetPreferred,
            TransportPolicy::SoranetStrict,
            TransportPolicy::DirectOnly,
        ] {
            assert_eq!(TransportPolicy::parse(policy.label()), Some(policy));
            assert_eq!(policy.to_string(), policy.label());
        }
        for policy in [
            AnonymityPolicy::GuardPq,
            AnonymityPolicy::MajorityPq,
            AnonymityPolicy::StrictPq,
        ] {
            assert_eq!(AnonymityPolicy::parse(policy.label()), Some(policy));
            assert_eq!(policy.to_string(), policy.label());
        }
        for phase in [
            RolloutPhase::Canary,
            RolloutPhase::Ramp,
            RolloutPhase::Default,
        ] {
            assert_eq!(RolloutPhase::parse(phase.label()), Some(phase));
        }
        for mode in [WriteModeHint::ReadOnly, WriteModeHint::UploadPqOnly] {
            assert_eq!(WriteModeHint::parse(mode.label()), Some(mode));
        }
    }

    #[test]
    fn policy_labels_reject_aliases_whitespace_and_case_changes() {
        for rejected in [
            "",
            "canary ",
            " Canary",
            "CANARY",
            "stage-a",
            "stage_a",
            "soranet",
            "soranet_first",
            "guard-pq",
            "guard_pq",
            "strict",
            "upload",
            "read_only",
        ] {
            assert_eq!(TransportPolicy::parse(rejected), None);
            assert_eq!(AnonymityPolicy::parse(rejected), None);
            assert_eq!(RolloutPhase::parse(rejected), None);
            assert_eq!(WriteModeHint::parse(rejected), None);
        }
    }

    #[test]
    fn rollout_defaults_and_explicit_fallback_order_are_fixed() {
        assert_eq!(
            TransportPolicy::default(),
            TransportPolicy::SoranetPreferred
        );
        assert_eq!(AnonymityPolicy::default(), AnonymityPolicy::GuardPq);
        assert_eq!(RolloutPhase::default(), RolloutPhase::Canary);
        assert_eq!(WriteModeHint::default(), WriteModeHint::ReadOnly);
        for (phase, policy) in [
            (RolloutPhase::Canary, AnonymityPolicy::GuardPq),
            (RolloutPhase::Ramp, AnonymityPolicy::MajorityPq),
            (RolloutPhase::Default, AnonymityPolicy::StrictPq),
        ] {
            assert_eq!(phase.default_anonymity_policy(), policy);
        }
        assert_eq!(
            AnonymityPolicy::StrictPq.fallback(),
            Some(AnonymityPolicy::MajorityPq)
        );
        assert_eq!(
            AnonymityPolicy::MajorityPq.fallback(),
            Some(AnonymityPolicy::GuardPq)
        );
        assert_eq!(AnonymityPolicy::GuardPq.fallback(), None);
    }

    #[test]
    fn upload_policy_requires_pq_for_every_requested_transport() {
        assert!(!WriteModeHint::ReadOnly.enforces_pq_only());
        assert!(WriteModeHint::UploadPqOnly.enforces_pq_only());
        for transport in [
            TransportPolicy::SoranetPreferred,
            TransportPolicy::SoranetStrict,
            TransportPolicy::DirectOnly,
        ] {
            for anonymity in [
                AnonymityPolicy::GuardPq,
                AnonymityPolicy::MajorityPq,
                AnonymityPolicy::StrictPq,
            ] {
                assert_eq!(
                    WriteModeHint::ReadOnly.apply(transport, anonymity),
                    (transport, anonymity)
                );
                assert_eq!(
                    WriteModeHint::UploadPqOnly.apply(transport, anonymity),
                    (TransportPolicy::SoranetStrict, AnonymityPolicy::StrictPq)
                );
            }
        }
    }
}
