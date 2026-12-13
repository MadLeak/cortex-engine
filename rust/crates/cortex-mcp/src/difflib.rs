//! `difflib.get_close_matches` for the "did you mean" hint of an unknown title (no junk, no autojunk: titles are short).
use std::collections::HashMap;

/// Total size of the matching blocks of `a` against `b` (`SequenceMatcher.get_matching_blocks`).
fn matches(a: &[char], b: &[char]) -> usize {
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut new: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = b2j.get(c) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = if j > 0 {
                        j2len.get(&(j - 1)).copied().unwrap_or(0)
                    } else {
                        0
                    } + 1;
                    new.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = new;
        }
        (besti, bestj, bestsize)
    };
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut total = 0;
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            total += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    total
}

/// `SequenceMatcher(None, x, word).ratio()`.
pub fn ratio(x: &str, word: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (x.chars().collect(), word.chars().collect());
    let len = a.len() + b.len();
    if len == 0 {
        return 1.0;
    }
    2.0 * matches(&a, &b) as f64 / len as f64
}

/// The `n` best `possibilities` for `word` whose ratio is at least `cutoff`, best first (ties: the larger string).
pub fn get_close_matches<'a>(
    word: &str,
    possibilities: impl IntoIterator<Item = &'a str>,
    n: usize,
    cutoff: f64,
) -> Vec<&'a str> {
    let mut found: Vec<(f64, &str)> = possibilities
        .into_iter()
        .filter_map(|x| {
            let r = ratio(x, word);
            (r >= cutoff).then_some((r, x))
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.cmp(a.1))
    });
    found.into_iter().take(n).map(|(_, x)| x).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_matches_python() {
        // difflib.SequenceMatcher(None, "abcd", "bcde").ratio() == 0.75
        assert!((ratio("abcd", "bcde") - 0.75).abs() < 1e-12);
        assert!((ratio("", "") - 1.0).abs() < 1e-12);
        assert_eq!(ratio("abc", "xyz"), 0.0);
    }

    #[test]
    fn close_matches_are_ranked_and_cut() {
        let got = get_close_matches("appel", ["ape", "apple", "peach", "puppy"], 3, 0.6);
        assert_eq!(got, ["apple", "ape"]);
    }
}
