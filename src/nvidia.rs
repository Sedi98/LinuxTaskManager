//! Figures of NVIDIA cards with NVIDIA's own driver, which tells the kernel nothing. They come from
//! its library NVML (`libnvidia-ml.so.1`), which is part of the driver and is only looked for at run time.

use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    ptr::null_mut,
    time::{Duration, Instant},
};

/// What a process uses of a card. Shares are in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcUse {
    pub sm: f32,
    pub enc: f32,
    pub dec: f32,
    pub memory: u64,
}

/// One look at a card. What it can't tell is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub usage: Option<f32>,
    pub encoder: Option<f32>,
    pub decoder: Option<f32>,
    /// Used and all of its memory.
    pub memory: Option<(u64, u64)>,
    pub temp: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub procs: HashMap<i32, ProcUse>,
}

impl Reading {
    fn is_idle(&self) -> bool {
        self.usage.unwrap_or(0.) == 0. && self.procs.is_empty()
    }
}

// The library's own structures, as in `nvml.h`.
type Code = i32;
type Device = *mut c_void;
const SUCCESS: Code = 0;
const NOT_FOUND: Code = 6;
const TOO_SMALL: Code = 7;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rates {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

/// The second and third versions of the call use this one, the first a smaller one.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessInfo {
    pid: u32,
    memory: u64,
    gpu_instance: u32,
    compute_instance: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sample {
    pid: u32,
    /// In microseconds.
    time: u64,
    sm: u32,
    memory: u32,
    enc: u32,
    dec: u32,
}

type Plain = unsafe extern "C" fn() -> Code;
type Find = unsafe extern "C" fn(*const c_char, *mut Device) -> Code;
type Fill<T> = unsafe extern "C" fn(Device, *mut T) -> Code;
type Choose = unsafe extern "C" fn(Device, i32, *mut u32) -> Code;
type Coder = unsafe extern "C" fn(Device, *mut u32, *mut u32) -> Code;
type List = unsafe extern "C" fn(Device, *mut u32, *mut ProcessInfo) -> Code;
type Samples = unsafe extern "C" fn(Device, *mut Sample, *mut u32, u64) -> Code;

struct Functions {
    init: Plain,
    shutdown: Plain,
    find: Find,
    rates: Option<Fill<Rates>>,
    memory: Option<Fill<Memory>>,
    temperature: Option<Choose>,
    clock: Option<Choose>,
    encoder: Option<Coder>,
    decoder: Option<Coder>,
    graphics: Option<List>,
    compute: Option<List>,
    samples: Option<Samples>,
}

impl Functions {
    fn load() -> Option<Self> {
        // SAFETY: loads the driver's library, which is never unloaded. Every type is that of `nvml.h`.
        unsafe {
            let library = libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if library.is_null() {
                return None;
            }
            /// The caller must name the type that the function has.
            unsafe fn get<T: Copy>(library: *mut c_void, name: &CStr) -> Option<T> {
                assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
                // SAFETY: a function pointer is as large as the address found, which isn't null.
                unsafe {
                    let found = libc::dlsym(library, name.as_ptr());
                    (!found.is_null()).then(|| std::mem::transmute_copy(&found))
                }
            }
            Some(Self {
                init: get(library, c"nvmlInit_v2")?,
                shutdown: get(library, c"nvmlShutdown")?,
                find: get(library, c"nvmlDeviceGetHandleByPciBusId_v2")?,
                rates: get(library, c"nvmlDeviceGetUtilizationRates"),
                memory: get(library, c"nvmlDeviceGetMemoryInfo"),
                temperature: get(library, c"nvmlDeviceGetTemperature"),
                clock: get(library, c"nvmlDeviceGetClockInfo"),
                encoder: get(library, c"nvmlDeviceGetEncoderUtilization"),
                decoder: get(library, c"nvmlDeviceGetDecoderUtilization"),
                graphics: get(library, c"nvmlDeviceGetGraphicsRunningProcesses_v3")
                    .or_else(|| get(library, c"nvmlDeviceGetGraphicsRunningProcesses_v2")),
                compute: get(library, c"nvmlDeviceGetComputeRunningProcesses_v3")
                    .or_else(|| get(library, c"nvmlDeviceGetComputeRunningProcesses_v2")),
                samples: get(library, c"nvmlDeviceGetProcessUtilization"),
            })
        }
    }
}

/// Asks for a list: first for its length, then for the entries. `None` when the card can't tell.
fn list<T: Clone + Default>(mut ask: impl FnMut(*mut u32, *mut T) -> Code) -> Option<Vec<T>> {
    let mut count = 0;
    match ask(&mut count, null_mut()) {
        SUCCESS | NOT_FOUND => return Some(Vec::new()),
        TOO_SMALL => {}
        _ => return None,
    }
    // Others can start meanwhile.
    count += 16;
    let mut entries = vec![T::default(); count as usize];
    match ask(&mut count, entries.as_mut_ptr()) {
        SUCCESS => entries.truncate(count as usize),
        NOT_FOUND => entries.clear(),
        _ => return None,
    }
    Some(entries)
}

/// The driver keeps older samples and gives them again. This finds those that are about now.
#[derive(Default)]
struct Latest {
    /// The time of the newest sample, and when it was first seen.
    newest: Option<(u64, Instant)>,
}

impl Latest {
    /// In microseconds.
    const SPAN: u64 = 1_000_000;

    /// From where on to ask for samples.
    fn since(&self) -> u64 {
        self.newest.map_or(0, |(time, _)| time.saturating_sub(Self::SPAN))
    }

    /// The last sample of every process, as long as samples keep coming.
    fn pick(&mut self, samples: Vec<Sample>, now: Instant) -> HashMap<i32, Sample> {
        let newest = samples.iter().map(|s| s.time).max().unwrap_or(0);
        if newest > self.newest.map_or(0, |(time, _)| time) {
            self.newest = Some((newest, now));
        }
        let mut latest: HashMap<i32, Sample> = HashMap::new();
        let Some((newest, seen)) = self.newest else { return latest };
        if now - seen > Duration::from_micros(2 * Self::SPAN) {
            return latest; // nothing has worked since
        }
        for s in samples.into_iter().filter(|s| s.time + Self::SPAN >= newest) {
            let kept = latest.entry(s.pid as i32).or_insert(s);
            if s.time > kept.time {
                *kept = s;
            }
        }
        latest
    }
}

/// Asking a card keeps it awake. This leaves one that has nothing to do alone for a while, so
/// that a laptop can switch it off.
#[derive(Default)]
pub struct Rest {
    idle: u32,
    until: Option<Instant>,
}

impl Rest {
    pub const AFTER: u32 = 10;
    pub const LENGTH: Duration = Duration::from_secs(15);

    pub fn is_over(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|until| now < until) {
            return false;
        }
        self.until = None;
        true
    }

    pub fn saw(&mut self, idle: bool, now: Instant) {
        self.idle = if idle { self.idle + 1 } else { 0 };
        if self.idle >= Self::AFTER {
            // One more look decides whether it goes on resting.
            self.idle = Self::AFTER - 1;
            self.until = Some(now + Self::LENGTH);
        }
    }
}

