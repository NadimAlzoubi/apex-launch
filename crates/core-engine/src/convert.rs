//! Conversions such as `10 km to mi`, behind a trait so new kinds can be added.

use std::collections::BTreeMap;

use crate::math;

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub value: f64,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub value: f64,
    pub unit: String,
    /// Extra context for the user, e.g. where a currency rate came from.
    pub note: Option<String>,
}

/// Extension point: implement this and add it with [`Registry::register`].
pub trait Converter: Send + Sync {
    fn convert(&self, request: &Request) -> Option<Conversion>;
}

#[derive(Default)]
pub struct Registry {
    converters: Vec<Box<dyn Converter>>,
}

impl Registry {
    /// Units, plus currency when the config supplies rates.
    pub fn with_defaults(currency: &CurrencyRates) -> Self {
        let mut registry = Self::default();
        registry.register(Box::new(Units));
        if !currency.rates.is_empty() {
            registry.register(Box::new(currency.clone()));
        }
        registry
    }

    pub fn register(&mut self, converter: Box<dyn Converter>) {
        self.converters.push(converter);
    }

    pub fn convert(&self, input: &str) -> Option<(Request, Conversion)> {
        let request = parse_request(input)?;
        let result = self.converters.iter().find_map(|c| c.convert(&request))?;
        result.value.is_finite().then_some((request, result))
    }
}

/// Parse `<number><unit> to|in <unit>`.
pub fn parse_request(input: &str) -> Option<Request> {
    let input = input.trim().to_lowercase();
    let (left, to) = [" to ", " in ", " إلى "].iter().find_map(|sep| input.rsplit_once(sep))?;
    let left = left.trim();
    let unit_start = left.find(|c: char| c.is_alphabetic() || c == '°')?;
    let (number, from) = left.split_at(unit_start);
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.is_empty() {
        return None;
    }
    Some(Request { value: math::evaluate(number).ok()?, from: from.into(), to: to.into() })
}

/// Built-in physical and data units.
pub struct Units;

#[derive(PartialEq, Clone, Copy)]
enum Dimension {
    Length,
    Mass,
    Data,
    Time,
    Speed,
    Volume,
    Area,
}

/// (dimension, factor to the base unit, symbol, aliases)
type Unit = (Dimension, f64, &'static str, &'static [&'static str]);

const UNITS: &[Unit] = &[
    (Dimension::Length, 0.001, "mm", &["millimeter", "millimeters"]),
    (Dimension::Length, 0.01, "cm", &["centimeter", "centimeters"]),
    (Dimension::Length, 1.0, "m", &["meter", "meters", "metre", "metres"]),
    (Dimension::Length, 1000.0, "km", &["kilometer", "kilometers", "kilometre", "kilometres"]),
    (Dimension::Length, 0.0254, "in", &["inch", "inches"]),
    (Dimension::Length, 0.3048, "ft", &["foot", "feet"]),
    (Dimension::Length, 0.9144, "yd", &["yard", "yards"]),
    (Dimension::Length, 1609.344, "mi", &["mile", "miles"]),
    (Dimension::Mass, 0.001, "g", &["gram", "grams"]),
    (Dimension::Mass, 1.0, "kg", &["kilogram", "kilograms", "kilo", "kilos"]),
    (Dimension::Mass, 1000.0, "t", &["tonne", "tonnes"]),
    (Dimension::Mass, 0.028_349_523_125, "oz", &["ounce", "ounces"]),
    (Dimension::Mass, 0.453_592_37, "lb", &["lbs", "pound", "pounds"]),
    (Dimension::Data, 1.0, "B", &["byte", "bytes"]),
    (Dimension::Data, 1e3, "KB", &["kilobyte", "kilobytes"]),
    (Dimension::Data, 1e6, "MB", &["megabyte", "megabytes"]),
    (Dimension::Data, 1e9, "GB", &["gigabyte", "gigabytes"]),
    (Dimension::Data, 1e12, "TB", &["terabyte", "terabytes"]),
    (Dimension::Data, 1024.0, "KiB", &["kibibyte"]),
    (Dimension::Data, 1_048_576.0, "MiB", &["mebibyte"]),
    (Dimension::Data, 1_073_741_824.0, "GiB", &["gibibyte"]),
    (Dimension::Data, 1_099_511_627_776.0, "TiB", &["tebibyte"]),
    (Dimension::Time, 0.001, "ms", &["millisecond", "milliseconds"]),
    (Dimension::Time, 1.0, "s", &["sec", "second", "seconds"]),
    (Dimension::Time, 60.0, "min", &["minute", "minutes"]),
    (Dimension::Time, 3600.0, "h", &["hr", "hour", "hours"]),
    (Dimension::Time, 86400.0, "d", &["day", "days"]),
    (Dimension::Time, 604_800.0, "wk", &["week", "weeks"]),
    (Dimension::Speed, 1.0, "m/s", &["mps"]),
    (Dimension::Speed, 1.0 / 3.6, "km/h", &["kmh", "kph"]),
    (Dimension::Speed, 0.44704, "mph", &[]),
    (Dimension::Volume, 0.001, "ml", &["milliliter", "milliliters"]),
    (Dimension::Volume, 1.0, "l", &["liter", "liters", "litre", "litres"]),
    (Dimension::Volume, 3.785_411_784, "gal", &["gallon", "gallons"]),
    (Dimension::Area, 1.0, "m2", &["m²", "sqm"]),
    (Dimension::Area, 0.092_903_04, "ft2", &["ft²", "sqft"]),
    (Dimension::Area, 10_000.0, "ha", &["hectare", "hectares"]),
    (Dimension::Area, 4_046.856_422_4, "acre", &["acres"]),
];

fn find_unit(name: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.2.eq_ignore_ascii_case(name) || u.3.contains(&name))
}

fn temperature(name: &str) -> Option<char> {
    match name.trim_start_matches('°') {
        "c" | "celsius" => Some('C'),
        "f" | "fahrenheit" => Some('F'),
        "k" | "kelvin" => Some('K'),
        _ => None,
    }
}

impl Converter for Units {
    fn convert(&self, request: &Request) -> Option<Conversion> {
        if let (Some(from), Some(to)) = (temperature(&request.from), temperature(&request.to)) {
            let celsius = match from {
                'F' => (request.value - 32.0) / 1.8,
                'K' => request.value - 273.15,
                _ => request.value,
            };
            let (value, unit) = match to {
                'F' => (celsius * 1.8 + 32.0, "°F"),
                'K' => (celsius + 273.15, "K"),
                _ => (celsius, "°C"),
            };
            return Some(Conversion { value, unit: unit.into(), note: None });
        }
        let (from, to) = (find_unit(&request.from)?, find_unit(&request.to)?);
        (from.0 == to.0).then(|| Conversion {
            value: request.value * from.1 / to.1,
            unit: to.2.into(),
            note: None,
        })
    }
}

/// Offline currency table: how many units of each currency one `base` buys.
/// The app never downloads rates; the user or an administrator maintains them.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CurrencyRates {
    pub base: String,
    pub as_of: String,
    pub rates: BTreeMap<String, f64>,
}

