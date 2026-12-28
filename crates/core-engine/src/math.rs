//! Instant math: a small recursive-descent evaluator over `f64`.
//!
//! Percentages follow desk-calculator rules: `200 + 10%` is 220 and
//! `10% of 50` is 5. `%` directly before an operand is modulo (`10 % 3`).

const MAX_DEPTH: usize = 64;
const MAX_LEN: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathError {
    Syntax,
    DivisionByZero,
    NotFinite,
    TooComplex,
}

impl std::fmt::Display for MathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Syntax => "not a valid expression",
            Self::DivisionByZero => "division by zero",
            Self::NotFinite => "result is not a finite number",
            Self::TooComplex => "expression is too complex",
        })
    }
}

impl std::error::Error for MathError {}

/// Evaluate `input` as an expression.
pub fn evaluate(input: &str) -> Result<f64, MathError> {
    parse(input).map(|(value, _)| value)
}

/// Evaluate only when `input` is clearly meant as math: it has to contain an
/// operator or a function call. Plain numbers and ISO dates are left to search.
pub fn evaluate_if_math(input: &str) -> Option<f64> {
    if !input.chars().any(|c| ascii_digit(c).is_some()) && !input.contains('(') {
        return None;
    }
    if looks_like_date(input.trim()) {
        return None;
    }
    match parse(input) {
        Ok((value, operations)) if operations > 0 => Some(value),
        _ => None,
    }
}

/// Format with 12 significant digits so `0.1 + 0.2` reads `0.3`.
pub fn format_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let magnitude = value.abs();
    if !(1e-6..1e15).contains(&magnitude) {
        let text = format!("{value:.11e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        return format!("{}e{exponent}", trim_zeros(mantissa));
    }
    let integer_digits = magnitude.log10().floor() as i32 + 1;
    let decimals = (12 - integer_digits).clamp(0, 17) as usize;
    trim_zeros(&format!("{value:.decimals$}")).to_owned()
}

fn trim_zeros(text: &str) -> &str {
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { text }
}

fn looks_like_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    matches!(parts.as_slice(), [y, m, d]
        if y.len() == 4 && m.len() == 2 && d.len() == 2
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())))
}

/// Western, Arabic-Indic and Extended Arabic-Indic digits.
fn ascii_digit(c: char) -> Option<char> {
    let digit = match c {
        '0'..='9' => return Some(c),
        '\u{0660}'..='\u{0669}' => c as u32 - 0x0660,
        '\u{06F0}'..='\u{06F9}' => c as u32 - 0x06F0,
        _ => return None,
    };
    char::from_digit(digit, 10)
}

fn normalize(c: char) -> char {
    match c {
        '×' | '·' => '*',
        '÷' => '/',
        '−' | '–' => '-',
        '٫' => '.',
        '٬' => ',',
        '٪' => '%',
        _ => ascii_digit(c).unwrap_or_else(|| c.to_ascii_lowercase()),
    }
}

fn parse(input: &str) -> Result<(f64, usize), MathError> {
    if input.len() > MAX_LEN {
        return Err(MathError::TooComplex);
    }
    let mut parser =
        Parser { chars: input.chars().map(normalize).collect(), pos: 0, depth: 0, operations: 0 };
    let value = parser.sum()?;
    parser.skip_spaces();
    if parser.pos != parser.chars.len() {
        return Err(MathError::Syntax);
    }
    if !value.is_finite() {
        return Err(MathError::NotFinite);
    }
    Ok((value, parser.operations))
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    operations: usize,
}

/// A value plus whether it was written as a bare percentage.
struct Term {
    value: f64,
    percent: bool,
}

impl Term {
    fn plain(value: f64) -> Self {
        Self { value, percent: false }
    }
}

impl Parser {
    fn skip_spaces(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_spaces();
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, expected: char) -> bool {
        let found = self.peek() == Some(expected);
        if found {
            self.pos += 1;
        }
        found
    }

    fn eat_word(&mut self, word: &str) -> bool {
        self.skip_spaces();
        let end = self.pos + word.len();
        let matches = self.chars.get(self.pos..end).is_some_and(|s| s.iter().copied().eq(word.chars()))
            && !self.chars.get(end).is_some_and(|c| c.is_alphabetic());
        if matches {
            self.pos = end;
        }
        matches
    }

