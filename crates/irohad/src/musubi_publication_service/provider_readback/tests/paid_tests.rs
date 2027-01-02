//! Exact payment collection, bounded scheduling and authenticated CAR ownership.
use super::*;
use crate::musubi_publication_service::provider_readback::paid::PaidReadback;
use iroha_musubi_service::MusubiPublicationServiceBackendErrorV1 as Error;
use std::time::{Duration, Instant};

const GRACE: Duration = Duration::from_secs(30);

fn collect(
    job: &mut PaidReadback,
    core: &mut ReadbackCoreV1<FixtureSourceV1>,
    request: &MusubiProviderReadbackRequestV1,
) -> Result<MusubiProviderReadbackResponseV1, Error> {
    let started = Instant::now();
    loop {
        let result = job
            .collect(core, request, GRACE)
            .expect("owner has a transfer");
        if !matches!(result, Err(Error::ReadbackPending)) {
            return result;
        }
        assert!(started.elapsed() < GRACE);
        std::thread::yield_now();
    }
}

#[test]
fn paid_readback_priority_is_bounded_and_specific_to_an_acknowledged_location() {
    let (first, _) = fixture_request();
    let mut second = first.clone();
    second.provider = ProviderId::new([0x81; 32]);
    assert_ne!(first.provider, second.provider);
    let mut job = PaidReadback::default();
    assert!(!job.reserved(&second, GRACE));
    job.acknowledge(&first, None);
    assert!(!job.reserved(&first, GRACE));
    assert!(job.reserved(&second, GRACE));
    let mut changed = second.clone();
    changed.location.revision += 1;
    assert!(!job.reserved(&changed, GRACE));
    changed = second.clone();
    changed.operation_id[3] ^= 1;
    assert!(!job.reserved(&changed, GRACE));
    assert!(job.take_priority(&second).is_none());
    let original = job.take_priority(&first).unwrap();
    job.acknowledge(&first, Some(original));
    assert_eq!(job.take_priority(&first), Some(original));
    job.acknowledge(&first, Some(original.checked_sub(GRACE).unwrap()));
    assert!(!job.reserved(&second, GRACE));
    job.acknowledge(&second, None);
    assert!(job.reserved(&first, GRACE));
    // An actual failure on the next attempt consumes priority without replacing it.
    assert!(job.take_priority(&second).is_some());
    assert!(!job.reserved(&first, GRACE));
}

#[test]
fn paid_readback_retains_only_the_exact_authenticated_transfer_across_polls() {
    let (request, source) = fixture_request();
    let plan = source.plan.clone();
    let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
    let mut job = PaidReadback::default();
    assert!(!job.has_transfer());
    assert_eq!(
        job.start(&mut core, &request, plan.clone(), None),
        Err(Error::ReadbackPending)
    );
    assert!(job.has_transfer());
    for field in 0..5 {
        let mut foreign = request.clone();
        match field {
            0 => foreign.provider = ProviderId::new([0x81; 32]),
            1 => foreign.location.revision += 1,
            2 => foreign.operation_id[0] ^= 1,
            3 => foreign.expected_policy_revision += 1,
            _ => foreign.finalized_registration.snapshot.finalized_height += 1,
        }
        assert_eq!(
            job.collect(&mut core, &foreign, GRACE),
            Some(Err(Error::Retryable))
        );
        assert_eq!(
            job.start(&mut core, &foreign, plan.clone(), None),
            Err(Error::Retryable)
        );
    }
    let verified = collect(&mut job, &mut core, &request).unwrap();
    verified.validate_for(&request).unwrap();
    assert!(!job.has_transfer());
    assert!(job.collect(&mut core, &request, GRACE).is_none());
    assert_eq!(core.source.car_calls, 1);
}

#[test]
fn paid_readback_never_completes_incomplete_excess_or_altered_bytes() {
    for (case, expected) in [
        (0, Error::Retryable),
        (1, Error::Permanent),
        (2, Error::Permanent),
    ] {
        let (request, mut source) = fixture_request();
        match case {
            0 => {
                source.car.pop();
            }
            1 => source.car.push(1),
            _ => source.car[0] ^= 1,
        }
        let plan = source.plan.clone();
        let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
        let mut job = PaidReadback::default();
        assert_eq!(
            job.start(&mut core, &request, plan, None),
            Err(Error::ReadbackPending)
        );
        assert_eq!(collect(&mut job, &mut core, &request), Err(expected));
        assert!(!job.has_transfer());
        assert_eq!(core.source.car_calls, 1);
    }
}

#[test]
fn abandoned_paid_readback_can_be_reclaimed_only_after_completion() {
    let (request, source) = fixture_request();
    let plan = source.plan.clone();
    let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
    let mut job = PaidReadback::default();
    assert_eq!(
        job.start(&mut core, &request, plan, None),
        Err(Error::ReadbackPending)
    );
    let mut replacement = request.clone();
    replacement.location.revision += 1;
    let started = Instant::now();
    while let Some(refusal) = job.collect(&mut core, &replacement, Duration::ZERO) {
        assert_eq!(refusal, Err(Error::Retryable));
        assert!(started.elapsed() < GRACE);
        std::thread::yield_now();
    }
    assert!(!job.has_transfer());
    assert!(job.collect(&mut core, &request, GRACE).is_none());
    assert_eq!(core.source.car_calls, 1);
}

