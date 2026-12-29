use super::*;
use crate::ProgramMetadata;
use crate::pointer_abi::PointerType;
use iroha_data_model::name::MAX_NAME_BYTES;
use iroha_data_model::privacy::{PRIVACY_RETIRED_PROTOCOL_LABELS_V1, PrivacyProtocolIdV1};
use iroha_data_model::zk::BackendTag;

fn test_tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
    out.extend_from_slice(&(kind as u16).to_be_bytes());
    out.push(1);
    out.extend_from_slice(
        &u32::try_from(payload.len())
            .expect("test payload length")
            .to_be_bytes(),
    );
    out.extend_from_slice(payload);
    let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
    out.extend_from_slice(&hash);
    out
}

#[test]
fn encoded_private_input_transport_rejects_unbounded_state_before_retention() {
    let too_many = vec![Vec::new(); MAX_PRIVATE_INPUTS_V1 + 1];
    assert!(matches!(
        DefaultHost::with_encoded_private_inputs(too_many),
        Err(VMError::NoritoInvalid)
    ));

    let too_large = vec![vec![0_u8; MAX_PRIVATE_INPUT_RECORD_BYTES_V1 + 1]];
    assert!(matches!(
        DefaultHost::with_encoded_private_inputs(too_large),
        Err(VMError::NoritoInvalid)
    ));

    let bounded_but_malformed = vec![vec![0xA5; MAX_PRIVATE_INPUT_RECORD_BYTES_V1]];
    let host = DefaultHost::with_encoded_private_inputs(bounded_but_malformed)
        .expect("bounded bytes are decoded only after runtime metering");
    assert_eq!(host.private_inputs.len(), 1);
    assert_eq!(
        host.private_inputs[0].len(),
        MAX_PRIVATE_INPUT_RECORD_BYTES_V1
    );
}

#[test]
fn unchecked_private_input_injector_is_test_only() {
    let oversized = vec![vec![0_u8; MAX_PRIVATE_INPUT_RECORD_BYTES_V1 + 1]];
    let host = DefaultHost::with_encoded_private_inputs_unchecked(oversized);
    assert_eq!(
        host.private_inputs[0].len(),
        MAX_PRIVATE_INPUT_RECORD_BYTES_V1 + 1
    );
}

#[test]
fn default_host_rejects_noncanonical_axt_policy_snapshot_without_panicking() {
    let snapshot = AxtPolicySnapshot {
        version: 1,
        entries: Vec::new(),
    };

    assert!(matches!(
        DefaultHost::new().with_axt_policy_from_snapshot(&snapshot),
        Err(AxtPolicySnapshotValidationError::VersionMismatch {
            expected: 0,
            actual: 1,
        })
    ));
}

fn dummy_zk_batch_envelope() -> OpenVerifyEnvelope {
    OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        "test-circuit-v1",
        [0x11; 32],
        vec![0x22; 64],
        vec![0x33; 96],
    )
}

fn valid_vrf_request(chain_id: &[u8], input: &[u8]) -> crate::vrf::VrfVerifyRequest {
    use blstrs::{G1Projective, G2Projective, Scalar};
    use group::{Curve as _, Group as _};

    let secret = Scalar::from(7_u64);
    let public_key = (G1Projective::generator() * secret)
        .to_affine()
        .to_compressed();
    let mut preimage =
        Vec::with_capacity(b"iroha:vrf:v1:input|".len() + chain_id.len() + 1 + input.len());
    preimage.extend_from_slice(b"iroha:vrf:v1:input|");
    preimage.extend_from_slice(chain_id);
    preimage.push(b'|');
    preimage.extend_from_slice(input);
    let message: [u8; 32] = iroha_crypto::Hash::new(&preimage).into();
    const DST: &[u8] = b"BLS12381G2_XMD:SHA-256_SSWU_RO_IROHA_VRF_V1";
    let proof = (G2Projective::hash_to_curve(&message, DST, &[]) * secret)
        .to_affine()
        .to_compressed();
    crate::vrf::VrfVerifyRequest {
        variant: 1,
        pk: public_key.to_vec(),
        proof: proof.to_vec(),
        chain_id: chain_id.to_vec(),
        input: input.to_vec(),
    }
}

fn run_vm_dispatched_vrf_batch(payload: &[u8]) -> (IVM, DefaultHost, u64) {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let scall = crate::encoding::wide::encode_sys(
        crate::instruction::wide::system::SCALL,
        u8::try_from(syscalls::SYSCALL_VRF_VERIFY_BATCH).expect("syscall fits"),
    );
    let mut code = Vec::new();
    code.extend_from_slice(&scall.to_le_bytes());
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load VRF batch test program");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, payload))
        .expect("allocate VRF batch");
    vm.set_register(10, pointer);
    vm.set_register(11, u64::MAX);
    vm.set_register(12, u64::MAX);
    let mut host = DefaultHost::new().with_chain_id(b"test-chain".to_vec());
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &vm)
        .expect("quote VRF batch without decoding");
    let instruction_gas = gas::cost_of(scall).expect("SCALL is scheduled");
    vm.set_gas_limit(instruction_gas.saturating_add(quote));
    vm.run_with_host(&mut host)
        .expect("VRF status paths do not trap");
    (vm, host, quote)
}

fn run_vm_dispatched_zk_batch(payload: &[u8]) -> (IVM, DefaultHost, u64) {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let scall = crate::encoding::wide::encode_sys(
        crate::instruction::wide::system::SCALL,
        u8::try_from(syscalls::SYSCALL_ZK_VERIFY_BATCH).expect("syscall fits"),
    );
    let mut code = Vec::new();
    code.extend_from_slice(&scall.to_le_bytes());
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load ZK batch test program");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, payload))
        .expect("allocate ZK batch");
    vm.set_register(10, pointer);
    vm.set_register(11, u64::MAX);
    vm.set_register(12, u64::MAX);
    let mut host = DefaultHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &vm)
        .expect("quote ZK batch without decoding");
    let instruction_gas = gas::cost_of(scall).expect("SCALL is scheduled");
    vm.set_gas_limit(instruction_gas.saturating_add(quote));
    vm.run_with_host(&mut host)
        .expect("ZK status paths do not trap");
    (vm, host, quote)
}

#[test]
fn downcast_default_host() {
    let mut host: Box<dyn IVMHost + Send + Sync> = Box::new(DefaultHost::new());
    assert!(host.as_any().downcast_mut::<DefaultHost>().is_some());
}

#[test]
fn default_host_pointer_decoders_enforce_owned_provenance_and_integrity() {
    let blob = test_tlv(PointerType::Blob, b"owned-heap-input");

    let mut heap_vm = IVM::new(u64::MAX);
    let heap_pointer = heap_vm
        .alloc_heap(u64::try_from(blob.len()).expect("TLV length fits u64"))
        .expect("allocate complete HEAP envelope");
    heap_vm
        .store_bytes(heap_pointer, &blob)
        .expect("store complete HEAP envelope");
    heap_vm.set_register(10, heap_pointer);
    DefaultHost::new()
        .syscall(syscalls::SYSCALL_SHA256_HASH, &mut heap_vm)
        .expect("allocated HEAP must be a valid pointer-ABI source");
    let digest = heap_vm
        .validate_tlv(heap_vm.register(10))
        .expect("validate hash result");
    assert_eq!(digest.type_id, PointerType::Blob);
    assert_eq!(digest.payload.len(), 32);

    for (label, pointer) in [
        ("unallocated HEAP", Memory::HEAP_START),
        ("OUTPUT", Memory::OUTPUT_START),
        ("stack", Memory::STACK_START),
    ] {
        let mut vm = IVM::new(u64::MAX);
        vm.store_bytes(pointer, &blob)
            .unwrap_or_else(|error| panic!("store {label} envelope: {error:?}"));
        vm.set_register(10, pointer);
        assert!(
            matches!(
                DefaultHost::new().syscall(syscalls::SYSCALL_SHA256_HASH, &mut vm),
                Err(VMError::NoritoInvalid)
            ),
            "{label} bytes must not acquire pointer provenance"
        );
        assert_eq!(vm.register(10), pointer);
    }

    let mut partial_vm = IVM::new(u64::MAX);
    let owned_blob_bytes = blob
        .len()
        .checked_sub(8)
        .expect("Blob envelope exceeds one HEAP alignment unit");
    let partial_pointer = partial_vm
        .alloc_heap(u64::try_from(owned_blob_bytes).expect("partial length fits u64"))
        .expect("allocate truncated HEAP ownership");
    partial_vm
        .store_bytes(partial_pointer, &blob)
        .expect("write across the unowned HEAP boundary");
    partial_vm.set_register(10, partial_pointer);
    assert!(matches!(
        DefaultHost::new().syscall(syscalls::SYSCALL_SHA256_HASH, &mut partial_vm),
        Err(VMError::NoritoInvalid)
    ));

    for malformed in [test_tlv(PointerType::Name, b"wrong-type"), {
        let mut corrupted = blob.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        corrupted
    }] {
        let mut vm = IVM::new(u64::MAX);
        let pointer = vm
            .alloc_host_tlv(&malformed)
            .expect("allocate malformed adversarial envelope");
        vm.set_register(10, pointer);
        assert!(matches!(
            DefaultHost::new().syscall(syscalls::SYSCALL_SHA256_HASH, &mut vm),
            Err(VMError::NoritoInvalid)
        ));
    }

    let mut code_vm = IVM::new(u64::MAX);
    let mut code = crate::encoding::wide::encode_halt().to_le_bytes().to_vec();
    let code_pointer = u64::try_from(code.len()).expect("code offset fits u64");
    code.extend_from_slice(&blob);
    code_vm.load_code(&code).expect("load arbitrary code bytes");
    code_vm.set_register(10, code_pointer);
    assert!(matches!(
        DefaultHost::new().syscall(syscalls::SYSCALL_SHA256_HASH, &mut code_vm),
        Err(VMError::NoritoInvalid)
    ));
}

