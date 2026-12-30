//! Conversions typed into Spotlight: "5 miles in km", "70 f to c" or "20 usd in eur". Units by
//! a table, money by the day's rates (see `rates`). Without saying into what, a unit goes into
//! the one people would want: "5 miles" is told in kilometres. Two units can stand together, as
//! in "5'11" or "2 lb 4 oz".

use crate::rates::Rates;

/// What a unit measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Length,
    Weight,
    Volume,
    Area,
    Speed,
    Time,
    Data,
    Heat,
    Energy,
    Pressure,
}

struct Unit {
    /// As it's written in an answer.
    sign: &'static str,
    of: Of,
    /// How many of its kind's basic unit it is; for heat see `in_kelvin`.
    size: f64,
    names: &'static [&'static str],
    /// The sign of the unit it's told in when none is asked for.
    into: &'static str,
}

const fn unit(
    sign: &'static str,
    of: Of,
    size: f64,
    names: &'static [&'static str],
    into: &'static str,
) -> Unit {
    Unit {
        sign,
        of,
        size,
        names,
        into,
    }
}

#[rustfmt::skip]
const UNITS: &[Unit] = &[
    unit("mm", Of::Length, 0.001, &["mm", "millimeter", "millimetre"], "in"),
    unit("cm", Of::Length, 0.01, &["cm", "centimeter", "centimetre"], "in"),
    unit("m", Of::Length, 1.0, &["m", "meter", "metre"], "ft"),
    unit("km", Of::Length, 1000.0, &["km", "kilometer", "kilometre"], "mi"),
    unit("in", Of::Length, 0.0254, &["in", "inch", "inches", "\""], "cm"),
    unit("ft", Of::Length, 0.3048, &["ft", "foot", "feet", "'"], "m"),
    unit("yd", Of::Length, 0.9144, &["yd", "yard"], "m"),
    unit("mi", Of::Length, 1609.344, &["mi", "mile"], "km"),
    unit("mg", Of::Weight, 1e-6, &["mg", "milligram"], "g"),
    unit("g", Of::Weight, 0.001, &["g", "gram", "gramme"], "oz"),
    unit("kg", Of::Weight, 1.0, &["kg", "kilo", "kilogram"], "lb"),
    unit("t", Of::Weight, 1000.0, &["t", "tonne"], "lb"),
    unit("oz", Of::Weight, 0.028349523125, &["oz", "ounce"], "g"),
    unit("lb", Of::Weight, 0.45359237, &["lb", "lbs", "pound"], "kg"),
    unit("st", Of::Weight, 6.35029318, &["st", "stone"], "kg"),
    unit("ml", Of::Volume, 0.001, &["ml", "milliliter", "millilitre"], "fl oz"),
    unit("l", Of::Volume, 1.0, &["l", "liter", "litre"], "gal"),
    unit("tsp", Of::Volume, 0.00492892159375, &["tsp", "teaspoon"], "ml"),
    unit("tbsp", Of::Volume, 0.01478676478125, &["tbsp", "tablespoon"], "ml"),
    unit("fl oz", Of::Volume, 0.0295735295625, &["floz", "fluidounce"], "ml"),
    unit("cups", Of::Volume, 0.2365882365, &["cup"], "ml"),
    unit("pt", Of::Volume, 0.473176473, &["pt", "pint"], "ml"),
    unit("qt", Of::Volume, 0.946352946, &["qt", "quart"], "l"),
    unit("gal", Of::Volume, 3.785411784, &["gal", "gallon"], "l"),
    unit("m²", Of::Area, 1.0, &["m2", "m²", "sqm", "squaremeter", "squaremetre"], "ft²"),
    unit("ft²", Of::Area, 0.09290304, &["ft2", "ft²", "sqft", "squarefoot", "squarefeet"], "m²"),
    unit("km²", Of::Area, 1e6, &["km2", "km²", "sqkm"], "mi²"),
    unit("mi²", Of::Area, 2589988.110336, &["mi2", "mi²", "sqmi", "squaremile"], "km²"),
    unit("acres", Of::Area, 4046.8564224, &["acre"], "ha"),
    unit("ha", Of::Area, 10000.0, &["ha", "hectare"], "acres"),
    unit("m/s", Of::Speed, 1.0, &["m/s", "mps"], "km/h"),
    unit("km/h", Of::Speed, 1.0 / 3.6, &["km/h", "kmh", "kph"], "mph"),
    unit("mph", Of::Speed, 0.44704, &["mph", "mi/h"], "km/h"),
    unit("kn", Of::Speed, 1852.0 / 3600.0, &["kn", "knot"], "km/h"),
    unit("ms", Of::Time, 0.001, &["ms", "millisecond"], "s"),
    unit("s", Of::Time, 1.0, &["s", "sec", "second"], "min"),
    unit("min", Of::Time, 60.0, &["min", "minute"], "h"),
    unit("h", Of::Time, 3600.0, &["h", "hr", "hour"], "min"),
    unit("days", Of::Time, 86400.0, &["day"], "h"),
    unit("weeks", Of::Time, 604800.0, &["week"], "days"),
    unit("years", Of::Time, 31557600.0, &["year", "yr"], "days"),
    unit("B", Of::Data, 1.0, &["b", "byte"], "KB"),
    unit("KB", Of::Data, 1e3, &["kb", "kilobyte"], "MB"),
    unit("MB", Of::Data, 1e6, &["mb", "megabyte"], "GB"),
    unit("GB", Of::Data, 1e9, &["gb", "gigabyte"], "MB"),
    unit("TB", Of::Data, 1e12, &["tb", "terabyte"], "GB"),
    unit("KiB", Of::Data, 1024.0, &["kib"], "KB"),
    unit("MiB", Of::Data, 1048576.0, &["mib"], "MB"),
    unit("GiB", Of::Data, 1073741824.0, &["gib"], "GB"),
    unit("°C", Of::Heat, 0.0, &["c", "°c", "celsius", "degc"], "°F"),
    unit("°F", Of::Heat, 0.0, &["f", "°f", "fahrenheit", "degf"], "°C"),
    unit("K", Of::Heat, 0.0, &["k", "kelvin"], "°C"),
    unit("J", Of::Energy, 1.0, &["j", "joule"], "kcal"),
    unit("kJ", Of::Energy, 1000.0, &["kj", "kilojoule"], "kcal"),
    unit("kcal", Of::Energy, 4184.0, &["kcal", "cal", "calorie"], "kJ"),
    unit("kWh", Of::Energy, 3.6e6, &["kwh"], "kJ"),
    unit("bar", Of::Pressure, 1e5, &["bar"], "psi"),
    unit("psi", Of::Pressure, 6894.757293168, &["psi"], "bar"),
    unit("atm", Of::Pressure, 101325.0, &["atm"], "bar"),
];

