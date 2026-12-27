//! Unit conversion ("5 km to mi", "180 cm in ft", "20 c"): length, mass, volume, temperature.
//!
//! Ported from RustCast (https://github.com/MystikoLab/rustcast, src/unit_conversion.rs, v0.8.3),
//! MIT License, Copyright (c) 2025 Umang Surana. The iced-specific `ToApp` impl is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitCategory {
    Length,
    Mass,
    Volume,
    Temperature,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnitDef {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub category: UnitCategory,
    pub scale: f64,
    pub offset: f64,
}

const UNITS: &[UnitDef] = &[
    // Length (base: meter)
    UnitDef {
        name: "mm",
        aliases: &[
            "mm",
            "millimeter",
            "millimetre",
            "millimeters",
            "millimetres",
        ],
        category: UnitCategory::Length,
        scale: 0.001,
        offset: 0.0,
    },
    UnitDef {
        name: "cm",
        aliases: &[
            "cm",
            "centimeter",
            "centimetre",
            "centimeters",
            "centimetres",
        ],
        category: UnitCategory::Length,
        scale: 0.01,
        offset: 0.0,
    },
    UnitDef {
        name: "m",
        aliases: &["m", "meter", "metre", "meters", "metres"],
        category: UnitCategory::Length,
        scale: 1.0,
        offset: 0.0,
    },
    UnitDef {
        name: "km",
        aliases: &["km", "kilometer", "kilometre", "kilometers", "kilometres"],
        category: UnitCategory::Length,
        scale: 1000.0,
        offset: 0.0,
    },
    UnitDef {
        name: "in",
        aliases: &["in", "inch", "inches"],
        category: UnitCategory::Length,
        scale: 0.0254,
        offset: 0.0,
    },
    UnitDef {
        name: "ft",
        aliases: &["ft", "foot", "feet"],
        category: UnitCategory::Length,
        scale: 0.3048,
        offset: 0.0,
    },
    UnitDef {
        name: "yd",
        aliases: &["yd", "yard", "yards"],
        category: UnitCategory::Length,
        scale: 0.9144,
        offset: 0.0,
    },
    UnitDef {
        name: "mi",
        aliases: &["mi", "mile", "miles"],
        category: UnitCategory::Length,
        scale: 1609.344,
        offset: 0.0,
    },
    // Mass (base: gram)
    UnitDef {
        name: "mg",
        aliases: &["mg", "milligram", "milligrams"],
        category: UnitCategory::Mass,
        scale: 0.001,
        offset: 0.0,
    },
    UnitDef {
        name: "g",
        aliases: &["g", "gram", "grams"],
        category: UnitCategory::Mass,
        scale: 1.0,
        offset: 0.0,
    },
    UnitDef {
        name: "kg",
        aliases: &["kg", "kilogram", "kilograms"],
        category: UnitCategory::Mass,
        scale: 1000.0,
        offset: 0.0,
    },
    UnitDef {
        name: "oz",
        aliases: &["oz", "ounce", "ounces"],
        category: UnitCategory::Mass,
        scale: 28.349_523_125,
        offset: 0.0,
    },
    UnitDef {
        name: "lb",
        aliases: &["lb", "lbs", "pound", "pounds"],
        category: UnitCategory::Mass,
        scale: 453.592_37,
        offset: 0.0,
    },
    // Volume (base: liter)
    UnitDef {
        name: "ml",
        aliases: &[
            "ml",
            "milliliter",
            "millilitre",
            "milliliters",
            "millilitres",
        ],
        category: UnitCategory::Volume,
        scale: 0.001,
        offset: 0.0,
    },
    UnitDef {
        name: "l",
        aliases: &["l", "liter", "litre", "liters", "litres"],
        category: UnitCategory::Volume,
        scale: 1.0,
        offset: 0.0,
    },
    UnitDef {
        name: "tsp",
        aliases: &["tsp", "teaspoon", "teaspoons"],
        category: UnitCategory::Volume,
        scale: 0.004_928_921_593_75,
        offset: 0.0,
    },
    UnitDef {
        name: "tbsp",
        aliases: &["tbsp", "tablespoon", "tablespoons"],
        category: UnitCategory::Volume,
        scale: 0.014_786_764_781_25,
        offset: 0.0,
    },
    UnitDef {
        name: "floz",
        aliases: &["floz", "fl-oz", "fl_oz", "fluidounce", "fluidounces"],
        category: UnitCategory::Volume,
        scale: 0.029_573_529_562_5,
        offset: 0.0,
    },
    UnitDef {
        name: "cup",
        aliases: &["cup", "cups"],
        category: UnitCategory::Volume,
        scale: 0.236_588_236_5,
        offset: 0.0,
    },
    UnitDef {
        name: "pt",
        aliases: &["pt", "pint", "pints"],
        category: UnitCategory::Volume,
        scale: 0.473_176_473,
        offset: 0.0,
    },
    UnitDef {
        name: "qt",
        aliases: &["qt", "quart", "quarts"],
        category: UnitCategory::Volume,
        scale: 0.946_352_946,
        offset: 0.0,
    },
    UnitDef {
        name: "gal",
        aliases: &["gal", "gallon", "gallons"],
        category: UnitCategory::Volume,
        scale: 3.785_411_784,
        offset: 0.0,
    },
    // Temperature (base: celsius)
    UnitDef {
        name: "c",
        aliases: &["c", "celsius", "centigrade"],
        category: UnitCategory::Temperature,
        scale: 1.0,
        offset: 0.0,
    },
    UnitDef {
        name: "f",
        aliases: &["f", "fahrenheit"],
        category: UnitCategory::Temperature,
        scale: 5.0 / 9.0,
        offset: -32.0,
    },
    UnitDef {
        name: "k",
        aliases: &["k", "kelvin", "kelvins"],
        category: UnitCategory::Temperature,
        scale: 1.0,
        offset: -273.15,
    },
];

