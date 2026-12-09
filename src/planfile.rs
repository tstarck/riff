//! Plan file
//!
//! A rename pair is a line starting with `<` immediately followed by a line
//! starting with `>` like this:
//!
//! ```
//! < src
//! > dst
//! ```
//!
//! Exactly one space after the marker is stripped. The src name is preserved
//! verbatim (sources are permissive), but the dst filename is trimmed from
//! leading and trailing whitespace with a warning.  NUL or empty-after-trim
//! names are errors on either side.
//!
//! Everything that is not a rename pair is a comment. Comments are retained
//! with their positions at rewrites.
//!
//! Paths in the file are relative to the directory of the plan file.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use crate::name::{self, NameError};
use crate::relpath;

#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    /// Base-relative source name (verbatim).
    pub src: String,
    /// Base-relative destination name (normalized).
    pub dst: String,
    /// 1-based line number of the `<` marker.
    pub line: usize,
}

impl Pair {
    pub fn new(line: usize, src: impl Into<String>, dst: impl Into<String>) -> Self {
        Self {
            src: src.into(),
            dst: dst.into(),
            line,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// The `<` line of pair `idx` (index into `PlanFile::pairs`).
    PairSrc(usize),
    /// The `>` line of pair `idx`.
    PairDst(usize),
    /// Original comment text (no trailing newline).
    Comment(String),
}

/// One parse error (exit 2).
#[derive(Debug, Clone, PartialEq)]
pub struct PlanFileError {
    pub line: usize,
    pub name: String,
    pub reason: NameError,
}

impl fmt::Display for PlanFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}: name {:?}: {}",
            self.line, self.name, self.reason
        )
    }
}

impl std::error::Error for PlanFileError {}

#[derive(Debug, Default)]
pub struct PruneReport {
    pub missing: usize,
    pub same: usize,
    /// One report per dropped pair, in file order.
    pub notes: Vec<String>,
}

