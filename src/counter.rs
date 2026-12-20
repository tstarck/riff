//! Counter rendering: replace hash mark runs with a number
//!
//! The counter index itself is decided by the caller; this module only renders
//! values into the hash runs.

#[derive(Debug, Clone, Copy)]
pub struct Fmt {
    /// Padding character
    pub pad_char: char,
    /// Append ordinal suffix (1st, 2nd, 3rd, 11th, …).
    pub ord: bool,
    /// Initial counter value
    pub from: i64,
    /// Increment per file
    pub step: i64,
}

impl Default for Fmt {
    /// The default counter: decimal, zero-padded, no ordinal suffix, starting
    /// at 1 and stepping by 1.
    fn default() -> Self {
        Self {
            pad_char: '0',
            ord: false,
            from: 1,
            step: 1,
        }
    }
}

impl Fmt {
    /// Zero based index within the applicable set → value.
    pub fn value(self, idx0: usize) -> i64 {
        self.from + idx0 as i64 * self.step
    }

    /// Replace every hash mark run in `text` with the counter for `idx0`. Each
    /// run is padded to its own width. Negative values are not padded, and a
    /// value wider than the run is never truncated. Add ordinal suffix when
    /// `ord` is set.
    pub fn render(self, text: &str, idx0: usize) -> String {
        let v = self.value(idx0);
        let num = v.to_string();
        let suffix = if self.ord { ordinal_suffix(v) } else { "" };
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('#') {
            out.push_str(&rest[..at]);
            let width = rest[at..].bytes().take_while(|&b| b == b'#').count();
            let n = num.chars().count();
            if v >= 0 && n < width {
                out.extend(std::iter::repeat_n(self.pad_char, width - n));
            }
            out.push_str(&num);
            out.push_str(suffix);
            rest = &rest[at + width..];
        }
        out.push_str(rest);
        out
    }
}

/// Proper English ordinals.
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
        assert_eq!(f().render("#", 0), "1");
        assert_eq!(f().render("#", 4), "5");
        let from5 = Fmt { from: 5, ..f() };
        assert_eq!(from5.render("#", 0), "5");
        assert_eq!(from5.render("#", 2), "7");
    }

    #[test]
    fn run_width_zero_pads() {
        // The run length is the minimum width, zero-padded by default…
        assert_eq!(f().render("###", 0), "001");
        assert_eq!(f().render("###", 99), "100");
        assert_eq!(f().render("#", 0), "1");
        // …and a wider value is never truncated.
        let zero = Fmt { from: 0, ..f() };
        assert_eq!(zero.render("##", 1234), "1234");
    }

    #[test]
    fn pad_char() {
        let u = Fmt { pad_char: '_', ..f() };
        assert_eq!(u.render("###", 0), "__1"); // v = 1, padded to width 3
        assert_eq!(u.render("###", 41), "_42"); // v = 42, one pad char
        assert_eq!(u.render("###", 99), "100"); // v = 100 fills the width
        assert_eq!(u.render("###", 999), "1000"); // v = 1000 overflows: untouched
    }

    #[test]
    fn step() {
        let s2 = Fmt { step: 2, ..f() };
        assert_eq!(s2.render("#", 0), "1");
        assert_eq!(s2.render("#", 1), "3");
        assert_eq!(s2.render("#", 2), "5");
        let down = Fmt { from: 10, step: -2, ..f() };
        assert_eq!(down.render("#", 0), "10");
        assert_eq!(down.render("#", 1), "8");
        let flat = Fmt { step: 0, ..f() };
        assert_eq!(flat.render("#", 0), "1");
        assert_eq!(flat.render("#", 7), "1"); // step:0 → constant
    }

    #[test]
    fn negative_values_are_not_padded() {
        let neg = Fmt { from: -1, ..f() };
        assert_eq!(neg.render("###", 0), "-1");
    }

    #[test]
    fn all_runs_get_the_same_value() {
        // Each run is padded to its own width.
        assert_eq!(f().render("#-#", 0), "1-1");
        assert_eq!(f().render("#-##", 0), "1-01");
    }

    #[test]
    fn no_runs_passes_text_through() {
        assert_eq!(f().render("-copy", 3), "-copy");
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
            assert_eq!(o.render("#", idx), want, "idx {idx}");
        }
    }

    #[test]
    fn ord_suffix_follows_the_padded_number() {
        let o = Fmt { ord: true, ..f() };
        assert_eq!(o.render("###", 0), "001st");
        assert_eq!(o.render("##", 10), "11th");
    }
}
