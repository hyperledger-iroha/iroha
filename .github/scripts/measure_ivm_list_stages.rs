//! Compare the actual release IVM List entry points and their original memory operations.
use ivm::{
    IVM,
    list::{self, ListLayoutV1},
};
use std::{env, hint::black_box, time::Instant};

#[repr(C)]
struct Timespec {
    sec: std::ffi::c_long,
    nsec: std::ffi::c_long,
}

unsafe extern "C" {
    fn clock_gettime(clock: std::ffi::c_int, value: *mut Timespec) -> std::ffi::c_int;
}

fn process_ns() -> u64 {
    let mut value = Timespec { sec: 0, nsec: 0 };
    #[cfg(target_os = "linux")]
    let clock = 2;
    #[cfg(target_os = "macos")]
    let clock = 12;
    // The OS writes one timespec through this exclusive pointer.
    assert_eq!(unsafe { clock_gettime(clock, &mut value) }, 0);
    value.sec as u64 * 1_000_000_000 + value.nsec as u64
}

#[cfg(erased)]
#[inline(always)]
fn context(vm: &mut IVM) -> &mut dyn ivm::host::SyscallContext {
    black_box(vm)
}
#[cfg(not(erased))]
#[inline(always)]
fn context(vm: &mut IVM) -> &mut IVM {
    black_box(vm)
}

fn measure(mut operation: impl FnMut(&mut IVM), vm: &mut IVM, count: usize, shape: &str) {
    let mut cpu = Vec::new();
    let mut wall = Vec::new();
    if shape == "reuse" {
        for _ in 0..count {
            operation(vm);
        }
        vm.memory.clear_tracking();
    }
    for _ in 0..10 {
        let begin = Instant::now();
        let t = process_ns();
        for _ in 0..count {
            operation(vm);
        }
        cpu.push((process_ns() - t) as f64 / count as f64);
        wall.push(begin.elapsed().as_secs_f64() * 1e9 / count as f64);
        if shape == "reuse" {
            vm.memory.clear_tracking();
        }
    }
    cpu.sort_by(f64::total_cmp);
    wall.sort_by(f64::total_cmp);
    println!(
        "{} {:.6} {:.6}",
        10 * count,
        (cpu[4] + cpu[5]) / 2.0,
        (wall[4] + wall[5]) / 2.0
    );
}

