//! Levelled output: verbosity, ANSI colour gating, column-aware truncation.
//!
//! errors/warnings → stderr, info and above → stdout. Colours are on when
//! the relevant stream is a TTY and not disabled by `--no-color`,
//! `RIFF_NO_COLOR` or `NO_COLOR`. stdout and stderr are gated independently.

use std::io::IsTerminal;

pub const GRAY: &str = "90";
pub const YELLOW: &str = "33";
pub const RED: &str = "31";

#[derive(Clone, Copy, Debug)]
pub struct Out {
    level: u8,
    color_out: bool,
    color_err: bool,
    truncate: bool,
    width: usize,
}

impl Out {
    pub fn new(level: u8, no_color_flag: bool) -> Self {
        let env_off =
            std::env::var_os("RIFF_NO_COLOR").is_some() || std::env::var_os("NO_COLOR").is_some();
        let off = no_color_flag || env_off;
        Self {
            level,
            color_out: !off && std::io::stdout().is_terminal(),
            color_err: !off && std::io::stderr().is_terminal(),
            truncate: level <= 2 && std::io::stdout().is_terminal(),
            width: detect_width(),
        }
    }

    /// For tests: fully controlled environment.
    #[cfg(test)]
    pub fn test(level: u8, color_out: bool, color_err: bool, truncate: bool, width: usize) -> Self {
        Self {
            level,
            color_out,
            color_err,
            truncate,
            width,
        }
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    /// `max(80, terminal width)` columns — the truncation threshold.
    pub fn threshold(&self) -> usize {
        self.width.max(80)
    }

    pub fn info(&self, msg: &str) {
        if self.level >= 1 {
            println!("{msg}");
        }
    }

    pub fn info2(&self, msg: &str) {
        if self.level >= 2 {
            println!("{msg}");
        }
    }

    pub fn dbg(&self, msg: &str) {
        if self.level >= 3 {
            println!("{msg}");
        }
    }

    pub fn warn(&self, msg: &str) {
        if self.level >= 1 {
            let label = paint(self.color_err, YELLOW, "warning:");
            eprintln!("{label} {msg}");
        }
    }

    pub fn error(&self, msg: &str) {
        let label = paint(self.color_err, RED, "error:");
        eprintln!("{label} {msg}");
    }

    /// Default-level per-rename report:
    ///
    /// ```text
    /// old-name
    ///   → new-name
    /// ```
    ///
    /// At level ≥ 2 an execution-order index is prefixed.
    pub fn rename_report(&self, idx: Option<usize>, old: &str, new: &str) {
        if self.level < 1 {
            return;
        }
        let o = self.trunc(old);
        let n = self.trunc(new);
        let numbered = self.level >= 2;
        let old_line = match (idx, numbered) {
            (Some(i), true) => format!("{i:>3}: {}", paint(self.color_out, GRAY, &o)),
            _ => paint(self.color_out, GRAY, &o),
        };
        let pad = if numbered { "     " } else { "  " };
        println!("{old_line}");
        println!("{pad}→ {n}");
    }

    /// Cycle-breaking temp step (§9.2), shown dimmed at level ≥ 2 only.
    pub fn temp_report(&self, idx: usize, from: &str, to: &str) {
        if self.level < 2 {
            return;
        }
        let line1 = format!("{idx:>3}: {}", self.trunc(from));
        let line2 = format!("     → {}", self.trunc(to));
        println!("{}", paint(self.color_out, GRAY, &line1));
        println!("{}", paint(self.color_out, GRAY, &line2));
    }

    /// Truncate to the threshold when enabled; otherwise identity.
    pub fn trunc(&self, s: &str) -> String {
        if self.truncate {
            truncate_name(s, self.threshold())
        } else {
            s.to_string()
        }
    }
}

pub fn paint(enabled: bool, code: &str, s: &str) -> String {
    if enabled {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

/// `$COLUMNS` → terminal_size → 80.
pub fn detect_width() -> usize {
    if let Some(c) = std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&c| c > 0)
    {
        return c;
    }
    terminal_size::terminal_size()
        .map(|(w, _)| w.0 as usize)
        .unwrap_or(80)
}

/// Column-aware truncation: keep ~60% head + `…` + ~40% tail, measured in
/// display columns (CJK counts as 2). Short strings pass through unchanged.
pub fn truncate_name(s: &str, t: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if t == 0 {
        return String::new();
    }
    let w = s.width();
    if w <= t {
        return s.to_string();
    }
    let head_t = t * 3 / 5;
    let tail_t = t.saturating_sub(head_t + 1); // room for the ellipsis
    let chars: Vec<char> = s.chars().collect();
    let mut head = String::new();
    let mut cw = 0usize;
    for &c in &chars {
        let cw2 = c.width().unwrap_or(0);
        if cw + cw2 > head_t {
            break;
        }
        head.push(c);
        cw += cw2;
    }
    let mut tail = String::new();
    let mut tw = 0usize;
    for &c in chars.iter().rev() {
        let cw2 = c.width().unwrap_or(0);
        if tw + cw2 > tail_t {
            break;
        }
        tail.insert(0, c);
        tw += cw2;
    }
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_passes_short_strings() {
        assert_eq!(truncate_name("abc", 80), "abc");
        assert_eq!(truncate_name(&"x".repeat(80), 80), "x".repeat(80));
    }

    #[test]
    fn truncation_math() {
        let s = "a".repeat(100);
        let out = truncate_name(&s, 80);
        assert_eq!(out.chars().count(), 80);
        assert!(out.starts_with(&"a".repeat(48)));
        assert!(out.contains('…'));
        let tail = out[51..].to_string(); // skip 48 head + 3-byte ellipsis
        assert_eq!(tail.chars().count(), 31);
    }

    #[test]
    fn truncation_cjk_columns() {
        // 50 CJK chars = 100 columns > 80. With even-width chars an even
        // threshold can't be filled exactly (head+tail even, +1 odd): 79 or 80.
        let s = "中".repeat(50);
        let out = truncate_name(&s, 80);
        use unicode_width::UnicodeWidthStr;
        assert!((79..=80).contains(&out.width()));
        assert!(out.contains('…'));
    }

    #[test]
    fn truncation_cjk_boundary() {
        // 40 CJK = 80 cols exactly: untouched.
        let s = "中".repeat(40);
        assert_eq!(truncate_name(&s, 80), s);
        // 41 CJK = 82 cols: even-width chars leave one column of slack.
        let s = "中".repeat(41);
        let out = truncate_name(&s, 80);
        use unicode_width::UnicodeWidthStr;
        assert!((79..=80).contains(&out.width()));
    }

    #[test]
    fn paint_gating() {
        assert_eq!(paint(false, GRAY, "x"), "x");
        assert_eq!(paint(true, GRAY, "x"), "\x1b[90mx\x1b[0m");
    }

    #[test]
    fn report_levels() {
        let o = Out::test(0, false, false, false, 80);
        o.rename_report(None, "a", "b"); // nothing printed, no panic
        let o = Out::test(1, false, false, false, 80);
        let o2 = Out::test(2, false, false, false, 80);
        let o3 = Out::test(3, false, false, false, 80);
        for o in [o, o2, o3] {
            o.rename_report(Some(7), "a", "b");
        }
    }
}
