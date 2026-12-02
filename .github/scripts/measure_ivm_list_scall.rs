//! Check actual host-call privacy classifications and the precise partially retained trace.
use iroha_allocation::AllocationBudget;
use ivm::{
    IVM, VMError,
    execution_memory_recorder::{
        DiagnosticMemoryAccessKind, DiagnosticMemoryAccessRecorder, DiagnosticMemoryPrivacyTag,
    },
    execution_step_recorder::DiagnosticStepRecorder,
    list::{ListLayoutV1, allocate_words, get_words, try_set_words},
};
struct H {
    base: u64,
    layout: ListLayoutV1,
}
impl ivm::IVMHost for H {
    fn prepare_syscall(&self, _: u32, _: ivm::host::SyscallQuote<'_>) -> Result<u64, VMError> {
        Ok(0)
    }
    fn syscall(
        &mut self,
        number: u32,
        c: &mut dyn ivm::host::SyscallContext,
    ) -> Result<u64, VMError> {
        assert_eq!(number, ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS);
        assert!(try_set_words(
            c,
            self.base,
            self.layout,
            62,
            &[0x123456789abcdef0]
        )?);
        assert_eq!(
            get_words(c, self.base, self.layout, 62)?,
            Some(vec![0x123456789abcdef0])
        );
        Ok(0)
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
fn main() {
    let budget = AllocationBudget::new(128 << 20);
    let mut vm = IVM::try_new_with_memory_budget(100, &budget).unwrap();
    let prog = [
        ivm::encoding::wide::encode_scall(ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS),
        ivm::encoding::wide::encode_halt(),
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>();
    vm.load_code(&prog).unwrap();
    let layout = ListLayoutV1::try_new(64, 1).unwrap();
    let base = allocate_words(
        &mut vm,
        layout,
        &(0..63).map(|i| vec![i]).collect::<Vec<_>>(),
    )
    .unwrap();
    let addr = base + 16 + 62 * 8;
    let capacity: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut steps = DiagnosticStepRecorder::try_new(64, &budget).unwrap();
    let diag = DiagnosticMemoryAccessRecorder::try_new(capacity, &budget).unwrap();
    let writes = vm.memory.try_write_log_snapshot().unwrap().len();
    let mut host = H { base, layout };
    let result = vm.run_with_host_diagnostic_steps_and_memory(&mut host, &mut steps, &diag);
    diag.with_records(|rows| {
        for r in rows {
            println!("{:?}", r);
        }
        assert!(
            rows.windows(2)
                .all(|r| r[0].access_ordinal <= r[1].access_ordinal)
        );
        for r in rows
            .iter()
            .filter(|r| r.address >= base && r.address < base + 528)
        {
            assert_eq!(r.privacy_tag, DiagnosticMemoryPrivacyTag::Public);
        }
        if result.is_ok() {
            let recorded: Vec<_> = rows
                .iter()
                .filter(|r| r.address >= base && r.address < base + 528)
                .collect();
            let groups = [
                (base, DiagnosticMemoryAccessKind::Read),
                (base + 8, DiagnosticMemoryAccessKind::Read),
                (addr, DiagnosticMemoryAccessKind::Write),
                (base, DiagnosticMemoryAccessKind::Read),
                (base + 8, DiagnosticMemoryAccessKind::Read),
                (addr, DiagnosticMemoryAccessKind::Read),
            ];
            assert_eq!(recorded.len(), 48);
            for (xs, (a, k)) in recorded.chunks_exact(8).zip(groups) {
                for (i, r) in xs.iter().enumerate() {
                    assert_eq!(r.address, a + i as u64);
                    assert_eq!(r.kind, k);
                    assert_eq!(r.byte_offset, i as u32);
                }
            }
        }
    });
    let now = vm.memory.try_write_log_snapshot().unwrap();
    let rs = vm.memory.try_read_log_snapshot().unwrap();
    println!(
        "result={:?} instructions={} rows={} writes_added={} reads={} gas={} pool={} peak={}",
        result,
        steps.records().len(),
        diag.len(),
        now.len() - writes,
        rs.len(),
        vm.remaining_gas(),
        budget.reserved_bytes(),
        budget.peak_reserved_bytes()
    );
    if capacity >= 100 {
        assert!(result.is_ok());
        assert_eq!(now.len(), writes + 1);
    } else {
        assert!(matches!(result, Err(VMError::Deferred(_))));
        assert!(diag.len() <= capacity);
    }
    drop((vm, steps, diag, now, rs));
    assert_eq!(budget.reserved_bytes(), 0);
}