impl CurrencyRates {
    fn rate(&self, code: &str) -> Option<f64> {
        if self.base.eq_ignore_ascii_case(code) {
            return Some(1.0);
        }
        let rate = self.rates.iter().find(|(k, _)| k.eq_ignore_ascii_case(code)).map(|(_, v)| *v)?;
        (rate > 0.0).then_some(rate)
    }
}

impl Converter for CurrencyRates {
    fn convert(&self, request: &Request) -> Option<Conversion> {
        let (from, to) = (self.rate(&request.from)?, self.rate(&request.to)?);
        Some(Conversion {
            value: (request.value / from * to * 100.0).round() / 100.0,
            unit: request.to.to_uppercase(),
            note: Some(if self.as_of.is_empty() {
                "offline rate from config.toml".into()
            } else {
                format!("offline rate, {}", self.as_of)
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(registry: &Registry, input: &str) -> Option<String> {
        registry.convert(input).map(|(_, c)| format!("{} {}", math::format_number(c.value), c.unit))
    }

    #[test]
    fn units() {
        let registry = Registry::with_defaults(&CurrencyRates::default());
        assert_eq!(convert(&registry, "10 km to m").as_deref(), Some("10000 m"));
        assert_eq!(convert(&registry, "1 mile in km").as_deref(), Some("1.609344 km"));
        assert_eq!(convert(&registry, "5 in to cm").as_deref(), Some("12.7 cm"));
        assert_eq!(convert(&registry, "100°F to c").as_deref(), Some("37.7777777778 °C"));
        assert_eq!(convert(&registry, "2 GiB to MiB").as_deref(), Some("2048 MiB"));
        assert_eq!(convert(&registry, "2 kg to km"), None);
        assert_eq!(convert(&registry, "guide to rust"), None);
        assert_eq!(convert(&registry, "10 usd to eur"), None);
    }

    #[test]
    fn currency_uses_configured_rates() {
        let rates = CurrencyRates {
            base: "USD".into(),
            as_of: "2026-12-01".into(),
            rates: BTreeMap::from([("EUR".into(), 0.5), ("JOD".into(), 0.25)]),
        };
        let registry = Registry::with_defaults(&rates);
        assert_eq!(convert(&registry, "10 eur to jod").as_deref(), Some("5 JOD"));
        let (_, conversion) = registry.convert("10 usd to eur").unwrap();
        assert!(conversion.note.unwrap().contains("2026-12-01"));
    }

    #[test]
    fn custom_converter_can_be_registered() {
        struct Dozens;
        impl Converter for Dozens {
            fn convert(&self, r: &Request) -> Option<Conversion> {
                (r.from == "dozen" && r.to == "pieces").then(|| Conversion {
                    value: r.value * 12.0,
                    unit: "pieces".into(),
                    note: None,
                })
            }
        }
        let mut registry = Registry::default();
        registry.register(Box::new(Dozens));
        assert_eq!(convert(&registry, "2 dozen to pieces").as_deref(), Some("24 pieces"));
    }
}
