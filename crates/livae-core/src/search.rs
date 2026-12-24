//! Fuzzy ranking shared by the launcher and the clipboard history on both systems.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Fast non-cryptographic hasher for the local in-memory search cache (avoids SipHash on 500 strings per keystroke).
#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.0;
        while bytes.len() >= 8 {
            let chunk = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            h = (h.rotate_left(5) ^ chunk).wrapping_mul(K);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let chunk = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64;
            h = (h.rotate_left(5) ^ chunk).wrapping_mul(K);
            bytes = &bytes[4..];
        }
        for &b in bytes {
            h = (h.rotate_left(5) ^ b as u64).wrapping_mul(K);
        }
        self.0 = h;
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

thread_local! {
    static SCRATCH: RefCell<(Matcher, Vec<char>)> = RefCell::new((Matcher::new(Config::DEFAULT), Vec::new()));
}

/// Reuse the thread-local matcher on the hot path, falling back to a local matcher if a caller invokes
/// `search::rank` reentrantly from inside a `boost` callback.
fn with_scratch<R>(f: impl FnOnce(&mut Matcher, &mut Vec<char>) -> R) -> R {
    SCRATCH.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            let (matcher, buf) = &mut *guard;
            f(matcher, buf)
        } else {
            let mut matcher = Matcher::new(Config::DEFAULT);
            let mut buf = Vec::new();
            f(&mut matcher, &mut buf)
        }
    })
}

/// Indices of `items` matching `query`, best first. An empty query keeps the given order.
/// `boost` adds to an item's score (for example recent use), so a frequent app wins a tie.
pub fn rank<S: AsRef<str>>(query: &str, items: &[S], boost: impl Fn(usize) -> u32) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let (ql, pattern) = (query.to_lowercase(), fuzzy(query));
    let ql_ascii = ql.is_ascii();
    let hits = with_scratch(|matcher, buf| {
        items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let text = s.as_ref();
                let score = pattern.score(Utf32Str::new(text, buf), matcher)?;
                let bonus = if ql_ascii && text.is_ascii() {
                    prefix_ascii(text.as_bytes(), ql.as_bytes())
                } else {
                    prefix(&text.to_lowercase(), &ql)
                };
                Some((score + bonus + boost(i), i))
            })
            .collect()
    });
    best(hits, |i| items[i].as_ref().len())
}

/// `rank` for a list searched again on every keystroke (the clipboard history): each text is made ready for matching
/// once and kept while the list still holds it. Same results as `rank`.
pub struct Cache {
    ready: FastMap<String, Ready>,
    matcher: Matcher,
    round: u64,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").field("ready", &self.ready.len()).field("round", &self.round).finish()
    }
}

impl Default for Cache {
    fn default() -> Self {
        Self { ready: FastMap::default(), matcher: Matcher::new(Config::DEFAULT), round: 0 }
    }
}

#[derive(Debug)]
struct Ready {
    /// The text as the matcher sees it; None when that is its own bytes.
    chars: Option<Vec<char>>,
    /// Cached lowercase text for non-ASCII items; computed lazily on first match.
    lower: Option<String>,
    round: u64,
}

impl Cache {
    pub fn rank<S: AsRef<str>>(&mut self, query: &str, items: &[S], boost: impl Fn(usize) -> u32) -> Vec<usize> {
        let query = query.trim();
        if query.is_empty() {
            return (0..items.len()).collect();
        }
        let (ql, pattern) = (query.to_lowercase(), fuzzy(query));
        let ql_ascii = ql.is_ascii();
        self.round += 1;
        let round = self.round;
        let mut hits = Vec::new();
        let mut unique = 0usize;
        for (i, s) in items.iter().enumerate() {
            let text = s.as_ref();
            let r = match self.ready.get_mut(text) {
                Some(r) => r,
                None => self.ready.entry(text.to_string()).or_insert_with(|| Ready::new(text)),
            };
            if r.round != round {
                r.round = round;
                unique += 1;
            }
            // As Utf32Str::new: its own bytes when every grapheme starts with an ASCII character.
            let haystack = r.chars.as_deref().map_or(Utf32Str::Ascii(text.as_bytes()), Utf32Str::Unicode);
            if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                let bonus = if ql_ascii && text.is_ascii() {
                    prefix_ascii(text.as_bytes(), ql.as_bytes())
                } else {
                    let lower = r.lower.get_or_insert_with(|| text.to_lowercase());
                    prefix(lower, &ql)
                };
                hits.push((score + bonus + boost(i), i));
            }
        }
        if self.ready.len() > unique {
            self.ready.retain(|_, r| r.round == round);
        }
        best(hits, |i| items[i].as_ref().len())
    }
}

