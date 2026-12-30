//! The day's exchange rates, for money in Spotlight. They're the European Central Bank's, which
//! it puts on the web once every working day for anyone to read. Asked for only when somebody
//! types a sum of money, and at most once a day; nothing about anyone is sent along. Kept in
//! `%APPDATA%\Macbar\rates.txt`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";
/// How long the rates stand, and how long until they're asked for again after that failed.
const FRESH: u64 = 24 * 60 * 60;
const AGAIN: Duration = Duration::from_secs(5 * 60);

/// The currencies the bank gives rates for, besides the euro they're all counted in.
const KNOWN: [&str; 29] = [
    "USD", "JPY", "CZK", "DKK", "GBP", "HUF", "PLN", "RON", "SEK", "CHF", "ISK", "NOK", "TRY",
    "AUD", "BRL", "CAD", "CNY", "HKD", "IDR", "ILS", "INR", "KRW", "MXN", "MYR", "NZD", "PHP",
    "SGD", "THB", "ZAR",
];

/// Whether `code` is a currency there are rates for.
pub fn knows(code: &str) -> bool {
    code == "EUR" || KNOWN.contains(&code)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rates {
    /// The day they're of, as "2026-12-29".
    pub date: String,
    /// When they were fetched, in seconds since 1970.
    fetched: u64,
    /// How much of each currency a euro is.
    each: HashMap<String, f64>,
}

impl Rates {
    /// How much of `code` a euro is.
    pub fn of(&self, code: &str) -> Option<f64> {
        if code == "EUR" {
            return Some(1.0);
        }
        self.each.get(code).copied()
    }

    /// The day they're of, as "Dec 29".
    pub fn day(&self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let mut parts = self.date.split('-').skip(1).map(str::parse::<usize>);
        match (parts.next(), parts.next()) {
            (Some(Ok(month @ 1..=12)), Some(Ok(day))) => format!("{} {day}", MONTHS[month - 1]),
            _ => self.date.clone(),
        }
    }

    /// Reads the file they're kept in.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rates = Self {
            date: String::new(),
            fetched: 0,
            each: HashMap::new(),
        };
        for line in text.lines() {
            let Some((name, value)) = line.split_once(' ') else {
                continue;
            };
            match name {
                "date" => rates.date = value.to_owned(),
                "fetched" => rates.fetched = value.parse().ok()?,
                code => rates.add(code, value),
            }
        }
        (!rates.each.is_empty()).then_some(rates)
    }

    fn add(&mut self, code: &str, value: &str) {
        let value = value
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && *v > 0.0);
        if let Some(value) = value.filter(|_| KNOWN.contains(&code)) {
            self.each.insert(code.to_owned(), value);
        }
    }

    /// Reads the bank's own file.
    fn from_bank(xml: &str, fetched: u64) -> Option<Self> {
        // `name='value'`, with either kind of quotes.
        let value = |part: &str, name: &str| {
            let rest = part.split_once(&format!("{name}="))?.1;
            let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            Some(rest[1..].split_once(quote)?.0.to_owned())
        };
        let mut rates = Self {
            date: String::new(),
            fetched,
            each: HashMap::new(),
        };
        for part in xml.split("<Cube").skip(1) {
            if let Some(date) = value(part, "time") {
                rates.date = date;
            }
            if let (Some(code), Some(rate)) = (value(part, "currency"), value(part, "rate")) {
                rates.add(&code, &rate);
            }
        }
        (!rates.each.is_empty() && !rates.date.is_empty()).then_some(rates)
    }

    fn to_text(&self) -> String {
        let mut codes: Vec<_> = self.each.iter().collect();
        codes.sort_by(|a, b| a.0.cmp(b.0));
        let mut text = format!("date {}\nfetched {}\n", self.date, self.fetched);
        for (code, rate) in codes {
            text += &format!("{code} {rate}\n");
        }
        text
    }
}

static HERE: Mutex<Option<Rates>> = Mutex::new(None);
static ASKING: AtomicBool = AtomicBool::new(false);
static FAILED: Mutex<Option<Instant>> = Mutex::new(None);