#[derive(Default)]
struct Card {
    latest: Latest,
    rest: Rest,
    last: Option<Reading>,
}

/// The library, loaded when a card is awake for the first time.
#[derive(Default)]
pub struct Library {
    functions: Option<Functions>,
    ready: bool,
    /// When to try again after it didn't answer.
    retry: Option<Instant>,
    cards: HashMap<String, Card>,
}

impl Library {
    /// Reads the card at a PCI slot. `can_sleep` says whether Linux switches it off when it isn't used.
    /// `None` when the library doesn't answer.
    pub fn read(&mut self, slot: &str, can_sleep: bool) -> Option<Reading> {
        let now = Instant::now();
        let card = self.cards.entry(slot.to_string()).or_default();
        if can_sleep && !card.rest.is_over(now) {
            return card.last.clone(); // it had nothing to do
        }
        if !self.ready {
            if self.retry.is_some_and(|at| now < at) {
                return None;
            }
            self.retry = Some(now + Duration::from_secs(10));
            if self.functions.is_none() {
                self.functions = Functions::load();
            }
            // SAFETY: takes no arguments. It fails when the driver isn't loaded or is another version.
            self.ready = unsafe { (self.functions.as_ref()?.init)() } == SUCCESS;
            if !self.ready {
                return None;
            }
        }
        let reading = Self::ask(self.functions.as_ref()?, slot, &mut card.latest, now);
        card.last = reading.clone();
        match &reading {
            Some(reading) if can_sleep => card.rest.saw(reading.is_idle(), now),
            Some(_) => {}
            None => self.close(), // start over, as after an update of the driver
        }
        reading
    }

    /// Lets go of the cards once all of them rest or sleep: an open one may not switch off.
    pub fn release(&mut self, awake: &[&str]) {
        let resting = |slot: &&str| self.cards.get(*slot).is_some_and(|card| card.rest.until.is_some());
        if awake.iter().all(resting) {
            self.close();
            self.retry = None;
        }
    }

    fn close(&mut self) {
        if std::mem::take(&mut self.ready)
            && let Some(functions) = &self.functions
        {
            // SAFETY: takes no arguments and ends what `init` began.
            unsafe { (functions.shutdown)() };
        }
    }