impl Ready {
    fn new(text: &str) -> Ready {
        let chars = (!text.is_ascii()).then(|| nucleo_matcher::chars::graphemes(text).collect::<Vec<char>>()).filter(|c| !c.iter().all(char::is_ascii));
        Ready { chars, lower: None, round: 0 }
    }
}

fn fuzzy(query: &str) -> Pattern {
    Pattern::new(query, CaseMatching::Ignore, Normalization::Smart, AtomKind::Fuzzy)
}

/// A name that starts with the query reads as the obvious pick.
#[inline]
fn prefix(lower: &str, query_lower: &str) -> u32 {
    if lower.starts_with(query_lower) { 200 } else { 0 }
}

#[inline]
fn prefix_ascii(text: &[u8], query_lower: &[u8]) -> u32 {
    if text.len() >= query_lower.len() && text[..query_lower.len()].eq_ignore_ascii_case(query_lower) { 200 } else { 0 }
}

#[inline]
fn name_bonus_ascii(name: &[u8], ql: &[u8]) -> u32 {
    if name.eq_ignore_ascii_case(ql) {
        400
    } else if name.len() >= ql.len() && name[..ql.len()].eq_ignore_ascii_case(ql) {
        200
    } else if name.split(|b| !b.is_ascii_alphanumeric()).any(|w| w.len() >= ql.len() && w[..ql.len()].eq_ignore_ascii_case(ql)) {
        150
    } else {
        0
    }
}

/// Indices by score, best first; ties go to the shorter text.
fn best(hits: Vec<(u32, usize)>, len: impl Fn(usize) -> usize) -> Vec<usize> {
    sorted(hits, len).into_iter().map(|(_, i)| i).collect()
}

fn sorted(mut hits: Vec<(u32, usize)>, len: impl Fn(usize) -> usize) -> Vec<(u32, usize)> {
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(len(a.1).cmp(&len(b.1))));
    hits
}

/// Like `rank`, for items with hidden search words: `(name, words)`. The name counts first (an exact name beats a
/// name that starts with the query, which beats one that merely contains it); the words only find an item whose name
/// does not match ("wifi" finds Wi-Fi, "dark mode" finds Colors). Ties go to the shorter name.
pub fn rank_words<N: AsRef<str>, W: AsRef<str>>(query: &str, items: &[(N, W)], boost: impl Fn(usize) -> u32) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..items.len()).collect();
    }
    rank_words_scored(query, items, boost).into_iter().map(|(_, i)| i).collect()
}

