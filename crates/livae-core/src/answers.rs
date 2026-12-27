//! What the launcher answers for a query, copied on Enter: maths, units, money and the time somewhere.

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The answer, shown large ("497.00 RON").
    pub title: String,
    /// What it is from ("100 EUR, ECB rate of 30.10.2026").
    pub detail: String,
    /// What Enter copies ("497.00").
    pub copy: String,
}

/// Every answer for `q`, best first. `currency` is the one to convert money to when none is named.
pub fn answers(q: &str, currency: &str) -> Vec<Answer> {
    let mut out = Vec::new();
    if let Some(v) = crate::calc::evaluate(q) {
        out.push(Answer { title: v.clone(), detail: String::new(), copy: v });
    }
    if let Some(results) = crate::units::convert_query(q) {
        out.extend(results.into_iter().take(3).map(|(value, unit)| {
            let v = trimmed(value, 6);
            Answer { title: format!("{v} {}", unit.name), detail: String::new(), copy: v }
        }));
    }
    out.extend(crate::currency::answers(q, currency));
    out.extend(crate::timezones::answers(q));
    out
}

/// `v` with at most `places` decimals and no zeros after them: "2.5", "14", and "0", never "-0".
pub(crate) fn trimmed(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    match s.trim_end_matches('0').trim_end_matches('.') {
        "-0" => "0".into(),
        s => s.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_lose_the_zeros_after_them_and_a_minus_before_zero() {
        assert_eq!((trimmed(12.34, 6), trimmed(7.0, 6), trimmed(100.0, 10)), ("12.34".into(), "7".into(), "100".into()));
        assert_eq!((trimmed(1e-10, 6), trimmed(-1e-10, 6), trimmed(-0.0, 10)), ("0".into(), "0".into(), "0".into()));
        assert_eq!(answers("0/-5", "RON")[0].title, "0");
        assert_eq!(answers("180 cm in ft", "RON")[0].title, "5.905512 ft");
    }
}