fn by_name(name: &str) -> Option<&'static Unit> {
    let named = |name: &str| UNITS.iter().find(|unit| unit.names.contains(&name));
    let degrees = || {
        let scale = name.strip_prefix("degree")?;
        named(scale.strip_prefix('s').unwrap_or(scale)).filter(|unit| unit.of == Of::Heat)
    };
    named(name)
        .or_else(|| named(name.strip_suffix('s')?))
        .or_else(degrees)
}

fn by_sign(sign: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|unit| unit.sign == sign)
}

fn in_kelvin(value: f64, sign: &str) -> f64 {
    match sign {
        "°C" => value + 273.15,
        "°F" => (value - 32.0) / 1.8 + 273.15,
        _ => value,
    }
}

/// An amount in two units, the smaller one after the larger, as in "5'11" or "1 h 30 min".
struct Mixed {
    /// How many of its kind's basic unit it is.
    size: f64,
    /// As it's written in an answer.
    said: String,
    larger: &'static Unit,
}

/// Reads what stands after the `first` number of such an amount: "'11", "ft11in" or "h30min".
fn mixed(first: f64, rest: &str) -> Option<Mixed> {
    let (larger, rest) = rest.split_at(rest.find(|c: char| c.is_ascii_digit())?);
    let larger = by_name(larger.strip_suffix("and").unwrap_or(larger))?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let second: f64 = rest[..end].parse().ok()?;
    let smaller = match (&rest[end..], larger.sign) {
        // Nobody says the inches of "5'11", or the minutes of "1h30".
        ("" | "''", "ft") => by_sign("in")?,
        ("", "h") => by_sign("min")?,
        (name, _) => by_name(name)?,
    };
    let more = second * smaller.size;
    // Fewer than make one of the larger: "5 ft 11 lb" and "1 h 90 min" are something else.
    (first >= 0.0 && larger.of == smaller.of && larger.of != Of::Heat && more < larger.size).then(
        || Mixed {
            size: first * larger.size + more,
            said: format!(
                "{} {} {} {}",
                rounded(first, 9),
                larger.sign,
                rounded(second, 9),
                smaller.sign
            ),
            larger,
        },
    )
}