/// `rank_words` with each item's score, best first, so lists ranked apart (apps, commands, quicklinks) can be
/// merged into one order. An empty query matches nothing.
pub fn rank_words_scored<N: AsRef<str>, W: AsRef<str>>(query: &str, items: &[(N, W)], boost: impl Fn(usize) -> u32) -> Vec<(u32, usize)> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let ql = query.to_lowercase();
    let ql_ascii = ql.is_ascii();
    let pattern = fuzzy(query);
    // The hidden words must contain every typed word as written: fuzzy matching there let "chrome" find Display.
    let exact = Pattern::new(query, CaseMatching::Ignore, Normalization::Smart, AtomKind::Substring);
    let hits: Vec<(u32, usize)> = with_scratch(|matcher, buf| {
        items
            .iter()
            .enumerate()
            .filter_map(|(i, (name, words))| {
                let (name, words) = (name.as_ref(), words.as_ref());
                let by_name = pattern.score(Utf32Str::new(name, buf), matcher).map(|s| {
                    // A whole name, its start, or the start of one of its words beats letters scattered across words
                    // ("report" finds Quarterly report.pdf before Wireless Auto Import).
                    let bonus = if ql_ascii && name.is_ascii() {
                        name_bonus_ascii(name.as_bytes(), ql.as_bytes())
                    } else {
                        let lower = name.to_lowercase();
                        if lower == ql {
                            400
                        } else if lower.starts_with(&ql) {
                            200
                        } else if lower.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&ql)) {
                            150
                        } else {
                            0
                        }
                    };
                    s + bonus
                });
                let score = match by_name {
                    Some(s) => s,
                    None if words.is_empty() => return None,
                    None => exact.score(Utf32Str::new(words, buf), matcher)?,
                };
                Some((score + boost(i), i))
            })
            .collect()
    });
    sorted(hits, |i| items[i].0.as_ref().len())
}

#[cfg(test)]
mod tests {
    use super::{rank, rank_words_scored, Cache};

    #[test]
    fn cache_ranks_as_rank_does() {
        let items = ["Résumé été", "resume", "e\u{301}te", "Project notes", "notes project", "ünïcode Σ", "report.pdf"];
        let mut cache = Cache::default();
        for q in ["r", "re", "res", "e", "été", "pro not", "Σ", "zzz", " "] {
            for _ in 0..2 {
                assert_eq!(cache.rank(q, &items, |i| i as u32), rank(q, &items, |i| i as u32), "{q}");
            }
        }
        cache.rank("r", &items[..2], |_| 0);
        assert_eq!(cache.ready.len(), 2);
    }

    #[test]
    fn prefix_and_fuzzy_matches_rank_first() {
        let apps = ["Activity Monitor", "DaVinci Resolve", "Discord", "Ghostty", "Google Chrome"];
        let r = rank("dav", &apps, |_| 0);
        assert_eq!(apps[r[0]], "DaVinci Resolve");
        let r = rank("gc", &apps, |_| 0);
        assert_eq!(apps[r[0]], "Google Chrome");
        assert!(rank("zzz", &apps, |_| 0).is_empty());
        assert_eq!(rank("  ", &apps, |_| 0).len(), apps.len());
    }

    #[test]
    fn scored_words_merge_across_lists() {
        let apps = [("Battery", "sleep energy")];
        let commands = [("Sleep", "suspend"), ("Turn Off Displays", "sleep displays")];
        let (a, c) = (rank_words_scored("sleep", &apps, |_| 0), rank_words_scored("sleep", &commands, |_| 0));
        // The command named Sleep beats an app that only lists "sleep" among its hidden words.
        assert!(c[0].0 > a[0].0 && c[0].1 == 0);
        assert!(rank_words_scored(" ", &apps, |_| 0).is_empty());
    }

    #[test]
    fn a_word_in_the_name_beats_scattered_letters() {
        let names = [("Wireless Auto Import", ""), ("Quarterly report.pdf", "")];
        assert_eq!(rank_words_scored("report", &names, |_| 0)[0].1, 1);
    }

    #[test]
    fn boost_breaks_ties() {
        let apps = ["Discord", "Disk Utility"];
        assert_eq!(apps[rank("dis", &apps, |i| if i == 1 { 500 } else { 0 })[0]], "Disk Utility");
    }

    #[test]
    fn reentrant_boost_callback_does_not_panic() {
        let r = rank("a", &["a", "ab"], |_| rank("a", &["a"], |_| 0).len() as u32);
        assert_eq!(r, vec![0, 1]);
        let rw = rank_words_scored("a", &[("a", ""), ("ab", "")], |_| {
            rank_words_scored("a", &[("a", "")], |_| 0).len() as u32
        });
        assert_eq!(rw.len(), 2);
    }
}
