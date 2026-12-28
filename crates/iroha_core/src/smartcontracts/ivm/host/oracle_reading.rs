//! Read of the newest retained Soracles feed event for a running program.

use super::*;
use iroha_data_model::{
    events::data::oracle::FeedEventRecord,
    oracle::{FeedConfigVersion, FeedId},
};
use ivm_abi::error::VmTrap;

impl QueryStateRef<'_, '_, '_> {
    /// Return the active version and newest retained event of one feed.
    ///
    /// This is the record that native oracle consumers validate: they too read the last entry of
    /// the feed history and compare it with the registered configuration.
    pub(super) fn read_latest_oracle_event(
        &self,
        feed: &FeedId,
    ) -> Option<(FeedConfigVersion, &FeedEventRecord)> {
        macro_rules! latest {
            ($state:expr) => {{
                let world = $state.world();
                let config = world.oracle_feeds().get(feed)?;
                let record = world.oracle_history().get(feed)?.last()?;
                Some((config.feed_config_version, record))
            }};
        }
        match *self {
            Self::View(view) => latest!(view),
            Self::QueryView(view) => latest!(view),
            Self::Block(block) => latest!(block),
            Self::Transaction(transaction) => latest!(transaction),
        }
    }
}

impl<QS: Default + QueryStateAccess> CoreHostImpl<'_, '_, QS> {
    /// Serve `ORACLE_LATEST_READING` from the attached ledger state and its own block time.
    pub(super) fn execute_oracle_latest_reading(
        &mut self,
        vm: &mut dyn ivm::host::SyscallContext,
        syscall: u32,
    ) -> Result<u64, ivm::VMError> {
        let feed = FeedId(Self::decode_query_key(
            vm,
            vm.public_register(10)?,
            PointerType::Name,
        )?);
        let state = self
            .query_state
            .get()
            .ok_or(ivm::VMError::Trap(VmTrap::NotImplemented { syscall }))?;
        let block_time_ms = state
            .oracle_block_time_ms()
            .ok_or(ivm::VMError::Trap(VmTrap::NotImplemented { syscall }))?;
        ivm::oracle::publish_latest_reading(vm, state.latest_oracle_event(&feed), block_time_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        block::BlockHeader,
        oracle::{FeedEvent, FeedEventOutcome, FeedSuccess, ObservationValue, ReportEntry},
    };
    use iroha_test_samples::ALICE_ID;
    use ivm::IVMHost as _;

    const BLOCK_TIME_MS: u64 = 1_717_171_717_000;
    const RECORDED_AT_MS: u64 = BLOCK_TIME_MS - 4_000;

    fn feed_id() -> FeedId {
        iroha_data_model::oracle::kits::price_xor_usd()
            .feed_config
            .feed_id
    }
    fn state() -> State {
        State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }
    fn header() -> BlockHeader {
        BlockHeader::new(std::num::NonZeroU64::MIN, None, None, BLOCK_TIME_MS, 0)
    }
    fn success(mantissa: i128, scale: u32) -> FeedEventOutcome {
        let value = ObservationValue::new(mantissa, scale);
        FeedEventOutcome::Success(FeedSuccess {
            value,
            entries: [false, false, true]
                .map(|outlier| ReportEntry {
                    oracle_id: ALICE_ID.clone(),
                    observation_hash: HashOf::from_untyped_unchecked(Hash::new(b"observation")),
                    value,
                    outlier,
                })
                .to_vec(),
        })
    }
    fn record(version: FeedConfigVersion, slot: u64, outcome: FeedEventOutcome) -> FeedEventRecord {
        FeedEventRecord {
            event: FeedEvent {
                feed_id: feed_id(),
                feed_config_version: version,
                slot,
                request_hash: Hash::new(slot.to_le_bytes()),
                outcome,
            },
            recorded_at_ms: RECORDED_AT_MS,
            evidence_hashes: Vec::new(),
        }
    }
    // Select only the test VM's policy. No runtime root or generic host becomes eligible.
    fn oracle_vm(number: u32) -> ivm::IVM {
        let profile = ivm::IvmProfileId::of_policy(ivm::SyscallPolicy::AbiV1Oracle);
        let mut program = ivm::ProgramMetadata::default().encode_for_profile(profile);
        program.extend_from_slice(&ivm::encoding::wide::encode_scall(number).to_le_bytes());
        program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        let mut vm = ivm::IVM::new(100_000);
        vm.load_program_for_profile(&program, profile).unwrap();
        vm
    }

    /// Read the fixture feed inside `transaction`, as the outcome text and the optional value.
    fn read(
        transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<(String, Option<String>, u64)>, ivm::VMError> {
        let mut host = CoreHostImpl::new(ALICE_ID.clone());
        // The signed creation time must not influence the reported age.
        host.set_block_time_ms(1);
        host.set_query_state(transaction);
        host.set_local_contract_debug_view_execution();
        let number = ivm::syscalls::SYSCALL_ORACLE_LATEST_READING;
        let mut vm = oracle_vm(number);
        let name = CoreHost::encode_tlv_payload(
            PointerType::Name,
            &CoreHost::encode_norito_payload(&feed_id().0).unwrap(),
        )
        .unwrap();
        let pointer = vm.alloc_input_tlv(&name).unwrap();
        vm.set_register(10, pointer);
        let available = vm.remaining_gas();
        assert_eq!(host.prepare_syscall(number, vm.syscall_quote())?, available);
        vm.run_with_host(&mut host)?;
        assert!(
            vm.remaining_gas() > 0,
            "unused query reserve must be returned"
        );
        let minimum = ivm::gas::cost_of(ivm::encoding::wide::encode_scall(number)).unwrap()
            + ivm::oracle::oracle_reading_gas(0, 0);
        let spent = available - vm.remaining_gas();
        let option = |words| ivm::sum::SumLayoutV1::option(words).unwrap();
        let (some, words) = ivm::sum::read_words(
            &vm,
            vm.register(10),
            option(ivm::oracle::ORACLE_READING_WORDS),
        )?;
        if !some {
            assert_eq!(spent, minimum, "absent feed pays only SCALL and one lookup");
            return Ok(None);
        }
        assert!(spent > minimum, "published envelopes must be charged");
        let (has_value, value) = ivm::sum::read_words(&vm, words[0], option(1))?;
        let value = has_value.then(|| {
            let tlv = vm.memory.validate_tlv(value[0]).unwrap();
            iroha_primitives::numeric_abi::DecimalValueV1::decode_frame(tlv.payload)
                .unwrap()
                .into_numeric()
                .to_string()
        });
        let outcome = vm.memory.validate_tlv(words[1]).unwrap().payload.to_vec();
        let age = vm.memory.validate_tlv(words[4]).unwrap();
        let age = iroha_primitives::numeric_abi::IntValueV1::decode_frame(age.payload)
            .unwrap()
            .into_int()
            .to_string()
            .parse()
            .unwrap();
        Ok(Some((String::from_utf8(outcome).unwrap(), value, age)))
    }

    #[test]
    fn reading_follows_registration_history_and_active_version() {
        let state = state();
        let mut block = state.block(header());
        let mut transaction = block.transaction();
        assert_eq!(read(&transaction).unwrap(), None, "unregistered feed");

        let config = iroha_data_model::oracle::kits::price_xor_usd().feed_config;
        let version = config.feed_config_version;
        let world = &mut transaction.world;
        world.oracle_feeds.insert(feed_id(), config.clone());
        assert_eq!(read(&transaction).unwrap(), None, "no history");

        let first = record(version, 1, success(12_345, 4));
        let world = &mut transaction.world;
        world.oracle_history.insert(feed_id(), vec![first.clone()]);
        assert_eq!(
            read(&transaction).unwrap(),
            Some(("success".into(), Some("1.2345".into()), 4_000))
        );

        let missing = record(version, 2, FeedEventOutcome::Missing);
        let world = &mut transaction.world;
        world
            .oracle_history
            .insert(feed_id(), vec![first.clone(), missing]);
        assert_eq!(
            read(&transaction).unwrap(),
            Some(("missing".into(), None, 4_000)),
            "the newest event wins over an older success"
        );

        let unrepresentable = record(version, 3, success(1, 29));
        let world = &mut transaction.world;
        world
            .oracle_history
            .insert(feed_id(), vec![unrepresentable]);
        assert_eq!(
            read(&transaction).unwrap(),
            Some(("unrepresentable".into(), None, 4_000))
        );

        let world = &mut transaction.world;
        world.oracle_history.insert(feed_id(), vec![first]);
        let mut upgraded = config;
        upgraded.feed_config_version = FeedConfigVersion(version.0 + 1);
        world.oracle_feeds.insert(feed_id(), upgraded);
        assert_eq!(
            read(&transaction).unwrap(),
            Some(("superseded".into(), None, 4_000))
        );
    }

    #[test]
    fn reading_is_refused_without_state_or_with_a_future_event() {
        let mut vm = ivm::IVM::new(100_000);
        let name = CoreHost::encode_tlv_payload(
            PointerType::Name,
            &CoreHost::encode_norito_payload(&feed_id().0).unwrap(),
        )
        .unwrap();
        let pointer = vm.alloc_input_tlv(&name).unwrap();
        vm.set_register(10, pointer);
        let number = ivm::syscalls::SYSCALL_ORACLE_LATEST_READING;
        assert!(matches!(
            CoreHost::new(ALICE_ID.clone()).syscall(number, &mut vm),
            Err(ivm::VMError::Trap(VmTrap::UnknownSyscall(n))) if n == number
        ));
        assert!(matches!(
            CoreHost::new(ALICE_ID.clone()).execute_oracle_latest_reading(&mut vm, number),
            Err(ivm::VMError::Trap(VmTrap::NotImplemented { syscall })) if syscall == number
        ));

        let state = state();
        let mut block = state.block(header());
        let mut transaction = block.transaction();
        let config = iroha_data_model::oracle::kits::price_xor_usd().feed_config;
        let mut future = record(config.feed_config_version, 1, success(1, 0));
        future.recorded_at_ms = BLOCK_TIME_MS + 1;
        transaction.world.oracle_feeds.insert(feed_id(), config);
        transaction
            .world
            .oracle_history
            .insert(feed_id(), vec![future]);
        assert!(matches!(
            read(&transaction),
            Err(ivm::VMError::Trap(VmTrap::DecodeError))
        ));
    }

    #[test]
    fn oracle_clocks_follow_the_execution_class_on_a_shared_host() {
        use ivm::syscalls::{
            SYSCALL_CURRENT_TIME_MS as CURRENT, SYSCALL_SYSVAR_BLOCK_TIME_MS as BLOCK_TIME,
        };

        let state = state();
        let mut block = state.block(header());
        let transaction = block.transaction();
        let mut host = CoreHostImpl::new(ALICE_ID.clone());
        host.set_query_state(&transaction);
        let signed = BLOCK_TIME_MS - 10_000;
        host.set_block_time_ms(signed);
        let mut vm = oracle_vm(CURRENT);
        host.execution_class = HostExecutionClass::Contract;
        host.syscall(CURRENT, &mut vm).unwrap();
        assert_eq!(vm.register(10), signed);
        host.syscall(BLOCK_TIME, &mut vm).unwrap();
        assert_eq!(vm.register(10), BLOCK_TIME_MS);

        // This is the class transition made by a nested contract call to a view.
        for class in [HostExecutionClass::View, HostExecutionClass::LocalViewDebug] {
            host.execution_class = class;
            for syscall in [CURRENT, BLOCK_TIME] {
                host.syscall(syscall, &mut vm).unwrap();
                assert_eq!(vm.register(10), BLOCK_TIME_MS);
            }
        }
        host.execution_class = HostExecutionClass::Contract;
        host.syscall(CURRENT, &mut vm).unwrap();
        assert_eq!(vm.register(10), signed, "the caller retains its own clock");

        host.set_trigger_id("oracle_tick".parse().unwrap());
        host.syscall(CURRENT, &mut vm).unwrap();
        assert_eq!(vm.register(10), BLOCK_TIME_MS);
        let mut ordinary = ivm::IVM::new(100_000);
        for syscall in [CURRENT, BLOCK_TIME] {
            host.syscall(syscall, &mut ordinary).unwrap();
            assert_eq!(
                ordinary.register(10),
                signed,
                "ordinary V1 keeps its logical time"
            );
        }
    }

    #[test]
    fn oracle_view_requires_a_header_and_generic_host_stays_closed() {
        let mut host = CoreHost::new(ALICE_ID.clone());
        let number = ivm::syscalls::SYSCALL_ORACLE_LATEST_READING;
        let mut vm = oracle_vm(number);
        assert!(matches!(
            host.prepare_syscall(number, vm.syscall_quote()),
            Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall })) if syscall == number
        ));
        assert!(matches!(
            host.syscall(number, &mut vm),
            Err(ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall })) if syscall == number
        ));

        host.set_local_contract_debug_view_execution();
        host.set_block_time_ms(123);
        for number in [
            ivm::syscalls::SYSCALL_CURRENT_TIME_MS,
            ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS,
        ] {
            vm.set_register(10, 456);
            assert!(matches!(
                host.syscall(number, &mut vm),
                Err(ivm::VMError::Trap(VmTrap::NotImplemented { syscall })) if syscall == number
            ));
            assert_eq!(vm.register(10), 456);
        }
    }

    #[test]
    fn oracle_registry_and_native_instruction_prices_agree() {
        let policy = ivm::SyscallPolicy::AbiV1Oracle;
        for &number in ivm::syscalls::syscalls_for_policy(policy) {
            let spec = ivm::host::host_syscall_metering_spec(policy, number).unwrap();
            assert_eq!(
                spec.formula == ivm::host::HostSyscallGasFormula::NativeInstruction,
                ivm::gas::native::queued_instruction_gas(number).is_some(),
                "instruction price for syscall {number:#x}"
            );
        }
    }
}
