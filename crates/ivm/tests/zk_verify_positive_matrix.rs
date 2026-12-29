use iroha_data_model::zk::{BackendTag, OpenVerifyEnvelope};
use ivm::{IVMHost, syscalls};

mod common;
use common::make_raw_tlv as make_tlv;

fn build_env(public_input_len: usize) -> Vec<u8> {
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        ivm::host::LABEL_VOTE_BALLOT,
        [1; 32],
        vec![1; public_input_len],
        vec![2, 3, 4],
    );
    norito::to_bytes(&envelope).expect("encode canonical envelope")
}

#[test]
fn default_host_fails_closed_for_canonical_input_size_matrix() {
    let mut vm = ivm::IVM::new(u64::MAX);
    let cfg = ivm::host::ZkHalo2Config {
        enabled: true,
        ..Default::default()
    };
    let mut host = ivm::host::DefaultHost::new().with_zk_halo2_config(cfg);
    for public_input_len in [8, 16] {
        let env = build_env(public_input_len);
        let tlv = make_tlv(ivm::PointerType::NoritoBytes as u16, &env);
        let ptr = vm.alloc_input_tlv(&tlv).expect("alloc tlv");
        vm.set_register(10, ptr);
        let _ = host
            .syscall(syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT, &mut vm)
            .expect("syscall ok");
        assert_eq!(vm.register(10), 0);
        assert_eq!(
            vm.register(11),
            ivm::host::ERR_BACKEND,
            "standalone host must fail closed without a verifier-key registry"
        );
    }
}
