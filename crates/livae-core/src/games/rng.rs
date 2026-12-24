//! The day's dice: a small generator seeded from the date, so the Mac and the PC deal the same cards without ever
//! asking a server. Nothing here depends on the machine, the build or the standard library's hasher.

use chrono::NaiveDate;

/// SplitMix64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The generator for `date` and one use of it ("run", "board"…).
    pub fn for_day(date: NaiveDate, salt: &str) -> Self {
        Self(seed(&format!("{}/{salt}", date.format("%Y-%m-%d"))))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (0 when `n` is 0).
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        (((self.next_u64() >> 11) as u128 * n as u128) >> 53) as usize
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }

    /// `0..n` in a shuffled order.
    pub fn order(&mut self, n: usize) -> Vec<usize> {
        let mut v: Vec<usize> = (0..n).collect();
        self.shuffle(&mut v);
        v
    }
}

/// FNV-1a over the text: the same number on every machine.
pub fn seed(text: &str) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// Days since 01.01.2026 (negative before it).
pub fn day_index(date: NaiveDate) -> i64 {
    let start = NaiveDate::from_ymd_opt(2026, 1, 1).expect("a real date");
    (date - start).num_days()
}

/// Today's `per_day` items out of a pack of `len`: the pack is dealt in a shuffled order and only reshuffled once it
/// has been used up, so nothing repeats until the whole pack has been seen.
pub fn rotation(date: NaiveDate, salt: &str, len: usize, per_day: usize) -> Vec<usize> {
    if len == 0 || per_day == 0 {
        return Vec::new();
    }
    let days = (len / per_day).max(1) as i64;
    let index = day_index(date);
    let (cycle, at) = (index.div_euclid(days), index.rem_euclid(days) as usize);
    let order = Rng::new(seed(&format!("{salt}/cycle/{cycle}"))).order(len);
    (0..per_day).map(|k| order[(at * per_day + k) % len]).collect()
}

/// The `n`th item ever dealt from a pack of `len`: as `rotation`, the whole pack in a shuffled order, then again in
/// another one.
pub fn deal(n: i64, salt: &str, len: usize) -> usize {
    let len = len.max(1) as i64;
    Rng::new(seed(&format!("{salt}/cycle/{}", n.div_euclid(len)))).order(len as usize)[n.rem_euclid(len) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_same_day_deals_the_same_numbers_everywhere() {
        // Fixed values: a change here would give the Mac and the PC different puzzles after an update of one of them.
        assert_eq!(seed(""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(seed("a"), 0xAF63_DC4C_8601_EC8C);
        let mut a = Rng::new(1);
        assert_eq!([a.next_u64(), a.next_u64()], [0x910A_2DEC_8902_5CC1, 0xBEEB_8DA1_658E_EC67]);
        let (mut x, mut y) = (Rng::for_day(day(2026, 12, 1), "digits"), Rng::for_day(day(2026, 12, 1), "digits"));
        assert_eq!((0..8).map(|_| x.next_u64()).collect::<Vec<_>>(), (0..8).map(|_| y.next_u64()).collect::<Vec<_>>());
        assert_ne!(Rng::for_day(day(2026, 12, 1), "digits").next_u64(), Rng::for_day(day(2026, 12, 2), "digits").next_u64());
        assert_ne!(Rng::for_day(day(2026, 12, 1), "run").next_u64(), Rng::for_day(day(2026, 12, 1), "board").next_u64());
    }

    #[test]
    fn below_stays_in_range_and_shuffles_keep_every_item() {
        let mut r = Rng::new(42);
        assert!((0..2000).all(|_| r.below(7) < 7));
        assert_eq!(r.below(0), 0);
        let mut seen = [false; 7];
        (0..500).for_each(|_| seen[r.below(7)] = true);
        assert!(seen.iter().all(|s| *s));
        let mut o = r.order(40);
        o.sort_unstable();
        assert_eq!(o, (0..40).collect::<Vec<_>>());
    }

    #[test]
    fn a_pack_is_used_up_before_anything_repeats() {
        // 60 items, 5 a day: 12 days without a repeat, each day's five distinct.
        let start = day(2026, 1, 1);
        let mut seen = std::collections::HashSet::new();
        for d in 0..12 {
            let today = rotation(start + chrono::TimeDelta::days(d), "verdict", 60, 5);
            assert_eq!(today.len(), 5);
            assert!(today.iter().all(|i| seen.insert(*i)), "day {d} repeats");
        }
        assert_eq!(seen.len(), 60);
        let dealt: std::collections::HashSet<usize> = (60..120).map(|n| deal(n, "board", 60)).collect();
        assert_eq!((dealt.len(), deal(-1, "board", 60) < 60), (60, true));
        // Dates before the start work the same way.
        assert_eq!(rotation(day(2025, 6, 1), "verdict", 60, 5).len(), 5);
        assert_eq!(day_index(day(2025, 12, 31)), -1);
        assert!(rotation(start, "x", 0, 3).is_empty());
        // A pack smaller than a day's draw still fills the day.
        assert_eq!(rotation(start, "x", 2, 3).len(), 3);
    }
}
