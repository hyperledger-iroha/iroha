//! Generated renewal through real original custody wallets and native executed carriers.
//! These component controls do not claim full worker renewal or running service qualification.

use super::*;
use crate::managed::native_operation::{
    test_support::{
        UnavailablePeers,
        native_fixture::{NativeFixture, quote_instructions},
    },
    verify_carrier,
};
use iroha_data_model::{
    asset::AssetDefinitionId,
    executor::ValidationFail,
    isi::{
        InstructionBox, Log,
        error::{InstructionExecutionError, InvalidParameterError},
        sorafs::MutateSorafsStreamTokenCustody,
    },
    sorafs::stream_token_custody::{
        SorafsStreamTokenCustodyActionV1, SorafsStreamTokenCustodyRevocationV1,
    },
    transaction::{FeePaymentIntent, error::TransactionRejectionReason},
};
use iroha_primitives::numeric::Quantity;
use std::{collections::BTreeMap, sync::Arc};

/// The I/O budget each native operation of a [`Fixture`] receives when it starts: a step of
/// fixture construction, or one startup turn. A deadline the fixture's own setup or an earlier
/// operation could spend would test nothing about the operation that inherits it.
pub(super) const OPERATION_BUDGET: Duration = Duration::from_secs(300);

/// How long after its own selection a setup predecessor's renewal midpoint falls. Its signing
/// window is half the policy validity plus this lead.
const PREDECESSOR_MIDPOINT_LEAD_MS: u64 = 2_000;

/// The longest interval a slow host stretches a short one to: the validity these fixtures use
/// when no short interval is wanted.
const PACED_INTERVAL_LIMIT_MS: u64 = 120_000;

/// A short interval, long enough for the host that runs the test.
///
/// Custody intervals are absolute UTC instants chosen before signing, as in production, and a
/// body, its request and its wallet operation must all finish inside them. That work is proof
/// checking and durable file writes, which can take tens of seconds on a loaded host. `setup`
/// is how long the test's own fixture has just taken for work of the same kind. The interval
/// is `nominal_ms`, or three times that setup up to [`PACED_INTERVAL_LIMIT_MS`] when longer.
/// It is still chosen once, before signing, and every expiry check applies to it unchanged.
pub(super) fn paced_interval_ms(nominal_ms: u64, setup: Duration) -> u64 {
    let paced = u64::try_from(setup.as_millis())
        .unwrap()
        .saturating_mul(3)
        .min(PACED_INTERVAL_LIMIT_MS);
    nominal_ms.max(paced)
}

#[test]
fn paced_interval_follows_a_slow_setup_and_never_shortens_the_nominal_one() {
    let paced = |nominal, setup| paced_interval_ms(nominal, Duration::from_secs(setup));
    assert_eq!(paced(8_000, 0), 8_000);
    assert_eq!(paced(8_000, 2), 8_000);
    assert_eq!(paced(8_000, 10), 30_000);
    assert_eq!(paced(8_000, 3_600), PACED_INTERVAL_LIMIT_MS);
    assert_eq!(paced(600_000, 3_600), 600_000);
}

/// The role a fixture's initial enrollment plays in its test.
#[derive(Clone, Copy)]
enum InitialInterval {
    /// Setup only: tests read its retained material or renew it. It takes the policy's whole
    /// validity and is issued in the past, so its signing window is not a sleep constant and
    /// generated renewal is legal [`PREDECESSOR_MIDPOINT_LEAD_MS`] after its selection. Its
    /// issue time still lies inside the provider's admission interval: the fixture selects it
    /// only once that interval has been open long enough.
    Predecessor,
    /// The interval itself is under test: this validity, paced by [`paced_interval_ms`] and
    /// issued at its selection.
    Exact(u64),
}

pub(super) struct Fixture {
    pub(super) temporary: tempfile::TempDir,
    pub(super) prepared: PreparedLocalnet,
    pub(super) owner: ManagedStreamTokenCustody,
    pub(super) native: NativeFixture,
    pub(super) policy: SignerCustodyPolicyV1,
    // The fee configuration every operation shares; its deadline is never read.
    template: BoundedTransactionOptions,
    // The I/O deadline of the native operation in progress.
    deadline: std::sync::Mutex<Instant>,
    pub(super) initial: ManagedCustodyEnrollmentInterval,
}
impl Fixture {
    /// Enrolled custody whose initial enrollment is a setup [`InitialInterval::Predecessor`]
    /// under the two-minute policy validity.
    pub(super) fn predecessor() -> Self {
        Self::predecessor_with_renewal_validity(120_000)
    }
    /// [`Self::predecessor`] under a policy whose enrollments last `renewal_validity_ms`, paced
    /// by [`paced_interval_ms`]. Tests take the selected validity from the policy.
    pub(super) fn predecessor_with_renewal_validity(renewal_validity_ms: u64) -> Self {
        Self::predecessor_with_policy_lifetime(renewal_validity_ms, Duration::from_secs(600))
    }
    // The deep-history campaign selects its original finite policy before native Configure;
    // ordinary renewal and short-expiry fixtures keep the existing ten-minute policy above.
    pub(super) fn predecessor_with_policy_lifetime(
        renewal_validity_ms: u64,
        policy_lifetime: Duration,
    ) -> Self {
        Self::build(
            InitialInterval::Predecessor,
            renewal_validity_ms,
            policy_lifetime,
        )
    }
    /// Enrolled custody whose initial interval is itself under test: `validity_ms` from its
    /// selection, paced by [`paced_interval_ms`], under the two-minute policy validity.
    pub(super) fn enrolled(validity_ms: u64) -> Self {
        Self::build(
            InitialInterval::Exact(validity_ms),
            120_000,
            Duration::from_secs(600),
        )
    }
    fn build(role: InitialInterval, nominal_validity_ms: u64, policy_lifetime: Duration) -> Self {
        let started = Instant::now();
        let temporary = tempfile::tempdir().unwrap();
        let ports = crate::managed::LocalnetPorts::reserve().unwrap();
        let prepared = crate::localnet::prepare_localnet_at(
            "custody-renewal",
            &temporary.path().join("generation"),
            &ports,
            crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities,
            None,
        )
        .unwrap();
        let mut owner = ManagedStreamTokenCustody::open(
            &prepared,
            crate::managed::native_operation::test_support::provider_id(&prepared, 0),
        )
        .unwrap();
        let mut native = NativeFixture::from_generated(&prepared, &owner.authority);
        native.retain_http_listeners(&prepared, &ports);
        let log = quote_instructions(
            &native,
            &owner.authority.config,
            [InstructionBox::from(Log::new(
                iroha_data_model::Level::INFO,
                "custody renewal prerequisites".into(),
            ))],
        );
        assert_eq!(native.chain.commit(vec![log]), vec![true]);
        // Generating and executing genesis is work of the kind the short intervals must hold.
        let setup = started.elapsed();
        let (role, renewal_validity_ms) = match role {
            InitialInterval::Predecessor => (role, paced_interval_ms(nominal_validity_ms, setup)),
            InitialInterval::Exact(validity_ms) => (
                InitialInterval::Exact(paced_interval_ms(validity_ms, setup)),
                nominal_validity_ms,
            ),
        };
        // The policy covers as many consecutive bodies as it does at their nominal validity.
        let policy_lifetime = policy_lifetime
            * u32::try_from(renewal_validity_ms.div_ceil(nominal_validity_ms)).unwrap();
        // Every enrollment body lies inside its provider's admission interval, which opens at
        // the generated network's creation, in whole seconds (`Selection::matches_unsigned`).
        let provider_from = owner
            .authority
            .provider_plan()
            .unwrap()
            .admission_material()
            .issued_at
            .checked_mul(1000)
            .unwrap();
        if matches!(role, InitialInterval::Predecessor) {
            // A predecessor is issued at most half its validity before it is selected.
            assert!(renewal_validity_ms >= 2 * PREDECESSOR_MIDPOINT_LEAD_MS);
            // It can therefore be selected only once its provider's interval has been open that
            // long. Fixture setup can take less time, so wait for it here, before the policy's
            // lifetime starts: the predecessor keeps its timing relative to its selection
            // whatever the setup took.
            let selectable_from =
                provider_from + renewal_validity_ms.div_ceil(2) - PREDECESSOR_MIDPOINT_LEAD_MS;
            let setup_done = now_ms().unwrap();
            wait_until(
                selectable_from,
                Duration::from_millis(selectable_from.saturating_sub(setup_done) + 2_000),
            );
            eprintln!(
                "fixture predecessor timing: setup_ms={} validity_ms={renewal_validity_ms} provider_open_ms={} waited_ms={}",
                setup.as_millis(),
                setup_done.saturating_sub(provider_from),
                selectable_from.saturating_sub(setup_done),
            );
        }
        // The policy's finite lifetime starts once the executed chain exists: generating and
        // executing genesis is fixture setup, not custody time.
        let mut policy = super::transport_tests::policy(&owner);
        let policy_selected = now_ms().unwrap();
        policy.active_until_unix_ms = policy_selected
            .checked_add(u64::try_from(policy_lifetime.as_millis()).unwrap())
            .unwrap();
        policy.max_validity_ms = renewal_validity_ms;
        policy.max_anchor_age_ms = 120_000;
        if matches!(role, InitialInterval::Predecessor) {
            policy.active_from_unix_ms = policy
                .active_from_unix_ms
                .min(policy_selected - renewal_validity_ms.div_ceil(2));
        }
        let asset = AssetDefinitionId::parse_address_literal(
            crate::genesis::profile::TAIRA_XOR_ASSET_DEFINITION_ID,
        )
        .unwrap();
        // One fee configuration; every native operation takes its own budget when it starts.
        let options_from_now = || BoundedTransactionOptions {
            fee_payment: FeePaymentIntent::authority(Vec::new(), None),
            max_total_fees: BTreeMap::from([(asset.clone(), Quantity::from(1_000u64))]),
            deadline: Instant::now() + OPERATION_BUDGET,
        };
        drop(ports);
        // Configure's UTC authorization and budget start after the fixture's own native
        // observation, at the configure execution boundary.
        assert_eq!(
            owner
                .bootstrap_native_configure_authorized(&mut native, &policy, || {
                    (now_ms().unwrap() + 240_000, options_from_now())
                })
                .finalized
                .unwrap()
                .height,
            3
        );
        let (initial, enrolled) = owner.bootstrap_native_enroll_with_interval(
            &mut native,
            &policy,
            |now| {
                let (issued, validity_ms) = match role {
                    InitialInterval::Exact(validity_ms) => (now, validity_ms),
                    // The midpoint, half the validity after issue, falls the lead after `now`.
                    InitialInterval::Predecessor => (
                        now + PREDECESSOR_MIDPOINT_LEAD_MS - renewal_validity_ms.div_ceil(2),
                        renewal_validity_ms,
                    ),
                };
                assert!(
                    issued >= provider_from,
                    "fixture enrollment issued before its provider admission interval"
                );
                let expires = issued.checked_add(validity_ms).unwrap();
                ManagedCustodyEnrollmentInterval {
                    issued_at_unix_ms: issued,
                    expires_at_unix_ms: expires,
                    deadline_unix_ms: expires,
                }
            },
            &options_from_now(),
        );
        let validity_ms = match role {
            InitialInterval::Exact(validity_ms) => validity_ms,
            InitialInterval::Predecessor => renewal_validity_ms,
        };
        assert_eq!(
            initial.expires_at_unix_ms - initial.issued_at_unix_ms,
            validity_ms
        );
        assert_eq!(initial.deadline_unix_ms, initial.expires_at_unix_ms);
        assert_eq!(enrolled.finalized.unwrap().height, 4);
        let template = options_from_now();
        Self {
            temporary,
            prepared,
            owner,
            native,
            policy,
            deadline: std::sync::Mutex::new(template.deadline),
            template,
            initial,
        }
    }
    /// When generated renewal of the initial enrollment becomes legal: its validity midpoint.
    pub(super) fn renewable_at(&self) -> u64 {
        self.initial.issued_at_unix_ms
            + (self.initial.expires_at_unix_ms - self.initial.issued_at_unix_ms).div_ceil(2)
    }
    /// Wait for [`Self::renewable_at`]. A predecessor reaches it at most
    /// [`PREDECESSOR_MIDPOINT_LEAD_MS`] after its selection.
    pub(super) fn wait_renewable(&self) {
        let renewable = self.renewable_at();
        wait_until(
            renewable,
            Duration::from_millis(renewable.saturating_sub(now_ms().unwrap()) + 2_000),
        );
    }
    /// Wait for the actual expiry of the initial interval, which has already started.
    fn wait_initial_expiry(&self) {
        let validity_ms = self.initial.expires_at_unix_ms - self.initial.issued_at_unix_ms;
        wait_until(
            self.initial.expires_at_unix_ms,
            Duration::from_millis(validity_ms + 2_000),
        );
    }
    /// Wait for the actual expiry of a renewal body, which has already started and lasts at
    /// most the policy validity.
    pub(super) fn wait_body_expiry(&self, expires_at_unix_ms: u64) {
        wait_until(
            expires_at_unix_ms,
            Duration::from_millis(self.policy.max_validity_ms + 2_000),
        );
    }
    /// The I/O deadline of the native operation in progress.
    pub(super) fn deadline(&self) -> Instant {
        *self.deadline.lock().unwrap()
    }
    /// The fixture's fees with the deadline of the native operation in progress.
    pub(super) fn options(&self) -> BoundedTransactionOptions {
        BoundedTransactionOptions {
            deadline: self.deadline(),
            ..self.template.clone()
        }
    }
    /// Select an explicit deadline for the native operation in progress.
    pub(super) fn set_deadline(&self, deadline: Instant) {
        *self.deadline.lock().unwrap() = deadline;
    }
    /// Start one native operation of this fixture with its own fresh [`OPERATION_BUDGET`].
    pub(super) fn begin_operation(&self) {
        self.set_deadline(Instant::now() + OPERATION_BUDGET);
    }
    pub(super) fn unavailable_peers(&self) -> UnavailablePeers {
        self.native.unavailable_peers(&self.prepared)
    }

