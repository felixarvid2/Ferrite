//! String keys that keep siblings in order. A key can always be made between
//! two others, so moving one item changes one record.

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u64 = 62;
/// Appending and prepending step through the first `WIDTH` digits, so that keys
/// stay short when bookmarks are added at an end, which is the common case.
const WIDTH: usize = 4;
const STEP: u64 = BASE;
pub(crate) const MAX_KEY: usize = 512;

fn digit(c: u8) -> u64 {
    DIGITS.iter().position(|&d| d == c).unwrap_or(0) as u64
}

fn head(k: &str) -> u64 {
    (0..WIDTH).fold(0, |n, i| {
        n * BASE + k.as_bytes().get(i).map_or(0, |&c| digit(c))
    })
}

fn from_head(mut n: u64) -> String {
    let mut out = [b'0'; WIDTH];
    for slot in out.iter_mut().rev() {
        *slot = DIGITS.get((n % BASE) as usize).copied().unwrap_or(b'0');
        n /= BASE;
    }
    let s: String = out.iter().map(|&b| b as char).collect();
    // A key never ends in the lowest digit, or nothing would fit before it.
    s.trim_end_matches('0').to_string()
}

/// A key strictly between `a` and `b` (`None` = the start or the end).
/// `a` must sort before `b`.
pub(crate) fn between(a: Option<&str>, b: Option<&str>) -> String {
    let limit = BASE.pow(WIDTH as u32);
    match (a, b) {
        (None, None) => from_head(limit / 2 + 1),
        (Some(a), None) if head(a) + STEP < limit => from_head(head(a) + STEP),
        (None, Some(b)) if head(b) > STEP => from_head(head(b) - STEP),
        _ => midpoint(a.unwrap_or("").as_bytes(), b.map(str::as_bytes)),
    }
}

fn midpoint(a: &[u8], b: Option<&[u8]>) -> String {
    let mut out = String::new();
    let mut i = 0;
    let mut bounded = b;
    loop {
        let lo = a.get(i).map_or(0, |&c| digit(c));
        let hi = bounded.map_or(BASE, |b| b.get(i).map_or(0, |&c| digit(c)));
        if hi > lo + 1 {
            out.push(
                DIGITS
                    .get(((lo + hi) / 2) as usize)
                    .map_or('V', |&c| c as char),
            );
            return out;
        }
        out.push(DIGITS.get(lo as usize).map_or('0', |&c| c as char));
        if hi > lo {
            bounded = None; // already below b, only a limits from here
        }
        i += 1;
        // `a < b` guarantees an end; this guards against keys that break that.
        if i > MAX_KEY * 2 {
            out.push('V');
            return out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rng;

    fn check(a: Option<&str>, b: Option<&str>) -> String {
        let k = between(a, b);
        assert!(a.is_none_or(|a| a < k.as_str()), "{a:?} < {k} < {b:?}");
        assert!(b.is_none_or(|b| k.as_str() < b), "{a:?} < {k} < {b:?}");
        assert!(!k.ends_with('0'), "{k}");
        k
    }

    #[test]
    fn many_inserts_at_the_same_place() {
        // Right after the same item, right before the same item, and at both ends.
        let a = check(None, None);
        let mut hi = check(Some(&a), None);
        for _ in 0..1000 {
            hi = check(Some(&a), Some(&hi));
        }
        assert!(hi.len() < 250, "{}", hi.len());
        let mut lo = a.clone();
        let top = check(Some(&a), None);
        for _ in 0..1000 {
            lo = check(Some(&lo), Some(&top));
        }
        let mut end = a.clone();
        let mut start = a.clone();
        for _ in 0..5000 {
            end = check(Some(&end), None);
            start = check(None, Some(&start));
        }
        assert!(end.len() <= 4 && start.len() <= 4);
    }

    #[test]
    fn random_inserts_stay_ordered() {
        let mut rng = Rng::new(3);
        let mut keys: Vec<String> = Vec::new();
        for _ in 0..3000 {
            let i = rng.below(keys.len() + 1);
            let a = i.checked_sub(1).map(|j| keys[j].as_str());
            let k = check(a, keys.get(i).map(String::as_str));
            keys.insert(i, k);
        }
    }
}
