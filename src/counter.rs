//! Counter formatting: plain/zero-padded decimal, ordinals, Roman numerals.
//!
//! The counter index itself (scope-local 1..n, see dsl.rs/main.rs) is
//! decided by the caller; this module only formats a value.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterError {
    /// Roman numerals only cover 1..=4999 (legacy quirk of emitting a
    /// literal `1` is fixed: it is now a plan-time error).
    RomanOutOfRange { value: i64 },
}

impl std::fmt::Display for CounterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CounterError::RomanOutOfRange { value } => {
                write!(f, "counter value {value} out of roman range (1–4999)")
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Fmt {
    /// Zero-pad decimal to this width.
    pub pad: Option<usize>,
    /// Append ordinal suffix (1st, 2nd, 3rd, 11th, …).
    pub ord: bool,
    /// Roman numerals (lowercase), 1–4999 only.
    pub roman: bool,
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
            roman: false,
            from: 1,
        }
    }
}

impl Fmt {
    /// 0-based index within the applicable set → value.
    pub fn value(self, idx0: usize) -> i64 {
        self.from + idx0 as i64
    }

    pub fn format(self, idx0: usize) -> Result<String, CounterError> {
        let v = self.value(idx0);
        if self.roman {
            return roman(v).ok_or(CounterError::RomanOutOfRange { value: v });
        }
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
        Ok(s)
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

fn roman(v: i64) -> Option<String> {
    if !(1..=4999).contains(&v) {
        return None;
    }
    const TABLE: &[(i64, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = v;
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while n >= val {
            out.push_str(sym);
            n -= val;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f() -> Fmt {
        Fmt::default()
    }

    #[test]
    fn plain_and_from() {
        assert_eq!(f().format(0).unwrap(), "1");
        assert_eq!(f().format(4).unwrap(), "5");
        let from5 = Fmt { from: 5, ..f() };
        assert_eq!(from5.format(0).unwrap(), "5");
        assert_eq!(from5.format(2).unwrap(), "7");
    }

    #[test]
    fn pad() {
        let p = Fmt {
            pad: Some(3),
            ..f()
        };
        assert_eq!(p.format(0).unwrap(), "001");
        assert_eq!(p.format(99).unwrap(), "100");
        assert_eq!(p.format(1233).unwrap(), "1234"); // value longer than pad: untouched
        let neg = Fmt {
            pad: Some(3),
            from: -1,
            ..f()
        };
        assert_eq!(neg.format(0).unwrap(), "-1"); // negative: no padding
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
            assert_eq!(o.format(idx).unwrap(), want, "idx {idx}");
        }
    }

    #[test]
    fn ord_with_pad() {
        let o = Fmt {
            ord: true,
            pad: Some(2),
            ..f()
        };
        assert_eq!(o.format(0).unwrap(), "01st");
        assert_eq!(o.format(10).unwrap(), "11th");
    }

    #[test]
    fn roman_table() {
        let r = Fmt { roman: true, ..f() };
        // (idx0, expected) — value = idx0 + 1.
        let cases = [
            (0, "i"),             // 1
            (3, "iv"),            // 4
            (8, "ix"),            // 9
            (39, "xl"),           // 40
            (89, "xc"),           // 90
            (399, "cd"),          // 400
            (498, "cdxcix"),      // 499
            (899, "cm"),          // 900
            (998, "cmxcix"),      // 999
            (1992, "mcmxciii"),   // 1993
            (4998, "mmmmcmxcix"), // 4999
        ];
        for (idx, want) in cases {
            assert_eq!(r.format(idx).unwrap(), want, "idx {idx}");
        }
        assert!(matches!(
            r.format(4999),
            Err(CounterError::RomanOutOfRange { value: 5000 })
        ));
        let zero = Fmt {
            roman: true,
            from: 0,
            ..f()
        };
        assert!(zero.format(0).is_err());
    }
}