    fn sum(&mut self) -> Result<f64, MathError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(MathError::TooComplex);
        }
        let mut total = self.product()?.value;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                break;
            };
            self.operations += 1;
            let rhs = self.product()?;
            let amount = if rhs.percent { total * rhs.value } else { rhs.value };
            total += sign * amount;
        }
        self.depth -= 1;
        Ok(total)
    }

    fn product(&mut self) -> Result<Term, MathError> {
        let mut left = self.unary()?;
        loop {
            let value = if self.eat('*') || self.eat_word("of") {
                left.value * self.unary()?.value
            } else if self.eat('/') {
                let divisor = self.unary()?.value;
                if divisor == 0.0 {
                    return Err(MathError::DivisionByZero);
                }
                left.value / divisor
            } else if self.eat('%') || self.eat_word("mod") {
                let divisor = self.unary()?.value;
                if divisor == 0.0 {
                    return Err(MathError::DivisionByZero);
                }
                left.value % divisor
            } else if self.peek().is_some_and(|c| c == '(' || c.is_alphabetic()) {
                // Implicit multiplication: 2(3 + 4), 2pi
                left.value * self.unary()?.value
            } else {
                return Ok(left);
            };
            self.operations += 1;
            left = Term::plain(value);
        }
    }

    fn unary(&mut self) -> Result<Term, MathError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(MathError::TooComplex);
        }
        let result = if self.eat('-') {
            let term = self.unary()?;
            Term { value: -term.value, ..term }
        } else if self.eat('+') {
            self.unary()?
        } else {
            self.power()?
        };
        self.depth -= 1;
        Ok(result)
    }

    fn power(&mut self) -> Result<Term, MathError> {
        let base = self.postfix()?;
        if self.eat('^') {
            self.operations += 1;
            let exponent = self.unary()?.value;
            return Ok(Term::plain(base.value.powf(exponent)));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Result<Term, MathError> {
        let value = self.primary()?;
        if self.peek() == Some('%') && !self.percent_is_modulo() {
            self.pos += 1;
            return Ok(Term { value: value / 100.0, percent: true });
        }
        Ok(Term::plain(value))
    }

    /// `%` is modulo when an operand follows it, but `50% of 80` is a percentage.
    fn percent_is_modulo(&self) -> bool {
        let rest: String = self.chars[self.pos + 1..].iter().collect();
        let rest = rest.trim_start();
        let is_of = rest.strip_prefix("of").is_some_and(|r| !r.starts_with(|c: char| c.is_alphabetic()));
        !is_of && rest.starts_with(|c: char| c.is_ascii_digit() || c.is_alphabetic() || c == '(' || c == '.')
    }

    fn primary(&mut self) -> Result<f64, MathError> {
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let value = self.sum()?;
                if self.eat(')') { Ok(value) } else { Err(MathError::Syntax) }
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.identifier(),
            _ => Err(MathError::Syntax),
        }
    }

    fn number(&mut self) -> Result<f64, MathError> {
        let mut text = String::new();
        while let Some(&c) = self.chars.get(self.pos) {
            if c == ',' {
                // Accept only as a thousands separator: exactly three digits follow.
                let digits = self.chars[self.pos + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                if digits != 3 || text.contains('.') {
                    return Err(MathError::Syntax);
                }
            } else if c.is_ascii_digit() || c == '.' {
                text.push(c);
            } else {
                break;
            }
            self.pos += 1;
        }
        text.parse().map_err(|_| MathError::Syntax)
    }

    fn identifier(&mut self) -> Result<f64, MathError> {
        let start = self.pos;
        while self.chars.get(self.pos).is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        match name.as_str() {
            "pi" => return Ok(std::f64::consts::PI),
            "e" => return Ok(std::f64::consts::E),
            _ => {}
        }
        let function: fn(f64) -> f64 = match name.as_str() {
            "sqrt" => f64::sqrt,
            "abs" => f64::abs,
            "round" => f64::round,
            "floor" => f64::floor,
            "ceil" => f64::ceil,
            "ln" => f64::ln,
            "log" => f64::log10,
            "sin" => f64::sin,
            "cos" => f64::cos,
            "tan" => f64::tan,
            _ => return Err(MathError::Syntax),
        };
        if !self.eat('(') {
            return Err(MathError::Syntax);
        }
        let argument = self.sum()?;
        if !self.eat(')') {
            return Err(MathError::Syntax);
        }
        self.operations += 1;
        Ok(function(argument))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(input: &str) -> String {
        evaluate(input).map_or_else(|e| format!("{e:?}"), format_number)
    }

    #[test]
    fn precedence_and_parentheses() {
        assert_eq!(show("2 + 3 * 4"), "14");
        assert_eq!(show("(2 + 3) * 4"), "20");
        assert_eq!(show("2^3^2"), "512");
        assert_eq!(show("-2^2"), "-4");
        assert_eq!(show("2(3+4)"), "14");
        assert_eq!(show("10 / 4 / 5"), "0.5");
    }

    #[test]
    fn decimals() {
        assert_eq!(show("0.1 + 0.2"), "0.3");
        assert_eq!(show(".5 * 3"), "1.5");
        assert_eq!(show("1,234.5 + 1"), "1235.5");
        assert_eq!(show("1/3"), "0.333333333333");
        assert_eq!(show("1.2.3"), "Syntax");
    }

    #[test]
    fn percentages() {
        assert_eq!(show("200 + 10%"), "220");
        assert_eq!(show("200 - 10%"), "180");
        assert_eq!(show("50% of 80"), "40");
        assert_eq!(show("50% * 80"), "40");
        assert_eq!(show("10 % 3"), "1");
        assert_eq!(show("15%"), "0.15");
    }

    #[test]
    fn functions_and_localized_digits() {
        assert_eq!(show("sqrt(16) + abs(-2)"), "6");
        assert_eq!(show("٣ + ٤٫٥"), "7.5");
        assert_eq!(show("6 × 7 ÷ 2"), "21");
    }

    #[test]
    fn errors() {
        assert_eq!(evaluate("1/0"), Err(MathError::DivisionByZero));
        assert_eq!(evaluate("(1+2"), Err(MathError::Syntax));
        assert_eq!(evaluate(""), Err(MathError::Syntax));
        assert_eq!(evaluate("sqrt(-1)"), Err(MathError::NotFinite));
        assert_eq!(evaluate(&"(".repeat(400)), Err(MathError::TooComplex));
        assert_eq!(evaluate(&"-".repeat(400)), Err(MathError::TooComplex));
    }

    #[test]
    fn only_triggers_on_real_expressions() {
        assert_eq!(evaluate_if_math("2+2"), Some(4.0));
        for not_math in ["report", "2026", "2026-12-27", "file(1).txt", "e", "-5", "c++"] {
            assert_eq!(evaluate_if_math(not_math), None, "{not_math}");
        }
    }

    #[test]
    fn large_and_small_numbers() {
        assert_eq!(show("10^20"), "1e20");
        assert_eq!(show("999999999999 + 1"), "1000000000000");
        assert_eq!(show("1/10^9"), "1e-9");
    }
}