#[test]
fn default_host_public_input_result_spills_to_owned_heap() {
    let mut vm = IVM::new(u64::MAX);
    vm.alloc_input_tlv(&vec![0; Memory::INPUT_SIZE as usize])
        .expect("fill INPUT exactly");

    let name: Name = "payload".parse().expect("public input name");
    let name_payload = norito::to_bytes(&name).expect("encode public input name");
    let name_pointer = vm
        .alloc_host_tlv(&test_tlv(PointerType::Name, &name_payload))
        .expect("spill public input name to HEAP");
    let expected = test_tlv(PointerType::Blob, b"heap-backed-public-input");
    let mut inputs = BTreeMap::new();
    inputs.insert(name, expected);
    let mut host = DefaultHost::new().with_public_inputs(inputs);
    vm.set_register(10, name_pointer);

    host.syscall(syscalls::SYSCALL_GET_PUBLIC_INPUT, &mut vm)
        .expect("materialize public input after INPUT exhaustion");

    let output_pointer = vm.register(10);
    assert!((Memory::HEAP_START..Memory::INPUT_START).contains(&output_pointer));
    let output = vm
        .validate_tlv(output_pointer)
        .expect("validate HEAP result");
    assert_eq!(output.type_id, PointerType::Blob);
    assert_eq!(output.payload, b"heap-backed-public-input");
}

#[test]
fn default_host_large_public_input_dispatch_stays_within_reserved_quote() {
    let name: Name = "large_payload".parse().expect("public input name");
    let payload = vec![0x6b; (Memory::INPUT_SIZE as usize) * 2];
    let expected = test_tlv(PointerType::Blob, &payload);
    let mut inputs = BTreeMap::new();
    inputs.insert(name.clone(), expected);
    let mut host = DefaultHost::new().with_public_inputs(inputs);
    let mut vm = IVM::new(1_000_000);
    let code = [
        crate::encoding::wide::encode_sys(
            crate::instruction::wide::system::SCALL,
            u8::try_from(syscalls::SYSCALL_GET_PUBLIC_INPUT).expect("syscall fits"),
        )
        .to_le_bytes(),
        crate::encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat();
    vm.load_code(&code).expect("load public-input program");
    let name_payload = norito::to_bytes(&name).expect("encode public input name");
    let name_pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::Name, &name_payload))
        .expect("allocate input name");
    vm.set_register(10, name_pointer);

    vm.run_with_host(&mut host)
        .expect("dispatcher must reconcile the heap-sized result quote");

    let output_pointer = vm.register(10);
    assert!((Memory::HEAP_START..Memory::INPUT_START).contains(&output_pointer));
    let output = vm
        .validate_tlv(output_pointer)
        .expect("validate heap-backed public input");
    assert_eq!(output.type_id, PointerType::Blob);
    assert_eq!(output.payload, payload);
}

#[test]
fn nested_call_rollback_restores_committed_output() {
    let mut host = DefaultHost::new();
    host.pub_output = vec![1, 2, 3];
    let checkpoint = host.begin_forwarded_call();
    host.pub_output = vec![9; 1024];

    assert!(host.rollback_forwarded_call(checkpoint));
    assert_eq!(host.pub_output, [1, 2, 3]);
}

#[test]
fn conservative_quote_ignores_registers_outside_the_syscall_signature() {
    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, &[0x5A; 256]))
        .expect("allocate quote fixture");
    let syscall = syscalls::SYSCALL_REGISTER_DOMAIN;
    let baseline = conservative_syscall_gas_quote(syscall, &vm);

    vm.set_register(15, pointer);
    vm.registers.set_tag(15, true);
    assert_eq!(
        conservative_syscall_gas_quote(syscall, &vm),
        baseline,
        "an unrelated secret register must not influence public gas"
    );

    vm.set_register(10, pointer);
    assert!(
        conservative_syscall_gas_quote(syscall, &vm) > baseline,
        "the documented r10 argument must remain part of the quote"
    );
}

fn maximum_bounded_state_path(index: usize) -> StatePath {
    let prefix = format!("k{index:02}/");
    let suffix_len = syscalls::STATE_MAX_PATH_BYTES
        .checked_sub(prefix.len())
        .expect("bounded prefix fits in Name");
    let path: StatePath = format!("{prefix}{}", "a".repeat(suffix_len))
        .parse()
        .expect("maximum bounded state path");
    assert_eq!(path.as_ref().len(), syscalls::STATE_MAX_PATH_BYTES);
    assert!(
        state_path_payload_len(&path).expect("state path length")
            <= syscalls::STATE_MAX_PATH_FRAME_BYTES
    );
    assert_eq!(
        state_path_payload_len(&path).expect("state path length"),
        norito::to_bytes(&path).expect("encode state path").len(),
        "path bound and canonical framed encoding must use one size definition"
    );
    path
}

fn maximum_bounded_state_map_fixture(fill: u8) -> (Name, Vec<u8>) {
    let base: Name = "b"
        .repeat(syscalls::STATE_MAP_MAX_BASE_BYTES)
        .parse()
        .expect("maximum map base");
    let key = vec![fill; syscalls::STATE_MAP_MAX_KEY_BYTES];
    let path = canonical_state_map_path(&base, &key).expect("maximum bounded map path");
    assert_eq!(
        path.as_ref().len(),
        syscalls::STATE_MAP_MAX_BASE_BYTES + 1 + 2 * syscalls::STATE_MAP_MAX_KEY_BYTES
    );
    assert_eq!(
        state_path_payload_len(&path).expect("framed path length"),
        norito::to_bytes(&path).expect("encode maximum path").len()
    );
    (base, key)
}

#[test]
fn maximum_state_map_base_and_key_fit_final_framed_path() {
    let (base, key) = maximum_bounded_state_map_fixture(0xa5);
    let base_len = state_path_name_payload_len(&base).expect("base length");
    assert!(base_len <= syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES);
    let path = canonical_state_map_path(&base, &key).expect("maximum canonical map path");
    let path_len = state_path_payload_len(&path).expect("path length");
    assert!(path_len <= syscalls::STATE_MAX_PATH_FRAME_BYTES);
    let (_, output_bound) =
        quote_canonical_state_map_path_lengths(base_len, key.len()).expect("header quote");
    assert!(output_bound >= path_len);
    let (_, configured_output_bound) = quote_canonical_state_map_path_lengths(
        syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES,
        syscalls::STATE_MAP_MAX_KEY_BYTES,
    )
    .expect("configured maximum header lengths");
    assert!(configured_output_bound <= syscalls::STATE_MAX_PATH_FRAME_BYTES);

    assert_eq!(
        canonical_state_map_path(&base, &[0u8; syscalls::STATE_MAP_MAX_KEY_BYTES + 1]),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        quote_canonical_state_map_path_lengths(syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES + 1, 1),
        Err(VMError::NoritoInvalid)
    );
    assert!("b".repeat(MAX_NAME_BYTES + 1).parse::<Name>().is_err());
    assert!(
        "p".repeat(syscalls::STATE_MAX_PATH_BYTES + 1)
            .parse::<StatePath>()
            .is_err()
    );
}

#[test]
fn state_keys_page_bound_covers_admissible_pages_and_rejects_item_overflow() {
    let maximum_items = usize::try_from(syscalls::STATE_KEYS_MAX_ITEMS)
        .expect("the V1 state-key page limit must fit usize");
    for count in [0_usize, 1, maximum_items] {
        let keys: Vec<StatePath> = (0..count)
            .map(|index| {
                let prefix = format!("k{index:02}/");
                format!("{prefix}{}", "a".repeat(8 * 1024 - prefix.len()))
                    .parse()
                    .expect("bounded page path")
            })
            .collect();
        let encoded = norito::to_bytes(&keys).expect("encode bounded state-key page");
        let quote =
            state_keys_page_gas_quote(&keys, 0, 0, u64::try_from(count).expect("small page"))
                .expect("quote bounded state-key page");
        assert!(
            quote.saturating_sub(STATE_QUERY_GAS_BASE)
                >= u64::try_from(encoded.len()).expect("encoded page length"),
            "page bound underquoted {count} large state paths"
        );
        assert!(encoded.len() <= syscalls::STATE_MAP_MAX_PAGE_BYTES);
    }
    let oversized: Vec<StatePath> = (0..=maximum_items)
        .map(maximum_bounded_state_path)
        .collect();
    assert_eq!(
        state_keys_page_gas_quote(&oversized, 0, 0, syscalls::STATE_KEYS_MAX_ITEMS + 1,),
        Err(VMError::NoritoInvalid)
    );
}

#[test]
fn state_path_and_page_bounds_ignore_ambient_layout() {
    let path: StatePath = "state/ambient_layout_probe"
        .parse()
        .expect("valid state path");
    let canonical_name = encode_canonical_norito(&path).expect("encode canonical state path");
    let canonical_path_len = state_path_payload_len(&path).expect("canonical state path length");
    let canonical_tail = state_keys_response_tail_after_item(0, 0, path.as_ref())
        .expect("canonical state-key page tail");

    assert_eq!(canonical_path_len, canonical_name.len());

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let alternate_name = norito::to_bytes(&path).expect("encode alternate-layout state path");
    assert_ne!(
        alternate_name, canonical_name,
        "fixture must distinguish the ambient layout from canonical V1"
    );
    assert_eq!(
        state_path_payload_len(&path),
        Ok(canonical_path_len),
        "path admission and gas must use canonical V1 lengths"
    );
    assert_eq!(
        state_keys_response_tail_after_item(0, 0, path.as_ref()),
        Ok(canonical_tail),
        "page selection and response bounds must use canonical V1 lengths"
    );
}

#[test]
fn maximum_state_map_page_is_accepted_by_key_decoder() {
    let (base, maximum_key) = maximum_bounded_state_map_fixture(0xa5);
    let mut expected_last = Vec::new();
    let mut paths = Vec::new();
    for index in 0..syscalls::STATE_KEYS_MAX_ITEMS {
        let mut key = maximum_key.clone();
        let last = key.len() - 1;
        key[last] = u8::try_from(index).expect("bounded index");
        if index + 1 == syscalls::STATE_KEYS_MAX_ITEMS {
            expected_last = key.clone();
        }
        paths.push(canonical_state_map_path(&base, &key).expect("bounded map path"));
    }
    let page = norito::to_bytes(&paths).expect("encode maximum map page");
    assert!(page.len() <= syscalls::STATE_MAP_MAX_PAGE_BYTES);
    state_keys_page_gas_quote(&paths, 0, 0, syscalls::STATE_KEYS_MAX_ITEMS)
        .expect("quote maximum map page");
    assert_eq!(
        canonical_state_map_key_at(
            &page,
            &base,
            syscalls::STATE_KEYS_MAX_ITEMS.saturating_sub(1),
        )
        .expect("decode last key"),
        Some(expected_last)
    );
}