fn from_kelvin(value: f64, sign: &str) -> f64 {
    match sign {
        "°C" => value - 273.15,
        "°F" => (value - 273.15) * 1.8 + 32.0,
        _ => value,
    }
}

/// What a query asks to be converted.
#[derive(Debug, PartialEq)]
struct Asked {
    amount: f64,
    from: String,
    into: Option<String>,
}

/// Reads "5 miles in km", "5mi to km", "$20 in eur" or "5 miles". None if it isn't of that form.
fn asked(query: &str) -> Option<Asked> {
    let query = query.trim().to_lowercase();
    // The marks for feet and inches as they're written on paper and on the web.
    let query = query.replace(['’', '′'], "'").replace(['”', '″'], "\"");
    // A sign for money stands before the number.
    let (before, query) = match query.chars().next()? {
        sign if money_sign(sign).is_some() => (money_sign(sign), &query[sign.len_utf8()..]),
        _ => (None, query.as_str()),
    };
    let query = query.trim_start();
    let digits = query
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',')))
        .unwrap_or(query.len());
    // A number below nothing is only for heat, which is checked with the unit.
    let (minus, digits) = match query.strip_prefix('-') {
        Some(rest) => (
            true,
            1 + rest
                .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',')))
                .unwrap_or(rest.len()),
        ),
        None => (false, digits),
    };
    let amount = crate::calc::read_number(&query[usize::from(minus)..digits])?;
    let rest = query[digits..].trim();
    let (from, into) = [" in ", " to ", " as ", " into ", "=", "→"]
        .iter()
        // From the end, as an inch is an "in" too: "5 in in cm".
        .filter_map(|by| rest.rsplit_once(by))
        .next()
        .map_or((rest, None), |(from, into)| (from, Some(into)));
    // "$20 in eur" has nothing between the number and "in".
    let (from, into) = match (
        before,
        rest.strip_prefix("in ").or(rest.strip_prefix("to ")),
    ) {
        (Some(money), Some(into)) => (money.to_owned(), Some(into)),
        (Some(money), None) if rest.is_empty() => (money.to_owned(), None),
        (Some(_), None) => return None,
        (None, _) => (without_spaces(from), into),
    };
    if from.is_empty() || into.is_some_and(|into| into.trim().is_empty()) {
        return None;
    }
    Some(Asked {
        amount: if minus { -amount } else { amount },
        from,
        into: into.map(without_spaces),
    })
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

fn money_sign(sign: char) -> Option<&'static str> {
    Some(match sign {
        '$' => "usd",
        '€' => "eur",
        '£' => "gbp",
        '¥' => "jpy",
        '₹' => "inr",
        _ => return None,
    })
}

/// The currency people mean by `name`, as its three letters.
fn currency(name: &str) -> Option<String> {
    let known = match name {
        "$" | "dollar" | "dollars" | "buck" | "bucks" => "usd",
        "€" | "euro" | "euros" => "eur",
        "£" | "quid" | "pound" | "pounds" => "gbp",
        "¥" | "yen" => "jpy",
        "₹" | "rupee" | "rupees" => "inr",
        "franc" | "francs" => "chf",
        "peso" | "pesos" => "mxn",
        "yuan" | "rmb" => "cny",
        name if name.len() == 3 && name.chars().all(|c| c.is_ascii_alphabetic()) => name,
        _ => return None,
    };
    Some(known.to_uppercase())
}

/// What a query comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The amount in the other unit, as it's shown and copied, and how it came to that.
    Is(String, String),
    /// It's about money, and the day's rates aren't here yet.
    NeedsRates,
}

