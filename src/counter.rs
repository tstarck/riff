//! Counter formatting: plain/zero-padded decimal or ordinals
//!
//! The counter index itself (scope-local 1..n) is decided by the caller; this
//! module only formats a value.

#[derive(Debug, Clone, Copy)]
pub struct Fmt {
    /// Zero-pad decimal to this width.
    pub pad: Option<usize>,
    /// Append ordinal suffix (1st, 2nd, 3rd, 11th, …).
    pub ord: bool,
    /// First counter value (default 1).
    pub from: i64,
}

impl Default for Fmt {
    /// The default counter format: decimal, unpadded, no suffix,
    /// starting at 1 (a counter starting at 0 would be opt-in via
    /// `from:0`, not the default).
    fn default() -> Self {
        Self {
            pad: None,
            ord: false,
            from: 1,
        }
    }
}

impl Fmt {
    /// 0-based index within the applicable set → value.
    pub fn value(self, idx0: usize) -> i64 {
        self.from + idx0 as i64
    }

    pub fn format(self, idx0: usize) -> String {
        let v = self.value(idx0);
        let mut s = v.to_string();
        if let Some(n) = self.pad
            && v >= 0
            && s.len() < n
        {
            s = "0".repeat(n - s.len()) + &s;
        }
        if self.ord {
            s.push_str(ordinal_suffix(v));
        }
        s
    }
}

/// Proper English ordinals: 11–13 (and 111–133, …) take `th`.
/// (Legacy only excluded exactly 11/12/13, yielding `111st`; fixed.)
fn ordinal_suffix(v: i64) -> &'static str {
    if v < 1 {
        return "th";
    }
    let last2 = (v % 100).unsigned_abs();
    if (11..=13).contains(&last2) {
        return "th";
    }
    match (v % 10).unsigned_abs() {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f() -> Fmt {
        Fmt::default()
    }

    #[test]
    fn plain_and_from() {
        assert_eq!(f().format(0), "1");
        assert_eq!(f().format(4), "5");
        let from5 = Fmt { from: 5, ..f() };
        assert_eq!(from5.format(0), "5");
        assert_eq!(from5.format(2), "7");
    }

    #[test]
    fn pad() {
        let p = Fmt {
            pad: Some(3),
            ..f()
        };
        assert_eq!(p.format(0), "001");
        assert_eq!(p.format(99), "100");
        assert_eq!(p.format(1233), "1234"); // value longer than pad: untouched
        let neg = Fmt {
            pad: Some(3),
            from: -1,
            ..f()
        };
        assert_eq!(neg.format(0), "-1"); // negative: no padding
    }

    #[test]
    fn ordinals() {
        let o = Fmt { ord: true, ..f() };
        let cases = [
            (0, "1st"),
            (1, "2nd"),
            (2, "3rd"),
            (10, "11th"),
            (11, "12th"),
            (12, "13th"),
            (13, "14th"),
            (48, "49th"),
            (110, "111th"),
            (111, "112th"),
            (112, "113th"),
        ];
        for (idx, want) in cases {
            assert_eq!(o.format(idx), want, "idx {idx}");
        }
    }

    #[test]
    fn ord_with_pad() {
        let o = Fmt {
            ord: true,
            pad: Some(2),
            ..f()
        };
        assert_eq!(o.format(0), "01st");
        assert_eq!(o.format(10), "11th");
    }
}