#[test]
fn state_map_key_decoder_rejects_pages_not_produced_by_ordered_base_scan() {
    let base: Name = "orders".parse().expect("map base");
    let other: Name = "payments".parse().expect("foreign map base");
    let first = canonical_state_map_path(&base, &[0x01]).expect("first map path");
    let second = canonical_state_map_path(&base, &[0x02]).expect("second map path");
    let foreign = canonical_state_map_path(&other, &[0x03]).expect("foreign map path");

    for paths in [
        vec![second.clone(), first.clone()],
        vec![first.clone(), first.clone()],
        vec![first.clone(), foreign],
    ] {
        let page = encode_canonical_norito(&paths).expect("encode adversarial page");
        assert_eq!(
            canonical_state_map_key_at(&page, &base, u64::MAX),
            Err(VMError::NoritoInvalid),
            "the complete page must be validated even when the index is out of range"
        );
    }
}

#[test]
fn state_map_key_decoder_rejects_oversized_sequence_during_bounded_decode() {
    let base: Name = "orders".parse().expect("map base");
    let paths = (0..=syscalls::STATE_KEYS_MAX_ITEMS)
        .map(|index| {
            canonical_state_map_path(&base, &index.to_le_bytes())
                .expect("canonical bounded map path")
        })
        .collect::<Vec<_>>();
    let page = encode_canonical_norito(&paths).expect("encode oversized map page");

    assert_eq!(
        canonical_state_map_key_at(&page, &base, 0),
        Err(VMError::DecodeError),
        "the top-level sequence limit must reject before Vec<StatePath> materialization"
    );
}

#[test]
fn state_keys_prepare_minimum_fits_default_and_rejects_bad_limits() {
    let empty = norito::to_bytes(&Vec::<StatePath>::new()).expect("encode empty state-key page");
    let prefix: StatePath = "k".parse().expect("state prefix");
    let prefix_len = state_path_payload_len(&prefix).expect("prefix length");
    let minimum = state_keys_prepare_minimum(prefix_len, syscalls::STATE_KEYS_MAX_ITEMS)
        .expect("prepare maximum page");
    assert!(
        minimum
            >= state_path_gas(prefix_len)
                .saturating_add(u64::try_from(empty.len()).expect("page length"))
    );
    assert!(
        minimum < 1_000_000,
        "an empty 64-item page must fit V1 default gas"
    );
    assert_eq!(
        state_keys_prepare_minimum(prefix_len, syscalls::STATE_KEYS_MAX_ITEMS + 1),
        Err(VMError::NoritoInvalid)
    );
}

#[test]
fn debug_log_quote_and_execution_charge_payload_bytes() {
    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, &[b'x'; 256]))
        .expect("allocate debug log fixture");
    vm.set_register(10, pointer);
    let mut host = DefaultHost::new();

    let quoted = host
        .prepare_syscall(syscalls::SYSCALL_DEBUG_LOG, &vm)
        .expect("quote debug log");
    let actual = host
        .syscall(syscalls::SYSCALL_DEBUG_LOG, &mut vm)
        .expect("execute debug log");
    assert_eq!(quoted, actual);
    assert_eq!(actual, debug_log_gas(256));
}

#[test]
fn default_host_accepts_only_the_canonical_envelope_schema() {
    let host = DefaultHost::new();
    let envelope = dummy_zk_batch_envelope();
    assert_eq!(host.validate_zk_open_envelope(&envelope), Err(ERR_BACKEND));

    let legacy = norito::to_bytes(&42_u64).expect("encode non-envelope archive");
    assert_eq!(decode_canonical_zk_envelope(&legacy), Err(ERR_DECODE));

    let canonical =
        encode_canonical_norito(&envelope).expect("encode canonical data-model envelope");
    assert!(decode_canonical_zk_envelope(&canonical).is_ok());
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&envelope).expect("encode alternate-layout data-model envelope")
    };
    assert_ne!(alternate, canonical);
    assert!(
        norito::decode_from_bytes::<OpenVerifyEnvelope>(&alternate).is_ok(),
        "ordinary Norito decoding must accept the advertised alternate layout"
    );
    assert_eq!(decode_canonical_zk_envelope(&alternate), Err(ERR_DECODE));
}

#[test]
fn default_host_rejects_every_reserved_privacy_circuit_label_before_dispatch() {
    let host = DefaultHost::new();
    for label in PrivacyProtocolIdV1::ALL
        .into_iter()
        .map(PrivacyProtocolIdV1::canonical_label)
        .chain(PRIVACY_RETIRED_PROTOCOL_LABELS_V1)
    {
        for circuit_id in [
            label.to_owned(),
            format!("halo2/ipa::{label}"),
            format!("generic/namespace/{label}"),
        ] {
            let mut envelope = dummy_zk_batch_envelope();
            envelope.circuit_id = circuit_id.clone();
            assert_eq!(
                host.validate_zk_open_envelope(&envelope),
                Err(ERR_DECODE),
                "reserved circuit id {circuit_id:?}"
            );
        }

        for near_miss in [format!("generic-{label}"), format!("{label}-generic")] {
            let mut envelope = dummy_zk_batch_envelope();
            envelope.circuit_id = near_miss.clone();
            assert_eq!(
                host.validate_zk_open_envelope(&envelope),
                Err(ERR_BACKEND),
                "portable near miss {near_miss:?} must pass shape validation"
            );
        }
    }
}

#[test]
fn time_syscalls_use_configured_deterministic_value() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();

    assert_eq!(
        host.syscall(syscalls::SYSCALL_CURRENT_TIME_MS, &mut vm),
        Ok(DefaultHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 0);

    host.set_current_time_ms(42);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm),
        Ok(DefaultHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 42);
}

#[test]
fn block_height_syscall_uses_configured_deterministic_value() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();

    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT, &mut vm),
        Ok(DefaultHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 0);

    host.set_current_block_height(77);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT, &mut vm),
        Ok(DefaultHost::sysvar_gas(0))
    );
    assert_eq!(vm.register(10), 77);
}

#[test]
fn chain_id_sysvar_charges_returned_bytes() {
    crate::set_banner_enabled(false);
    let chain_id = b"chain-A".to_vec();
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new().with_chain_id(chain_id.clone());

    assert_eq!(
        host.syscall(syscalls::SYSCALL_SYSVAR_CHAIN_ID, &mut vm),
        Ok(DefaultHost::sysvar_gas(chain_id.len()))
    );
    let tlv = vm.validate_tlv(vm.register(10)).expect("chain tlv");
    assert_eq!(tlv.type_id, PointerType::Blob);
    assert_eq!(tlv.payload, chain_id.as_slice());
}

#[test]
fn default_host_vrf_verify_status_paths_charge_bytes_and_examined_items() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new().with_chain_id(b"test-chain".to_vec());

    let wrong_type_payload = b"{\"not\":\"vrf\"}";
    let wrong_type_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, wrong_type_payload))
        .expect("alloc wrong type");
    vm.set_register(10, wrong_type_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(0, wrong_type_payload.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 1);

    let malformed = [0xff];
    let malformed_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &malformed))
        .expect("alloc malformed request");
    vm.set_register(10, malformed_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(0, malformed.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 2);

    let bad_pk = crate::vrf::VrfVerifyRequest {
        variant: 1,
        pk: vec![1],
        proof: vec![2; 96],
        chain_id: b"test-chain".to_vec(),
        input: b"message".to_vec(),
    };
    let body = norito::to_bytes(&bad_pk).expect("encode vrf request");
    let bad_pk_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &body))
        .expect("alloc bad pk request");
    vm.set_register(10, bad_pk_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(1, body.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 4);
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 2,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn default_host_vrf_batch_empty_request_is_rejected_without_output() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let request = crate::vrf::VrfVerifyBatchRequest { items: Vec::new() };
    let body = encode_canonical_norito(&request).expect("encode canonical VRF batch request");
    let ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &body))
        .expect("alloc batch request");

    let ambient_probe = vec!["first".to_owned(), "second".to_owned()];
    let canonical_probe =
        encode_canonical_norito(&ambient_probe).expect("encode canonical ambient probe");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let ambient_before =
        norito::to_bytes(&ambient_probe).expect("encode alternate-layout ambient probe");
    assert_ne!(ambient_before, canonical_probe);

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(0, body.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 9);
    assert_eq!(vm.register(12), u64::MAX);
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
    assert_eq!(
        norito::to_bytes(&ambient_probe).expect("encode ambient probe after syscall"),
        ambient_before,
        "host canonical decode and encode must restore the ambient layout"
    );
}