/// Works out `query` if it's a conversion. `rates` are those there are.
pub fn convert(query: &str, rates: Option<&Rates>) -> Option<Answer> {
    let asked = asked(query)?;
    let into = asked.into.as_deref().map(by_name);
    // "5 ft 2 in cm" isn't about square feet, though "ft2" is.
    let fits = |unit: &&Unit| into.flatten().is_none_or(|into| into.of == unit.of);
    if by_name(&asked.from).filter(fits).is_none()
        && let Some(amount) = mixed(asked.amount, &asked.from)
    {
        let into = match (into, amount.larger.sign) {
            (Some(into), _) => into?,
            // How tall somebody is.
            (None, "ft") => by_sign("cm")?,
            (None, _) => by_sign(amount.larger.into)?,
        };
        let is = rounded(amount.size / into.size, 6);
        return (into.of == amount.larger.of)
            .then(|| Answer::Is(format!("{is} {}", into.sign), amount.said));
    }
    // A pound is a weight, unless it's to be dollars.
    let money = asked.into.as_deref().and_then(currency);
    let money = money.is_some_and(|into| crate::rates::knows(&into)) && matches!(into, Some(None));
    if let Some(from) = by_name(&asked.from).filter(|_| !money) {
        let into = match into {
            Some(into) => into?,
            // One letter alone means too many things, but for "70 f" and "20 c".
            None if asked.from.chars().count() < 2 && !matches!(from.sign, "°C" | "°F") => {
                return None;
            }
            None => by_sign(from.into)?,
        };
        if from.of != into.of || asked.amount < 0.0 && from.of != Of::Heat {
            return None;
        }
        let amount = rounded(asked.amount, 9);
        let sign = from.sign;
        let (value, how) = if from.of == Of::Heat {
            let value = from_kelvin(in_kelvin(asked.amount, sign), into.sign);
            ((value * 100.0).round() / 100.0, format!("{amount} {sign}"))
        } else {
            let each = from.size / into.size;
            let how = format!("{amount} {sign} × {}", rounded(each, 7));
            (asked.amount * each, how)
        };
        let is = format!("{} {}", rounded(value, 6), into.sign);
        return Some(Answer::Is(is, how));
    }
    let from = currency(&asked.from)?;
    let into = match &asked.into {
        Some(into) => currency(into)?,
        None if from == "USD" => "EUR".to_owned(),
        None => "USD".to_owned(),
    };
    if asked.amount < 0.0 || !crate::rates::knows(&from) || !crate::rates::knows(&into) {
        return None;
    }
    let Some(rates) = rates else {
        return Some(Answer::NeedsRates);
    };
    let value = asked.amount * rates.of(&into)? / rates.of(&from)?;
    let how = format!("European Central Bank, {}", rates.day());
    // One yen isn't "0.01 USD".
    let value = match value {
        value if value > 0.0 && value < 0.1 => rounded(value, 3),
        value => format!("{value:.2}"),
    };
    Some(Answer::Is(format!("{value} {into}"), how))
}

