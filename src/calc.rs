//! Sums typed into Spotlight, worked out as they're typed: "12*3", "1,250 + 300" or
//! "15% of 80".

/// Works out `text` if it's a sum, as "12*3" or "(1+2)^3 / 4": the answer, formatted.
pub fn calculate(text: &str) -> Option<String> {
    let text: String = text
        .to_lowercase()
        .replace(" of ", "*")
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '×' | 'x' => '*',
            '÷' => '/',
            // The minus and the dash that text copied from elsewhere has.
            '−' | '–' => '-',
            c => c,
        })
        .collect();
    // "2+2=" asks for the same.
    let text = text.trim_matches('=');
    // A plain number isn't a sum, with a sign before it or without, as in "+49 170 123", and
    // neither is anything with no number in it.
    let unsigned = text.trim_start_matches(['+', '-']);
    if !text.chars().any(|c| c.is_ascii_digit()) || !unsigned.chars().any(|c| "+-*/^%(".contains(c))
    {
        return None;
    }
    let mut parser = Sum {
        chars: text.chars().collect(),
        at: 0,
        depth: 0,
    };
    let value = parser.expression()?;
    if parser.at != parser.chars.len() || !value.is_finite() {
        return None;
    }
    // What adding and taking away leaves far behind the point is only rounding.
    let exact = !unsigned.contains(['+', '-']);
    Some(format_number(value, exact))
}