fn main() {
    let args = env::args().collect::<Vec<_>>();
    let task = &args[1];
    let mode = &args[2];
    let shape = &args[3];
    assert!(matches!(shape.as_str(), "reuse" | "append"));
    #[cfg(not(frozen))]
    let pool = iroha_allocation::AllocationBudget::new(256 << 20);
    #[cfg(not(frozen))]
    let mut vm = if mode == "funded" {
        IVM::try_new_with_memory_budget(u64::MAX, &pool).unwrap()
    } else {
        assert_eq!(mode, "local");
        IVM::new(u64::MAX)
    };
    #[cfg(frozen)]
    let mut vm = {
        assert_eq!(mode, "local");
        IVM::new(u64::MAX)
    };
    let layout = ListLayoutV1::try_new(64, 1).unwrap();
    let values = (0..63).map(|v| vec![v]).collect::<Vec<_>>();
    let base = list::allocate_words(&mut vm, layout, &values).unwrap();
    let at = base + 16 + 62 * 8;
    #[cfg(not(frozen))]
    if task == "tight" {
        assert_eq!(mode, "funded");
        let start = pool.reserved_bytes();
        let peak = pool.peak_reserved_bytes();
        pool.set_limit_bytes(start);
        let refusal = list::get_words(context(&mut vm), base, layout, 62).unwrap_err();
        let ivm::VMError::Deferred(ivm::error::VmDeferral::AllocationDeferred(
            iroha_allocation::AllocationRefusal::Capacity {
                requested_bytes,
                reserved_bytes,
                limit_bytes,
                ..
            },
        )) = refusal
        else {
            panic!("unexpected original-pool refusal: {refusal:?}")
        };
        assert_eq!(requested_bytes, 4 * size_of::<ivm::AccessRange>());
        assert_eq!((reserved_bytes, limit_bytes), (start, start));
        assert_eq!(pool.peak_reserved_bytes(), peak);
        pool.set_limit_bytes(256 << 20);
        assert!(vm.memory.try_read_log_snapshot().unwrap().is_empty());
        assert_eq!(
            list::get_words(context(&mut vm), base, layout, 62).unwrap(),
            Some(vec![62])
        );
        let reads = vm.memory.try_read_log_snapshot().unwrap();
        assert_eq!(
            reads.iter().map(|r| (r.addr, r.len)).collect::<Vec<_>>(),
            [(base, 8), (base + 8, 8), (at, 8)]
        );
        println!(
            "tight {requested_bytes} {start} {peak} {} {}",
            pool.reserved_bytes(),
            vm.remaining_gas()
        );
        drop((reads, vm));
        assert_eq!(pool.reserved_bytes(), 0);
        return;
    }
    if task == "controls" {
        let mut addresses = Vec::new();
        let mut writes = vec![(base, 63u64), (base + 8, 64)];
        writes.extend((0..63).map(|i| (base + 16 + 8 * i, i)));
        for v in 0..8 {
            assert!(list::try_set_words(context(&mut vm), base, layout, 62, &[v]).unwrap());
            addresses.extend([base, base + 8]);
            writes.push((at, v));
            assert_eq!(
                list::get_words(context(&mut vm), base, layout, 62).unwrap(),
                Some(vec![v])
            );
            addresses.extend([base, base + 8, at]);
            assert!(list::try_push_words(context(&mut vm), base, layout, &[63]).unwrap());
            addresses.extend([base, base + 8]);
            writes.extend([(at + 8, 63), (base, 64)]);
            assert!(!list::try_push_words(context(&mut vm), base, layout, &[64]).unwrap());
            addresses.extend([base, base + 8]);
            assert_eq!(
                list::pop_words(context(&mut vm), base, layout).unwrap(),
                Some(vec![63])
            );
            addresses.extend([base, base + 8, at + 8]);
            writes.extend([(at + 8, 0), (base, 63)]);
            assert!(list::contains_words(context(&mut vm), base, layout, &[v]).unwrap());
            addresses.extend([base, base + 8]);
            addresses.extend((0..63).map(|i| base + 16 + 8 * i));
            assert!(
                list::get_words(context(&mut vm), base, layout, 63)
                    .unwrap()
                    .is_none()
            );
            addresses.extend([base, base + 8]);
        }
        #[cfg(frozen)]
        let (reads, log, root) = (
            vm.memory.read_set(),
            vm.memory.write_log(),
            vm.memory.root(),
        );
        #[cfg(not(frozen))]
        let (reads, log, root) = (
            vm.memory.try_read_log_snapshot().unwrap(),
            vm.memory.try_write_log_snapshot().unwrap(),
            vm.memory.root().unwrap(),
        );
        assert_eq!(reads.len(), addresses.len());
        assert_eq!(log.len(), writes.len());
        for (r, a) in reads.iter().zip(addresses) {
            assert_eq!((r.addr, r.len), (a, 8));
        }
        for (r, (a, v)) in log.iter().zip(writes) {
            #[cfg(frozen)]
            assert_eq!((r.addr, r.bytes.as_ref()), (a, v.to_le_bytes().as_slice()));
            #[cfg(not(frozen))]
            assert_eq!((r.address(), r.bytes()), (a, v.to_le_bytes().as_slice()));
        }
        println!(
            "trace {} {} {} {root}",
            reads.len(),
            log.len(),
            vm.remaining_gas()
        );
        #[cfg(not(frozen))]
        {
            let s = ivm::cache_memory::memory_stats();
            println!(
                "owners {} {} {} {} {}",
                s.active_bytes,
                s.retained_bytes,
                s.peak_reserved_bytes,
                pool.reserved_bytes(),
                pool.peak_reserved_bytes()
            );
            drop((reads, log, vm));
            assert_eq!(pool.reserved_bytes(), 0);
        }
        return;
    }
    let n = match task.as_str() {
        "contains" => 192,
        "pushpop" => 2048,
        _ => 8192,
    };
    match task.as_str() {
        "vec" => measure(
            |_| {
                black_box(vec![black_box(62u64)]);
            },
            &mut vm,
            n,
            shape,
        ),
        "geometry" => measure(
            |_| {
                let l = black_box(layout);
                black_box(l.allocation_bytes().unwrap());
                black_box(l.slot_offset(black_box(62)).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "load" => measure(
            |v| {
                black_box(v.load_u64(at).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "store" => measure(
            |v| {
                v.store_u64(at, 62).unwrap();
            },
            &mut vm,
            n,
            shape,
        ),
        "triple" => measure(
            |v| {
                black_box((
                    v.load_u64(base).unwrap(),
                    v.load_u64(base + 8).unwrap(),
                    v.load_u64(at).unwrap(),
                ));
            },
            &mut vm,
            n,
            shape,
        ),
        "header" => measure(
            |v| {
                black_box(list::len(context(v), base, layout).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "missing" => measure(
            |v| {
                black_box(list::get_words(context(v), base, layout, 63).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "get" => measure(
            |v| {
                black_box(list::get_words(context(v), base, layout, 62).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "set" => measure(
            |v| {
                black_box(list::try_set_words(context(v), base, layout, 62, &[62]).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "pushpop" => measure(
            |v| {
                let a = list::try_push_words(context(v), base, layout, &[63]).unwrap();
                let b = list::pop_words(context(v), base, layout).unwrap();
                black_box((a, b));
            },
            &mut vm,
            n,
            shape,
        ),
        "contains" => measure(
            |v| {
                black_box(list::contains_words(context(v), base, layout, &[62]).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "memory_load" => measure(
            |v| {
                black_box(v.memory.load_u64(at).unwrap());
            },
            &mut vm,
            n,
            shape,
        ),
        "memory_store" => measure(
            |v| {
                v.memory.store_u64(at, 62).unwrap();
            },
            &mut vm,
            n,
            shape,
        ),
        "raw_get_trace" => measure(
            |v| {
                let len = v.load_u64(base).unwrap();
                let cap = v.load_u64(base + 8).unwrap();
                assert_eq!((len, cap), (63, 64));
                black_box(vec![v.load_u64(at).unwrap()]);
            },
            &mut vm,
            n,
            shape,
        ),
        "raw_set_trace" => measure(
            |v| {
                let len = v.load_u64(base).unwrap();
                let cap = v.load_u64(base + 8).unwrap();
                assert_eq!((len, cap), (63, 64));
                v.store_u64(at, 62).unwrap();
            },
            &mut vm,
            n,
            shape,
        ),
        "raw_pushpop_trace" => measure(
            |v| {
                let len = v.load_u64(base).unwrap();
                let cap = v.load_u64(base + 8).unwrap();
                assert_eq!((len, cap), (63, 64));
                v.store_u64(at + 8, 63).unwrap();
                v.store_u64(base, 64).unwrap();
                let len = v.load_u64(base).unwrap();
                let cap = v.load_u64(base + 8).unwrap();
                assert_eq!((len, cap), (64, 64));
                let q = v.load_u64(at + 8).unwrap();
                v.store_u64(at + 8, 0).unwrap();
                v.store_u64(base, 63).unwrap();
                black_box((true, Some(vec![q])));
            },
            &mut vm,
            n,
            shape,
        ),
        _ => panic!("unknown stage"),
    }
    assert_eq!(vm.remaining_gas(), u64::MAX);
}