#[test]
fn default_host_vrf_verification_rejects_absent_host_chain_context() {
    crate::set_banner_enabled(false);
    let request = crate::vrf::VrfVerifyRequest {
        variant: 1,
        pk: vec![1; 48],
        proof: vec![2; 96],
        chain_id: b"guest-selected-chain".to_vec(),
        input: b"message".to_vec(),
    };
    let body = encode_canonical_norito(&request).expect("encode canonical VRF request");
    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &body))
        .expect("allocate VRF request");
    vm.set_register(10, pointer);
    let mut host = DefaultHost::new();

    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(1, body.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 8);

    let batch = crate::vrf::VrfVerifyBatchRequest {
        items: vec![request],
    };
    let batch_body = encode_canonical_norito(&batch).expect("encode canonical VRF batch request");
    let batch_pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &batch_body))
        .expect("allocate VRF batch request");
    vm.set_register(10, batch_pointer);
    vm.set_register(11, u64::MAX);
    vm.set_register(12, u64::MAX);

    assert_eq!(
        host.syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &mut vm),
        Ok(DefaultHost::vrf_verify_gas(1, batch_body.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 8);
    assert_eq!(vm.register(12), 0);
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 2,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn vm_dispatched_vrf_batch_count_boundaries_have_stable_refunds() {
    let invalid = crate::vrf::VrfVerifyRequest {
        variant: 0,
        pk: Vec::new(),
        proof: Vec::new(),
        chain_id: b"test-chain".to_vec(),
        input: Vec::new(),
    };
    for count in [0_usize, crate::vrf::MAX_VRF_VERIFY_BATCH_ITEMS_V1 + 1] {
        let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
            items: vec![invalid.clone(); count],
        })
        .expect("encode rejected VRF batch");
        let (vm, host, quote) = run_vm_dispatched_vrf_batch(&payload);
        assert_eq!(
            quote,
            DefaultHost::vrf_verify_gas(crate::vrf::MAX_VRF_VERIFY_BATCH_ITEMS_V1, payload.len())
        );
        assert_eq!(vm.register(10), 0);
        assert_eq!(vm.register(11), 9);
        assert_eq!(vm.register(12), u64::MAX);
        assert_eq!(
            vm.remaining_gas(),
            quote - DefaultHost::vrf_verify_gas(0, payload.len())
        );
        assert_eq!(
            host.vrf_execution_counters(),
            VrfExecutionCounters {
                canonical_decodes: 1,
                backend_invocations: 0,
                response_allocations: 0,
            }
        );
    }

    for count in [1_usize, crate::vrf::MAX_VRF_VERIFY_BATCH_ITEMS_V1] {
        let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
            items: vec![invalid.clone(); count],
        })
        .expect("encode admitted VRF batch");
        let (vm, host, quote) = run_vm_dispatched_vrf_batch(&payload);
        assert_eq!(vm.register(10), 0);
        assert_eq!(
            vm.register(11),
            3,
            "count {count} must pass batch admission"
        );
        assert_eq!(vm.register(12), 0);
        assert_eq!(
            vm.remaining_gas(),
            quote - DefaultHost::vrf_verify_gas(1, payload.len())
        );
        assert_eq!(
            host.vrf_execution_counters(),
            VrfExecutionCounters {
                canonical_decodes: 1,
                backend_invocations: 0,
                response_allocations: 0,
            }
        );
    }
}

#[test]
fn vm_dispatched_vrf_batch_rejects_alternate_layout_and_restores_ambient_flags() {
    let request = crate::vrf::VrfVerifyBatchRequest {
        items: vec![crate::vrf::VrfVerifyRequest {
            variant: 0,
            pk: Vec::new(),
            proof: Vec::new(),
            chain_id: Vec::new(),
            input: Vec::new(),
        }],
    };
    let canonical = encode_canonical_norito(&request).expect("encode canonical VRF batch");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&request).expect("encode alternate-layout VRF batch")
    };
    assert_ne!(alternate, canonical);
    assert!(
        norito::decode_from_bytes::<crate::vrf::VrfVerifyBatchRequest>(&alternate).is_ok(),
        "ordinary Norito must accept its advertised alternate layout"
    );

    let ambient_probe = vec!["first".to_owned(), "second".to_owned()];
    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let ambient_before = norito::to_bytes(&ambient_probe).expect("encode ambient VRF layout probe");
    let (vm, host, quote) = run_vm_dispatched_vrf_batch(&alternate);
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 2);
    assert_eq!(vm.register(12), u64::MAX);
    assert_eq!(
        vm.remaining_gas(),
        quote - DefaultHost::vrf_verify_gas(0, alternate.len())
    );
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
    assert_eq!(
        norito::to_bytes(&ambient_probe).expect("encode ambient probe after VRF syscall"),
        ambient_before
    );
}

#[test]
fn vm_dispatched_vrf_batch_rejects_forged_vector_length_before_backend_or_output() {
    const FORGED_LENGTH: u64 = 1 << 40;
    let request = crate::vrf::VrfVerifyBatchRequest { items: Vec::new() };
    let mut bare = Vec::new();
    {
        let _canonical =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::core::serialize_to_buffer(&request, &mut bare)
            .expect("encode bare canonical VRF batch");
    }
    assert!(
        bare.ends_with(&0_u64.to_le_bytes()),
        "empty batch must end in its zero sequence count"
    );
    let count_offset = bare.len() - core::mem::size_of::<u64>();
    bare[count_offset..].copy_from_slice(&FORGED_LENGTH.to_le_bytes());
    let forged = norito::core::frame_bare_with_header_flags::<crate::vrf::VrfVerifyBatchRequest>(
        &bare,
        norito::core::default_encode_flags(),
    )
    .expect("frame forged VRF batch with a valid checksum");

    let (vm, host, quote) = run_vm_dispatched_vrf_batch(&forged);
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 2);
    assert_eq!(vm.register(12), u64::MAX);
    assert_eq!(
        vm.remaining_gas(),
        quote - DefaultHost::vrf_verify_gas(0, forged.len())
    );
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn vm_dispatched_vrf_batch_refunds_unexamined_items() {
    let valid = valid_vrf_request(b"test-chain", b"valid");
    let invalid = crate::vrf::VrfVerifyRequest {
        variant: 0,
        pk: Vec::new(),
        proof: Vec::new(),
        chain_id: b"test-chain".to_vec(),
        input: b"invalid".to_vec(),
    };
    let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
        items: vec![valid, invalid],
    })
    .expect("encode VRF batch with second-item failure");
    let (vm, host, quote) = run_vm_dispatched_vrf_batch(&payload);

    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), 3);
    assert_eq!(vm.register(12), 1);
    assert_eq!(
        vm.remaining_gas(),
        quote - DefaultHost::vrf_verify_gas(2, payload.len())
    );
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 1,
            response_allocations: 0,
        }
    );
}

#[test]
fn vm_dispatched_vrf_batch_success_refunds_reserved_tail() {
    let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
        items: vec![valid_vrf_request(b"test-chain", b"success")],
    })
    .expect("encode successful VRF batch");
    let (vm, host, quote) = run_vm_dispatched_vrf_batch(&payload);

    assert_eq!(vm.register(11), 0);
    assert_eq!(vm.register(12), u64::MAX);
    let output = vm.validate_tlv(vm.register(10)).expect("VRF output");
    assert_eq!(output.type_id, PointerType::NoritoBytes);
    assert_eq!(
        norito::decode_from_bytes::<Vec<[u8; 32]>>(output.payload)
            .expect("decode VRF outputs")
            .len(),
        1
    );
    assert_eq!(
        vm.remaining_gas(),
        quote - DefaultHost::vrf_verify_gas(1, payload.len())
    );
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 1,
            response_allocations: 1,
        }
    );
}

#[test]
fn vrf_prepare_rejects_wrong_type_and_oversized_payload_without_decode() {
    let mut vm = IVM::new(u64::MAX);
    let wrong_type = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"wrong type"))
        .expect("allocate wrong-type VRF request");
    vm.set_register(10, wrong_type);
    let host = DefaultHost::new();
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &vm),
        Err(VMError::NoritoInvalid)
    );

    let oversized = vec![0_u8; crate::vrf::MAX_VRF_VERIFY_PAYLOAD_BYTES_V1 + 1];
    let envelope = test_tlv(PointerType::NoritoBytes, &oversized);
    let pointer = vm
        .alloc_heap(u64::try_from(envelope.len()).expect("oversized envelope length fits"))
        .expect("allocate oversized envelope");
    vm.store_bytes(pointer, &envelope)
        .expect("store oversized envelope");
    vm.set_register(10, pointer);
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &vm),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters::default()
    );
}

#[test]
fn unaffordable_vrf_batch_stops_before_decode_or_backend_work() {
    let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
        items: vec![valid_vrf_request(b"test-chain", b"unaffordable")],
    })
    .expect("encode VRF batch");
    let mut vm = IVM::new(u64::MAX);
    let scall = crate::encoding::wide::encode_sys(
        crate::instruction::wide::system::SCALL,
        u8::try_from(syscalls::SYSCALL_VRF_VERIFY_BATCH).expect("syscall fits"),
    );
    let mut code = Vec::new();
    code.extend_from_slice(&scall.to_le_bytes());
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load VRF batch program");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &payload))
        .expect("allocate VRF batch");
    vm.set_register(10, pointer);
    vm.set_register(11, 0xfeed);
    vm.set_register(12, 0xbeef);
    let mut host = DefaultHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &vm)
        .expect("quote VRF batch");
    vm.set_gas_limit(quote);

    assert_eq!(vm.run_with_host(&mut host), Err(VMError::OutOfGas));
    assert_eq!(vm.register(10), pointer);
    assert_eq!(vm.register(11), 0xfeed);
    assert_eq!(vm.register(12), 0xbeef);
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters::default()
    );
}

#[test]
fn vrf_batch_allocation_failure_reports_metered_work_without_publication() {
    let payload = encode_canonical_norito(&crate::vrf::VrfVerifyBatchRequest {
        items: vec![valid_vrf_request(b"test-chain", b"allocation")],
    })
    .expect("encode successful VRF batch");
    let input = test_tlv(PointerType::NoritoBytes, &payload);
    let mut vm = IVM::new(u64::MAX);
    let pointer = vm
        .alloc_input_tlv(&input)
        .expect("allocate canonical VRF batch");
    let aligned_used = input.len().next_multiple_of(8);
    let remaining = usize::try_from(Memory::INPUT_SIZE)
        .expect("INPUT size fits usize")
        .saturating_sub(aligned_used);
    vm.alloc_input_tlv(&vec![0_u8; remaining])
        .expect("fill the remaining INPUT allocator");
    vm.memory
        .set_heap_limit(0)
        .expect("disable heap spill allocation");
    vm.set_register(10, pointer);
    vm.set_register(11, 0xfeed);
    vm.set_register(12, 0xbeef);
    let mut host = DefaultHost::new();
    let actual = DefaultHost::vrf_verify_gas(1, payload.len());

    let error = host
        .syscall(syscalls::SYSCALL_VRF_VERIFY_BATCH, &mut vm)
        .expect_err("response allocation must fail");
    assert_eq!(error.split_metered(), (Some(actual), VMError::OutOfMemory));
    assert_eq!(vm.register(10), pointer);
    assert_eq!(vm.register(11), 0xfeed);
    assert_eq!(vm.register(12), 0xbeef);
    assert_eq!(
        host.vrf_execution_counters(),
        VrfExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 1,
            response_allocations: 0,
        }
    );
}

