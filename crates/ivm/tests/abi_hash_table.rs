//! Canonical hash rows distinguish named host profiles within ABI V1.
#[test]
fn abi_hash_markdown_matches_computed_values() {
    let table = ivm::syscalls::render_abi_hashes_markdown_table();
    // Every immutable named host profile uses ABI version 1 with a separate exact identity.
    let mut rows = Vec::new();
    for line in table.lines() {
        if line.starts_with("|---") {
            continue;
        }
        if line.starts_with("| Policy ") {
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        rows.push(line.to_string());
    }
    assert_eq!(
        rows.len(),
        4,
        "expected baseline, lifecycle, carrier and billing profile rows"
    );
    let mut parsed = Vec::new();
    for row in rows {
        let parts: Vec<_> = row.split('|').map(|s| s.trim()).collect();
        assert!(parts.len() >= 3);
        let name = parts[1];
        let hex = parts[2];
        assert_eq!(hex.len(), 64, "abi hash must be 32 bytes hex");
        parsed.push((name.to_string(), hex.to_string()));
    }
    // Check ABI v1 value matches compute_abi_hash(AbiV1)
    let v1 = parsed
        .iter()
        .find(|(n, _)| n == "ABI v1")
        .expect("ABI v1 row present");
    let expected = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    assert_eq!(v1.1, hex::encode(expected), "V1 hash mismatch");
    let named = parsed
        .iter()
        .find(|(name, _)| name == ivm::syscalls::RUNTIME_LIFECYCLE_HOST_PROFILE)
        .expect("named runtime lifecycle profile row present");
    let named_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1RuntimeLifecycle);
    assert_eq!(named.1, hex::encode(named_hash));
    assert_ne!(named.1, v1.1);
    let carrier = parsed
        .iter()
        .find(|(name, _)| name == ivm::syscalls::GENERIC_CARRIER_HOST_PROFILE)
        .unwrap();
    assert_eq!(
        carrier.1,
        hex::encode(ivm::IvmProfileId::C10_GENERIC_CARRIER.abi_hash())
    );
    assert_ne!(carrier.1, named.1);
    assert_ne!(carrier.1, v1.1);
    let billing = parsed
        .iter()
        .find(|(name, _)| name == ivm::syscalls::SUBSCRIPTION_BILLING_HOST_PROFILE)
        .expect("fixed billing profile row");
    assert_eq!(
        billing.1,
        hex::encode(ivm::IvmProfileId::C10_SUBSCRIPTION_BILLING.abi_hash())
    );
    for other in [v1, named, carrier] {
        assert_ne!(billing.1, other.1);
    }
}

#[test]
fn subscription_static_validation_and_loading_agree() {
    let profile = ivm::IvmProfileId::C10_SUBSCRIPTION_BILLING;
    let mut bytes = ivm::ProgramMetadata::default().encode_for_profile(profile, 0);
    bytes.extend_from_slice(&ivm::syscalls::SUBSCRIPTION_BILLING_CODE);
    ivm::IVM::validate_program_for_profile(&bytes, profile).unwrap();
    let mut vm = ivm::IVM::new(100_000);
    vm.load_program_for_profile(&bytes, profile).unwrap();
    assert_eq!(vm.profile_id(), profile);
    for other in ivm::IvmProfileId::IMPLEMENTED {
        if other != profile {
            assert!(ivm::IVM::validate_program_for_profile(&bytes, other).is_err());
            assert!(
                ivm::IVM::new(100_000)
                    .load_program_for_profile(&bytes, other)
                    .is_err()
            );
        }
    }
    bytes.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    assert!(ivm::IVM::validate_program_for_profile(&bytes, profile).is_err());
    assert!(
        ivm::IVM::new(100_000)
            .load_program_for_profile(&bytes, profile)
            .is_err()
    );
}
