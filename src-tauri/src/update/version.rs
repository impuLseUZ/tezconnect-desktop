//! Version numbers like "0.2.0" or "1.4.0-beta.2" (the same rules as `src/lib/version.ts`).

use std::cmp::Ordering;

/// 1–32 characters of `[0-9A-Za-z.+-]`, starting with a digit.
pub fn is_valid(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// Compares by numeric parts ("0.10.0" is newer than "0.2.0"); a pre-release ("-beta")
/// comes before the release; build metadata ("+…") is ignored.
pub fn compare(a: &str, b: &str) -> Ordering {
    let split = |v: &str| {
        let v = v.split('+').next().unwrap_or_default();
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (v, None),
        };
        let parts: Vec<u64> = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        (parts, pre)
    };
    let (x, xp) = split(a);
    let (y, yp) = split(b);
    for i in 0..x.len().max(y.len()) {
        let o = x.get(i).copied().unwrap_or(0).cmp(&y.get(i).copied().unwrap_or(0));
        if o != Ordering::Equal {
            return o;
        }
    }
    match (xp, yp) {
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (x, y) => x.cmp(&y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_parts_and_pre_releases() {
        assert_eq!(compare("0.2.0", "0.10.0"), Ordering::Less);
        assert_eq!(compare("1.0.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare("0.2", "0.2.0"), Ordering::Equal);
        assert_eq!(compare("1.0.0-beta.2", "1.0.0"), Ordering::Less);
        assert_eq!(compare("1.0.0+build7", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn validity() {
        assert!(is_valid("0.2.0"));
        assert!(is_valid("1.4.0-beta.2+20261217"));
        assert!(!is_valid(""));
        assert!(!is_valid("v1.0"));
        assert!(!is_valid("1.0 beta"));
    }
}
