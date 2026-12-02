//! Exercise actual IVM-host push/pop and every diagnostic recorder boundary at several widths.
use iroha_allocation::AllocationBudget;
use ivm::{
    execution_memory_recorder::{DiagnosticMemoryAccessKind as Kind,DiagnosticMemoryAccessRecorder,DiagnosticMemoryPrivacyTag},
    execution_step_recorder::DiagnosticStepRecorder,
    list::{self,ListLayoutV1}, IVM, VMError,
};
struct Host { base:u64, layout:ListLayoutV1, value:Vec<u64> }
impl ivm::IVMHost for Host {
    fn prepare_syscall(&self,_:u32,_:ivm::host::SyscallQuote<'_>)->Result<u64,VMError>{Ok(0)}
    fn syscall(&mut self,number:u32,c:&mut dyn ivm::host::SyscallContext)->Result<u64,VMError>{
        assert_eq!(number,ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS);
        assert!(list::try_push_words(c,self.base,self.layout,&self.value)?);
        assert_eq!(list::pop_words(c,self.base,self.layout)?.as_ref(),Some(&self.value));
        Ok(0)
    }
    fn as_any(&mut self)->&mut dyn std::any::Any{self}
}
fn run(width:u64,cap:usize){
    let pool=AllocationBudget::new(128<<20);
    let mut vm=IVM::try_new_with_memory_budget(100,&pool).unwrap();
    let prog=[ivm::encoding::wide::encode_scall(ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS),ivm::encoding::wide::encode_halt()].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    vm.load_code(&prog).unwrap();
    let layout=ListLayoutV1::try_new(2,width).unwrap();
    let one=vec![7;width as usize];
    let base=list::allocate_words(&mut vm,layout,&[one]).unwrap();
    let slot=base+16+8*width;
    let mut host=Host{base,layout,value:(0..width).map(|w|0xf00d5a00+w).collect()};
    let before=vm.memory.try_write_log_snapshot().unwrap().len();
    let mut steps=DiagnosticStepRecorder::try_new(64,&pool).unwrap();
    let diag=DiagnosticMemoryAccessRecorder::try_new(cap,&pool).unwrap();
    let result=vm.run_with_host_diagnostic_steps_and_memory(&mut host,&mut steps,&diag);
    assert!(result.is_ok()||matches!(result,Err(VMError::Deferred(_))));
    let mut expected=vec![(base,Kind::Read),(base+8,Kind::Read)];
    for i in 0..width{expected.push((slot+i*8,Kind::Write));}
    expected.extend([(base,Kind::Write),(base,Kind::Read),(base+8,Kind::Read)]);
    for i in 0..width{expected.push((slot+i*8,Kind::Read));}
    for i in 0..width{expected.push((slot+i*8,Kind::Write));}
    expected.push((base,Kind::Write));
    diag.with_records(|rows|{
        assert!(rows.windows(2).all(|w|w[0].access_ordinal<=w[1].access_ordinal));
        let guest:Vec<_>=rows.iter().filter(|r|r.address>=base&&r.address<base+layout.allocation_bytes().unwrap()).collect();
        assert_eq!(guest.len()%8,0);
        if result.is_ok(){assert_eq!(guest.len(),8*expected.len())}
        for (group,(addr,kind)) in guest.chunks_exact(8).zip(&expected){
            for (offset,row) in group.iter().enumerate(){
                assert_eq!(row.address,*addr+offset as u64);
                assert_eq!(row.kind,*kind);assert_eq!(row.byte_offset,offset as u32);
                assert_eq!(row.privacy_tag,DiagnosticMemoryPrivacyTag::Public);
            }
        }
        println!("step {width} {cap} rows {} guest {} result {:?} gas {} reserved {} peak {}",rows.len(),guest.len(),result,vm.remaining_gas(),pool.reserved_bytes(),pool.peak_reserved_bytes());
    });
    let writes=vm.memory.try_write_log_snapshot().unwrap();let reads=vm.memory.try_read_log_snapshot().unwrap();
    let mut expected_writes:Vec<_>=(0..width).map(|i|(slot+i*8,0xf00d5a00+i)).collect();
    expected_writes.push((base,2));expected_writes.extend((0..width).map(|i|(slot+i*8,0)));expected_writes.push((base,1));
    assert!(writes.len()-before<=expected_writes.len());
    if result.is_ok(){assert_eq!(writes.len()-before,expected_writes.len());}
    for (row,(addr,word)) in writes[before..].iter().zip(expected_writes){
        assert_eq!(row.address(),addr);assert_eq!(row.bytes(),word.to_le_bytes());
    }
    println!("audit {} {} {} {:?} {}",writes.len()-before,reads.len(),vm.memory.root().unwrap(),steps.records().len(),pool.reserved_bytes());
    drop((writes,reads,diag,steps,vm));assert_eq!(pool.reserved_bytes(),0);
}
fn main(){
    for width in [1,2,7]{
        for cap in (0..(8*(6+3*width)+33)).step_by(4){run(width,cap as usize);}
    }
}