#[test]
fn default_host_zk_verify_status_paths_charge_payload_bytes() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();

    let malformed = [0xff, 0x00, 0x01];
    let ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &malformed))
        .expect("alloc malformed envelope");
    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_ZK_VERIFY_TRANSFER, &mut vm),
        Ok(gas::zk_verify_gas(malformed.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), ERR_DECODE);

    let canonical =
        norito::to_bytes(&dummy_zk_batch_envelope()).expect("encode canonical data-model envelope");
    let canonical_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &canonical))
        .expect("allocate canonical envelope");
    vm.set_register(10, canonical_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_ZK_VERIFY_TRANSFER, &mut vm),
        Ok(host
            .zk_gas_schedule()
            .actual_single_gas(canonical.len(), 64))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), ERR_BACKEND);

    let batch_payload = b"batch-envelope";
    let batch_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, batch_payload))
        .expect("alloc batch envelope");
    vm.set_register(10, batch_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &mut vm),
        Ok(host
            .zk_gas_schedule()
            .conservative_batch_gas(1, batch_payload.len()))
    );
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), ERR_DECODE);
    assert_eq!(
        host.zk_execution_counters(),
        ZkExecutionCounters {
            canonical_decodes: 3,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn zk_batch_prepare_quotes_every_declared_proof_including_rejected_count() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let host = DefaultHost::new();
    let payload = norito::to_bytes(&vec![
        dummy_zk_batch_envelope(),
        dummy_zk_batch_envelope(),
        dummy_zk_batch_envelope(),
    ])
    .expect("encode bounded ZK batch");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &payload))
        .expect("allocate bounded ZK batch");
    vm.set_register(10, pointer);

    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &vm),
        Ok(gas::zk_verify_batch_gas(3, payload.len()))
    );

    let oversized = norito::to_bytes(
        &std::iter::repeat_with(dummy_zk_batch_envelope)
            .take(gas::HOST_ZK_VERIFY_MAX_BATCH_PROOFS + 1)
            .collect::<Vec<_>>(),
    )
    .expect("encode oversized ZK batch");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &oversized))
        .expect("allocate oversized ZK batch");
    vm.set_register(10, pointer);
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &vm),
        Ok(gas::zk_verify_batch_gas(
            gas::HOST_ZK_VERIFY_MAX_BATCH_PROOFS + 1,
            oversized.len()
        ))
    );
}

#[test]
fn vm_dispatched_zk_batch_malformed_header_paths_are_metered_before_decode() {
    let canonical =
        norito::to_bytes(&vec![dummy_zk_batch_envelope()]).expect("encode canonical ZK batch");
    assert!(canonical.len() > norito::core::Header::SIZE);
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let ambient_probe = vec!["first".to_owned(), "second".to_owned()];
    {
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        let ambient_before = norito::to_bytes(&ambient_probe).expect("encode ambient batch probe");
        assert!(decode_canonical_zk_batch(&canonical, 16).is_ok());
        assert_eq!(
            norito::to_bytes(&ambient_probe).expect("encode ambient probe after batch decode"),
            ambient_before,
            "canonical batch decoding must restore the ambient layout"
        );
    }
    let alternate_layout = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&vec![dummy_zk_batch_envelope()])
            .expect("encode alternate-layout ZK batch")
    };
    assert_ne!(alternate_layout, canonical);
    assert!(
        norito::decode_from_bytes::<Vec<OpenVerifyEnvelope>>(&alternate_layout).is_ok(),
        "ordinary Norito decoding must accept the advertised alternate layout"
    );
    assert!(matches!(
        decode_canonical_zk_batch(&alternate_layout, 16),
        Err(ERR_DECODE)
    ));

    let mut wrong_schema = canonical.clone();
    wrong_schema[6] ^= 1; // schema starts after magic + major + minor
    let mut wrong_flags = canonical.clone();
    wrong_flags[norito::core::Header::SIZE - 1] = 0x80;
    let mut wrong_checksum = canonical;
    wrong_checksum[31] ^= 1; // CRC64 follows the encoded payload length

    for (label, payload) in [
        ("schema", wrong_schema),
        ("flags", wrong_flags),
        ("checksum", wrong_checksum),
        ("alternate layout", alternate_layout),
    ] {
        let (vm, host, quote) = run_vm_dispatched_zk_batch(&payload);
        assert_eq!(
            quote,
            host.zk_gas_schedule()
                .conservative_batch_gas(1, payload.len()),
            "{label}"
        );
        assert_eq!(vm.register(10), 0, "{label}");
        assert_eq!(vm.register(11), ERR_DECODE, "{label}");
        assert_eq!(vm.register(12), u64::MAX, "{label}");
        assert_eq!(vm.remaining_gas(), 0, "{label}");
        assert_eq!(
            host.zk_execution_counters(),
            ZkExecutionCounters {
                canonical_decodes: 1,
                backend_invocations: 0,
                response_allocations: 0,
            },
            "{label}"
        );
    }
}

#[test]
fn vm_dispatched_zk_batch_count_boundaries_have_stable_status_and_work() {
    for count in [0_usize, 17] {
        let payload = norito::to_bytes(
            &(0..count)
                .map(|_| dummy_zk_batch_envelope())
                .collect::<Vec<_>>(),
        )
        .expect("encode boundary ZK batch");
        let (vm, host, quote) = run_vm_dispatched_zk_batch(&payload);
        let quoted_count = count.max(1);
        assert_eq!(
            quote,
            host.zk_gas_schedule()
                .conservative_batch_gas(quoted_count, payload.len())
        );
        assert_eq!(vm.register(10), 0);
        assert_eq!(
            vm.register(11),
            if count == 0 { ERR_DECODE } else { ERR_BATCH }
        );
        assert_eq!(vm.register(12), u64::MAX);
        assert_eq!(vm.remaining_gas(), 0);
        assert_eq!(
            host.zk_execution_counters(),
            ZkExecutionCounters {
                canonical_decodes: 1,
                backend_invocations: 0,
                response_allocations: 0,
            }
        );
    }

    for count in [1_usize, 16] {
        let payload = norito::to_bytes(
            &(0..count)
                .map(|_| dummy_zk_batch_envelope())
                .collect::<Vec<_>>(),
        )
        .expect("encode admitted ZK batch");
        let (vm, host, quote) = run_vm_dispatched_zk_batch(&payload);
        let actual = host.zk_gas_schedule().actual_batch_gas(
            count,
            payload.len(),
            u64::try_from(count).expect("bounded count") * 2,
        );
        assert_eq!(vm.remaining_gas(), quote - actual);
        assert_eq!(vm.register(11), ERR_BACKEND);
        assert_eq!(vm.register(12), 0);
        let output = vm.validate_tlv(vm.register(10)).expect("batch output");
        assert_eq!(output.type_id, PointerType::NoritoBytes);
        let statuses: Vec<u8> = norito::decode_from_bytes(output.payload).expect("decode statuses");
        assert_eq!(statuses, vec![0; count]);
        assert_eq!(
            u64::try_from(TLV_ENVELOPE_OVERHEAD + output.payload.len()).expect("bounded output"),
            host.zk_gas_schedule().batch_output_bytes(count)
        );
        assert_eq!(
            host.zk_execution_counters(),
            ZkExecutionCounters {
                canonical_decodes: 1,
                backend_invocations: 0,
                response_allocations: 1,
            }
        );
    }
}

#[test]
fn zk_batch_allocation_failure_does_not_count_a_guest_visible_response() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let payload =
        norito::to_bytes(&vec![dummy_zk_batch_envelope()]).expect("encode canonical ZK batch");
    let input = test_tlv(PointerType::NoritoBytes, &payload);
    let pointer = vm
        .alloc_input_tlv(&input)
        .expect("allocate canonical ZK batch");
    let aligned_used = input.len().next_multiple_of(8);
    let remaining = usize::try_from(Memory::INPUT_SIZE)
        .expect("INPUT size fits usize")
        .saturating_sub(aligned_used);
    vm.alloc_input_tlv(&vec![0_u8; remaining])
        .expect("fill the remaining INPUT allocator");
    vm.memory
        .set_heap_limit(0)
        .expect("disable heap spill allocation");
    vm.set_register(10, pointer);

    let mut host = DefaultHost::new();
    assert_eq!(
        host.syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &mut vm),
        Err(VMError::OutOfMemory)
    );
    assert_eq!(
        host.zk_execution_counters(),
        ZkExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn unaffordable_zk_batch_stops_before_decode_or_backend_work() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut code = Vec::new();
    code.extend_from_slice(
        &crate::encoding::wide::encode_sys(
            crate::instruction::wide::system::SCALL,
            u8::try_from(syscalls::SYSCALL_ZK_VERIFY_BATCH).expect("syscall fits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load ZK batch test program");
    let payload = norito::to_bytes(&vec![dummy_zk_batch_envelope(), dummy_zk_batch_envelope()])
        .expect("encode ZK batch");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &payload))
        .expect("allocate ZK batch");
    vm.set_register(10, pointer);
    vm.set_register(11, 0xfeed);
    vm.set_register(12, 0xbeef);
    let mut host = DefaultHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &vm)
        .expect("quote bounded ZK batch");
    vm.set_gas_limit(quote);

    assert_eq!(vm.run_with_host(&mut host), Err(VMError::OutOfGas));
    assert_eq!(vm.register(10), pointer);
    assert_eq!(vm.register(11), 0xfeed);
    assert_eq!(vm.register(12), 0xbeef);
    assert_eq!(host.zk_execution_counters(), ZkExecutionCounters::default());
}