fn path() -> Option<PathBuf> {
    Some(crate::settings::path()?.with_file_name("rates.txt"))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// The rates there are, however old.
pub fn kept() -> Option<Rates> {
    let mut here = HERE.lock().unwrap_or_else(|e| e.into_inner());
    if here.is_none()
        && let Some(path) = path()
        && let crate::files::Read::Text(text) = crate::files::read(&path)
    {
        *here = Rates::parse(&text);
    }
    here.clone()
}

/// Whether `rates`, those kept, are to be asked for again at `now`. A clock that was ahead when
/// they came doesn't keep them for longer.
fn old(rates: &Rates, now: u64) -> bool {
    now.checked_sub(rates.fetched)
        .is_none_or(|age| age >= FRESH)
}

/// Asks the bank for the day's rates if those kept are older than a day, on a thread of its
/// own, and calls `done` there once they've come. Returns whether they're on their way.
pub fn renew(done: impl Fn() + Send + 'static) -> bool {
    if kept().is_some_and(|rates| !old(&rates, now())) {
        return false;
    }
    let failed = *FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if failed.is_some_and(|at| at.elapsed() < AGAIN) {
        return false;
    }
    if ASKING.swap(true, Ordering::AcqRel) {
        return true;
    }
    std::thread::spawn(move || {
        let bytes = crate::update::fetch(URL);
        let rates = bytes.and_then(|bytes| {
            let xml = String::from_utf8_lossy(&bytes);
            Rates::from_bank(&xml, now())
        });
        let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        *failed = rates.is_none().then(Instant::now);
        drop(failed);
        if let Some(rates) = rates {
            if let Some(path) = path() {
                let _ = crate::files::write(&path, &rates.to_text());
            }
            *HERE.lock().unwrap_or_else(|e| e.into_inner()) = Some(rates);
        }
        ASKING.store(false, Ordering::Release);
        done();
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banks_file_is_read_and_kept() {
        let xml = "<gesmes:Envelope><Cube><Cube time='2026-12-29'>\
                   <Cube currency='USD' rate='1.1762'/><Cube currency=\"JPY\" rate=\"183.05\"/>\
                   <Cube currency='XXX' rate='2'/><Cube currency='GBP' rate='-1'/>\
                   <Cube currency='INR' rate='x'/></Cube></Cube></gesmes:Envelope>";
        let rates = Rates::from_bank(xml, 1_800_000_000).unwrap();
        assert_eq!(rates.date, "2026-12-29");
        assert_eq!(
            (rates.of("USD"), rates.of("JPY")),
            (Some(1.1762), Some(183.05))
        );
        assert_eq!(rates.of("EUR"), Some(1.0));
        // What it doesn't know, or that makes no sense, isn't there.
        assert_eq!(
            (rates.of("XXX"), rates.of("GBP"), rates.of("INR")),
            (None, None, None)
        );
        assert_eq!(Rates::parse(&rates.to_text()), Some(rates));
    }

    #[test]
    fn the_rates_are_asked_for_once_a_day_at_most() {
        let day = 24 * 60 * 60;
        let rates = Rates::parse("date 2026-12-29\nfetched 1800000000\nUSD 1.1762\n").unwrap();
        for (now, again) in [
            (1_800_000_000, false),
            (1_800_000_000 + day - 1, false),
            (1_800_000_000 + day, true),
            // The clock was a year ahead when they came.
            (1_800_000_000 - 365 * day, true),
        ] {
            assert_eq!(old(&rates, now), again, "{now}");
        }
    }

    #[test]
    fn a_page_that_isnt_the_banks_file_gives_nothing() {
        for text in [
            "",
            "<html>Sorry</html>",
            "<Cube time='2026-12-29'>",
            "<Cube currency=",
        ] {
            assert_eq!(Rates::from_bank(text, 1), None, "{text}");
        }
        assert_eq!(Rates::parse("date 2026-12-29\n"), None);
        assert_eq!(Rates::parse("not a file of ours"), None);
    }
}
