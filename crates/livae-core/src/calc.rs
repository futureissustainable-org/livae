//! The launcher's calculator: a query with digits and an operator is evaluated as maths.

/// The longest query read as maths, in bytes.
const MAX_LEN: usize = 256;

/// The answer as text ("14", "2.5"), or None when the query is not maths.
pub fn evaluate(q: &str) -> Option<String> {
    // Maths typed by hand is short. A long pasted text is not maths, and thousands of nested brackets in one would
    // overflow the stack in the parser.
    if q.len() > MAX_LEN {
        return None;
    }
    let q = q.trim().replace('×', "*").replace('÷', "/").replace(',', ".");
    if !q.chars().any(|c| c.is_ascii_digit()) || !q.chars().any(|c| "+-*/^%()".contains(c)) {
        return None;
    }
    // The parser divides two whole numbers like C does (5/2 = 2): a division is worked out in decimals instead.
    let q = if q.contains('/') { decimals(&q) } else { q };
    let value = evalexpr::eval(&q).ok()?;
    match value {
        evalexpr::Value::Int(n) => Some(n.to_string()),
        evalexpr::Value::Float(f) if f.is_finite() => Some(crate::answers::trimmed(f, 10)),
        _ => None,
    }
}

/// Every whole number written as a decimal ("5" becomes "5.0"); decimals and names stay as they are.
fn decimals(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 8);
    let mut rest = q;
    while let Some(start) = rest.find(|c: char| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
        let token = &rest[start..];
        let end = token.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')).unwrap_or(token.len());
        out.push_str(&rest[..start + end]);
        if token[..end].bytes().all(|b| b.is_ascii_digit()) {
            out.push_str(".0");
        }
        rest = &token[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{decimals, evaluate};

    #[test]
    fn maths_only() {
        assert_eq!(evaluate("2+3*4").as_deref(), Some("14"));
        assert_eq!(evaluate("10/4.0").as_deref(), Some("2.5"));
        assert_eq!(evaluate("3 × 4").as_deref(), Some("12"));
        assert_eq!(evaluate("1,5*2").as_deref(), Some("3"));
        // A plain number or a word is a search, not maths.
        assert_eq!(evaluate("2024"), None);
        assert_eq!(evaluate("notepad"), None);
        assert_eq!(evaluate("1/0.0"), None);
        // Division is exact; whole answers stay whole, and dividing by zero is no answer.
        assert_eq!(evaluate("5/2").as_deref(), Some("2.5"));
        assert_eq!(evaluate("1/3").as_deref(), Some("0.3333333333"));
        assert_eq!(evaluate("(9+1)/5 + 2^3").as_deref(), Some("10"));
        assert_eq!(evaluate("1/0"), None);
        assert_eq!(decimals("12/4.5+x1/(3)"), "12.0/4.5+x1/(3.0)");
        // A long pasted text is never parsed, however deep its brackets go.
        assert_eq!(evaluate(&format!("{}1+1{}", "(".repeat(40), ")".repeat(40))).as_deref(), Some("2"));
        assert_eq!(evaluate(&format!("{}1+1{}", "(".repeat(200), ")".repeat(200))), None);
    }
}
