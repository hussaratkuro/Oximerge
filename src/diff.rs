//! Line diffs: Myers' longest common subsequence, then aligned blocks for
//! two files (left, right) or three (left, merged middle, right).

use std::collections::HashMap;
use std::ops::Range;

/// Matched index pairs of the longest common subsequence, in order.
pub fn lcs<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let mut out: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    out.extend(myers(&a[pre..a.len() - suf], &b[pre..b.len() - suf]).into_iter().map(|(x, y)| (x + pre, y + pre)));
    out.extend((0..suf).map(|k| (a.len() - suf + k, b.len() - suf + k)));
    out
}

// The trace costs O(D²) memory, so past this many edits the middle
// is shown as one changed block; switch to linear-space Myers if that bites.
const D_MAX: i32 = 3000;

fn myers<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as i32, b.len() as i32);
    if n == 0 || m == 0 {
        return vec![];
    }
    let off = n + m + 1;
    let mut v = vec![0i32; (2 * off + 1) as usize];
    let mut trace: Vec<Vec<i32>> = vec![];
    let at = |snap: &Vec<i32>, d: i32, k: i32| snap[(k + d + 1) as usize];
    'outer: for d in 0..=(n + m) {
        if d > D_MAX {
            return vec![];
        }
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) { v[(off + k + 1) as usize] } else { v[(off + k - 1) as usize] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                break 'outer;
            }
            k += 2;
        }
    }
    let (mut x, mut y) = (n, m);
    let mut pairs = vec![];
    for d in (0..trace.len() as i32).rev() {
        let snap = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(snap, d, k - 1) < at(snap, d, k + 1)) { k + 1 } else { k - 1 };
        let prev_x = at(snap, d, prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        x = prev_x;
        y = prev_y;
    }
    pairs.reverse();
    pairs
}

/// Each line as a number, equal numbers for equal lines (whitespace ignored when asked).
pub fn ids(docs: &[&[String]], ignore_ws: bool) -> Vec<Vec<u32>> {
    let mut seen: HashMap<String, u32> = HashMap::new();
    docs.iter()
        .map(|lines| {
            lines
                .iter()
                .map(|l| {
                    let key: String = if ignore_ws { l.split_whitespace().collect() } else { l.clone() };
                    let next = seen.len() as u32;
                    *seen.entry(key).or_insert(next)
                })
                .collect()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Same,
    Change,
    /// Three-way: both sides changed the middle differently.
    Conflict,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub r: [Range<usize>; 3],
    pub kind: Kind,
    /// Panes `g` and `g + 1` differ here (the gutter between them gets arrows).
    pub differs: [bool; 2],
}

impl Block {
    pub fn rows(&self) -> usize {
        self.r.iter().map(|r| r.len()).max().unwrap_or(0)
    }
}

/// Aligned blocks for 2 or 3 files. With 3, the middle one is the base.
pub fn blocks(ids: &[Vec<u32>]) -> Vec<Block> {
    let n = ids.len();
    let lens = [0, 1, 2].map(|p| ids.get(p).map_or(0, |v| v.len()));
    let sync: Vec<[usize; 3]> = if n == 2 {
        lcs(&ids[0], &ids[1]).into_iter().map(|(a, b)| [a, b, 0]).collect()
    } else {
        let mut left = vec![None; lens[1]];
        for (b, l) in lcs(&ids[1], &ids[0]) {
            left[b] = Some(l);
        }
        lcs(&ids[1], &ids[2]).into_iter().filter_map(|(b, r)| left[b].map(|l| [l, b, r])).collect()
    };
    let slice = |p: usize, r: &Range<usize>| &ids[p][r.clone()];
    let mut out: Vec<Block> = vec![];
    let mut prev = [0usize; 3];
    for (k, s) in sync.iter().copied().chain(std::iter::once(lens)).enumerate() {
        let end = k == sync.len();
        if (0..n).any(|p| s[p] > prev[p]) {
            let r = [0, 1, 2].map(|p| if p < n { prev[p]..s[p] } else { 0..0 });
            let kind = if n == 3 && slice(0, &r[0]) != slice(1, &r[1]) && slice(2, &r[2]) != slice(1, &r[1]) && slice(0, &r[0]) != slice(2, &r[2]) { Kind::Conflict } else { Kind::Change };
            let differs = [0, 1].map(|g| g + 1 < n && slice(g, &r[g]) != slice(g + 1, &r[g + 1]));
            out.push(Block { r, kind, differs });
        }
        if end {
            break;
        }
        match out.last_mut() {
            Some(b) if b.kind == Kind::Same && (0..n).all(|p| b.r[p].end == s[p]) => {
                for p in 0..n {
                    b.r[p].end += 1;
                }
            }
            _ => out.push(Block { r: [0, 1, 2].map(|p| if p < n { s[p]..s[p] + 1 } else { 0..0 }), kind: Kind::Same, differs: [false; 2] }),
        }
        prev = [0, 1, 2].map(|p| if p < n { s[p] + 1 } else { 0 });
    }
    out
}

/// Which characters of `a` are not in `b` (for highlighting inside a changed line).
pub fn changed_chars(a: &[char], b: &[char]) -> Vec<bool> {
    let mut changed = vec![true; a.len()];
    if a.len() > 2000 || b.len() > 2000 {
        return changed;
    }
    for (i, _) in lcs(a, b) {
        changed[i] = false;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split(' ').filter(|x| !x.is_empty()).map(String::from).collect()
    }

    #[test]
    fn lcs_is_longest_and_ordered() {
        let (a, b) = (lines("a b c a b b a"), lines("c b a b a c"));
        let m = lcs(&a, &b);
        assert_eq!(m.len(), 4);
        assert!(m.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        assert!(m.iter().all(|&(x, y)| a[x] == b[y]));
        assert!(lcs::<u8>(&[], &[1, 2]).is_empty());
    }

    #[test]
    fn two_way_blocks() {
        let (a, b) = (lines("a b c d"), lines("a x c d e"));
        let ids = ids(&[&a, &b], false);
        let bl = blocks(&ids);
        let r: Vec<_> = bl.iter().map(|b| (b.r[0].clone(), b.r[1].clone(), b.kind)).collect();
        assert_eq!(r, [(0..1, 0..1, Kind::Same), (1..2, 1..2, Kind::Change), (2..4, 2..4, Kind::Same), (4..4, 4..5, Kind::Change)]);
        assert!(bl[1].differs[0] && !bl[1].differs[1]);
        assert_eq!(blocks(&super::ids(&[&lines("x"), &lines("")], false)).len(), 1);
    }

    #[test]
    fn three_way_conflicts() {
        let (l, base, r) = (lines("a L c d"), lines("a b c d"), lines("a R c D"));
        let bl = blocks(&ids(&[&l, &base, &r], false));
        let kinds: Vec<_> = bl.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [Kind::Same, Kind::Conflict, Kind::Same, Kind::Change]);
        assert_eq!(bl[3].r, [3..4, 3..4, 3..4]);
        assert_eq!(bl[3].differs, [false, true]);
        // Ignoring whitespace makes these equal.
        let ws = ids(&[&["a  b".to_string()], &["a b".to_string()]], true);
        assert_eq!(ws[0], ws[1]);
        assert_eq!(changed_chars(&['a', 'b', 'c'], &['a', 'c']), [false, true, false]);
    }
}