/// The query's value in the unit it names, or in every other unit of its kind.
pub fn convert_query(query: &str) -> Option<Vec<(f64, &'static UnitDef)>> {
    let (value, source, target) = parse_query(query)?;
    let base = to_base(value, source);
    let wanted = |u: &&UnitDef| u.name != source.name && target.map_or(u.category == source.category, |t| u.name == t.name);
    let results: Vec<_> = UNITS.iter().filter(wanted).map(|u| (from_base(base, u), u)).collect();
    (!results.is_empty()).then_some(results)
}

/// The value, its unit, and the unit asked for, if one is.
fn parse_query(query: &str) -> Option<(f64, &'static UnitDef, Option<&'static UnitDef>)> {
    let (number, rest) = parse_number_prefix(query)?;
    // "1,5 km" is one and a half. A comma before three digits can be a thousand ("1,000 km") or a decimal ("1,609 km"):
    // no answer is better than one wrong by a thousand.
    if number.split_once(',').is_some_and(|(whole, part)| part.len() == 3 && whole.trim_start_matches(['+', '-']) != "0") {
        return None;
    }
    let value = number.replace(',', ".").parse().ok()?;
    let rest = rest.to_lowercase();
    let words: Vec<&str> = rest.split_whitespace().collect();
    let (source, target) = match words[..] {
        [source] => (source, None),
        [source, target] | [source, "to" | "in", target] => (source, Some(target)),
        _ => return None,
    };
    let source = find_unit(source)?;
    let target = match target {
        Some(t) => Some(find_unit(t).filter(|t| t.category == source.category)?),
        None => None,
    };
    Some((value, source, target))
}

/// A number, signed or not, and what follows it.
fn parse_number_prefix(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let rest = s.strip_prefix(['+', '-']).unwrap_or(s).trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ','));
    let (number, rest) = s.split_at(s.len() - rest.len());
    number.contains(|c: char| c.is_ascii_digit()).then_some((number, rest))
}

fn find_unit(token: &str) -> Option<&'static UnitDef> {
    UNITS.iter().find(|unit| unit.aliases.contains(&token))
}

fn to_base(value: f64, unit: &UnitDef) -> f64 {
    (value + unit.offset) * unit.scale
}

fn from_base(value: f64, unit: &UnitDef) -> f64 {
    value / unit.scale - unit.offset
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(left: f64, right: f64) {
        assert!((left - right).abs() < 1e-9, "{left} != {right}");
    }

    #[test]
    fn parse_number_prefix_supports_signs_and_decimals() {
        assert_eq!(parse_number_prefix("  -12.5 kg"), Some(("-12.5", " kg")));
        assert_eq!(parse_number_prefix("+0.75m"), Some(("+0.75", "m")));
        assert_eq!(parse_number_prefix("kg"), None);
    }

    #[test]
    fn convert_query_returns_specific_target_conversion() {
        let results = convert_query("100 c to f").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.name, "f");
        approx_eq(results[0].0, 212.0);
        assert_eq!(convert_query("100 c f"), convert_query("100 C in F"));
    }

    #[test]
    fn convert_query_returns_all_units_for_category_without_target() {
        let results = convert_query("1 m").unwrap();
        assert!(results.iter().all(|(_, unit)| unit.category == UnitCategory::Length && unit.name != "m"));
        assert!(["km", "ft"].iter().all(|name| results.iter().any(|(_, unit)| unit.name == *name)));
    }

    #[test]
    fn a_comma_is_a_decimal_unless_it_may_be_a_thousand() {
        approx_eq(convert_query("1,5 km to m").unwrap()[0].0, 1500.0);
        approx_eq(convert_query("-0,125 km to m").unwrap()[0].0, -125.0);
        for q in ["1,000 km to m", "1,234.5 km to m", "1,234,567 km to m"] {
            assert_eq!(convert_query(q), None, "{q}");
        }
    }

    #[test]
    fn convert_query_rejects_category_mismatches_and_invalid_queries() {
        assert!(convert_query("10 kg to m").is_none());
        assert!(convert_query("abc").is_none());
        assert!(convert_query("10").is_none());
    }

    #[test]
    fn conversion_base_helpers_round_trip_temperature() {
        let celsius = find_unit("c").unwrap();
        let kelvin = find_unit("k").unwrap();

        let base = to_base(100.0, kelvin);
        approx_eq(base, -173.15);
        approx_eq(from_base(base, kelvin), 100.0);
        approx_eq(from_base(to_base(0.0, celsius), celsius), 0.0);
    }
}