#[test]
fn forged_batch_count_cannot_buy_more_backend_work_than_was_quoted() {
    crate::set_banner_enabled(false);
    let mut payload = norito::to_bytes(&vec![
        dummy_zk_batch_envelope(),
        dummy_zk_batch_envelope(),
        dummy_zk_batch_envelope(),
    ])
    .expect("encode ZK batch");
    let count_offset = {
        let view = norito::core::from_bytes_view(&payload).expect("inspect ZK batch");
        view.as_bytes().as_ptr() as usize - payload.as_ptr() as usize
    };
    payload[count_offset..count_offset + 8].copy_from_slice(&1_u64.to_le_bytes());

    let mut vm = IVM::new(u64::MAX);
    let mut code = Vec::new();
    code.extend_from_slice(
        &crate::encoding::wide::encode_sys(
            crate::instruction::wide::system::SCALL,
            u8::try_from(syscalls::SYSCALL_ZK_VERIFY_BATCH).expect("syscall fits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load forged-count test program");
    let pointer = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &payload))
        .expect("allocate forged-count batch");
    vm.set_register(10, pointer);
    let mut host = DefaultHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_ZK_VERIFY_BATCH, &vm)
        .expect("quote declared count without decoding");
    assert_eq!(quote, gas::zk_verify_batch_gas(1, payload.len()));
    vm.set_gas_limit(quote.saturating_add(16));

    vm.run_with_host(&mut host)
        .expect("invalid Norito checksum is a metered decode status");
    assert_eq!(vm.register(10), 0);
    assert_eq!(vm.register(11), ERR_DECODE);
    assert_eq!(
        host.zk_execution_counters(),
        ZkExecutionCounters {
            canonical_decodes: 1,
            backend_invocations: 0,
            response_allocations: 0,
        }
    );
}

#[test]
fn default_host_zk_read_helpers_charge_request_and_response_bytes() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();

    let roots_req = crate::zk_verify::RootsGetRequest {
        asset_id: "rose#garden".to_string(),
        max: 8,
    };
    let roots_payload = norito::to_bytes(&roots_req).expect("encode roots request");
    let roots_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &roots_payload))
        .expect("alloc roots request");
    vm.set_register(10, roots_ptr);
    let roots_quote = host
        .prepare_syscall(syscalls::SYSCALL_ZK_ROOTS_GET, &vm)
        .expect("quote roots get");
    let roots_gas = host
        .syscall(syscalls::SYSCALL_ZK_ROOTS_GET, &mut vm)
        .expect("roots get");
    assert!(roots_gas <= roots_quote);
    let roots_out = vm.validate_tlv(vm.register(10)).expect("roots tlv");
    assert_eq!(roots_out.type_id, PointerType::NoritoBytes);
    assert_eq!(
        roots_gas,
        DefaultHost::state_query_gas(roots_payload.len().saturating_add(roots_out.payload.len()))
    );

    let tally_req = crate::zk_verify::VoteGetTallyRequest {
        election_id: "election".to_string(),
    };
    let tally_payload = norito::to_bytes(&tally_req).expect("encode tally request");
    let tally_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &tally_payload))
        .expect("alloc tally request");
    vm.set_register(10, tally_ptr);
    let tally_quote = host
        .prepare_syscall(syscalls::SYSCALL_ZK_VOTE_GET_TALLY, &vm)
        .expect("quote vote tally");
    let tally_gas = host
        .syscall(syscalls::SYSCALL_ZK_VOTE_GET_TALLY, &mut vm)
        .expect("vote tally");
    assert!(tally_gas <= tally_quote);
    let tally_out = vm.validate_tlv(vm.register(10)).expect("tally tlv");
    assert_eq!(tally_out.type_id, PointerType::NoritoBytes);
    assert_eq!(
        tally_gas,
        DefaultHost::state_query_gas(tally_payload.len().saturating_add(tally_out.payload.len()))
    );
}

#[test]
fn default_host_state_has_len_and_keys_roundtrip() {
    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
        out.extend_from_slice(&(kind as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("test payload length")
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);
        let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
        out.extend_from_slice(&hash);
        out
    }

    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let key: StatePath = "orders/1".parse().expect("state key");
    let prefix: StatePath = "orders".parse().expect("state prefix");
    let key_payload = norito::to_bytes(&key).expect("encode key");
    let prefix_payload = norito::to_bytes(&prefix).expect("encode prefix");
    let key_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::NoritoBytes, &key_payload))
        .expect("alloc key");
    let prefix_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::NoritoBytes, &prefix_payload))
        .expect("alloc prefix");
    let value_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::NoritoBytes, b"value"))
        .expect("alloc value");

    vm.set_register(10, key_ptr);
    vm.set_register(11, value_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_SET, &mut vm),
        Ok(state_value_gas(key_payload.len(), b"value".len()))
    );

    vm.set_register(10, key_ptr);
    host.syscall(syscalls::SYSCALL_STATE_HAS, &mut vm)
        .expect("STATE_HAS");
    assert_eq!(vm.register(10), 1);

    vm.set_register(10, key_ptr);
    host.syscall(syscalls::SYSCALL_STATE_LEN, &mut vm)
        .expect("STATE_LEN");
    assert_eq!(vm.register(10), 5);
    assert_eq!(vm.register(11), 1);

    vm.set_register(10, prefix_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_COUNT, &mut vm),
        Ok(STATE_QUERY_GAS_BASE
            + u64::try_from(prefix_payload.len()).expect("path length fits")
            + u64::try_from(1 + key.as_ref().len()).expect("scan length fits"))
    );
    assert_eq!(vm.register(10), 1);

    vm.set_register(10, prefix_ptr);
    vm.set_register(11, 0);
    vm.set_register(12, syscalls::STATE_KEYS_MAX_ITEMS);
    host.syscall(syscalls::SYSCALL_STATE_KEYS, &mut vm)
        .expect("STATE_KEYS");
    assert_eq!(vm.register(11), 1);
    assert_eq!(vm.register(12), 1);
    let keys_tlv = vm.validate_tlv(vm.register(10)).expect("keys tlv");
    let keys: Vec<StatePath> = norito::decode_from_bytes(keys_tlv.payload).expect("decode keys");
    assert_eq!(keys, vec![key.clone()]);

    vm.set_register(10, key_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_DEL, &mut vm),
        Ok(state_path_gas(key_payload.len()))
    );
    vm.set_register(10, key_ptr);
    host.syscall(syscalls::SYSCALL_STATE_HAS, &mut vm)
        .expect("STATE_HAS absent");
    assert_eq!(vm.register(10), 0);
}

#[test]
fn state_path_from_name_is_explicit_and_state_rejects_name_carrier() {
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let name: Name = "orders".parse().expect("canonical Name");
    let name_payload = norito::to_bytes(&name).expect("encode Name");
    let name_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::Name, &name_payload))
        .expect("allocate Name");

    vm.set_register(10, name_ptr);
    let gas = host
        .syscall(syscalls::SYSCALL_STATE_PATH_FROM_NAME, &mut vm)
        .expect("convert Name to StatePath");
    let output = vm
        .validate_tlv(vm.register(10))
        .expect("validate StatePath output");
    assert_eq!(output.type_id, PointerType::NoritoBytes);
    let path: StatePath = norito::decode_from_bytes(output.payload).expect("decode StatePath");
    assert_eq!(path.as_ref(), name.as_ref());
    assert_eq!(
        gas,
        DefaultHost::path_gas(name_payload.len(), output.payload.len())
    );

    vm.set_register(10, name_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_STATE_HAS, &mut vm),
        Err(VMError::NoritoInvalid),
        "durable-state operations must not accept Name as a compatibility carrier"
    );
    assert_eq!(vm.register(10), name_ptr);
}

#[test]
fn host_state_dependent_prepare_reserves_without_observing_state() {
    let mut vm = IVM::new(4_000_000);
    let path: StatePath = "orders".parse().expect("state path");
    let path = norito::to_bytes(&path).expect("encode state path");
    let path = vm
        .alloc_input_tlv(&test_tlv(PointerType::NoritoBytes, &path))
        .expect("allocate state path");
    vm.set_register(10, path);
    vm.set_register(12, syscalls::STATE_KEYS_MAX_ITEMS);
    let empty = DefaultHost::new();
    let mut populated = DefaultHost::new();
    populated
        .state
        .insert("orders/1".parse().expect("state key"), vec![0u8; 128]);
    populated.public_inputs.insert(
        "public".parse().expect("public input name"),
        test_tlv(PointerType::Blob, &[0u8; 128]),
    );
    populated.fastpq_batch_active = true;

    let available = vm.remaining_gas();
    for syscall in [
        syscalls::SYSCALL_STATE_KEYS,
        syscalls::SYSCALL_STATE_COUNT,
        syscalls::SYSCALL_GET_PUBLIC_INPUT,
        syscalls::SYSCALL_TRANSFER_V1,
        syscalls::SYSCALL_TRANSFER_V1_BATCH_APPLY,
        syscalls::SYSCALL_AXT_TOUCH,
        syscalls::SYSCALL_VERIFY_DS_PROOF,
        syscalls::SYSCALL_USE_ASSET_HANDLE,
        syscalls::SYSCALL_AXT_COMMIT,
    ] {
        assert_eq!(empty.prepare_syscall(syscall, &vm), Ok(available));
        assert_eq!(populated.prepare_syscall(syscall, &vm), Ok(available));
    }

    let path_len = quote_state_path_payload_len_at(&vm, path).expect("quote state path");
    assert_eq!(
        empty.prepare_syscall(syscalls::SYSCALL_STATE_GET, &vm),
        Ok(state_get_gas_quote(path_len))
    );
    assert_eq!(
        populated.prepare_syscall(syscalls::SYSCALL_STATE_GET, &vm),
        Ok(state_get_gas_quote(path_len))
    );
    assert_eq!(
        empty.prepare_syscall(syscalls::SYSCALL_STATE_LEN, &vm),
        Ok(state_path_gas(path_len))
    );
    assert_eq!(
        populated.prepare_syscall(syscalls::SYSCALL_STATE_LEN, &vm),
        Ok(state_path_gas(path_len))
    );

    assert_eq!(
        reserve_available_syscall_gas(&IVM::new(0)),
        Err(VMError::OutOfGas)
    );
}