    fn ask(f: &Functions, slot: &str, latest: &mut Latest, now: Instant) -> Option<Reading> {
        let slot = CString::new(slot).ok()?;
        let mut device = null_mut();
        // SAFETY: here and below, every pointer is valid for the call, and `device` came from the library.
        if unsafe { (f.find)(slot.as_ptr(), &mut device) } != SUCCESS {
            return None;
        }
        fn fill<T: Default>(ask: impl FnOnce(*mut T) -> Code) -> Option<T> {
            let mut value = T::default();
            (ask(&mut value) == SUCCESS).then_some(value)
        }
        let coder = |ask: Option<Coder>| {
            let mut period = 0;
            fill(|value| unsafe { ask.map_or(NOT_FOUND, |ask| ask(device, value, &mut period)) }).map(|n| n as f32)
        };
        // Both have 0 for what is wanted here: the sensor of the chip and the clock for graphics.
        let choose = |ask: Option<Choose>| fill(|value| unsafe { ask.map_or(NOT_FOUND, |ask| ask(device, 0, value)) });
        let rates = fill(|value| unsafe { f.rates.map_or(NOT_FOUND, |ask| ask(device, value)) });
        let memory = fill(|value| unsafe { f.memory.map_or(NOT_FOUND, |ask| ask(device, value)) });

        let mut procs: HashMap<i32, ProcUse> = HashMap::new();
        for ask in [f.graphics, f.compute].into_iter().flatten() {
            for info in list(|count, entries| unsafe { ask(device, count, entries) }).unwrap_or_default() {
                // The highest number stands for unknown. Who draws and computes is in both lists.
                let memory = if info.memory == u64::MAX { 0 } else { info.memory };
                let known = procs.entry(info.pid as i32).or_default();
                known.memory = known.memory.max(memory);
            }
        }
        let since = latest.since();
        let samples = f.samples.and_then(|ask| list(|count, entries| unsafe { ask(device, entries, count, since) }));
        for (pid, s) in latest.pick(samples.unwrap_or_default(), now) {
            let known = procs.entry(pid).or_default();
            // It can't be more; some versions of the driver answer nonsense at times.
            let share = |n: u32| if n > 100 { 0. } else { n as f32 };
            (known.sm, known.enc, known.dec) = (share(s.sm), share(s.enc), share(s.dec));
        }
        Some(Reading {
            usage: rates.map(|r: Rates| (r.gpu as f32).min(100.)),
            encoder: coder(f.encoder),
            decoder: coder(f.decoder),
            memory: memory.map(|m: Memory| (m.used, m.total)),
            temp: choose(f.temperature).map(|t| t as f32),
            freq_mhz: choose(f.clock),
            procs,
        })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_are_as_large_as_the_librarys() {
        assert_eq!((size_of::<ProcessInfo>(), std::mem::offset_of!(ProcessInfo, memory)), (24, 8));
        assert_eq!((size_of::<Sample>(), std::mem::offset_of!(Sample, sm)), (32, 16));
        assert_eq!((size_of::<Memory>(), size_of::<Rates>()), (24, 8));
    }

    #[test]
    fn lists_are_asked_for_twice() {
        let ask = |first: Code, second: Code| {
            list(move |count: *mut u32, entries: *mut u32| unsafe {
                if entries.is_null() {
                    *count = 2;
                    return first;
                }
                assert_eq!(*count, 18);
                (*entries, *entries.add(1), *count) = (7, 8, 2);
                second
            })
        };
        assert_eq!(ask(TOO_SMALL, SUCCESS), Some(vec![7, 8]));
        assert_eq!([ask(NOT_FOUND, SUCCESS), ask(TOO_SMALL, NOT_FOUND)], [Some(vec![]), Some(vec![])]);
        assert_eq!([ask(3, SUCCESS), ask(TOO_SMALL, 3)], [None, None]);
    }

    #[test]
    fn old_samples_of_processes_are_left_out() {
        let sample = |pid, time, sm| Sample { pid, time, sm, ..Default::default() };
        let (mut latest, start) = (Latest::default(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        assert_eq!(latest.since(), 0);
        let of = |found: HashMap<i32, Sample>| {
            let mut list: Vec<_> = found.values().map(|s| (s.pid, s.sm)).collect();
            list.sort();
            list
        };
        let first = vec![sample(1, 9_000_000, 50), sample(1, 9_500_000, 20), sample(2, 1_000_000, 90)];
        assert_eq!(of(latest.pick(first.clone(), start)), [(1, 20)]);
        assert_eq!(latest.since(), 8_500_000);
        // The same again soon after still counts; without anything newer it is over.
        assert_eq!(of(latest.pick(first.clone(), after(500))), [(1, 20)]);
        assert_eq!(of(latest.pick(first, after(2500))), []);
        assert_eq!(of(latest.pick(vec![sample(2, 12_000_000, 5)], after(3000))), [(2, 5)]);
    }

    #[test]
    fn an_idle_card_is_left_alone_for_a_while() {
        let (mut rest, now) = (Rest::default(), Instant::now());
        for _ in 1..Rest::AFTER {
            rest.saw(true, now);
        }
        rest.saw(false, now);
        assert!(rest.is_over(now));
        for _ in 0..Rest::AFTER {
            assert!(rest.is_over(now));
            rest.saw(true, now);
        }
        assert!(!rest.is_over(now));
        let later = now + Rest::LENGTH;
        assert!(rest.is_over(later));
        rest.saw(true, later);
        assert!(!rest.is_over(later));
    }
}