    pub(super) fn current(&self) -> (FinalityVerifier, VerifiedStreamTokenCustodyStateV1) {
        let checkpoint =
            fixture_observe(&self.native, &self.owner.authority, self.deadline()).unwrap();
        let current =
            self.native
                .bootstrap_custody(&self.owner.authority, &self.policy, &checkpoint);
        (checkpoint, current)
    }
    fn select(&self, sequence: u64) -> BodyHistory {
        let (checkpoint, current) = self.current();
        // The body's authorization starts once the genuine current proof is available.
        let utc = now_ms().unwrap() + 60_000;
        self.select_with_deadline(sequence, utc, &checkpoint, &current)
    }
    fn select_with_deadline(
        &self,
        sequence: u64,
        utc: u64,
        checkpoint: &FinalityVerifier,
        current: &VerifiedStreamTokenCustodyStateV1,
    ) -> BodyHistory {
        let terms = Terms::new(utc, &self.options()).unwrap();
        let unsigned = self
            .owner
            .select_renewal_unsigned(
                sequence,
                &self.policy,
                current,
                checkpoint,
                &terms,
                self.deadline(),
            )
            .unwrap();
        self.owner.bootstrap_native_body(
            &self.native,
            current,
            CustodyPurpose::Renewal(sequence),
            unsigned,
            utc,
            &self.options(),
        )
    }
    fn prepare(
        &self,
        history: &BodyHistory,
    ) -> (PrivateDirectory, Selected<Original>, SignedTransaction) {
        let (directory, original, scope) = history.dispatch().unwrap();
        let directory = PrivateDirectory::open_exact(directory.path()).unwrap();
        let account = AccountService::new(self.owner.authority.config.clone()).unwrap();
        journal::explicit(
            &directory,
            original,
            now_ms().unwrap() + 60_000,
            &self.options(),
            &account,
            scope,
        )
        .unwrap();
        let original = self
            .owner
            .required_enrollment(CustodyPurpose::Renewal(2))
            .unwrap();
        let mut http = self.native.read_http(&self.owner.authority.config);
        let journal::Request::Enroll(request) = original
            .request(original.terms.signing_deadline(self.deadline()).unwrap())
            .unwrap()
        else {
            panic!("renewal must be Enroll")
        };
        account
            .prepare_stream_token_custody_enroll(
                &request,
                &original.directory().path().join("transaction"),
            )
            .unwrap();
        let signed = self
            .owner
            .verify_wallet(original.directory(), &original, self.deadline())
            .unwrap();
        http.finish();
        assert!(
            !original
                .directory()
                .path()
                .join("transaction/submission.json")
                .exists()
        );
        (directory, original, signed)
    }
}

pub(super) fn wait_until(utc: u64, limit: Duration) {
    let deadline = Instant::now() + limit;
    while now_ms().unwrap() < utc {
        assert!(
            Instant::now() < deadline,
            "original finite clock did not advance in bounded wait"
        );
        std::thread::sleep(Duration::from_millis(
            utc.saturating_sub(now_ms().unwrap()).min(25),
        ));
    }
}