/// `value` with ten figures after the point, or as many as it takes to say how much a tiny one
/// is if it's `exact`: "0.000001*0.00002" isn't 0.
fn format_number(value: f64, exact: bool) -> String {
    if value == value.trunc() && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let tiny = exact && value.abs() < 1e-4;
    let figures = match tiny {
        true => (5.0 - value.abs().log10().floor()).min(20.0) as usize,
        false => 10,
    };
    let text = format!("{value:.figures$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

/// Reads `text` as a number. Commas part the thousands, as in "1,250.50"; one that can't is a
/// decimal comma, as in "3,5".
pub fn read_number(text: &str) -> Option<f64> {
    let (whole, rest) = text.split_once('.').unwrap_or((text, ""));
    let mut groups = whole.split(',');
    let first = groups.next().is_some_and(|g| (1..=3).contains(&g.len()));
    if first && !rest.contains(',') && groups.all(|g| g.len() == 3) {
        return text.replace(',', "").parse().ok();
    }
    text.replacen(',', ".", 1).parse().ok()
}

struct Sum {
    chars: Vec<char>,
    at: usize,
    /// How many brackets, signs and powers are open, which each go a level deeper.
    depth: usize,
}

/// The deepest a sum may nest: far past anything typed by hand, and short of what would
/// overflow the stack.
const MOST_DEPTH: usize = 100;

impl Sum {
    /// Runs `inner` one level deeper, unless the sum is nested too far to read.
    fn nested(&mut self, inner: impl FnOnce(&mut Self) -> Option<f64>) -> Option<f64> {
        if self.depth >= MOST_DEPTH {
            return None;
        }
        self.depth += 1;
        let value = inner(self);
        self.depth -= 1;
        value
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.at += 1;
        }
        found
    }

    fn expression(&mut self) -> Option<f64> {
        let mut value = self.term()?.0;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                return Some(value);
            };
            // "100 + 10%" adds a tenth of what's there, as on a calculator.
            let (more, percentage) = self.term()?;
            value += sign * if percentage { value * more } else { more };
        }
    }

    /// A product, and whether it is nothing but a percentage, as "10%".
    fn term(&mut self) -> Option<(f64, bool)> {
        let mut value = self.power()?;
        let mut percentage = false;
        loop {
            if self.eat('*') {
                value *= self.power()?;
            } else if self.eat('/') {
                value /= self.power()?;
            } else if self.eat('%') {
                // "50%" alone is a percentage; "7 % 3" a remainder.
                match self.peek() {
                    Some(c) if c.is_ascii_digit() || c == '(' || c == '.' => {
                        value %= self.power()?
                    }
                    _ => {
                        value /= 100.0;
                        percentage = true;
                        continue;
                    }
                }
            } else {
                return Some((value, percentage));
            }
            percentage = false;
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat('^') {
            // Right to left: 2^3^2 is 2^9.
            return Some(base.powf(self.nested(Self::power)?));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.nested(Self::unary)?);
        }
        if self.eat('+') {
            return self.nested(Self::unary);
        }
        self.atom()
    }

    fn atom(&mut self) -> Option<f64> {
        if self.eat('(') {
            let value = self.nested(Self::expression)?;
            // A sum still being typed may not have closed its brackets yet.
            self.eat(')');
            return Some(value);
        }
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',')
        {
            self.at += 1;
        }
        let number: String = self.chars[start..self.at].iter().collect();
        read_number(&number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sum_nested_too_deep_is_not_a_sum() {
        for opener in ["(", "-", "+"] {
            let sum = format!("{}1+2", opener.repeat(5000));
            assert_eq!(calculate(&sum), None, "{opener}");
        }
        assert_eq!(calculate(&format!("1{}", "^2".repeat(5000))), None);
    }

    #[test]
    fn a_sum_nested_by_hand_still_works() {
        assert_eq!(calculate("((1+2)*(3+4))").as_deref(), Some("21"));
        assert_eq!(calculate("2^3^2").as_deref(), Some("512"));
        assert_eq!(calculate("-(-3)+1").as_deref(), Some("4"));
    }

    #[test]
    fn commas_part_the_thousands() {
        assert_eq!(calculate("1,000*2").as_deref(), Some("2000"));
        assert_eq!(calculate("1,250+300").as_deref(), Some("1550"));
        assert_eq!(calculate("1,250,000.5 * 2").as_deref(), Some("2500001"));
        assert_eq!(calculate("1250*2").as_deref(), Some("2500"));
        assert_eq!(calculate("1250.5*2").as_deref(), Some("2501"));
        assert_eq!(calculate(".5*2").as_deref(), Some("1"));
        // One that can't part thousands is a decimal comma.
        assert_eq!(calculate("3,5*2").as_deref(), Some("7"));
        assert_eq!(calculate("1,5,2+1"), None);
        assert_eq!(calculate("1,000"), None);
    }

    #[test]
    fn a_number_with_only_a_sign_is_no_sum_and_an_equals_sign_changes_nothing() {
        for query in ["-5", "+1", "+49 170 1234567", "--3", "=", "=5", "5="] {
            assert_eq!(calculate(query), None, "{query}");
        }
        assert_eq!(calculate("2+2=").as_deref(), Some("4"));
        assert_eq!(calculate("=2*3").as_deref(), Some("6"));
        assert_eq!(calculate("-5+2").as_deref(), Some("-3"));
        assert_eq!(calculate("-5%").as_deref(), Some("-0.05"));
        // As a web page or a letter writes them.
        assert_eq!(calculate("5 − 2 – 1").as_deref(), Some("2"));
        assert_eq!(calculate("6 × 4 ÷ 3").as_deref(), Some("8"));
    }

    #[test]
    fn a_tiny_answer_isnt_nothing_but_whats_left_by_rounding_is() {
        assert_eq!(
            calculate("0.000001*0.00002").as_deref(),
            Some("0.00000000002")
        );
        assert_eq!(calculate("1/3000000").as_deref(), Some("0.000000333333"));
        assert_eq!(calculate("0.0025*0.01").as_deref(), Some("0.000025"));
        assert_eq!(calculate("0.1+0.2").as_deref(), Some("0.3"));
        assert_eq!(calculate("0.1+0.2-0.3").as_deref(), Some("0"));
        assert_eq!(calculate("0.3-0.2-0.1").as_deref(), Some("0"));
        assert_eq!(calculate("1.1*1.1").as_deref(), Some("1.21"));
    }

    #[test]
    fn whats_half_typed_or_wrong_is_no_sum() {
        for query in [
            "5*", "(", "()", "5//2", "1.2.3+1", "15% of", "2**3", "5 5+", "7-zip", "c++", "3x",
            "sqrt(9)", "(1+2))", "1/0", "0/0", "9^9999",
        ] {
            assert_eq!(calculate(query), None, "{query}");
        }
    }

    #[test]
    fn a_percentage_is_of_what_it_is_added_to() {
        assert_eq!(calculate("100+10%").as_deref(), Some("110"));
        assert_eq!(calculate("200 - 15%").as_deref(), Some("170"));
        assert_eq!(calculate("15% of 80").as_deref(), Some("12"));
        assert_eq!(calculate("15% Of 80 + 1").as_deref(), Some("13"));
        // Not when it's a factor of something else.
        assert_eq!(calculate("1 + 10%*20").as_deref(), Some("3"));
        assert_eq!(calculate("1 + 20*10%").as_deref(), Some("3"));
    }

    #[test]
    fn sums_are_worked_out() {
        assert_eq!(calculate("12*3").as_deref(), Some("36"));
        assert_eq!(calculate("(1+2)^2 / 4").as_deref(), Some("2.25"));
        assert_eq!(calculate("2^3^2").as_deref(), Some("512"));
        assert_eq!(calculate("-4 + 10").as_deref(), Some("6"));
        assert_eq!(calculate("50%").as_deref(), Some("0.5"));
        assert_eq!(calculate("7 % 3").as_deref(), Some("1"));
        assert_eq!(calculate("3 x 4").as_deref(), Some("12"));
        assert_eq!(calculate("1/3").as_deref(), Some("0.3333333333"));
        assert_eq!(calculate("(2+3"), Some("5".into()));
        assert_eq!(calculate("42"), None);
        assert_eq!(calculate("steam"), None);
        assert_eq!(calculate("1/0"), None);
        assert_eq!(calculate("2+"), None);
    }
}
