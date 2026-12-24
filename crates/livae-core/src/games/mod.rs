//! What follows the evening note (Mateus, 24.12.2026): the run, seven quick cards of history, philosophy and science
//! that move the sun on in the panel's window; and the board, twenty words in five groups. Both are dealt from the
//! date alone, so the Mac and the PC serve the same ones without any network.
//!
//! Each is a small engine here (rules, its pack of cards or boards); `view` lays everything out once for both apps,
//! which only draw it and pass the clicks and keys on. What was played is kept in `games-state.json` (`state`), never
//! in the journal file.

pub mod board;
pub mod cards;
mod rng;
pub mod run;
pub mod state;
pub mod view;

pub use rng::{day_index, deal, rotation, seed, Rng};

/// 1234567 as "1,234,567".
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_are_grouped() {
        let g = [0, 12, 999, 1000, 65_546, 1_234_567].map(grouped);
        assert_eq!(g, ["0", "12", "999", "1,000", "65,546", "1,234,567"]);
    }
}
