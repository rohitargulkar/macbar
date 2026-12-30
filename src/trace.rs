//! A stopwatch for finding what holds the Dock up, only in a build with `--features trace`:
//! whatever keeps its thread for longer than `LONG_MS` is written to `target/trace.log`, and
//! every half minute what each kind of work has taken in all, the most first. Every
//! minute it also weighs the memory: how much is in use, how much is kept though it's free,
//! and which sizes of blocks there's the most of. Any other build has none of it.

#[cfg(feature = "trace")]
mod on {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Write;
    use std::time::{Duration, Instant};

    const LONG_MS: f64 = 5.0;

    thread_local! {
        static FRAMES: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
        /// How often each span ended and how long it took in all, since when.
        static TOTALS: RefCell<(HashMap<String, (u32, f64)>, Option<Instant>)> = RefCell::default();
    }

    fn add(name: &str, ms: f64) {
        const EVERY: Duration = Duration::from_secs(30);
        TOTALS.with_borrow_mut(|(totals, since)| {
            let total = totals.entry(name.to_owned()).or_default();
            *total = (total.0 + 1, total.1 + ms);
            let since = since.get_or_insert_with(Instant::now);
            if since.elapsed() < EVERY {
                return;
            }
            let mut all: Vec<_> = totals.drain().collect();
            all.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
            write(&format!("TOTALS of {:.0} s", since.elapsed().as_secs_f64()));
            for (name, (count, ms)) in all.into_iter().take(60) {
                write(&format!("{ms:9.2} ms  {count:5} times  {name}"));
            }
            *since = Instant::now();
        });
        weigh();
    }

    /// Writes down what the memory is made of, every minute.
    fn weigh() {
        use windows::Win32::System::Memory::{
            GetProcessHeaps, HEAP_FLAGS, HeapCompact, HeapLock, HeapUnlock, HeapWalk,
            PROCESS_HEAP_ENTRY,
        };
        const EVERY: Duration = Duration::from_secs(60);
        thread_local! {
            static LAST: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
        }
        if LAST.get().is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        LAST.set(Some(Instant::now()));
        let mut heaps = [Default::default(); 64];
        let count = unsafe { GetProcessHeaps(&mut heaps) } as usize;
        let before = private();
        let mut sizes: HashMap<u32, u32> = HashMap::new();
        let (mut busy, mut blocks, mut free) = (0u64, 0u32, 0u64);
        for &heap in heaps.iter().take(count) {
            let mut entry = PROCESS_HEAP_ENTRY::default();
            unsafe {
                if HeapLock(heap).is_err() {
                    continue;
                }
                while HeapWalk(heap, &mut entry).is_ok() {
                    // Busy is 4; 1 and 2 are regions and what isn't taken from Windows.
                    if entry.wFlags & 4 != 0 {
                        busy += u64::from(entry.cbData);
                        blocks += 1;
                        *sizes.entry(entry.cbData).or_default() += 1;
                    } else if entry.wFlags & 3 == 0 {
                        free += u64::from(entry.cbData);
                    }
                }
                let _ = HeapUnlock(heap);
            }
        }
        for (i, &heap) in heaps.iter().take(count).enumerate() {
            let mut sum = windows::Win32::System::Memory::HEAP_SUMMARY {
                cb: size_of::<windows::Win32::System::Memory::HEAP_SUMMARY>() as u32,
                ..Default::default()
            };
            let _ = unsafe { windows::Win32::System::Memory::HeapSummary(heap, 0, &mut sum) };
            if sum.cbCommitted > 200_000 {
                write(&format!(
                    "HEAP {i}: {:.1} MB in use of {:.1} taken",
                    sum.cbAllocated as f64 / 1_048_576.0,
                    sum.cbCommitted as f64 / 1_048_576.0
                ));
            }
        }
        for &heap in heaps.iter().take(count) {
            unsafe { HeapCompact(heap, HEAP_FLAGS(0)) };
        }
        let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
        write(&format!(
            "MEMORY {:.1} MB private, {:.1} in {blocks} blocks in use, {:.1} free but kept, \
             {:.1} private after tidying",
            mb(before),
            mb(busy),
            mb(free),
            mb(private())
        ));
        let mut most: Vec<_> = sizes.into_iter().collect();
        most.sort_by_key(|&(size, count)| std::cmp::Reverse(u64::from(size) * u64::from(count)));
        for (size, count) in most.into_iter().take(24) {
            let all = mb(u64::from(size) * u64::from(count));
            write(&format!("{all:9.2} MB in {count:6} blocks of {size}"));
        }
    }

    /// The memory only this process has, in bytes.
    fn private() -> u64 {
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut now = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&now) as u32;
        let _ =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut now).cast(), size) };
        now.PrivateUsage as u64
    }

    pub fn write(line: &str) {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/target/trace.log");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{line}");
        }
    }

    /// Times from here to where it's dropped.
    pub struct Span(String, Instant, u64);

    impl Span {
        pub fn new(name: impl Into<String>) -> Self {
            Self(name.into(), Instant::now(), private())
        }
    }

    impl Drop for Span {
        fn drop(&mut self) {
            let ms = self.1.elapsed().as_secs_f64() * 1000.0;
            let grew = private().saturating_sub(self.2) as f64 / 1_048_576.0;
            if grew >= 0.2 {
                write(&format!("GREW {grew:.1} MB in {}", self.0));
            }
            add(&self.0, ms);
            if ms >= LONG_MS {
                write(&format!("{ms:7.1} ms  {}", self.0));
            }
        }
    }

    /// Notes one frame of an animation, `since` seconds after the last.
    pub fn frame(since: f32) {
        FRAMES.with_borrow_mut(|frames| frames.push(f64::from(since) * 1000.0));
    }

    /// The animation ended: how evenly its frames came.
    pub fn frames_done() {
        let mut frames = FRAMES.take();
        if frames.len() < 5 {
            return;
        }
        frames.remove(0);
        let count = frames.len();
        let late = frames.iter().filter(|ms| **ms > 25.0).count();
        let sum: f64 = frames.iter().sum();
        let most = frames.iter().copied().fold(0.0, f64::max);
        write(&format!(
            "FRAMES {count}, {:.1} ms apart, worst {most:.0} ms, {late} late",
            sum / count as f64
        ));
    }
}

#[cfg(not(feature = "trace"))]
mod off {
    pub struct Span;

    impl Span {
        #[inline(always)]
        pub fn new(_: &str) -> Self {
            Self
        }
    }

    #[inline(always)]
    pub fn frame(_: f32) {}

    #[inline(always)]
    pub fn frames_done() {}
}

#[cfg(not(feature = "trace"))]
pub use off::*;
#[cfg(feature = "trace")]
pub use on::*;