#[test]
fn paid_readback_temporary_final_refusal_keeps_one_exact_verified_response() {
    let (request, source) = fixture_request();
    let plan = source.plan.clone();
    let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
    let mut job = PaidReadback::default();
    assert_eq!(
        job.start(&mut core, &request, plan, None),
        Err(Error::ReadbackPending)
    );
    let verified = collect(&mut job, &mut core, &request).unwrap();
    let mut other = request.clone();
    other.location.revision += 1;
    assert_eq!(
        job.after_validation(&request, verified.clone(), Err(Error::Retryable)),
        Err(Error::Retryable)
    );
    assert!(job.has_transfer());
    assert!(job.take_verified(&other, GRACE).is_none());
    assert_eq!(job.take_verified(&request, GRACE), Some(verified.clone()));
    assert!(job.take_verified(&request, GRACE).is_none());
    assert_eq!(
        job.after_validation(&request, verified.clone(), Err(Error::Permanent)),
        Err(Error::Permanent)
    );
    assert!(job.take_verified(&request, GRACE).is_none());
    assert_eq!(
        job.after_validation(&request, verified.clone(), Err(Error::Retryable)),
        Err(Error::Retryable)
    );
    assert!(job.take_verified(&request, Duration::ZERO).is_none());
    assert_eq!(
        job.after_validation(&request, verified.clone(), Ok(())),
        Ok(verified)
    );
    assert_eq!(core.source.car_calls, 1);
}

#[test]
fn cancelled_car_stops_reading_and_drops_its_original_reader() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Slow(Arc<AtomicUsize>);
    impl std::io::Read for Slow {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            assert_eq!(self.0.fetch_add(1, Ordering::SeqCst), 0);
            bytes[0] = 1;
            Ok(1)
        }
    }
    impl Drop for Slow {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    for size in [1, 2] {
        let counts = Arc::new(AtomicUsize::new(0));
        let stream = OpenCar {
            reader: Box::new(Slow(Arc::clone(&counts))),
            car: vec![0; size],
        };
        assert!(matches!(
            stream.drain(|| counts.load(Ordering::SeqCst) == 1),
            CarBytes::Incomplete
        ));
        assert_eq!(counts.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn contended_paid_transfer_cancels_only_an_idle_owner_and_joins_before_reuse() {
    use std::sync::mpsc;
    struct Delayed {
        started: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
        ended: mpsc::Sender<()>,
    }
    impl std::io::Read for Delayed {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            self.started.send(()).unwrap();
            self.resume.recv_timeout(GRACE).unwrap();
            bytes[0] = 0;
            Ok(1)
        }
    }
    impl Drop for Delayed {
        fn drop(&mut self) {
            let _ = self.ended.send(());
        }
    }
    let (request, mut source) = fixture_request();
    let (started, enter) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (ended, exit) = mpsc::channel();
    source.delayed = Some(Box::new(Delayed {
        started,
        resume,
        ended,
    }));
    let plan = source.plan.clone();
    let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
    let mut job = PaidReadback::default();
    let mut other = request.clone();
    other.location.revision += 1;
    assert_eq!(
        job.start(&mut core, &request, plan.clone(), None),
        Err(Error::ReadbackPending)
    );
    enter.recv_timeout(GRACE).unwrap();
    assert_eq!(
        job.collect(&mut core, &other, GRACE),
        Some(Err(Error::Retryable))
    );
    assert_eq!(
        job.collect(&mut core, &request, GRACE),
        Some(Err(Error::ReadbackPending))
    );
    assert!(job.renewal().is_ok());
    job.reject_target(&other);
    assert!(job.renewal().is_ok());
    assert_eq!(
        job.collect(&mut core, &other, Duration::ZERO),
        Some(Err(Error::Retryable))
    );
    assert_eq!(
        job.collect(&mut core, &request, GRACE),
        Some(Err(Error::Retryable))
    );
    assert_eq!(
        job.start(&mut core, &other, plan.clone(), None),
        Err(Error::Retryable)
    );
    assert_eq!(core.source.car_calls, 1);
    assert!(matches!(job.renewal(), Err(Error::Retryable)));
    assert!(exit.try_recv().is_err());
    release.send(()).unwrap();
    exit.recv_timeout(GRACE).unwrap();
    let now = Instant::now();
    while let Some(blocked) = job.collect(&mut core, &other, GRACE) {
        assert_eq!(blocked, Err(Error::Retryable));
        assert!(now.elapsed() < GRACE);
        std::thread::yield_now();
    }
    assert_eq!(
        job.start(&mut core, &other, plan, None),
        Err(Error::ReadbackPending)
    );
    collect(&mut job, &mut core, &other)
        .unwrap()
        .validate_for(&other)
        .unwrap();
    assert_eq!(core.source.car_calls, 2);
}

#[test]
fn permanent_target_refusal_retires_only_its_own_transfer_and_verified_result() {
    let (request, source) = fixture_request();
    let mut other = request.clone();
    other.operation_id[0] ^= 1;
    let plan = source.plan.clone();
    let mut core = ReadbackCoreV1::new(request.network_id, source).unwrap();
    let mut job = PaidReadback::default();
    assert!(job.renewal().unwrap().is_none());
    assert_eq!(
        job.start(&mut core, &request, plan.clone(), None),
        Err(Error::ReadbackPending)
    );
    job.reject_target(&other);
    let verified = collect(&mut job, &mut core, &request).unwrap();
    assert_eq!(
        job.after_validation(&request, verified, Err(Error::Retryable)),
        Err(Error::Retryable)
    );
    job.reject_target(&other);
    assert!(job.has_transfer());
    job.reject_target(&request);
    assert!(!job.has_transfer());
    assert!(job.take_verified(&request, GRACE).is_none());

    assert_eq!(
        job.start(&mut core, &request, plan, None),
        Err(Error::ReadbackPending)
    );
    job.reject_target(&request);
    let until = Instant::now() + GRACE;
    while job.has_transfer() {
        assert_eq!(
            job.collect(&mut core, &request, GRACE),
            Some(Err(Error::Retryable))
        );
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    assert!(job.renewal().unwrap().is_none());
}
