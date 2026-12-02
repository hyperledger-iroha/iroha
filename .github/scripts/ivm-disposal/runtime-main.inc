fn main() {
    let code=kotodama_program();
    let prepared=ivm::prepare_contract(Arc::from(code.clone())).unwrap();
    let pc=entrypoint_pc(&code,"add");let host=add_argument_host(&code);
    assert_eq!(prepared.entrypoint_pc("add"),Some(pc));
    for (kind, batch) in [(0,1),(0,2),(0,8),(1,1),(1,2),(1,8)] {
        for i in 0..160 {
            let mut entries=Vec::with_capacity(batch as usize);
            let start=Instant::now();let f0=faults();
            for _ in 0..batch {
                let mut v=IVM::new(u64::MAX);
                v.load_prepared(&prepared).unwrap();v.set_program_counter(pc).unwrap();
                let t = if kind==1 {Some(v.try_runtime_template().unwrap())} else {None};
                v.set_host(host.clone());
                if kind==1 {v.run().unwrap(); if i==0 {assert_eq!(int_result_i64(&v),11);}}
                entries.push((v,t));
            }
            let setup=start.elapsed().as_nanos();let f1=faults();
            for (mut v,t) in entries {
                let a=Instant::now();let fa=faults();
                if let Some(t)=&t { v.reset_from_runtime_template(t).unwrap();black_box(v.register(10));}
                else {v.run().unwrap();black_box(v.register(10)); if i==0 {assert_eq!(int_result_i64(&v),11);}}
                let body=a.elapsed().as_nanos();let fb=faults();let d=Instant::now();drop(v);
                let drop_ns=d.elapsed().as_nanos();let fc=faults();
                if i>=10 { println!("{kind},{batch},{},{},{body},{},{drop_ns},{}",setup/batch,(f1-f0)/batch as i64,fb-fa,fc-fb);}
                drop(t);
            }
        }
    }
}
fn faults()->i64 {
    // Linux reports minor page faults in field ten; RUSAGE_THREAD via libc
    // avoids per-observation /proc I/O. Storage follows the Linux/glibc API.
    let mut s=std::mem::MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(unsafe{libc::getrusage(libc::RUSAGE_THREAD,s.as_mut_ptr())},0);
    unsafe{s.assume_init()}.ru_minflt
}