#[test]
fn default_host_pointer_helpers_roundtrip_and_charge_gas() {
    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
        out.extend_from_slice(&(kind as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("test payload length")
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);
        let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
        out.extend_from_slice(&hash);
        out
    }

    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let payload = b"deterministic";
    let ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, payload))
        .expect("alloc blob");
    let envelope_len = 2 + 1 + 4 + payload.len() + iroha_crypto::Hash::LENGTH;

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_TO_NORITO, &mut vm),
        Ok(DefaultHost::pointer_gas(envelope_len))
    );
    let wrapped_ptr = vm.register(10);
    let wrapped = vm.validate_tlv(wrapped_ptr).expect("wrapped tlv");
    assert_eq!(wrapped.type_id, PointerType::NoritoBytes);
    assert_eq!(wrapped.payload.len(), envelope_len);

    vm.set_register(10, wrapped_ptr);
    vm.set_register(11, PointerType::Blob as u64);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm),
        Ok(DefaultHost::pointer_gas(envelope_len))
    );
    let roundtrip = vm.validate_tlv(vm.register(10)).expect("roundtrip tlv");
    assert_eq!(roundtrip.type_id, PointerType::Blob);
    assert_eq!(roundtrip.payload, payload);

    let blob_carrier = tlv(PointerType::Blob, &tlv(PointerType::Blob, payload));
    let blob_carrier_ptr = vm
        .alloc_input_tlv(&blob_carrier)
        .expect("alloc blob carrier");
    vm.set_register(10, blob_carrier_ptr);
    vm.set_register(11, PointerType::Blob as u64);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(vm.register(10), blob_carrier_ptr);
}

#[test]
fn common_helper_quotes_are_exact_at_length_boundaries() {
    crate::set_banner_enabled(false);
    for payload_len in [0, 1, 127, 128, 255, 256, 4095] {
        let mut vm = IVM::new(u64::MAX);
        let mut host = DefaultHost::new();
        let payload = vec![0x5a; payload_len];
        let pointer = vm
            .alloc_input_tlv(&test_tlv(PointerType::Blob, &payload))
            .expect("allocate boundary TLV");
        vm.set_register(10, pointer);
        let registers_before = (vm.register(10), vm.register(11));
        vm.memory.clear_tracking();
        let quote = host
            .prepare_syscall(syscalls::SYSCALL_POINTER_TO_NORITO, &vm)
            .expect("quote pointer conversion");
        assert_eq!(
            (vm.register(10), vm.register(11)),
            registers_before,
            "preparation must not mutate registers"
        );
        assert!(
            vm.memory.read_set().is_empty(),
            "preparation must not mutate memory access tracking"
        );
        assert_eq!(
            host.syscall(syscalls::SYSCALL_POINTER_TO_NORITO, &mut vm)
                .expect("convert pointer"),
            quote
        );
    }

    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let left = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"left"))
        .expect("allocate left TLV");
    vm.set_register(10, left);
    vm.set_register(11, Memory::OUTPUT_START);
    let error = host
        .prepare_syscall(syscalls::SYSCALL_TLV_EQ, &vm)
        .expect_err("invalid right pointer must fail strict pointer-ABI preparation");
    assert!(matches!(
        error,
        VMError::NoritoInvalid | VMError::MemoryAccessViolation { .. }
    ));
    assert!(host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm).is_err());

    vm.set_register(10, Memory::OUTPUT_START);
    vm.set_register(11, Memory::OUTPUT_START);
    assert!(
        host.prepare_syscall(syscalls::SYSCALL_TLV_EQ, &vm).is_err(),
        "equal raw addresses must not bypass pointer-ABI validation"
    );
    assert!(host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm).is_err());

    vm.set_register(10, 0);
    vm.set_register(11, Memory::OUTPUT_START);
    assert!(
        host.prepare_syscall(syscalls::SYSCALL_TLV_EQ, &vm).is_err(),
        "null comparison must still validate the non-null operand"
    );
    assert!(host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm).is_err());
}

#[test]
fn crypto_quotes_use_processed_lengths_and_saturate() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let json = Json::from(norito::json!({
        "z": [true, false],
        "a": "canonicalized",
    }));
    let json_payload = norito::to_bytes(&json).expect("encode JSON envelope");
    let message = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, &json_payload))
        .expect("allocate message");
    let signature = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"signature"))
        .expect("allocate signature");
    let public_key = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"public-key"))
        .expect("allocate public key");
    vm.set_register(10, message);
    vm.set_register(11, signature);
    vm.set_register(12, public_key);
    vm.set_register(13, u64::MAX);
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &vm)
        .expect("quote signature verification");
    let actual = host
        .syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &mut vm)
        .expect("unsupported scheme still reports processed gas");
    assert!(actual <= quote);

    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new().with_sm_enabled(true);
    for (register, payload) in [
        (10, Vec::new()),
        (11, Vec::new()),
        (12, vec![0xa5; 127]),
        (13, vec![0x5a; 128]),
    ] {
        let pointer = vm
            .alloc_input_tlv(&test_tlv(PointerType::Blob, &payload))
            .expect("allocate SM4 input");
        vm.set_register(register, pointer);
    }
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_SM4_GCM_SEAL, &vm)
        .expect("quote SM4");
    assert_eq!(quote, DefaultHost::sm4_gas(127, 128));
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SM4_GCM_SEAL, &mut vm)
            .expect("invalid key is a metered verification result"),
        quote
    );

    assert_eq!(DefaultHost::sm4_gas(usize::MAX, usize::MAX), u64::MAX);
    assert_eq!(
        DefaultHost::signature_verify_gas(usize::MAX, usize::MAX, usize::MAX),
        u64::MAX
    );
    assert_eq!(DefaultHost::tlv_eq_gas(usize::MAX, usize::MAX), u64::MAX);
}

#[test]
fn signature_and_sm2_verification_reject_retired_message_carriers() {
    crate::set_banner_enabled(false);
    for message_type in [PointerType::NoritoBytes, PointerType::Json] {
        let mut vm = IVM::new(u64::MAX);
        let message = vm
            .alloc_input_tlv(&test_tlv(message_type, b"message"))
            .expect("allocate retired message carrier");
        let signature = vm
            .alloc_input_tlv(&test_tlv(PointerType::Blob, b"signature"))
            .expect("allocate signature");
        let public_key = vm
            .alloc_input_tlv(&test_tlv(PointerType::Blob, b"public-key"))
            .expect("allocate public key");
        vm.set_register(10, message);
        vm.set_register(11, signature);
        vm.set_register(12, public_key);
        vm.set_register(13, u64::MAX);

        let mut host = DefaultHost::new();
        assert_eq!(
            host.prepare_syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &vm),
            Err(VMError::NoritoInvalid)
        );
        assert_eq!(
            host.syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &mut vm),
            Err(VMError::NoritoInvalid)
        );
        assert_eq!(vm.register(10), message);

        let mut sm_host = DefaultHost::new().with_sm_enabled(true);
        assert_eq!(
            sm_host.syscall(syscalls::SYSCALL_SM2_VERIFY, &mut vm),
            Err(VMError::NoritoInvalid)
        );
        assert_eq!(vm.register(10), message);
    }
}

#[test]
fn unaffordable_signature_syscall_preserves_inputs_before_dispatch() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut code = Vec::new();
    code.extend_from_slice(
        &crate::encoding::wide::encode_sys(
            crate::instruction::wide::system::SCALL,
            u8::try_from(syscalls::SYSCALL_VERIFY_SIGNATURE).expect("syscall fits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
    vm.load_code(&code).expect("load signature test program");
    let message = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"message"))
        .expect("allocate message");
    let signature = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"signature"))
        .expect("allocate signature");
    let public_key = vm
        .alloc_input_tlv(&test_tlv(PointerType::Blob, b"public-key"))
        .expect("allocate public key");
    vm.set_register(10, message);
    vm.set_register(11, signature);
    vm.set_register(12, public_key);
    let mut host = DefaultHost::new();
    let quote = host
        .prepare_syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &vm)
        .expect("quote signature verification");
    vm.set_gas_limit(quote.saturating_add(4));

    let error = vm
        .run_with_host(&mut host)
        .expect_err("the quote is one gas beyond the post-SCALL budget");

    assert_eq!(error, VMError::OutOfGas);
    assert_eq!(vm.register(10), message);
    assert_eq!(vm.register(11), signature);
    assert_eq!(vm.register(12), public_key);
}

#[test]
fn execution_proof_and_merkle_quotes_match_actual_costs() {
    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let proof_quote = host
        .prepare_syscall(syscalls::SYSCALL_PROVE_EXECUTION, &vm)
        .expect("quote proof");
    assert_eq!(
        host.syscall(syscalls::SYSCALL_PROVE_EXECUTION, &mut vm)
            .expect("produce proof"),
        proof_quote
    );

    for depth_cap in [0, 1, 8, 32, u64::MAX] {
        let mut vm = IVM::new(u64::MAX);
        let mut host = DefaultHost::new();
        vm.memory
            .store_u32(Memory::HEAP_START, 0xfeed_beef)
            .expect("seed Merkle leaf");
        vm.set_register(10, Memory::HEAP_START);
        vm.set_register(11, Memory::OUTPUT_START);
        vm.set_register(12, depth_cap);
        vm.set_register(13, 0);
        let quote = host
            .prepare_syscall(syscalls::SYSCALL_GET_MERKLE_COMPACT, &vm)
            .expect("quote compact proof");
        assert_eq!(
            host.syscall(syscalls::SYSCALL_GET_MERKLE_COMPACT, &mut vm)
                .expect("produce compact proof"),
            quote
        );
    }

    let mut vm = IVM::new(u64::MAX);
    let stack_top = vm.memory.stack_top();
    vm.set_register(10, stack_top);
    assert_eq!(
        DefaultHost::new().prepare_syscall(syscalls::SYSCALL_GET_MERKLE_PATH, &vm),
        Err(VMError::MemoryOutOfBounds)
    );
    vm.set_register(10, crate::parallel::REGISTER_COUNT as u64);
    assert_eq!(
        DefaultHost::new().prepare_syscall(syscalls::SYSCALL_GET_REGISTER_MERKLE_COMPACT, &vm),
        Err(VMError::RegisterOutOfBounds)
    );
}

#[test]
fn disabled_and_unknown_syscall_quotes_fail_closed_without_over_reserving() {
    let vm = IVM::new(u64::MAX);
    let host = DefaultHost::new();
    assert_eq!(host.prepare_syscall(syscalls::SYSCALL_SM3_HASH, &vm), Ok(0));
    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_REGISTER_DOMAIN, &vm),
        Ok(MUTATION_GAS)
    );
    assert_eq!(
        host.prepare_syscall(0xffff_fffe, &vm),
        Err(VMError::UnknownSyscall(0xffff_fffe))
    );
}