/// `value` with `count` digits that count, and none after the point that say nothing.
fn rounded(value: f64, count: i32) -> String {
    let size = value.abs();
    let digits = match size {
        0.0 => 0,
        _ => (count - 1 - size.log10().floor() as i32).clamp(0, 12) as usize,
    };
    let text = format!("{value:.digits$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    if text == "-0" { "0" } else { text }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(query: &str) -> Option<String> {
        match convert(query, None)? {
            Answer::Is(text, _) => Some(text),
            Answer::NeedsRates => None,
        }
    }

    #[test]
    fn units_are_converted_however_theyre_said() {
        for (query, answer) in [
            ("5 miles in km", "8.04672 km"),
            ("5mi to km", "8.04672 km"),
            ("5 miles", "8.04672 km"),
            ("1 mile in m", "1609.34 m"),
            ("70 f in c", "21.11 °C"),
            ("-40 f in c", "-40 °C"),
            ("0 c", "32 °F"),
            ("100 °F to °C", "37.78 °C"),
            ("150 lbs in kg", "68.0389 kg"),
            ("5 in in cm", "12.7 cm"),
            ("5 in to cm", "12.7 cm"),
            ("6 feet in cm", "182.88 cm"),
            ("1,500 m in km", "1.5 km"),
            ("2 cups in ml", "473.176 ml"),
            ("60 mph", "96.5606 km/h"),
            ("2 square feet in m2", "0.185806 m²"),
            ("1.5 hours in min", "90 min"),
            ("3 days in hours", "72 h"),
            ("1 tb in gb", "1000 GB"),
            ("30 psi in bar", "2.06843 bar"),
            ("2 inches", "5.08 cm"),
        ] {
            assert_eq!(is(query).as_deref(), Some(answer), "{query}");
        }
    }

    #[test]
    fn two_units_can_stand_together() {
        for (query, answer) in [
            ("5'11 in cm", "180.34 cm"),
            ("5'11\" in cm", "180.34 cm"),
            ("5’11” in cm", "180.34 cm"),
            ("5' 11'' to m", "1.8034 m"),
            ("5'11", "180.34 cm"),
            ("5 ft 11 in in cm", "180.34 cm"),
            ("5 ft 11 in cm", "180.34 cm"),
            ("5 feet and 11.5 inches in cm", "181.61 cm"),
            ("6'0 in cm", "182.88 cm"),
            ("5 ft 2 in cm", "157.48 cm"),
            ("5 ft2 in m2", "0.464515 m²"),
            ("5 ft2", "0.464515 m²"),
            ("2 lb 4 oz in kg", "1.02058 kg"),
            ("2 lb 4 oz", "1.02058 kg"),
            ("1h30", "90 min"),
            ("1 hour 30 minutes in s", "5400 s"),
        ] {
            assert_eq!(is(query).as_deref(), Some(answer), "{query}");
        }
        let how = convert("5'11 in cm", None);
        let said = "5 ft 11 in".to_owned();
        assert_eq!(how, Some(Answer::Is("180.34 cm".to_owned(), said)));
        for query in [
            "5'11 in kg",
            "-5'11 in cm",
            "5'13",
            "5 ft 11 lb",
            "5 in 11 ft",
            "1 h 90 min",
            "20 c 5 f",
            "5'",
            "5'x",
            "3 m 20",
            "5'11 in xyz",
        ] {
            assert_eq!(convert(query, None), None, "{query}");
        }
    }

    #[test]
    fn degrees_can_be_said_and_a_k_alone_is_no_heat() {
        assert_eq!(is("70 degrees f in c").as_deref(), Some("21.11 °C"));
        assert_eq!(is("20 degrees celsius").as_deref(), Some("68 °F"));
        assert_eq!(is("70° f").as_deref(), Some("21.11 °C"));
        assert_eq!(is("300 k in c").as_deref(), Some("26.85 °C"));
        for query in ["4k", "5k", "5 degrees", "5 degrees m"] {
            assert_eq!(convert(query, None), None, "{query}");
        }
    }

    #[test]
    fn it_says_how_it_came_to_the_answer() {
        let how = |query: &str| match convert(query, None) {
            Some(Answer::Is(_, how)) => how,
            other => panic!("{other:?}"),
        };
        assert_eq!(how("5 miles in km"), "5 mi × 1.609344");
        assert_eq!(how("1,500 m in km"), "1500 m × 0.001");
        assert_eq!(how("70 f in c"), "70 °F");
    }

    #[test]
    fn what_isnt_a_conversion_is_left_alone() {
        for query in [
            "",
            "5",
            "5 m",
            "5 g",
            "5 miles in kg",
            "-5 miles in km",
            "5 miles in",
            "miles in km",
            "notes in school",
            "2 chrome",
            "5 to 6",
            "3+4",
            "$20 of gas",
        ] {
            assert_eq!(convert(query, None), None, "{query}");
        }
    }

    #[test]
    fn money_goes_by_the_days_rates_and_says_when_it_has_none() {
        let rates = Rates::parse("date 2026-12-29\nUSD 1.25\nGBP 0.8\nJPY 160\n").unwrap();
        let of = |query: &str| convert(query, Some(&rates));
        let bank = "European Central Bank, Dec 29";
        let answer = |text: &str| Some(Answer::Is(text.to_owned(), bank.to_owned()));
        assert_eq!(of("20 usd in eur"), answer("16.00 EUR"));
        assert_eq!(of("$20 in eur"), answer("16.00 EUR"));
        assert_eq!(of("$20"), answer("16.00 EUR"));
        assert_eq!(of("16 euros"), answer("20.00 USD"));
        assert_eq!(of("8 gbp to jpy"), answer("1600.00 JPY"));
        assert_eq!(of("1,000 yen in dollars"), answer("7.81 USD"));
        assert_eq!(of("1 yen in dollars"), answer("0.00781 USD"));
        assert_eq!(of("0 yen in dollars"), answer("0.00 USD"));
        // Pounds are money beside money, and a weight otherwise.
        assert_eq!(of("8 pounds in euros"), answer("10.00 EUR"));
        assert_eq!(of("12.5 dollars in pounds"), answer("8.00 GBP"));
        assert_eq!(is("2 pounds in kg").as_deref(), Some("0.907185 kg"));
        assert_eq!(is("2 pounds").as_deref(), Some("0.907185 kg"));
        assert_eq!(of("5 pounds in miles"), None);
        assert_eq!(convert("20 usd in eur", None), Some(Answer::NeedsRates));
        // Three letters that aren't money ask for nothing.
        for query in ["5 the in usd", "20 usd in xyz", "3 app"] {
            assert_eq!(convert(query, None), None, "{query}");
        }
    }

    #[test]
    fn every_unit_has_one_to_go_into_and_names_of_its_own() {
        let mut names: Vec<&str> = Vec::new();
        for unit in UNITS {
            let into = by_sign(unit.into).unwrap_or_else(|| panic!("{}", unit.into));
            assert_eq!(into.of, unit.of, "{}", unit.sign);
            assert_ne!(into.sign, unit.sign);
            names.extend(unit.names);
        }
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "two units share a name");
    }
}
