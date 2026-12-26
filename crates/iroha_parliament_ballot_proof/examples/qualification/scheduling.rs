//! What a timed interval cost the operating system: time on a CPU, time able to run,
//! page faults and context switches of the whole process.
//!
//! Both readings are taken outside the timed interval. They explain an elapsed time:
//! time on a CPU is work, the rest of the runnable time was spent waiting for a CPU, and
//! the rest of the interval was blocked. They never replace the elapsed time in a
//! verdict.

use norito::json::JsonSerialize;

/// Counters of this process since it started, or their growth over an interval. A
/// counter that the system does not report is absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, JsonSerialize)]
pub struct Usage {
    /// Time on a CPU in user mode.
    pub user_ns: u64,
    /// Time on a CPU in the kernel.
    pub system_ns: u64,
    /// Faults served without and with input or output.
    pub minor_faults: u64,
    pub major_faults: u64,
    /// Switches because a thread waited, and because its CPU was taken away.
    pub voluntary_switches: u64,
    pub involuntary_switches: u64,
    /// Time the threads could run, on a CPU or waiting for one. macOS only. A reading
    /// taken while a thread is on a CPU can trail the CPU time of the same reading
    /// (measured: up to 10 ms on a loaded machine), so their difference is not exact.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runnable_ns: Option<u64>,
    /// Work that does not depend on the load of the machine. macOS only, and absent
    /// where the kernel has no counter, as in a virtual machine.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<u64>,
    #[norito(skip_serializing_if = "Option::is_none")]
    pub cycles: Option<u64>,
}

impl Usage {
    /// The counters now. Everything is zero or absent on a system without them.
    pub fn now() -> Self {
        #[allow(unused_mut)]
        let mut usage = counters::process();
        #[cfg(target_os = "macos")]
        detail::add(&mut usage);
        usage
    }

