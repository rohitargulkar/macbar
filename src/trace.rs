//! A stopwatch for finding what holds the Dock up, only in a build with `--features trace`:
//! whatever keeps its thread for longer than `LONG_MS` is written to `target/trace.log`, and
//! every half minute what each kind of work has taken in all, the most first.
//! Any other build has none of it.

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
    pub struct Span(String, Instant);

    impl Span {
        pub fn new(name: impl Into<String>) -> Self {
            Self(name.into(), Instant::now())
        }
    }

    impl Drop for Span {
        fn drop(&mut self) {
            let ms = self.1.elapsed().as_secs_f64() * 1000.0;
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