#[test]
fn generated_renewal_changes_native_head_and_preserves_initial_and_renewed_history_offline() {
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::enrolled(20_000);
    let initial = fixture
        .owner
        .retained_initial_enrollment(&fixture.policy, fixture.initial, fixture.deadline())
        .unwrap();
    assert_eq!(initial.statement().sequence, 1);
    assert_eq!(initial.finalized().height, 4);
    let initial_bytes = initial.bytes().to_vec();
    // Arithmetic-only selections do not produce proof or modify the genuine native head.
    let old = initial.statement();
    let midpoint = fixture.renewable_at();
    assert!(
        renewal::renewal_interval(
            old,
            &fixture.policy,
            midpoint - 1,
            fixture.policy.active_until_unix_ms,
            midpoint + 1_000
        )
        .is_err()
    );
    let capped_end = old.expires_at_unix_ms + 1;
    let capped =
        renewal::renewal_interval(old, &fixture.policy, midpoint, capped_end, midpoint + 1_000)
            .unwrap();
    assert_eq!(capped.expires_at_unix_ms, capped_end);
    assert!(
        renewal::renewal_interval(
            old,
            &fixture.policy,
            midpoint,
            old.expires_at_unix_ms,
            midpoint + 1_000
        )
        .is_err()
    );
    assert!(
        renewal::renewal_interval(old, &fixture.policy, midpoint, capped_end, capped_end + 1)
            .is_err()
    );

    let (old_checkpoint, old_current) = fixture.current();
    let observed_at = now_ms().unwrap();
    let selected_initial = fixture
        .owner
        .select_retained_current_enrollment(
&fixture.policy,
fixture.initial,
            EnrollmentFloor {
                height: initial.finalized().height,
                block_hash: *initial.finalized().block_hash.as_ref(),
            },
&old_current,
observed_at,
fixture.deadline(),

        )
        .unwrap_or_else(|error| {
            panic!(
                "initial current-use refusal: {error:?}; observed_at={observed_at}; issued={}; expires={}; policy_from={}; policy_until={}; current_height={}",
                fixture.initial.issued_at_unix_ms,
                fixture.initial.expires_at_unix_ms,
                fixture.policy.active_from_unix_ms,
                fixture.policy.active_until_unix_ms,
                old_current.height(),
            )
        });
    assert_eq!(selected_initial.bytes(), initial.bytes());
    assert_eq!(selected_initial.finalized(), initial.finalized());

    // Native current-use verification consumes real time. The clock may already have passed
    // the original midpoint: classify the genuine selection's own observation, rather than
    // assuming every host still reaches this call before it. The exact
    // midpoint-minus-one refusal above remains unconditional.
    let selection_started = now_ms().unwrap();
    let selection = fixture.owner.select_renewal_unsigned(
        2,
        &fixture.policy,
        &old_current,
        &old_checkpoint,
        &Terms::new(selection_started + 60_000, &fixture.options()).unwrap(),
        fixture.deadline(),
    );
    let selection_finished = now_ms().unwrap();
    match selection {
        Err(crate::managed::Error::Invalid(message))
            if message == "generated custody renewal is premature" =>
        {
            assert!(selection_started < midpoint);
        }
        Ok(unsigned) => {
            assert!(unsigned.selected_at_unix_ms >= midpoint);
            assert!(unsigned.selected_at_unix_ms >= selection_started);
            assert!(unsigned.selected_at_unix_ms <= selection_finished);
            assert_eq!(
                unsigned.statement.issued_at_unix_ms,
                unsigned.selected_at_unix_ms
            );
            assert_eq!(unsigned.statement.sequence, 2);
            assert_eq!(unsigned.statement.anchor.height, initial.finalized().height);
            assert_eq!(
                unsigned.statement.anchor.block_hash,
                *initial.finalized().block_hash.as_ref()
            );
            assert_eq!(
                unsigned.checkpoint,
                checkpoint_bytes(&old_checkpoint).unwrap()
            );
            assert_eq!(
                unsigned.selection.current.as_ref().unwrap(),
                old_current.current().unwrap().record()
            );
        }
        other => panic!("genuine midpoint selection failed: {:?}", other.err()),
    }
    assert_eq!(fixture.native.chain.height(), initial.finalized().height);
    assert_eq!(
        old_current
            .current()
            .unwrap()
            .control()
            .active_head
            .unwrap()
            .sequence,
        1
    );
    assert!(
        !fixture
            .owner
            .authority
            .directory
            .path()
            .join(renewal::directory_name(2).unwrap())
            .exists()
    );
    fixture.wait_renewable();
    let original = fixture.select(2);
    let (directory, original, signed) = fixture.prepare(&original);
    let wire = signed.encode_wire_v1().unwrap();
    let operation = std::fs::read(
        original
            .directory()
            .path()
            .join("transaction/operation.json"),
    )
    .unwrap();
    let original_bytes = directory
        .read("original.nrt", MAX_CHECKPOINT_BYTES + 128 * 1024)
        .unwrap();
    assert_eq!(
        fixture.native.chain.commit(vec![signed.clone()]),
        vec![true]
    );
    let (carrier, current) = fixture.current();
    let finalized = verify_carrier(&carrier, &signed).unwrap();
    assert_eq!(finalized.height, 5);
    let state = current.current().unwrap();
    assert_eq!(state.control().active_head.unwrap().sequence, 2);
    assert_eq!(state.control().next_sequence, 3);
    assert_ne!(
        state.record().active_enrollment.as_ref().unwrap(),
        &initial_bytes
    );
    let Action::Enroll {
        validity,
        enrollment,
        ..
    } = &original.action
    else {
        unreachable!()
    };
    assert!(validity.expires_at_unix_ms > fixture.initial.expires_at_unix_ms);
    assert_eq!(
        state.record().active_enrollment.as_ref().unwrap(),
        enrollment
    );
    original
        .directory()
        .write_atomic(
            "carrier.nrt",
            &checkpoint_bytes(&carrier).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    // A valid current proof and an unrelated original cut cannot be joined by shape alone.
    assert!(
        fixture
            .owner
            .select_renewal_unsigned(
                3,
                &fixture.policy,
                &old_current,
                &carrier,
                &Terms::new(now_ms().unwrap() + 60_000, &fixture.options()).unwrap(),
                fixture.deadline()
            )
            .is_err()
    );
    assert!(
        fixture
            .owner
            .select_renewal_unsigned(
                2,
                &fixture.policy,
                &current,
                &carrier,
                &Terms::new(now_ms().unwrap() + 60_000, &fixture.options()).unwrap(),
                fixture.deadline()
            )
            .is_err()
    );
    let renewed_for_runtime = fixture
        .owner
        .retained_renewed_enrollment(2, &fixture.policy, fixture.deadline())
        .unwrap();
    fixture
        .owner
        .verify_enrollment_at(
            &renewed_for_runtime,
            &fixture.policy,
            crate::managed::stream_token_custody::EnrollmentFloor {
                height: finalized.height,
                block_hash: *finalized.block_hash.as_ref(),
            },
            &current,
            now_ms().unwrap(),
            fixture.deadline(),
        )
        .unwrap();
    // Reconstruction selects the exact native sequence, never the highest directory name.
    fixture
        .owner
        .authority
        .directory
        .ensure_child(renewal::directory_name(64).unwrap())
        .unwrap();
    let selected = fixture
        .owner
        .select_retained_current_enrollment(
            &fixture.policy,
            fixture.initial,
            crate::managed::stream_token_custody::EnrollmentFloor {
                height: initial.finalized().height,
                block_hash: *initial.finalized().block_hash.as_ref(),
            },
            &current,
            now_ms().unwrap(),
            fixture.deadline(),
        )
        .unwrap();
    assert_eq!(selected.statement().sequence, 2);
    assert_eq!(selected.bytes(), renewed_for_runtime.bytes());
    assert_eq!(selected.finalized(), renewed_for_runtime.finalized());
    assert_eq!(
        selected.finalized().transaction_hash,
        finalized.transaction_hash
    );
    // Missing exact selected history cannot fall back to initial or another numbered journal.
    let retained_original = directory.path().join("original.nrt");
    let moved_original = directory.path().join("original-held.nrt");
    std::fs::rename(&retained_original, &moved_original).unwrap();
    assert!(
        fixture
            .owner
            .select_retained_current_enrollment(
                &fixture.policy,
                fixture.initial,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    std::fs::rename(&moved_original, &retained_original).unwrap();
    assert_eq!(
        directory
            .read("original.nrt", MAX_CHECKPOINT_BYTES + 128 * 1024)
            .unwrap(),
        original_bytes
    );
    assert!(
        fixture
            .owner
            .select_retained_current_enrollment(
                &fixture.policy,
                fixture.initial,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &old_current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    for (height, hash) in [(0, *finalized.block_hash.as_ref()), (2, [0; 32])] {
        assert!(
            fixture
                .owner
                .select_retained_current_enrollment(
                    &fixture.policy,
                    fixture.initial,
                    crate::managed::stream_token_custody::EnrollmentFloor {
                        height,
                        block_hash: hash
                    },
                    &current,
                    now_ms().unwrap(),
                    fixture.deadline(),
                )
                .is_err()
        );
    }
    // A genuine predecessor proof cannot select the newly committed runtime record.
    assert!(
        fixture
            .owner
            .verify_enrollment_at(
                &renewed_for_runtime,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &old_current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    // Conversely, the new native head cannot reactivate the old retained enrollment.
    assert!(
        fixture
            .owner
            .verify_enrollment_at(
                &initial,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    for (height, hash) in [
        (finalized.height + 1, *finalized.block_hash.as_ref()),
        (finalized.height, [99; 32]),
    ] {
        assert!(
            fixture
                .owner
                .verify_enrollment_at(
                    &renewed_for_runtime,
                    &fixture.policy,
                    crate::managed::stream_token_custody::EnrollmentFloor {
                        height,
                        block_hash: hash
                    },
                    &current,
                    now_ms().unwrap(),
                    fixture.deadline(),
                )
                .is_err()
        );
    }
    let mut changed_policy = fixture.policy.clone();
    changed_policy.max_anchor_age_ms -= 1;
    assert!(
        fixture
            .owner
            .retained_renewed_enrollment(2, &changed_policy, fixture.deadline())
            .is_err()
    );
    let mut changed_interval = fixture.initial;
    changed_interval.expires_at_unix_ms += 1;
    assert!(
        fixture
            .owner
            .retained_initial_enrollment(&fixture.policy, changed_interval, fixture.deadline())
            .is_err()
    );
    // Real current revocation rejects an otherwise unexpired renewed record. Historical
    // recovery below must still return its exact successful H5 carrier without reading H6.
    assert!(now_ms().unwrap() < renewed_for_runtime.statement().expires_at_unix_ms);
    let revoke = quote_instructions(
        &fixture.native,
        &fixture.owner.authority.config,
        [InstructionBox::from(MutateSorafsStreamTokenCustody {
            provider_id: fixture.owner.authority.provider_id().unwrap(),
            expected_revision: state.record().revision,
            expected_digest: state.anchor().state_digest,
            action: SorafsStreamTokenCustodyActionV1::Revoke(
                SorafsStreamTokenCustodyRevocationV1 {
                    signer: true,
                    attester: false,
                },
            ),
        })],
    );
    assert_eq!(fixture.native.chain.commit(vec![revoke]), vec![true]);
    let (_, revoked_for_runtime) = fixture.current();
    assert!(
        revoked_for_runtime
            .current()
            .unwrap()
            .control()
            .signer_revoked
    );
    assert!(
        fixture
            .owner
            .verify_enrollment_at(
                &renewed_for_runtime,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &revoked_for_runtime,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    assert!(
        fixture
            .owner
            .select_retained_current_enrollment(
                &fixture.policy,
                fixture.initial,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: finalized.height,
                    block_hash: *finalized.block_hash.as_ref()
                },
                &revoked_for_runtime,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    let mut changed_options = fixture.options();
    changed_options.max_total_fees.clear();
    let mut peers = fixture.unavailable_peers();
    assert!(
        fixture
            .owner
            .renew(
                2,
                original.terms.requested_deadline_unix_ms,
                &changed_options
            )
            .is_err()
    );
    assert!(
        fixture
            .owner
            .renew(
                2,
                original.terms.requested_deadline_unix_ms + 1,
                &fixture.options()
            )
            .is_err()
    );
    drop(fixture.owner);
    for _ in 0..2 {
        let mut owner = ManagedStreamTokenCustody::open(
            &fixture.prepared,
            crate::managed::native_operation::test_support::provider_id(&fixture.prepared, 0),
        )
        .unwrap();
        let deadline = Instant::now() + OPERATION_BUDGET;
        let progress = owner.recover_renewal(2, deadline).unwrap().unwrap();
        assert_eq!(progress.transaction_status, OperationStatus::Applied);
        assert_eq!(progress.finalized, Some(finalized));
        assert!(progress.current.is_none());
        let renewed = owner
            .retained_renewed_enrollment(2, &fixture.policy, deadline)
            .unwrap();
        assert_eq!(renewed.bytes(), enrollment);
        assert_eq!(renewed.statement().sequence, 2);
        assert_eq!(
            renewed.record_digest(),
            state.control().active_head.unwrap().record_digest
        );
        assert_eq!(*renewed.finalized(), finalized);
        assert_eq!(
            owner
                .retained_initial_enrollment(&fixture.policy, fixture.initial, deadline)
                .unwrap()
                .bytes(),
            initial_bytes
        );
        assert_eq!(
            directory
                .read("original.nrt", MAX_CHECKPOINT_BYTES + 128 * 1024)
                .unwrap(),
            original_bytes
        );
        assert_eq!(
            std::fs::read(
                original
                    .directory()
                    .path()
                    .join("transaction/operation.json")
            )
            .unwrap(),
            operation
        );
        assert_eq!(
            owner
                .verify_wallet(original.directory(), &original, deadline)
                .unwrap()
                .encode_wire_v1()
                .unwrap(),
            wire
        );
        assert!(
            !original
                .directory()
                .path()
                .join("transaction/submission.json")
                .exists()
        );
    }
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn expired_unrevoked_head_can_renew_but_real_revocation_invalidates_the_original_cas() {
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::enrolled(8_000);
    fixture.wait_initial_expiry();
    let retained = fixture
        .owner
        .retained_initial_enrollment(&fixture.policy, fixture.initial, fixture.deadline())
        .unwrap();
    let (_, expired_current) = fixture.current();
    assert!(
        fixture
            .owner
            .select_retained_current_enrollment(
                &fixture.policy,
                fixture.initial,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: retained.finalized().height,
                    block_hash: *retained.finalized().block_hash.as_ref()
                },
                &expired_current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );

    assert!(
        fixture
            .owner
            .verify_enrollment_at(
                &retained,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: retained.finalized().height,
                    block_hash: *retained.finalized().block_hash.as_ref()
                },
                &expired_current,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    ); // Genuine wall-clock expiry is not revived by fresh observation.
    let original = fixture.select(2); // Genuine elapsed old interval, never a clock rewrite.
    let (_directory, original, signed) = fixture.prepare(&original);
    let (_, before) = fixture.current();
    let state = before.current().unwrap();
    let revoke = quote_instructions(
        &fixture.native,
        &fixture.owner.authority.config,
        [InstructionBox::from(MutateSorafsStreamTokenCustody {
            provider_id: fixture.owner.authority.provider_id().unwrap(),
            expected_revision: state.record().revision,
            expected_digest: state.anchor().state_digest,
            action: SorafsStreamTokenCustodyActionV1::Revoke(
                SorafsStreamTokenCustodyRevocationV1 {
                    signer: false,
                    attester: true,
                },
            ),
        })],
    );
    assert_eq!(fixture.native.chain.commit(vec![revoke]), vec![true]);
    let (revoked_checkpoint, revoked) = fixture.current();
    assert!(revoked.current().unwrap().control().attester_revoked);
    assert!(
        fixture
            .owner
            .verify_enrollment_at(
                &retained,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: retained.finalized().height,
                    block_hash: *retained.finalized().block_hash.as_ref()
                },
                &revoked,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );

    assert!(
        fixture
            .owner
            .select_renewal_unsigned(
                2,
                &fixture.policy,
                &revoked,
                &revoked_checkpoint,
                &Terms::new(now_ms().unwrap() + 60_000, &fixture.options()).unwrap(),
                fixture.deadline()
            )
            .is_err()
    );
    assert_eq!(
        fixture.native.chain.commit(vec![signed.clone()]),
        vec![false]
    );
    let (rejected_carrier, after) = fixture.current();
    let rejected = rejected_carrier.verified_tip().unwrap();
    assert_eq!(rejected.block().network_entrypoint_count(), 1);
    assert_eq!(
        rejected
            .block()
            .external_transactions()
            .next()
            .unwrap()
            .encode_wire_v1()
            .unwrap(),
        signed.encode_wire_v1().unwrap()
    );
    assert_eq!(
        rejected
            .block()
            .network_output_at(0)
            .unwrap()
            .1
            .result
            .as_ref()
            .unwrap_err(),
        &TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                "StreamToken custody control rejected: Conflict".into()
            ))
        ))
    );
    assert!(verify_carrier(&rejected_carrier, &signed).is_err());
    assert_eq!(
        after.current().unwrap().record(),
        revoked.current().unwrap().record()
    );
    assert!(
        fixture
            .owner
            .retained_renewed_enrollment(2, &fixture.policy, fixture.deadline())
            .is_err()
    );
    assert!(!original.directory().path().join("carrier.nrt").exists());
    // A generated profile from another genuine signed genesis cannot consume this native proof.
    let other_ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let other = crate::localnet::prepare_localnet_at(
        "other-custody-renewal",
        &fixture.temporary.path().join("other"),
        &other_ports,
        crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities,
        None,
    )
    .unwrap();
    let other_owner = ManagedStreamTokenCustody::open(
        &other,
        crate::managed::native_operation::test_support::provider_id(&other, 0),
    )
    .unwrap();
    assert_ne!(
        other_owner.authority.config.network_id,
        fixture.owner.authority.config.network_id
    );
    assert!(
        other_owner
            .verify_enrollment_at(
                &retained,
                &fixture.policy,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: retained.finalized().height,
                    block_hash: *retained.finalized().block_hash.as_ref()
                },
                &revoked,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    assert!(
        other_owner
            .select_renewal_unsigned(
                2,
                &fixture.policy,
                &revoked,
                &revoked_checkpoint,
                &Terms::new(now_ms().unwrap() + 60_000, &fixture.options()).unwrap(),
                fixture.deadline()
            )
            .is_err()
    );
}

#[test]
fn missing_renewal_and_out_of_range_sequences_have_no_http_or_journal_effect() {
    let _guard = crate::managed::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let prepared = crate::localnet::prepare_localnet_at(
        "custody-renewal-empty",
        &temporary.path().join("generation"),
        &ports,
        crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities,
        None,
    )
    .unwrap();
    let mut owner = ManagedStreamTokenCustody::open(
        &prepared,
        crate::managed::native_operation::test_support::provider_id(&prepared, 0),
    )
    .unwrap();
    drop(ports);
    let mut peers = UnavailablePeers::start(&prepared);
    let deadline = Instant::now() + OPERATION_BUDGET;
    assert!(owner.recover_renewal(2, deadline).unwrap().is_none());
    assert!(
        !owner
            .authority
            .directory
            .path()
            .join(renewal::directory_name(2).unwrap())
            .exists()
    );
    for sequence in [0, 1, 65, u64::MAX] {
        assert!(owner.recover_renewal(sequence, deadline).is_err());
        assert!(owner.advance_renewal(sequence, deadline).is_err());
    }
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn unprepared_renewal_expires_without_replacing_original_or_creating_wallet_on_recovery() {
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::predecessor();
    fixture.wait_renewable();
    let history = fixture.select(2);
    let (directory, original, scope) = history.dispatch().unwrap();
    let directory = PrivateDirectory::open_exact(directory.path()).unwrap();
    let account = AccountService::new(fixture.owner.authority.config.clone()).unwrap();
    // The journal writes the real wallet request before recovery can observe it.
    // Allow that I/O and the first recovery to finish while the request is live, and the
    // second recovery to finish while the body still is.
    fixture.begin_operation();
    let Action::Enroll { validity, .. } = &original.action else {
        panic!("expected an enrollment body");
    };
    let body_expiry = validity.expires_at_unix_ms;
    let now = now_ms().unwrap();
    let request_window_ms = body_expiry.checked_sub(now).expect("renewal body is live") / 2;
    let utc = now + request_window_ms;
    assert!(now < utc && utc < body_expiry);
    journal::explicit(
        &directory,
        original,
        utc,
        &fixture.options(),
        &account,
        scope,
    )
    .unwrap();
    let original = fixture
        .owner
        .required_enrollment(CustodyPurpose::Renewal(2))
        .unwrap();
    let wallet = original.directory().open_child("transaction").unwrap();
    let request_bytes = wallet.read("preparation.json", 4 * 1024 * 1024).unwrap();
    let wallet_inventory = wallet.entries(8).unwrap();
    let bytes = directory
        .read("original.nrt", MAX_CHECKPOINT_BYTES + 128 * 1024)
        .unwrap();
    let mut peers = fixture.unavailable_peers();
    let report = fixture
        .owner
        .recover_renewal(2, Instant::now() + OPERATION_BUDGET)
        .unwrap()
        .unwrap();
    assert_eq!(report.transaction_status, OperationStatus::Absent);
    assert!(report.finalized.is_none() && report.current.is_none());
    wait_until(utc, Duration::from_millis(request_window_ms + 2_000));
    drop(fixture.owner);
    let mut owner = ManagedStreamTokenCustody::open(
        &fixture.prepared,
        crate::managed::native_operation::test_support::provider_id(&fixture.prepared, 0),
    )
    .unwrap();
    let report = owner
        .recover_renewal(2, Instant::now() + OPERATION_BUDGET)
        .unwrap()
        .unwrap();
    assert_eq!(report.transaction_status, OperationStatus::Expired);
    assert!(now_ms().unwrap() < body_expiry);
    assert!(report.finalized.is_none() && report.current.is_none());
    assert_eq!(
        directory
            .read("original.nrt", MAX_CHECKPOINT_BYTES + 128 * 1024)
            .unwrap(),
        bytes
    );
    assert!(
        !wallet.path().join("payload.json").exists()
            && !wallet.path().join("operation.json").exists()
    );
    assert_eq!(wallet.entries(8).unwrap(), wallet_inventory);
    assert_eq!(
        wallet.read("preparation.json", 4 * 1024 * 1024).unwrap(),
        request_bytes
    );
    // Expired paid authorization is still inspectable locally; this accessor grants no advance.
    assert_eq!(
        owner
            .inspect_local_initial_interval(&fixture.policy)
            .unwrap(),
        fixture.initial
    );
    let restored = owner
        .required_enrollment(CustodyPurpose::Renewal(2))
        .unwrap();
    assert_eq!(restored.terms.requested_deadline_unix_ms, utc);
    assert!(
        restored
            .terms
            .signing_deadline(Instant::now() + Duration::from_secs(300))
            .is_err()
    );
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

impl Fixture {
    /// Begin a startup turn: a native operation with its own fresh [`OPERATION_BUDGET`].
    pub(super) fn renewal_turn(&self) -> renewal::GeneratedRenewalTurn {
        self.begin_operation();
        self.renewal_turn_in_current_budget()
    }
    /// Begin a startup turn under the deadline already selected for it ([`Self::set_deadline`]).
    pub(super) fn renewal_turn_in_current_budget(&self) -> renewal::GeneratedRenewalTurn {
        let mut diagnostic =
            crate::managed::native_operation::deadline_diagnostics::StageGuard::enter(
                crate::managed::native_operation::deadline_diagnostics::Stage::RetainedInitial,
            );
        let initial = self
            .owner
            .retained_initial_enrollment(&self.policy, self.initial, self.deadline())
            .unwrap();
        diagnostic.change(crate::managed::native_operation::deadline_diagnostics::Stage::Begin);
        renewal::GeneratedRenewalTurn::begin(
            &self.owner,
            &self.policy,
            Fees::from_options(&self.options()).unwrap(),
            *initial.finalized(),
            self.deadline(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap()
    }

    // Only transport is replaced by an actually executed NativeFixture. The fresh predecessor
    // predicate, sealed live authorization, attempt transition and canonical wallet stay shared.
    // Match production by carrying the authorization already issued for this turn through
    // body completion and request retention, without repeating its issuance preflight.
    pub(super) fn retain_generated_attempt(
        &self,
        authorization: &renewal::GeneratedRenewalAuthorization,
        history: &BodyHistory,
        historical: &VerifiedStreamTokenCustodyStateV1,
    ) -> Result<Selected<Original>> {
        use crate::managed::native_operation::authorization::DispatchAuthorization;
        let proof_started = Instant::now();
        let (_, current) = self.current();
        let retention_started = Instant::now();
        let deadline = self.deadline();
        let (directory, original, scope) = history.dispatch()?;
        let account = authorization.bind_account(self.owner.wallet()?)?;
        let Action::Enroll { validity, .. } = &original.action else {
            unreachable!()
        };
        let inspection = body_history::NativeClosureInspector::new(original, &account, deadline);
        let retained = attempts::generated_native(
            crate::managed::native_operation::attempts::GeneratedSelection {
                operation: directory,
                purpose: original.dispatch_purpose()?,
                semantic: original.digest()?,
                scope,
                authorization,
                deadline,
                body_expiry: Some(validity.expires_at_unix_ms),
            },
            &inspection,
            |attempt| {
                original
                    .request(attempt.terms(), attempt.observation()?, deadline)?
                    .inspect(&account, &attempt.wallet_path())
            },
            |attempt| {
                original
                    .request(attempt.terms(), attempt.observation()?, deadline)?
                    .retire(&account, attempt.directory())
            },
            |attempt, observation, deadline| {
                original
                    .request(attempt.terms(), observation, deadline)?
                    .retain(&account, &attempt.wallet_path())
            },
            |_, deadline| {
                self.owner
                    .fresh_predecessor_observation(original, historical, &current, deadline)
            },
            |attempt| {
                let observed = attempt
                    .observation()?
                    .enrollment_observed_at_unix_ms
                    .ok_or_else(|| invalid("test original observation absent"))?;
                let now = now_ms()?;
                Ok(observed <= now && now - observed <= self.policy.max_anchor_age_ms)
            },
        )
        .and_then(|()| history.retained_selected(&self.owner));
        // Attribute the body's validity between the fresh proof and the request retention.
        let finished_at = Instant::now();
        eprintln!(
            "generated request retention timing: fresh_proof_us={}, native_attempt_us={}, helper_total_us={}, body_window_left_ms={}, ok={}",
            retention_started.duration_since(proof_started).as_micros(),
            finished_at.duration_since(retention_started).as_micros(),
            finished_at.duration_since(proof_started).as_micros(),
            now_ms().map_or(0, |now| validity.expires_at_unix_ms.saturating_sub(now)),
            retained.is_ok(),
        );
        retained
    }
}

// Use the production cursor/challenge/persistence owner. Only peer transport is supplied
// by the genuinely executed fixture; every proof and signed attestation is still verified.
fn fixture_observe(
    native: &NativeFixture,
    authority: &ServiceAuthority,
    deadline: Instant,
) -> Result<FinalityVerifier> {
    let started = Instant::now();
    let peers = std::cell::Cell::new(Duration::ZERO);
    let observed = authority.observe_finality_with_source(deadline, |_, _| {
        Ok(TimedSource {
            source: NativeRenewalSource {
                native,
                trace: None,
                replay_challenge: None,
            },
            spent: &peers,
        })
    });
    // Separate the executed fixture answering as four peers from the client's own verification.
    let total = started.elapsed();
    eprintln!(
        "fixture observation timing: total_ms={} peer_ms={} client_ms={} ok={}",
        total.as_millis(),
        peers.get().as_millis(),
        total.saturating_sub(peers.get()).as_millis(),
        observed.is_ok(),
    );
    let (checkpoint, verified) = observed?;
    assert_eq!(verified, 4);
    assert_eq!(checkpoint.checkpoint().height(), native.chain.height());
    Ok(checkpoint)
}

// Measures the time spent inside the wrapped transport. It changes no request or result.
struct TimedSource<'a, S> {
    source: S,
    spent: &'a std::cell::Cell<Duration>,
}
impl<S> TimedSource<'_, S> {
    fn timed<T>(&self, read: impl FnOnce(&S) -> T) -> T {
        let started = Instant::now();
        let value = read(&self.source);
        self.spent.set(self.spent.get() + started.elapsed());
        value
    }
}
impl<S: crate::verify::finality::FinalitySource> crate::verify::finality::FinalitySource
    for TimedSource<'_, S>
{
    type Error = S::Error;
    fn finality_proof(
        &self,
        height: std::num::NonZeroU64,
    ) -> std::result::Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof, Self::Error>
    {
        self.timed(|source| source.finality_proof(height))
    }
    fn latest_attestation(
        &self,
        peer: &iroha_model_base::peer::PeerId,
        challenge: &[u8; 32],
    ) -> std::result::Result<crate::verify::finality::FinalityAttestation, Self::Error> {
        self.timed(|source| source.latest_attestation(peer, challenge))
    }
    fn latest_finality_proof(
        &self,
        peer: &iroha_model_base::peer::PeerId,
        challenge: &[u8; 32],
    ) -> std::result::Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof, Self::Error>
    {
        self.timed(|source| source.latest_finality_proof(peer, challenge))
    }
    fn latest_attestations(
        &self,
        peers: &[iroha_model_base::peer::PeerId],
        challenge: &[u8; 32],
    ) -> Vec<std::result::Result<crate::verify::finality::FinalityAttestation, Self::Error>> {
        self.timed(|source| source.latest_attestations(peers, challenge))
    }
}

#[derive(Default)]
struct ObservationTrace {
    factories: Vec<u64>,
    proofs: Vec<u64>,
    challenges: Vec<[u8; 32]>,
}
struct NativeRenewalSource<'a> {
    native: &'a NativeFixture,
    trace: Option<&'a std::cell::RefCell<ObservationTrace>>,
    replay_challenge: Option<[u8; 32]>,
}
impl crate::verify::finality::FinalitySource for NativeRenewalSource<'_> {
    type Error = std::io::Error;
    fn finality_proof(
        &self,
        height: std::num::NonZeroU64,
    ) -> std::io::Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        if let Some(trace) = self.trace {
            trace.borrow_mut().proofs.push(height.get());
        }
        crate::verify::finality::FinalitySource::finality_proof(self.native, height)
    }
    fn latest_attestation(
        &self,
        peer: &iroha_model_base::peer::PeerId,
        challenge: &[u8; 32],
    ) -> std::io::Result<crate::verify::finality::FinalityAttestation> {
        if let Some(trace) = self.trace {
            trace.borrow_mut().challenges.push(*challenge);
        }
        crate::verify::finality::FinalitySource::latest_attestation(
            self.native,
            peer,
            self.replay_challenge.as_ref().unwrap_or(challenge),
        )
    }
    fn latest_attestations(
        &self,
        peers: &[iroha_model_base::peer::PeerId],
        challenge: &[u8; 32],
    ) -> Vec<std::io::Result<crate::verify::finality::FinalityAttestation>> {
        if norito::core::decode_limits_active() {
            // In-process native producers retain the caller's original cumulative charges.
            return peers
                .iter()
                .map(|peer| self.latest_attestation(peer, challenge))
                .collect();
        }
        if let Some(trace) = self.trace {
            trace
                .borrow_mut()
                .challenges
                .extend(peers.iter().map(|_| *challenge));
        }
        // Match HttpFinalitySource's bounded independent peer reads. Borrow the native
        // fixture itself, not this source's caller-only RefCell trace. Each worker produces
        // a fresh Core attestation; Raw results retain every independent verifier check.
        let native = self.native;
        let challenge = *self.replay_challenge.as_ref().unwrap_or(challenge);
        let mut results = Vec::with_capacity(peers.len());
        for batch in peers.chunks(8) {
            results.extend(std::thread::scope(|scope| {
                // Spawn the complete bounded batch before joining any worker.
                let mut handles = Vec::with_capacity(batch.len());
                for peer in batch {
                    handles.push(
                        std::thread::Builder::new()
                            .name("native-renewal-read".into())
                            .spawn_scoped(scope, move || {
                                crate::verify::finality::FinalitySource::latest_attestation(
                                    native, peer, &challenge,
                                )
                            }),
                    );
                }
                handles
                    .into_iter()
                    .map(|handle| match handle {
                        Ok(handle) => handle.join().unwrap_or_else(|_| {
                            Err(std::io::Error::other(
                                "native renewal attestation worker panicked",
                            ))
                        }),
                        Err(error) => Err(error),
                    })
                    .collect::<Vec<_>>()
            }));
        }
        results
    }
}

pub(super) struct FixtureReads<'a> {
    pub(super) native: &'a NativeFixture,
}
impl renewal::RenewalReads for FixtureReads<'_> {
    fn observe(
        &self,
        owner: &mut ManagedStreamTokenCustody,
        policy: &SignerCustodyPolicyV1,
        deadline: Instant,
    ) -> Result<(FinalityVerifier, CapturedCustody)> {
        require_deadline(deadline)?;
        let checkpoint = fixture_observe(self.native, &owner.authority, deadline)?;
        let current = self.native.bootstrap_custody_captured(
            &owner.authority,
            policy,
            &checkpoint,
            Some(deadline),
        )?;
        Ok((checkpoint, current))
    }
    fn retain_carrier(
        &self,
        authority: &ServiceAuthority,
        directory: &PrivateDirectory,
        carrier: renewal::CarrierReplay<'_>,
        deadline: Instant,
    ) -> Result<()> {
        require_deadline(deadline)?;
        assert!(carrier.height <= carrier.observed_height);
        let mut replay = authority.decode_checkpoint(carrier.checkpoint)?;
        crate::managed::native_operation::retain_carrier_progress(
            directory,
            carrier.transaction,
            &mut replay,
            carrier.height,
            self.native,
        )?;
        Ok(())
    }
}

#[test]
fn expired_unsigned_renewal_uses_new_closed_epoch_same_body_and_recovers_exact_native_carrier() {
    use crate::managed::native_operation::authorization::DispatchAuthorization;
    use iroha_wallet::operations::NativePreparationPhase;
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::enrolled(8_000);
    // Expired unrevoked use is refused, while its exact material remains a native predecessor.
    fixture.wait_initial_expiry();
    let initial = fixture
        .owner
        .retained_initial_enrollment(&fixture.policy, fixture.initial, fixture.deadline())
        .unwrap();
    let (_, historical) = fixture.current();
    assert!(
        fixture
            .owner
            .select_retained_current_enrollment(
                &fixture.policy,
                fixture.initial,
                crate::managed::stream_token_custody::EnrollmentFloor {
                    height: initial.finalized().height,
                    block_hash: *initial.finalized().block_hash.as_ref()
                },
                &historical,
                now_ms().unwrap(),
                fixture.deadline(),
            )
            .is_err()
    );
    let material = fixture
        .owner
        .retained_head_material_at(
            &fixture.policy,
            fixture.initial,
            initial.finalized().height,
            *initial.finalized().block_hash.as_ref(),
            &historical,
            fixture.deadline(),
        )
        .unwrap();
    assert_eq!(material.bytes(), initial.bytes());
    let history = fixture.select(2);
    let (directory, original, scope) = history.dispatch().unwrap();
    let directory = PrivateDirectory::open_exact(directory.path()).unwrap();
    let body = directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let account = fixture.owner.wallet().unwrap();
    // Two seconds at the nominal validity, and as much longer as the fixture was paced.
    let request_ms = (fixture.initial.expires_at_unix_ms - fixture.initial.issued_at_unix_ms) / 4;
    let old_utc = now_ms().unwrap() + request_ms;
    journal::explicit(
        &directory,
        original,
        old_utc,
        &fixture.options(),
        &account,
        scope,
    )
    .unwrap();
    let old = fixture
        .owner
        .required_enrollment(CustodyPurpose::Renewal(2))
        .unwrap();
    let request_path = old.directory().path().join("transaction");
    let old_request = std::fs::read(request_path.join("preparation.json")).unwrap();
    assert_eq!(
        old.request(fixture.deadline())
            .unwrap()
            .inspect(&account, &request_path)
            .unwrap()
            .phase(),
        NativePreparationPhase::RequestOnly
    );
    wait_until(old_utc, Duration::from_millis(request_ms + 1_000));
    let mut peers = fixture.unavailable_peers();
    let progress = fixture
        .owner
        .recover_renewal(2, fixture.deadline())
        .unwrap()
        .unwrap();
    assert_eq!(progress.transaction_status, OperationStatus::Expired);
    assert!(!request_path.join("payload.json").exists());
    let mut turn = fixture.renewal_turn();
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let selected = fixture
        .retain_generated_attempt(authorization, &history, &historical)
        .unwrap();
    assert!(selected.terms.requested_deadline_unix_ms > old_utc);
    assert_ne!(selected.directory().path(), old.directory().path());
    assert_eq!(
        old.request(fixture.deadline())
            .unwrap()
            .inspect(&account, &request_path)
            .unwrap()
            .phase(),
        NativePreparationPhase::Retired
    );
    assert_eq!(
        std::fs::read(request_path.join("preparation.json")).unwrap(),
        old_request
    );
    assert!(!request_path.join("payload.json").exists());
    assert_eq!(
        directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    let epochs = history.root().open_child("epochs").unwrap();
    assert_eq!(epochs.entries(128).unwrap().len(), 2); // one epoch + its exact replacement claim
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    assert!(
        authorization
            .check(
                Purpose::CustodyEnroll(fixture.owner.authority.provider_id().unwrap()),
                fixture.deadline()
            )
            .is_err()
    );
    fixture
        .retain_generated_attempt(authorization, &history, &historical)
        .unwrap();
    assert_eq!(epochs.entries(128).unwrap().len(), 2);
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();

    // Prepare the same retained successor through the ordinary positive-fee quote path once.
    let mut http = fixture.native.read_http(&fixture.owner.authority.config);
    let journal::Request::Enroll(request) = selected.request(fixture.deadline()).unwrap() else {
        unreachable!()
    };
    account
        .prepare_stream_token_custody_enroll(
            &request,
            &selected.directory().path().join("transaction"),
        )
        .unwrap();
    let signed = fixture
        .owner
        .verify_wallet(selected.directory(), &selected, fixture.deadline())
        .unwrap();
    let wire = signed.encode_wire_v1().unwrap();
    http.finish();
    assert_eq!(
        fixture.native.chain.commit(vec![signed.clone()]),
        vec![true]
    );
    let (_, renewed) = fixture.current();
    assert_eq!(
        renewed
            .current()
            .unwrap()
            .control()
            .active_head
            .unwrap()
            .sequence,
        2
    );
    assert!(!selected.directory().path().join("carrier.nrt").exists());
    // Crash prefix: native success already exists, local original carrier has not been retained.
    let reconciled = fixture
        .owner
        .reconcile_generated_with_reads(
            &mut turn,
            fixture.deadline(),
            &FixtureReads {
                native: &fixture.native,
            },
        )
        .unwrap();
    let renewal::Reconciliation::Current(recovered_head) = reconciled else {
        panic!("actual native head must finish original recovery")
    };
    let finalized = *recovered_head.finalized();
    assert_eq!(finalized.height, 5);
    assert_eq!(recovered_head.statement().sequence, 2);
    let replay = fixture
        .owner
        .authority
        .decode_checkpoint(
            &selected
                .directory()
                .read("carrier.nrt", MAX_CHECKPOINT_BYTES)
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        replay
            .verified_tip()
            .unwrap()
            .block()
            .network_entrypoint_count(),
        1
    );
    assert_eq!(
        replay
            .verified_tip()
            .unwrap()
            .block()
            .external_transactions()
            .next()
            .unwrap()
            .encode_wire_v1()
            .unwrap(),
        wire
    );
    let retained = fixture
        .owner
        .retained_renewed_enrollment(2, &fixture.policy, fixture.deadline())
        .unwrap();
    fixture
        .owner
        .verify_enrollment_at(
            &retained,
            &fixture.policy,
            crate::managed::stream_token_custody::EnrollmentFloor {
                height: finalized.height,
                block_hash: *finalized.block_hash.as_ref(),
            },
            &renewed,
            now_ms().unwrap(),
            fixture.deadline(),
        )
        .unwrap();
    assert_eq!(
        directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    drop(turn);
    // The reopened owner's recovery is its own native operation.
    fixture.begin_operation();
    let deadline = fixture.deadline();
    drop(fixture.owner);
    let mut peers = fixture.native.unavailable_peers(&fixture.prepared);
    let mut reopened = ManagedStreamTokenCustody::open(
        &fixture.prepared,
        crate::managed::native_operation::test_support::provider_id(&fixture.prepared, 0),
    )
    .unwrap();
    let recovered = reopened.recover_renewal(2, deadline).unwrap().unwrap();
    assert_eq!(recovered.finalized, Some(finalized));
    assert_eq!(recovered.transaction_status, OperationStatus::Applied);
    assert_eq!(
        reopened
            .verify_wallet(selected.directory(), &selected, deadline)
            .unwrap()
            .encode_wire_v1()
            .unwrap(),
        wire
    );
    assert!(
        !selected
            .directory()
            .path()
            .join("transaction/submission.json")
            .exists()
    );
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn renewal_selection_commitment_refuses_lost_body_and_uncertain_epoch_cannot_reissue_in_turn() {
    let _guard = crate::managed::native_test_guard();
    let fixture = Fixture::predecessor();
    fixture.wait_renewable();
    let history = fixture.select(2);
    let directory = PrivateDirectory::open_exact(history.dispatch().unwrap().0.path()).unwrap();
    let body = directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let mut peers = fixture.unavailable_peers();
    // Actual signed body publication precedes dispatch and grants no wallet phase by itself.
    assert!(
        BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2))
            .unwrap()
            .unwrap()
            .original()
            .is_some()
    );
    assert!(!directory.path().join("attempts").exists());
    let held = fixture.temporary.path().join("held-renewal-original.nrt");
    std::fs::rename(directory.path().join("original.nrt"), &held).unwrap();
    assert!(matches!(
        fixture.owner.original_renewal_if_present(2),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::RetainedMaterial
        ))
    ));
    assert!(!directory.path().join("original.nrt").exists());
    std::fs::rename(&held, directory.path().join("original.nrt")).unwrap();
    let name = renewal::directory_name(2).unwrap();
    let moved = fixture.temporary.path().join("held-renewal-directory");
    let root = history.root().path().to_owned();
    let root_identity = history.root().identity().unwrap();
    let body_identity = directory.identity().unwrap();
    // Windows denies rename while the selected body retains its ancestry. Model loss
    // between invocations, then prove the exact original directories were restored.
    drop(directory);
    drop(history);
    std::fs::rename(&root, &moved).unwrap();
    assert!(matches!(
        fixture.owner.original_renewal_if_present(2),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::RetainedMaterial
        ))
    ));
    assert!(
        !fixture
            .owner
            .authority
            .directory
            .path()
            .join(&name)
            .exists()
    );
    std::fs::rename(&moved, fixture.owner.authority.directory.path().join(&name)).unwrap();
    let history = BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2))
        .unwrap()
        .unwrap();
    let directory = history.dispatch().unwrap().0;
    assert_eq!(history.root().identity().unwrap(), root_identity);
    assert_eq!(directory.identity().unwrap(), body_identity);
    let mut turn = fixture.renewal_turn();
    let epochs = history.root().ensure_child("epochs").unwrap();
    epochs
        .write_atomic(
            "unknown.nrt",
            b"refuse this custody",
            PublishMode::CreateNew,
        )
        .unwrap();
    assert!(
        turn.authorize_retained(&fixture.owner, &history, fixture.deadline())
            .is_err()
    );
    std::fs::remove_file(epochs.path().join("unknown.nrt")).unwrap();
    // Even a failure before publication consumes issue permission in this turn. Removing the
    // obstruction cannot append; a later live invocation must own its own finite authorization.
    assert!(matches!(
        turn.authorize_retained(&fixture.owner, &history, fixture.deadline()),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::TransitionPending
        ))
    ));
    assert!(epochs.entries(0).unwrap().is_empty());
    let mut next_turn = fixture.renewal_turn();
    next_turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    assert_eq!(
        epochs.entries(128).unwrap(),
        vec![std::ffi::OsString::from("0001.nrt")]
    );
    assert_eq!(
        directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    assert!(!directory.path().join("attempts").exists());
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn expired_original_attester_body_is_terminal_without_epoch_or_wallet_replacement() {
    let _guard = crate::managed::native_test_guard();
    // The predecessor and the retained renewal must each finish a genuine wallet journal.
    let mut fixture = Fixture::predecessor_with_renewal_validity(30_000);
    fixture.wait_renewable();
    // The body is signed under an authorization as long as its own validity, selected only
    // after the genuine current proof is available.
    let (checkpoint, current) = fixture.current();
    let history = fixture.select_with_deadline(
        2,
        now_ms().unwrap() + fixture.policy.max_validity_ms,
        &checkpoint,
        &current,
    );
    let (directory, original, scope) = history.dispatch().unwrap();
    let directory = PrivateDirectory::open_exact(directory.path()).unwrap();
    let Action::Enroll { validity, .. } = &original.action else {
        unreachable!()
    };
    let expires = validity.expires_at_unix_ms;
    // The short absolute request interval bounds only this request, inside the body's validity.
    let now = now_ms().unwrap();
    let remaining = expires.checked_sub(now).expect("renewal body is live");
    let utc = now + remaining / 2;
    assert!(now < utc && utc < expires);
    journal::explicit(
        &directory,
        original,
        utc,
        &fixture.options(),
        &fixture.owner.wallet().unwrap(),
        scope,
    )
    .unwrap();
    let selected = fixture
        .owner
        .required_enrollment(CustodyPurpose::Renewal(2))
        .unwrap();
    let wallet = selected.directory().open_child("transaction").unwrap();
    let bytes = wallet.read("preparation.json", 4 * 1024 * 1024).unwrap();
    let body = directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let inventory = wallet.entries(8).unwrap();
    fixture.wait_body_expiry(expires);
    let mut peers = fixture.unavailable_peers();
    // Explicit one-intent calls cannot refresh the retained dispatch UTC or replace this body.
    // Semantic replacement requires a separate live generated issuer and native predecessor join.
    assert!(
        fixture
            .owner
            .renew(2, now_ms().unwrap() + 60_000, &fixture.options())
            .is_err()
    );
    assert!(!history.root().path().join("epochs").exists());
    assert_eq!(wallet.entries(8).unwrap(), inventory);
    assert_eq!(
        wallet.read("preparation.json", 4 * 1024 * 1024).unwrap(),
        bytes
    );
    assert_eq!(
        directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    assert_eq!(
        fixture
            .owner
            .recover_renewal(2, fixture.deadline())
            .unwrap()
            .unwrap()
            .transaction_status,
        OperationStatus::Expired
    );
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn renewal_observation_resumes_exact_cursor_with_fresh_quorum_and_persists_catchup() {
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::predecessor();
    let mut peers = fixture.unavailable_peers();
    let trace = std::cell::RefCell::new(ObservationTrace::default());
    let observe = |fixture: &Fixture| {
        fixture
            .owner
            .authority
            .observe_finality_with_source(fixture.deadline(), |height, _| {
                trace.borrow_mut().factories.push(height);
                Ok(NativeRenewalSource {
                    native: &fixture.native,
                    trace: Some(&trace),
                    replay_challenge: None,
                })
            })
    };
    assert!(
        read_optional(
            &fixture.owner.authority.directory,
            "current-checkpoint.nrt",
            MAX_CHECKPOINT_BYTES,
        )
        .unwrap()
        .is_none()
    );
    let (first, verified) = observe(&fixture).unwrap();
    assert_eq!(verified, 4);
    assert_eq!(first.checkpoint().height(), 4);
    assert_eq!(trace.borrow().factories, vec![1, 1]);
    assert!(trace.borrow().proofs.contains(&1));
    assert_eq!(trace.borrow().challenges.len(), 4);
    let first_challenge = trace.borrow().challenges[0];
    assert_ne!(first_challenge, [0; 32]);
    assert!(
        trace
            .borrow()
            .challenges
            .iter()
            .all(|value| value == &first_challenge)
    );
    let original = checkpoint_bytes(&first).unwrap();
    assert_eq!(
        fixture
            .owner
            .authority
            .directory
            .read("current-checkpoint.nrt", MAX_CHECKPOINT_BYTES)
            .unwrap()
            .as_slice(),
        original.as_slice()
    );

    *trace.borrow_mut() = ObservationTrace::default();
    let (resumed, verified) = observe(&fixture).unwrap();
    assert_eq!(verified, 4);
    assert_eq!(checkpoint_bytes(&resumed).unwrap(), original);
    assert_eq!(trace.borrow().factories, vec![4]);
    assert!(!trace.borrow().proofs.contains(&1));
    assert_eq!(trace.borrow().challenges.len(), 4);
    let resumed_challenge = trace.borrow().challenges[0];
    assert_ne!(resumed_challenge, first_challenge);
    assert!(
        trace
            .borrow()
            .challenges
            .iter()
            .all(|value| value == &resumed_challenge)
    );

    // Valid signatures over a previous challenge must not renew the retained cursor.
    *trace.borrow_mut() = ObservationTrace::default();
    let stale =
        fixture
            .owner
            .authority
            .observe_finality_with_source(fixture.deadline(), |height, _| {
                trace.borrow_mut().factories.push(height);
                Ok(NativeRenewalSource {
                    native: &fixture.native,
                    trace: Some(&trace),
                    replay_challenge: Some(first_challenge),
                })
            });
    assert!(stale.is_err());
    assert_eq!(trace.borrow().factories, vec![4]);
    assert_eq!(trace.borrow().challenges.len(), 4);
    assert_ne!(trace.borrow().challenges[0], first_challenge);
    assert_eq!(
        fixture
            .owner
            .authority
            .directory
            .read("current-checkpoint.nrt", MAX_CHECKPOINT_BYTES)
            .unwrap()
            .as_slice(),
        original.as_slice()
    );

    fixture
        .owner
        .authority
        .directory
        .write_atomic("current-checkpoint.nrt", &[0xff], PublishMode::Replace)
        .unwrap();
    *trace.borrow_mut() = ObservationTrace::default();
    assert!(observe(&fixture).is_err());
    assert!(trace.borrow().factories.is_empty());
    assert!(trace.borrow().proofs.is_empty());
    assert!(trace.borrow().challenges.is_empty());
    assert_eq!(
        fixture
            .owner
            .authority
            .directory
            .read("current-checkpoint.nrt", MAX_CHECKPOINT_BYTES)
            .unwrap()
            .as_slice(),
        [0xff].as_slice()
    );
    fixture
        .owner
        .authority
        .directory
        .write_atomic("current-checkpoint.nrt", &original, PublishMode::Replace)
        .unwrap();

    // A real paid native successor must be caught up from the retained H4, never accepted
    // through the cursor alone. This exercises the same persistence owner as production.
    let transaction = quote_instructions(
        &fixture.native,
        &fixture.owner.authority.config,
        [InstructionBox::from(Log::new(
            iroha_data_model::Level::INFO,
            "renewal observation successor".into(),
        ))],
    );
    assert_eq!(fixture.native.chain.commit(vec![transaction]), vec![true]);
    assert_eq!(fixture.native.chain.height(), 5);
    *trace.borrow_mut() = ObservationTrace::default();
    let (advanced, verified) = observe(&fixture).unwrap();
    assert_eq!(verified, 4);
    assert_eq!(advanced.checkpoint().height(), 5);
    assert_eq!(trace.borrow().factories, vec![4]);
    assert!(!trace.borrow().proofs.contains(&1));
    assert_eq!(trace.borrow().challenges.len(), 4);
    assert_ne!(trace.borrow().challenges[0], resumed_challenge);
    let retained = fixture
        .owner
        .authority
        .directory
        .read("current-checkpoint.nrt", MAX_CHECKPOINT_BYTES)
        .unwrap();
    assert_eq!(
        retained.as_slice(),
        checkpoint_bytes(&advanced).unwrap().as_slice()
    );
    assert_eq!(
        fixture
            .owner
            .authority
            .decode_checkpoint(&retained)
            .unwrap(),
        advanced
    );
    *trace.borrow_mut() = ObservationTrace::default();
    let expired =
        fixture
            .owner
            .authority
            .observe_finality_with_source(Instant::now(), |height, _| {
                trace.borrow_mut().factories.push(height);
                Ok(NativeRenewalSource {
                    native: &fixture.native,
                    trace: Some(&trace),
                    replay_challenge: None,
                })
            });
    assert!(expired.is_err());
    assert!(trace.borrow().factories.is_empty());
    assert_eq!(
        fixture
            .owner
            .authority
            .directory
            .read("current-checkpoint.nrt", MAX_CHECKPOINT_BYTES)
            .unwrap(),
        retained
    );
    assert!(peers.requests.lock().unwrap().is_empty());
    peers.finish();
}

#[test]
fn generated_pending_signed_body_requires_fresh_quorum_before_dispatch_and_preserves_original() {
    use iroha_wallet::operations::NativePreparationPhase;

    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::predecessor();
    fixture.wait_renewable();
    let mut turn = fixture.renewal_turn();
    let history = fixture.select(2);
    let (directory, original, signed) = fixture.prepare(&history);
    let wire = signed.encode_wire_v1().unwrap();
    let terms = original.terms.clone();
    let wallet = original.directory().open_child("transaction").unwrap();
    let inventory = wallet.entries(8).unwrap();
    let records = ["preparation.json", "payload.json", "operation.json"]
        .map(|name| (name, wallet.read(name, 4 * 1024 * 1024).unwrap()));
    let body = directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let anchor = history
        .root()
        .read("anchor.nrt", MAX_CHECKPOINT_BYTES)
        .unwrap();
    let selection = history.root().read("original.nrt", 128 * 1024).unwrap();
    assert_eq!(
        history.outer_bytes().unwrap().as_slice(),
        selection.as_slice()
    );
    let account = fixture.owner.wallet().unwrap();
    assert_eq!(
        original
            .request(fixture.deadline())
            .unwrap()
            .inspect(&account, wallet.path())
            .unwrap()
            .phase(),
        NativePreparationPhase::Signed
    );
    assert_eq!(fixture.native.chain.height(), 4);
    assert!(!original.directory().path().join("carrier.nrt").exists());
    assert!(!wallet.path().join("submission.json").exists());

    // The material phase sees native head 1 and an existing signed Renewal 2. It must enter
    // pending dispatch, preserve the paid body, and reach the ordinary fresh HTTP quorum gate.
    // This transport refuses that gate; it supplies no invented pending or successful receipt.
    let mut peers = fixture.unavailable_peers();
    let result = fixture.owner.reconcile_generated_with_reads(
        &mut turn,
        fixture.deadline(),
        &FixtureReads {
            native: &fixture.native,
        },
    );
    assert!(matches!(
        result,
        Err(crate::managed::Error::Invalid(message))
            if message == "fresh native operation quorum unavailable"
    ));
    {
        let requests = peers.requests.lock().unwrap();
        for peer in 0..4 {
            assert!(requests.iter().any(|request| {
                request.peer == peer
                    && request.method == "GET"
                    && request.path.split('?').next() == Some("/v1/bridge/finality/attestation/4")
            }));
        }
        assert!(requests.iter().all(|request| {
            request.method == "GET"
                && matches!(
                    request.path.split('?').next(),
                    Some("/v1/node/capabilities" | "/v1/bridge/finality/attestation/4")
                )
        }));
    }
    peers.finish();

    assert_eq!(fixture.native.chain.height(), 4);
    assert_eq!(wallet.entries(8).unwrap(), inventory);
    for (name, bytes) in records {
        assert_eq!(wallet.read(name, 4 * 1024 * 1024).unwrap(), bytes);
    }
    assert!(!wallet.path().join("submission.json").exists());
    assert!(!original.directory().path().join("carrier.nrt").exists());
    assert!(!original.directory().path().join("replay.nrt").exists());
    assert_eq!(
        directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    assert_eq!(
        history
            .root()
            .read("anchor.nrt", MAX_CHECKPOINT_BYTES)
            .unwrap(),
        anchor
    );
    assert_eq!(
        history.root().read("original.nrt", 128 * 1024).unwrap(),
        selection
    );
    let retained = fixture
        .owner
        .required_enrollment(CustodyPurpose::Renewal(2))
        .unwrap();
    assert_eq!(retained.directory().path(), original.directory().path());
    assert!(retained.terms == terms);
    let prepared = retained
        .request(fixture.deadline())
        .unwrap()
        .inspect(&account, wallet.path())
        .unwrap();
    assert_eq!(prepared.phase(), NativePreparationPhase::Signed);
    assert_eq!(
        prepared
            .into_signed_transaction()
            .unwrap()
            .encode_wire_v1()
            .unwrap(),
        wire
    );
}

#[path = "renewal_tests/batch_tests.rs"]
mod batch_tests;