    /// The growth from `earlier` to `self`.
    pub fn since(&self, earlier: &Self) -> Self {
        let growth = |now: Option<u64>, then: Option<u64>| Some(now?.saturating_sub(then?));
        Self {
            user_ns: self.user_ns.saturating_sub(earlier.user_ns),
            system_ns: self.system_ns.saturating_sub(earlier.system_ns),
            minor_faults: self.minor_faults.saturating_sub(earlier.minor_faults),
            major_faults: self.major_faults.saturating_sub(earlier.major_faults),
            voluntary_switches: self
                .voluntary_switches
                .saturating_sub(earlier.voluntary_switches),
            involuntary_switches: self
                .involuntary_switches
                .saturating_sub(earlier.involuntary_switches),
            runnable_ns: growth(self.runnable_ns, earlier.runnable_ns),
            instructions: growth(self.instructions, earlier.instructions),
            cycles: growth(self.cycles, earlier.cycles),
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod counters {
    use std::mem::MaybeUninit;

    use super::Usage;

    pub(super) fn process() -> Usage {
        let mut record = MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: the kernel fills the exclusively borrowed record. All zero is a valid
        // record too, so it is initialised whether the call succeeds or not.
        let record = unsafe {
            libc::getrusage(libc::RUSAGE_SELF, record.as_mut_ptr());
            record.assume_init()
        };
        let count = |value| u64::try_from(value).unwrap_or(0);
        Usage {
            user_ns: nanoseconds(record.ru_utime),
            system_ns: nanoseconds(record.ru_stime),
            minor_faults: count(record.ru_minflt),
            major_faults: count(record.ru_majflt),
            voluntary_switches: count(record.ru_nvcsw),
            involuntary_switches: count(record.ru_nivcsw),
            ..Usage::default()
        }
    }

    pub(super) fn nanoseconds(time: libc::timeval) -> u64 {
        let seconds = u64::try_from(time.tv_sec).unwrap_or(0);
        let micros = u64::try_from(time.tv_usec).unwrap_or(0);
        seconds * 1_000_000_000 + micros * 1_000
    }
}

#[cfg(not(unix))]
mod counters {
    pub(super) fn process() -> super::Usage {
        super::Usage::default()
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod detail {
    use std::mem::MaybeUninit;

    use super::Usage;

    unsafe extern "C" {
        // `struct mach_timebase_info { uint32_t numer, denom; }` of <mach/mach_time.h>.
        fn mach_timebase_info(info: *mut [u32; 2]) -> libc::c_int;
    }

    /// Replace the CPU times by those of the finer process record and add the counters
    /// only it has.
    pub(super) fn add(usage: &mut Usage) {
        let mut scale = [0u32; 2];
        let mut record = MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: both calls fill an exclusively borrowed record of the documented type
        // for the flavor. The record is read only after both succeeded.
        let record = unsafe {
            if mach_timebase_info(&raw mut scale) != 0
                || libc::proc_pid_rusage(
                    libc::getpid(),
                    libc::RUSAGE_INFO_V4,
                    record.as_mut_ptr().cast(),
                ) != 0
            {
                return;
            }
            record.assume_init()
        };
        let [numerator, denominator] = scale.map(u128::from);
        let nanoseconds = |ticks: u64| {
            u64::try_from(u128::from(ticks) * numerator / denominator.max(1)).unwrap_or(u64::MAX)
        };
        usage.user_ns = nanoseconds(record.ri_user_time);
        usage.system_ns = nanoseconds(record.ri_system_time);
        usage.runnable_ns = Some(nanoseconds(record.ri_runnable_time));
        usage.instructions = counted(record.ri_instructions);
        usage.cycles = counted(record.ri_cycles);
    }

    /// A process that runs has executed instructions, so a zero is a kernel without the
    /// counter and not a measurement.
    pub(super) fn counted(counter: u64) -> Option<u64> {
        (counter != 0).then_some(counter)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn growth_is_counter_by_counter() {
        let earlier = Usage {
            user_ns: 1,
            system_ns: 2,
            minor_faults: 3,
            major_faults: 4,
            voluntary_switches: 5,
            involuntary_switches: 6,
            runnable_ns: Some(7),
            instructions: Some(8),
            cycles: None,
        };
        let later = Usage {
            user_ns: 11,
            system_ns: 22,
            minor_faults: 33,
            major_faults: 44,
            voluntary_switches: 55,
            involuntary_switches: 66,
            runnable_ns: Some(77),
            instructions: Some(88),
            cycles: Some(99),
        };
        assert_eq!(
            later.since(&earlier),
            Usage {
                user_ns: 10,
                system_ns: 20,
                minor_faults: 30,
                major_faults: 40,
                voluntary_switches: 50,
                involuntary_switches: 60,
                runnable_ns: Some(70),
                instructions: Some(80),
                cycles: None,
            }
        );
        // A counter never runs backwards.
        assert_eq!(earlier.since(&later).user_ns, 0);
    }

    #[cfg(unix)]
    #[test]
    fn times_are_whole_nanoseconds() {
        let time = libc::timeval {
            tv_sec: 3,
            tv_usec: 25,
        };
        assert_eq!(counters::nanoseconds(time), 3_000_025_000);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_counter_the_kernel_lacks_is_absent() {
        assert_eq!(detail::counted(0), None);
        assert_eq!(detail::counted(7), Some(7));
        // Absent counters stay absent in a growth and are left out of the record.
        let usage = Usage::now();
        assert_eq!(
            usage.since(&usage).instructions.is_some(),
            usage.instructions.is_some()
        );
    }

    /// Other tests may run beside this one, so only lower bounds are certain.
    #[cfg(unix)]
    #[test]
    fn work_is_time_on_a_cpu() {
        let before = Usage::now();
        let start = Instant::now();
        let mut state = 1u64;
        // On a loaded machine the time may pass without this process on a CPU, and a
        // system may count its time in whole ticks.
        let growth = loop {
            for _ in 0..1_000 {
                state = std::hint::black_box(state.wrapping_mul(0x5851_f42d_4c95_7f2d) + 1);
            }
            let growth = Usage::now().since(&before);
            let ran = growth.user_ns + growth.system_ns;
            if ran > 0 && start.elapsed() >= Duration::from_millis(60) {
                break growth;
            }
        };
        // The runnable time is not compared with the time on a CPU: in one reading it
        // can trail it while a thread is still running.
        assert_eq!(growth.runnable_ns.is_some(), cfg!(target_os = "macos"));
        if let Some(instructions) = growth.instructions {
            assert!(instructions > 0, "{growth:?}");
        }
    }
}
