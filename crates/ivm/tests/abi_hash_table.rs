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
        ivm::IvmProfileId::IMPLEMENTED.len(),
        "each implemented profile has exactly one row"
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
    let pair = parsed
        .iter()
        .find(|(name, _)| name == ivm::syscalls::AXT_PAIR_HOST_PROFILE)
        .expect("paired AXT profile row present");
    assert_eq!(
        pair.1,
        hex::encode(ivm::IvmProfileId::C10_AXT_PAIR.abi_hash())
    );
    for predecessor in [v1, named, carrier] {
        assert_ne!(pair.1, predecessor.1);
    }
}