#[derive(Debug)]
pub struct ParseOutcome {
    pub file: PlanFile,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct PlanFile {
    /// Parent directory of the plan file; all paths resolve against it.
    #[allow(dead_code)]
    pub base_dir: PathBuf,
    pub pairs: Vec<Pair>,
    lines: Vec<Line>,
    original: String,
    line_ending: &'static str,
    ends_with_newline: bool,
}

/// Strip the marker char and exactly one following space.
fn strip_marker(raw: &str) -> &str {
    raw.strip_prefix(' ').unwrap_or(raw)
}

/// Dst name: strip the marker, then the hygiene pass — trimmed with a warning
/// naming the line.
fn dst_name_from(raw: &str, line: usize) -> Result<(String, Option<String>), PlanFileError> {
    let raw = strip_marker(raw);
    match name::normalize(raw) {
        Ok((n, h)) => Ok((n, name::describe(h, raw))),
        Err(e) => Err(PlanFileError {
            line,
            name: raw.to_string(),
            reason: e,
        }),
    }
}

/// Src name: strip the marker, but keep the name verbatim — sources are
/// permissive (a file may legitimately have leading/trailing whitespace), so
/// hygiene issues are not reported. NUL/newline/empty-after-trim still error.
fn src_name_from(raw: &str, line: usize) -> Result<String, PlanFileError> {
    let raw = strip_marker(raw);
    match name::check(raw) {
        Ok((n, _)) => Ok(n),
        Err(e) => Err(PlanFileError {
            line,
            name: raw.to_string(),
            reason: e,
        }),
    }
}

pub fn parse(text: &str, base_dir: PathBuf) -> Result<ParseOutcome, PlanFileError> {
    let raw_lines: Vec<&str> = text.lines().collect();
    let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let ends_with_newline = text.is_empty() || text.ends_with('\n');

    let mut file = PlanFile {
        base_dir,
        pairs: Vec::new(),
        lines: Vec::with_capacity(raw_lines.len()),
        original: text.to_string(),
        line_ending,
        ends_with_newline,
    };
    let mut warnings: Vec<String> = Vec::new();

    let mut i = 0;
    while i < raw_lines.len() {
        let line = raw_lines[i];
        let ln = i + 1;
        if let Some(rest) = line.strip_prefix('<') {
            if i + 1 < raw_lines.len() && raw_lines[i + 1].starts_with('>') {
                let src = src_name_from(rest, ln)?;
                let (dst, w) = dst_name_from(&raw_lines[i + 1][1..], ln + 1)?;
                if let Some(w) = w {
                    warnings.push(format!("line {}: {w}", ln + 1));
                }
                let idx = file.pairs.len();
                file.pairs.push(Pair::new(ln, src, dst));
                file.lines.push(Line::PairSrc(idx));
                file.lines.push(Line::PairDst(idx));
                i += 2;
                continue;
            } else {
                warnings.push(format!(
                    "line {ln}: dangling '<' marker (next line is not '>'), ignored"
                ));
                file.lines.push(Line::Comment(line.to_string()));
                i += 1;
                continue;
            }
        }
        if line.starts_with('>') {
            warnings.push(format!(
                "line {ln}: orphan '>' marker (previous line is not '<'), ignored"
            ));
            file.lines.push(Line::Comment(line.to_string()));
        } else {
            file.lines.push(Line::Comment(line.to_string()));
        }
        i += 1;
    }

    Ok(ParseOutcome { file, warnings })
}

impl PlanFile {
    /// A fresh, empty plan file. Uses LF endings and a trailing newline; the
    /// content is built by `push_pair`.
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            pairs: Vec::new(),
            lines: Vec::new(),
            original: String::new(),
            line_ending: "\n",
            ends_with_newline: true,
        }
    }

    /// Append a pair. Blank lines separate pairs for readability — they are not
    /// syntax. `Pair.line` is the 1-based line number the `<` marker will have
    /// once rendered, so replay diagnostics name real lines.
    pub fn push_pair(&mut self, src: impl Into<String>, dst: impl Into<String>) {
        if !self.lines.is_empty() {
            self.lines.push(Line::Comment(String::new()));
        }
        let line = self.lines.len() + 1;
        let idx = self.pairs.len();
        self.pairs.push(Pair::new(line, src, dst));
        self.lines.push(Line::PairSrc(idx));
        self.lines.push(Line::PairDst(idx));
    }

    /// Reconstruct the file text from the current line list.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (i, l) in self.lines.iter().enumerate() {
            match l {
                Line::PairSrc(idx) => {
                    out.push('<');
                    out.push(' ');
                    out.push_str(&self.pairs[*idx].src);
                }
                Line::PairDst(idx) => {
                    out.push('>');
                    out.push(' ');
                    out.push_str(&self.pairs[*idx].dst);
                }
                Line::Comment(c) => out.push_str(c),
            }
            if i + 1 < self.lines.len() || self.ends_with_newline {
                out.push_str(self.line_ending);
            }
        }
        out
    }

    /// True if a rewrite would change the file's bytes (pair pruned or a
    /// name trimmed/normalized).
    pub fn changed(&self) -> bool {
        self.render() != self.original
    }

    /// Drop pairs per the given flags; `disk` maps base-relative dir →
    /// on-disk names (directories absent from the map count as missing).
    /// A pair pruned as missing is not also counted as same.
    pub fn prune(
        &mut self,
        disk: &BTreeMap<String, BTreeSet<String>>,
        prune_missing: bool,
        prune_same: bool,
    ) -> PruneReport {
        let mut rep = PruneReport::default();
        if !(prune_missing || prune_same) {
            return rep;
        }
        let mut drop = vec![false; self.pairs.len()];
        for (idx, p) in self.pairs.iter().enumerate() {
            if prune_missing {
                let sp = relpath::split(&p.src);
                let present = disk.get(sp.dir()).map(|s| s.contains(sp.name())).unwrap_or(false);
                if !present {
                    drop[idx] = true;
                    rep.missing += 1;
                    rep.notes
                        .push(format!("pruned (missing): {} (line {})", p.src, p.line));
                    continue;
                }
            }
            if prune_same && p.src == p.dst {
                drop[idx] = true;
                rep.same += 1;
                rep.notes
                    .push(format!("pruned (same): {} (line {})", p.src, p.line));
            }
        }
        if drop.iter().any(|&d| d) {
            self.lines
                .retain(|l| !matches!(l, Line::PairSrc(i) | Line::PairDst(i) if drop[*i]));
            let mut remap = vec![0usize; self.pairs.len()];
            let mut pairs = Vec::with_capacity(self.pairs.len());
            for (idx, p) in self.pairs.iter().enumerate() {
                remap[idx] = pairs.len();
                if !drop[idx] {
                    pairs.push(p.clone());
                }
            }
            // The lines still reference old pair indices; renumber them.
            for l in &mut self.lines {
                match l {
                    Line::PairSrc(i) => *i = remap[*i],
                    Line::PairDst(i) => *i = remap[*i],
                    Line::Comment(_) => {}
                }
            }
            self.pairs = pairs;
        }
        rep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Result<ParseOutcome, PlanFileError> {
        super::parse(text, PathBuf::from("/base"))
    }

    #[test]
    fn parse_basic_pairs_and_comments() {
        let text =
            "# my plan\n\n< a.jpg\n> b.jpg\nnote in the middle\n< docs/c.jpg\n> docs/d.jpg\n";
        let o = p(text).unwrap();
        assert_eq!(o.warnings, Vec::<String>::new());
        assert_eq!(o.file.pairs.len(), 2);
        assert_eq!(o.file.pairs[0].src, "a.jpg");
        assert_eq!(o.file.pairs[0].dst, "b.jpg");
        assert_eq!(o.file.pairs[0].line, 3);
        assert_eq!(o.file.pairs[1].src, "docs/c.jpg");
        assert_eq!(o.file.pairs[1].line, 6);
    }

    #[test]
    fn strips_exactly_one_space() {
        let o = p("<a.jpg\n> b.jpg\n").unwrap();
        // no space after the marker: nothing to strip
        assert_eq!(o.file.pairs[0].src, "a.jpg");
        assert_eq!(o.warnings, Vec::<String>::new());
    }

    #[test]
    fn src_whitespace_preserved_dst_trimmed() {
        let o = p("<  a.jpg \n>  b.jpg\n").unwrap();
        // src keeps its whitespace verbatim (leading + trailing); dst is trimmed.
        assert_eq!(o.file.pairs[0].src, " a.jpg ");
        assert_eq!(o.file.pairs[0].dst, "b.jpg");
        // Only the dst line warns; src whitespace is legitimate and silent.
        assert_eq!(o.warnings.len(), 1);
        assert!(
            o.warnings[0].starts_with("line 2: name"),
            "{}",
            o.warnings[0]
        );
        // dst was normalized (the `>  b.jpg` line differs) → rewrite changes it.
        assert!(o.file.changed());
    }

    #[test]
    fn dangling_lt_is_warning() {
        let o = p("< a.jpg\nnot a marker\n").unwrap();
        assert_eq!(o.file.pairs.len(), 0);
        assert_eq!(o.warnings.len(), 1);
        assert!(
            o.warnings[0].starts_with("line 1: dangling '<'"),
            "{}",
            o.warnings[0]
        );
    }

    #[test]
    fn orphan_gt_is_warning() {
        let o = p("> b.jpg\n").unwrap();
        assert_eq!(o.file.pairs.len(), 0);
        assert!(
            o.warnings[0].starts_with("line 1: orphan '>'"),
            "{}",
            o.warnings[0]
        );
    }

    #[test]
    fn nul_name_is_error() {
        let e = p("< a\0.jpg\n> b.jpg\n").unwrap_err();
        assert_eq!(e.line, 1);
        assert_eq!(e.reason, NameError::Nul);
        assert!(e.to_string().starts_with("line 1:"));
    }

    #[test]
    fn empty_after_trim_is_error() {
        assert!(matches!(
            p("<   \n> b.jpg\n").unwrap_err().reason,
            NameError::Empty
        ));
    }

    #[test]
    fn render_roundtrip_byte_identical() {
        let text = "# keep me\n< a.jpg\n> b.jpg\n\n< docs/c.jpg\n> docs/d.jpg\n";
        let o = p(text).unwrap();
        assert!(!o.file.changed());
        assert_eq!(o.file.render(), text);
    }

    #[test]
    fn render_roundtrip_crlf_and_no_trailing_newline() {
        let crlf = "< a.jpg\r\n> b.jpg\r\n";
        let o = p(crlf).unwrap();
        assert_eq!(o.file.render(), crlf);
        let lfs = "< a.jpg\n> b.jpg";
        let o = p(lfs).unwrap();
        assert!(!o.file.ends_with_newline);
        assert_eq!(o.file.render(), lfs);
    }

    #[test]
    fn prune_missing_drops_absent_srcs() {
        let o = p("< a.jpg\n> b.jpg\n< gone.jpg\n> h.jpg\n< docs/c.jpg\n> docs/d.jpg\n").unwrap();
        let mut f = o.file;
        let mut disk = BTreeMap::new();
        disk.insert(String::new(), BTreeSet::from([String::from("a.jpg")]));
        disk.insert("docs".to_string(), BTreeSet::from([String::from("c.jpg")]));
        let rep = f.prune(&disk, true, false);
        assert_eq!((rep.missing, rep.same), (1, 0));
        assert_eq!(f.pairs.len(), 2);
        assert!(f.changed());
        assert!(!f.render().contains("gone.jpg"));
        assert!(f.render().contains("docs/c.jpg"));
    }

    #[test]
    fn prune_same_drops_identity_pairs() {
        let o = p("< a.jpg\n> a.jpg\n< b.jpg\n> c.jpg\n").unwrap();
        let mut f = o.file;
        let rep = f.prune(&BTreeMap::new(), false, true);
        assert_eq!((rep.missing, rep.same), (0, 1));
        assert_eq!(f.pairs.len(), 1);
        assert_eq!(f.pairs[0].src, "b.jpg");
    }

    #[test]
    fn missing_wins_over_same() {
        let o = p("< gone.jpg\n> gone.jpg\n").unwrap();
        let mut f = o.file;
        let rep = f.prune(&BTreeMap::new(), true, true);
        assert_eq!((rep.missing, rep.same), (1, 0));
        assert!(f.pairs.is_empty());
    }

    #[test]
    fn prune_keeps_comments() {
        let o = p("# header\n< a.jpg\n> a.jpg\n# footer\n").unwrap();
        let mut f = o.file;
        let _ = f.prune(&BTreeMap::new(), false, true);
        let rendered = f.render();
        assert_eq!(rendered, "# header\n# footer\n");
    }

    #[test]
    fn empty_file() {
        let o = p("").unwrap();
        assert!(o.file.pairs.is_empty());
        assert_eq!(o.file.render(), "");
        assert!(!o.file.changed());
    }

    #[test]
    fn hand_build_blank_line_between_pairs() {
        let mut f = PlanFile::new(PathBuf::from("/base"));
        f.push_pair("a.jpg", "b.jpg");
        f.push_pair("docs/c.jpg", "docs/d.jpg");
        assert_eq!(
            f.render(),
            "< a.jpg\n> b.jpg\n\n< docs/c.jpg\n> docs/d.jpg\n"
        );
        assert_eq!(f.pairs[0].line, 1);
        assert_eq!(f.pairs[1].line, 4);
    }

    #[test]
    fn hand_build_roundtrips_through_parse() {
        let mut f = PlanFile::new(PathBuf::from("/base"));
        f.push_pair("a.jpg", "b.jpg");
        f.push_pair("docs/c.jpg", "docs/d.jpg");
        let o = super::parse(&f.render(), PathBuf::from("/base")).unwrap();
        assert_eq!(o.file.pairs, f.pairs);
        assert_eq!(o.file.render(), f.render());
        assert!(!o.file.changed());
        assert!(o.warnings.is_empty());
    }

    #[test]
    fn hand_build_empty_file() {
        let f = PlanFile::new(PathBuf::from("/base"));
        assert_eq!(f.render(), "");
        assert!(f.pairs.is_empty());
    }
}
