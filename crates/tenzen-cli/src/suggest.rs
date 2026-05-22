//! Levenshtein-based "did you mean?" suggestions.
//!
//! Used by the CLI to enrich [`crate::error::BranchNotFoundWithSuggestion`]
//! and [`crate::error::RemoteNotFoundWithSuggestion`] when the user
//! types a name close to one that actually exists.
//!
//! A hand-rolled implementation (≈30 lines) keeps the dependency
//! footprint flat — we use this in two places and don't need the
//! breadth of `strsim`.

/// Returns the candidate closest to `input` (by Levenshtein distance)
/// when the distance is ≤ `max` **and** strictly less than `input`'s
/// length. The second guard prevents spurious suggestions for very
/// short typos (e.g. "x" → "main" with distance 4 — useless).
///
/// Ties are broken by first occurrence.
pub fn nearest<I>(input: &str, candidates: I, max: usize) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    let input_len = input.chars().count();
    let mut best: Option<(usize, String)> = None;
    for c in candidates {
        let d = levenshtein(input, &c);
        if d > max || d >= input_len {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| d < *b) {
            best = Some((d, c));
        }
    }
    best.map(|(_, name)| name)
}

/// Classic Wagner–Fischer edit distance over `char`s.
///
/// Operates in O(|a| · |b|) time and O(|b|) extra space.
#[must_use]
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr: Vec<usize> = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        curr[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_left_is_length_of_right() {
        assert_eq!(levenshtein("", "abc"), 3);
    }

    #[test]
    fn empty_right_is_length_of_left() {
        assert_eq!(levenshtein("abc", ""), 3);
    }

    #[test]
    fn classic_kitten_to_sitting() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }

    #[test]
    fn nearest_picks_closest_within_bound() {
        let cands = vec![
            "main".to_string(),
            "feature".to_string(),
            "develop".to_string(),
        ];
        assert_eq!(
            nearest("mian", cands.clone().into_iter(), 2),
            Some("main".into())
        );
    }

    #[test]
    fn nearest_returns_none_when_too_far() {
        let cands = vec!["main".to_string(), "feature".to_string()];
        assert_eq!(nearest("xyz", cands.into_iter(), 2), None);
    }

    #[test]
    fn nearest_rejects_short_input_with_long_candidate() {
        // "m" → "main" has distance 3, which equals input length 1's
        // upper bound (we want d < len(input)).
        let cands = vec!["main".to_string()];
        assert_eq!(nearest("m", cands.into_iter(), 3), None);
    }
}