#[test]
fn default_host_sm4_gcm_charges_aad_and_data_bytes() {
    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
        out.extend_from_slice(&(kind as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("test payload length")
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);
        let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
        out.extend_from_slice(&hash);
        out
    }

    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new().with_sm_enabled(true);
    let key = [0x11u8; 16];
    let nonce = [0x22u8; 12];
    let aad = b"aad";
    let plaintext = b"plaintext";
    let key_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, &key))
        .expect("alloc key");
    let nonce_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, &nonce))
        .expect("alloc nonce");
    let aad_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, aad))
        .expect("alloc aad");
    let plaintext_ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, plaintext))
        .expect("alloc plaintext");

    vm.set_register(10, key_ptr);
    vm.set_register(11, nonce_ptr);
    vm.set_register(12, aad_ptr);
    vm.set_register(13, plaintext_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SM4_GCM_SEAL, &mut vm),
        Ok(DefaultHost::sm4_gas(aad.len(), plaintext.len()))
    );
    let sealed_ptr = vm.register(10);
    let sealed_len = {
        let sealed = vm.validate_tlv(sealed_ptr).expect("sealed tlv");
        assert_eq!(sealed.type_id, PointerType::Blob);
        assert_eq!(sealed.payload.len(), plaintext.len() + 16);
        sealed.payload.len()
    };

    vm.set_register(10, key_ptr);
    vm.set_register(11, nonce_ptr);
    vm.set_register(12, aad_ptr);
    vm.set_register(13, sealed_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SM4_GCM_OPEN, &mut vm),
        Ok(DefaultHost::sm4_gas(aad.len(), sealed_len))
    );
    let opened = vm.validate_tlv(vm.register(10)).expect("opened tlv");
    assert_eq!(opened.type_id, PointerType::Blob);
    assert_eq!(opened.payload, plaintext);
}

#[test]
fn default_host_tlv_eq_charges_payload_bytes() {
    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
        out.extend_from_slice(&(kind as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("test payload length")
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);
        let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
        out.extend_from_slice(&hash);
        out
    }

    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let left = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, b"same"))
        .expect("alloc left");
    let right = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, b"same"))
        .expect("alloc right");

    vm.set_register(10, left);
    vm.set_register(11, right);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_TLV_EQ, &mut vm),
        Ok(DefaultHost::tlv_eq_gas(4, 4))
    );
    assert_eq!(vm.register(10), 1);
}

#[test]
fn default_host_tlv_len_charges_payload_bytes() {
    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(7 + payload.len() + iroha_crypto::Hash::LENGTH);
        out.extend_from_slice(&(kind as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("test payload length")
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);
        let hash: [u8; iroha_crypto::Hash::LENGTH] = iroha_crypto::Hash::new(payload).into();
        out.extend_from_slice(&hash);
        out
    }

    crate::set_banner_enabled(false);
    let mut vm = IVM::new(u64::MAX);
    let mut host = DefaultHost::new();
    let ptr = vm
        .alloc_input_tlv(&tlv(PointerType::Blob, b"length"))
        .expect("alloc tlv");

    vm.set_register(10, ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_TLV_LEN, &mut vm),
        Ok(DefaultHost::tlv_len_gas(6))
    );
    assert_eq!(vm.register(10), 6);
}

#[test]
fn input_publish_accepts_owned_public_heap_tlv_without_copying() {
    let mut host = DefaultHost::new();
    let mut vm = IVM::new(u64::MAX);
    let envelope = test_tlv(PointerType::Blob, b"heap result");
    let pointer = vm
        .alloc_heap(envelope.len() as u64)
        .expect("allocate owned heap range");
    vm.store_bytes(pointer, &envelope)
        .expect("store public heap TLV");
    vm.set_register(10, pointer);

    assert_eq!(
        host.prepare_syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &vm),
        Ok(DefaultHost::input_publish_gas(envelope.len()))
    );
    assert_eq!(
        host.syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &mut vm),
        Ok(DefaultHost::input_publish_gas(envelope.len()))
    );
    assert_eq!(vm.register(10), pointer);
}

#[test]
fn input_publish_rejects_malformed_and_unowned_heap_tlvs() {
    let mut host = DefaultHost::new();
    let mut vm = IVM::new(u64::MAX);

    let mut malformed = test_tlv(PointerType::Blob, b"bad hash");
    *malformed.last_mut().expect("hash byte") ^= 1;
    let malformed_pointer = vm
        .alloc_heap(malformed.len() as u64)
        .expect("allocate malformed envelope");
    vm.store_bytes(malformed_pointer, &malformed)
        .expect("store malformed envelope");
    vm.set_register(10, malformed_pointer);
    assert!(matches!(
        host.syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &mut vm),
        Err(VMError::NoritoInvalid)
    ));

    let unowned = test_tlv(PointerType::Blob, b"unowned");
    let unowned_pointer = Memory::HEAP_START + 0x10_000;
    vm.store_bytes(unowned_pointer, &unowned)
        .expect("memory permissions alone permit the adversarial write");
    vm.set_register(10, unowned_pointer);
    assert!(matches!(
        host.prepare_syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &vm),
        Err(VMError::NoritoInvalid)
    ));
    assert_eq!(vm.register(10), unowned_pointer);
}

#[test]
fn default_host_runtime_helpers_charge_declared_gas() {
    crate::set_banner_enabled(false);

    let record =
        crate::private_input::int_record(42_u64.into()).expect("encode typed private input");
    let mut host = DefaultHost::with_private_inputs(vec![record]).expect("construct bounded host");
    let mut vm = IVM::new(u64::MAX);
    vm.set_zk_mode(true);
    vm.set_register(10, 0);
    vm.set_register(11, PrivateInputKindV1::Int.tag());
    assert_eq!(
        host.syscall(syscalls::SYSCALL_GET_PRIVATE_INPUT, &mut vm),
        Ok(GET_PRIVATE_INPUT_GAS)
    );
    assert!(vm.register(10) >= Memory::HEAP_START);
    assert_eq!(
        vm.ensure_public_tlv_register(10),
        Err(VMError::PrivacyViolation),
        "the host must mark the complete private-input envelope as private memory"
    );

    vm.memory
        .set_heap_limit(0x10_000)
        .expect("shrink heap limit for grow test");
    vm.set_register(10, 4097);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_GROW_HEAP, &mut vm),
        Ok(DefaultHost::grow_heap_gas(4097))
    );

    assert_eq!(
        host.syscall(syscalls::SYSCALL_COMMIT_OUTPUT, &mut vm),
        Ok(COMMIT_OUTPUT_GAS)
    );

    let tlv = test_tlv(PointerType::Blob, b"publish");
    let publish_ptr = vm.alloc_input_tlv(&tlv).expect("alloc publish tlv");
    vm.set_register(10, publish_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_INPUT_PUBLISH_TLV, &mut vm),
        Ok(DefaultHost::input_publish_gas(tlv.len()))
    );

    let account_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::AccountId, b""))
        .expect("alloc account");
    let name_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::Name, b"k"))
        .expect("alloc name");
    let json_payload = b"{\"v\":1}";
    let json_ptr = vm
        .alloc_input_tlv(&test_tlv(PointerType::Json, json_payload))
        .expect("alloc json");
    vm.set_register(10, account_ptr);
    vm.set_register(11, name_ptr);
    vm.set_register(12, json_ptr);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_SET_ACCOUNT_DETAIL, &mut vm),
        Ok(DefaultHost::mutation_gas(json_payload.len()))
    );

    let msg = test_tlv(PointerType::Blob, b"m");
    let sig = test_tlv(PointerType::Blob, b"sig");
    let pk = test_tlv(PointerType::Blob, b"pk");
    let msg_ptr = vm.alloc_input_tlv(&msg).expect("alloc msg");
    let sig_ptr = vm.alloc_input_tlv(&sig).expect("alloc sig");
    let pk_ptr = vm.alloc_input_tlv(&pk).expect("alloc pk");
    vm.set_register(10, msg_ptr);
    vm.set_register(11, sig_ptr);
    vm.set_register(12, pk_ptr);
    vm.set_register(13, u64::MAX);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_VERIFY_SIGNATURE, &mut vm),
        Ok(DefaultHost::signature_verify_gas(1, 3, 2))
    );
    assert_eq!(vm.register(10), 0);

    let addr = crate::Memory::HEAP_START;
    vm.memory.store_u32(addr, 0xABCD).expect("store heap");
    vm.memory.commit();
    let path_len = vm.memory.merkle_path(addr).len();
    vm.set_register(10, addr);
    vm.set_register(11, crate::Memory::OUTPUT_START);
    vm.set_register(12, 0);
    assert_eq!(
        host.syscall(syscalls::SYSCALL_GET_MERKLE_PATH, &mut vm),
        Ok(DefaultHost::merkle_path_gas(path_len))
    );
    assert_eq!(
        vm.register(10),
        u64::try_from(path_len).expect("path len fits")
    );
}

#[test]
fn commit_output_charges_and_copies_only_the_written_prefix() {
    let full = usize::try_from(Memory::OUTPUT_SIZE).expect("output size fits usize");
    for size in [0_usize, 7, full] {
        let payload = vec![0x5a; size];
        let mut vm = IVM::new(u64::MAX);
        if !payload.is_empty() {
            vm.store_bytes(Memory::OUTPUT_START, &payload)
                .expect("write output prefix");
        }
        let mut host = DefaultHost::new();
        let expected =
            gas::commit_output_gas(u64::try_from(size).expect("output fixture length fits u64"));

        for _ in 0..3 {
            let quote = host
                .prepare_syscall(syscalls::SYSCALL_COMMIT_OUTPUT, &vm)
                .expect("quote output commit");
            let actual = host
                .syscall(syscalls::SYSCALL_COMMIT_OUTPUT, &mut vm)
                .expect("commit output");
            assert_eq!(quote, expected);
            assert_eq!(actual, expected);
            assert_eq!(host.take_output(), payload);
        }
    }
}

mod quantity_pointer_tests;
