use crate::counter::Fmt;
use crate::dsl::{CaseHow, CaseWhat, CutSpec, InsertAt, Program, Re, Scope, Step};
use crate::name::{self, NameError};
use crate::relpath;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug)]
pub enum FilterError {
    /// A filter or scope regex failed to compile.
    Regex {
        what: String,
        pattern: String,
        source: regex::Error,
    },
    /// A `for` glob failed to compile.
    Glob {
        pattern: String,
        source: globset::Error,
    },
    /// An `update` replacement references a group the pattern lacks. The
    /// regex crate would substitute an empty string for it (silent data
    /// loss), so it is a plan-time error instead.
    Repl {
        filter: &'static str,
        repl: String,
        detail: String,
    },
    /// A final dst name failed the hygiene pass.
    Name { rel: String, source: NameError },
    /// A filter produced a name containing `/`.
    PathSeparator { rel: String, dst: String },
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterError::Regex {
                what,
                pattern,
                source,
            } => write!(f, "{what} {pattern:?}: {source}"),
            FilterError::Glob { pattern, source } => {
                write!(f, "glob pattern {pattern:?}: {source}")
            }
            FilterError::Repl {
                filter,
                repl,
                detail,
            } => {
                write!(f, "{filter} replacement {repl:?}: {detail}")
            }
            FilterError::Name { rel, source } => write!(f, "{rel}: {source}"),
            FilterError::PathSeparator { rel, dst } => write!(
                f,
                "{rel}: filter result {dst:?} contains a path separator; \
                 renames stay within one directory"
            ),
        }
    }
}

impl std::error::Error for FilterError {}

/// One candidate rename: source and destination paths. Scan- and
/// filter-produced pairs share a directory (renames never cross
/// boundaries); hand-written plan pairs may carry different dirs, which
/// validation rejects by comparing the dir fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePair {
    /// Source path: directory (`""` = base) plus name.
    pub src: relpath::RelativePath,
    /// Destination path (name normalized: trimmed, no NUL/newline,
    /// non-empty).
    pub dst: relpath::RelativePath,
}

impl RenamePair {
    /// Directory of the source path (`""` = base dir).
    pub fn dir(&self) -> &str {
        self.src.dir()
    }
    pub fn src_name(&self) -> &str {
        self.src.name()
    }
    pub fn dst_name(&self) -> &str {
        self.dst.name()
    }

    /// True when the destination differs from the on-disk source.
    pub fn changed(&self) -> bool {
        self.src != self.dst
    }
}

pub struct Filtered {
    /// One result pair per input pair, in input order.
    pub results: Vec<RenamePair>,
    /// Hygiene warnings (names that were trimmed or contain odd/double
    /// whitespace), in input order.
    pub warnings: Vec<String>,
}

/// A `for` scope compiled to a matcher over the base-relative path.
enum ScopeM {
    Re(regex::Regex),
    Glob(globset::GlobMatcher),
}

impl ScopeM {
    fn matches(&self, rel: &str) -> bool {
        match self {
            ScopeM::Re(re) => re.is_match(rel),
            ScopeM::Glob(g) => g.is_match(rel),
        }
    }
}

/// One step with its scope compiled; `Op` holds the mutable state (the
/// insert counter index) separately so the scope is uniformly accessible.
struct Compiled {
    scope: Option<ScopeM>,
    op: Op,
}

enum Op {
    Insert {
        text: String,
        at: InsertTarget,
        fmt: Fmt,
        /// 0-based index into the entries this insert has applied to.
        idx: usize,
    },
    Cut {
        spec: CutSpec,
    },
    Update {
        re: regex::Regex,
        repl: String,
    },
    Delete {
        re: regex::Regex,
    },
    Case {
        how: CaseHow,
        what: CaseWhat,
        /// Custom separator characters or `None` for the default set.
        sep: Option<regex::Regex>,
        /// How many dot-separated parts the extension spans.
        depth: usize,
    },
    Squash,
}

/// Where `insert` places its text, with the anchor pattern compiled.
enum InsertTarget {
    Static(i64),
    /// The first match of `re`: `before` picks its start, `after` its end.
    Match { re: regex::Regex, before: bool },
}

fn compile_re(re: &Re, ignore_case: bool, what: &'static str) -> Result<regex::Regex, FilterError> {
    regex::RegexBuilder::new(&re.pat)
        .case_insensitive(ignore_case || re.inline_ci)
        .build()
        .map_err(|source| FilterError::Regex {
            what: what.to_string(),
            pattern: re.pat.clone(),
            source,
        })
}

fn compile_scope(scope: &Scope, ignore_case: bool) -> Result<ScopeM, FilterError> {
    match scope {
        Scope::Re(re) => Ok(ScopeM::Re(compile_re(re, ignore_case, "scope pattern")?)),
        Scope::Glob(pat) => {
            // `*` and `?` do not cross `/`; only `**` does
            let g = globset::GlobBuilder::new(pat)
                .case_insensitive(ignore_case)
                .literal_separator(true)
                .build()
                .map_err(|source| FilterError::Glob {
                    pattern: pat.clone(),
                    source,
                })?;
            Ok(ScopeM::Glob(g.compile_matcher()))
        }
    }
}

/// Reject `update` replacement strings that reference a missing group.
/// Unbraced refs greedily consume `[A-Za-z0-9_]+`: `$1a` is the group
/// *named* `1a`, `$1` is index 1, `$0` is the whole match, `$$` a literal
/// dollar.
fn validate_repl(re: &regex::Regex, repl: &str, filter: &'static str) -> Result<(), FilterError> {
    let max_group = re.captures_len() - 1; // group 0 = whole match
    let names: Vec<&str> = re.capture_names().flatten().collect();
    let err = |detail: String| FilterError::Repl {
        filter,
        repl: repl.to_string(),
        detail,
    };
    let b = repl.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'$' {
            i += 1;
            continue;
        }
        i += 1;
        if i >= b.len() {
            break; // bare trailing `$`
        }
        if b[i] == b'$' {
            i += 1; // `$$` → literal
            continue;
        }
        let start = i;
        if b[i] == b'{' {
            i += 1;
            while i < b.len() && b[i] != b'}' {
                i += 1;
            }
            if i >= b.len() {
                break; // unclosed `${` — the crate treats it as literal
            }
            let name = &repl[start + 1..i];
            i += 1;
            if let Ok(n) = name.parse::<usize>() {
                if n > max_group {
                    return Err(err(format!(
                        "references group {n}, but the pattern has {max_group} group(s)"
                    )));
                }
            } else if !names.contains(&name) {
                return Err(err(format!(
                    "references unknown group name {name:?} (named groups: {})",
                    names.join(", ")
                )));
            }
        } else if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let token = &repl[start..i];
            if let Ok(n) = token.parse::<usize>() {
                if n > max_group {
                    return Err(err(format!(
                        "references group {n}, but the pattern has {max_group} group(s)"
                    )));
                }
            } else if !names.contains(&token) {
                return Err(err(format!(
                    "references unknown group name {token:?} (named groups: {})",
                    names.join(", ")
                )));
            }
        }
        // `$` before anything else: literal.
    }
    Ok(())
}



/// Insert `text` before the char at index `pos`. Returns `false` if filename is
/// too short for position.
fn insert_at_char(name: &mut String, pos: i64, text: &str) -> bool {
    let n = name.chars().count() as i64;
    let at = resolve_pos(pos, n);
    if !(0..=n).contains(&at) {
        return false;
    }
    let mut chars = name.chars();
    let head: String = chars.by_ref().take(at as usize).collect();
    let tail: String = chars.collect();
    name.clear();
    name.push_str(&head);
    name.push_str(text);
    name.push_str(&tail);
    true
}

/// Resolve a possibly-negative position to a 0-based index; `n` is the char count.
fn resolve_pos(p: i64, n: i64) -> i64 {
    if p < 0 { n + p } else { p }
}

/// Remove chars `s..e` (clamped by the caller).
fn remove_char_range(name: &mut String, s: usize, e: usize) {
    let mut chars = name.chars();
    let head: String = chars.by_ref().take(s).collect();
    for _ in 0..(e - s) {
        chars.next();
    }
    let tail: String = chars.collect();
    name.clear();
    name.push_str(&head);
    name.push_str(&tail);
}

/// Legacy `tc=f`: ucfirst + capitalize the word char after every
/// separator (`\s _ , : ; - ( ) [ ]`).
fn title_after_sep(name: &str, sep_re: &regex::Regex) -> String {
    let mut chars = name.chars();
    let first = match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>(),
        None => return String::new(),
    };
    let mut out = first;
    out.extend(chars);
    sep_re
        .replace_all(&out, |caps: &regex::Captures| {
            format!("{}{}", &caps[1], caps[2].to_uppercase())
        })
        .into_owned()
}



/// Curated mappings for Latin chars with no canonical decomposition (the
/// rest are handled by NFD → strip-Mn; see `decompose_strip`).
fn translit(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'Æ' => "AE",
        'æ' => "ae",
        'Œ' => "OE",
        'œ' => "oe",
        'ð' => "d",
        'Ð' => "D",
        'þ' => "th",
        'Þ' => "TH",
        'ı' => "i",
        'ø' => "o",
        'Ø' => "O",
        'ſ' => "s",
        'ƒ' => "f",
        'Ƒ' => "F",
        _ => return None,
    })
}

/// NFD → drop combining marks (Mn) → keep the bases. Some only when at
/// least one mark was stripped *and* every base is Latin — otherwise the
/// char is returned unchanged (non-Latin scripts stay untouched, and
/// sequences like Hangul jamo have no Mn to strip).
fn decompose_strip(c: char) -> Option<String> {
    let dec: Vec<char> = c.nfd().collect();
    if dec.len() <= 1 {
        return None;
    }
    let bases: Vec<char> = dec
        .iter()
        .copied()
        .filter(|ch| !is_combining_mark(*ch))
        .collect();
    if bases.len() == dec.len() || bases.iter().any(|ch| !is_latin(*ch)) {
        return None;
    }
    // NFC after stripping is an identity (no combining chars remain), so
    // the bases alone are the normal form.
    Some(bases.iter().collect())
}

/// True for the Mn (combining mark) characters that can appear in an NFD
/// decomposition. std has no general-category query on `char`; the NFD of a
/// character whose base is Latin only ever yields marks from these four
/// blocks (Diacritical Marks + its Extended/Supplement/Symbols ranges).
fn is_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
    )
}

fn is_latin(c: char) -> bool {
    matches!(
        c,
        'A'..='Z'
            | 'a'..='z'
            | '\u{00C0}'..='\u{00FF}' // Latin-1 Supplement
            | '\u{0100}'..='\u{017F}' // Latin Ext-A
            | '\u{0180}'..='\u{024F}' // Latin Ext-B
    )
}

/// Full ASCII transliteration of Latin scripts (replaces legacy `j`):
/// curated table first, then NFD → strip-Mn for the rest; everything else
/// (including all non-Latin scripts) passes through unchanged.
fn squash(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if let Some(rep) = translit(c) {
            out.push_str(rep);
        } else if let Some(base) = decompose_strip(c) {
            out.push_str(&base);
        } else {
            out.push(c);
        }
    }
    out
}

/// Run the program over `pairs` (in scan order) and produce one result
/// pair per input pair. Scopes and name ops act on the evolving
/// destination name; `src` passes through untouched.
pub fn apply(
    program: &Program,
    pairs: &[RenamePair],
    ignore_case: bool,
) -> Result<Filtered, FilterError> {
    let mut steps: Vec<Compiled> = Vec::with_capacity(program.steps.len());
    for st in &program.steps {
        let (op, scope) = match st {
            Step::Insert {
                text,
                at,
                pad,
                ord,
                from,
                step,
                scope,
            } => {
                let at = match at {
                    InsertAt::Static(p) => InsertTarget::Static(*p),
                    InsertAt::After(re) => InsertTarget::Match {
                        re: compile_re(re, ignore_case, "insert pattern")?,
                        before: false,
                    },
                    InsertAt::Before(re) => InsertTarget::Match {
                        re: compile_re(re, ignore_case, "insert pattern")?,
                        before: true,
                    },
                };
                (
                    Op::Insert {
                        text: text.clone(),
                        at,
                        fmt: Fmt {
                            pad_char: pad.unwrap_or('0'),
                            ord: *ord,
                            from: *from,
                            step: *step,
                        },
                        idx: 0,
                    },
                    scope.as_ref(),
                )
            }
            Step::Cut { spec, scope } => (Op::Cut { spec: *spec }, scope.as_ref()),
            Step::Update { re, repl, scope } => {
                let re = compile_re(re, ignore_case, "update pattern")?;
                validate_repl(&re, repl, "update")?;
                (
                    Op::Update {
                        re,
                        repl: repl.clone(),
                    },
                    scope.as_ref(),
                )
            }
            Step::Delete { re, scope } => (
                Op::Delete {
                    re: compile_re(re, ignore_case, "delete pattern")?,
                },
                scope.as_ref(),
            ),
            Step::Case {
                how,
                what,
                sep,
                depth,
                scope,
            } => {
                // Custom `sep:<chars>`: same shape as the default regex
                // (one separator char, one word char), curated set replaced.
                let sep = match sep {
                    Some(s) => {
                        let class: String = s
                            .chars()
                            .map(|c| regex::escape(&c.to_string()))
                            .collect();
                        let pat = format!("([{class}])({w})", w = r"\w");
                        Some(
                            regex::Regex::new(&pat).map_err(|source| FilterError::Regex {
                                what: "case sep:".to_string(),
                                pattern: pat,
                                source,
                            })?,
                        )
                    }
                    None => None,
                };
                (
                    Op::Case {
                        how: *how,
                        what: *what,
                        sep,
                        depth: *depth,
                    },
                    scope.as_ref(),
                )
            }
            Step::Squash { scope } => (Op::Squash, scope.as_ref()),
        };
        steps.push(Compiled {
            scope: scope.map(|s| compile_scope(s, ignore_case)).transpose()?,
            op,
        });
    }

    let sep_re = regex::Regex::new(r"([\s_,:;()\[\]-])(\w)").expect("static regex compiles");

    let mut results: Vec<RenamePair> = Vec::with_capacity(pairs.len());
    let mut warnings: Vec<String> = Vec::new();

    for p in pairs {
        let src = p.src.clone();
        let dir = p.dir().to_string();
        let mut name = p.dst_name().to_string();

        // Scope is evaluated against the *current* dst path: preceding steps
        // may have changed the name part. Built on demand, invalidated when
        // the name changes.
        let mut rel_path: Option<String> = None;

        for step in steps.iter_mut() {
            if let Some(scope) = &step.scope {
                let path = rel_path.get_or_insert_with(|| {
                    if dir.is_empty() {
                        name.clone()
                    } else {
                        format!("{dir}/{name}")
                    }
                });
                if !scope.matches(path) {
                    continue;
                }
            }
            let mut changed = false;
            match &mut step.op {
                Op::Insert {
                    text,
                    at,
                    fmt,
                    idx,
                } => {
                    // A match anchor that found nothing yields `None` — skip
                    // before the counter is touched. A position the name does
                    // not have is rejected: name unchanged, counter unspent.
                    let pos = match at {
                        InsertTarget::Static(p) => Some(*p),
                        InsertTarget::Match { re, before } => re
                            .find(&name)
                            .map(|m| (if *before { m.start() } else { m.end() }) as i64),
                    };
                    if let Some(pos) = pos {
                        let replacement = fmt.render(text, *idx);
                        if insert_at_char(&mut name, pos, &replacement) {
                            *idx += 1;
                            changed = !replacement.is_empty();
                        }
                    }
                }
                Op::Cut { spec } => {
                    let n = name.chars().count() as i64;
                    let (lo, hi) = match *spec {
                        CutSpec::Span { anchor, count } => {
                            // Resolve and clamp the anchor first; the region is
                            // the half-open span between it and anchor+count.
                            let a = resolve_pos(anchor, n).clamp(0, n);
                            if count >= 0 {
                                (a, a + count)
                            } else {
                                (a + count, a)
                            }
                        }
                        CutSpec::Range { from, to } => (resolve_pos(from, n), resolve_pos(to, n)),
                    };
                    let lo = lo.clamp(0, n);
                    let hi = hi.clamp(0, n);
                    if lo < hi {
                        remove_char_range(&mut name, lo as usize, hi as usize);
                        changed = true;
                    }
                }
                Op::Update { re, repl } => {
                    let new = re.replace_all(&name, repl.as_str()).into_owned();
                    if new != name {
                        name = new;
                        changed = true;
                    }
                }
                Op::Delete { re } => {
                    let new = re.replace_all(&name, "").into_owned();
                    if new != name {
                        name = new;
                        changed = true;
                    }
                }
                Op::Case {
                    how,
                    what,
                    sep,
                    depth,
                } => {
                    let case = |s: &str| match how {
                        CaseHow::Lower => s.to_lowercase(),
                        CaseHow::Upper => s.to_uppercase(),
                        CaseHow::Title => {
                            title_after_sep(s, sep.as_ref().unwrap_or(&sep_re))
                        }
                    };
                    let new = match what {
                        CaseWhat::All => case(&name),
                        CaseWhat::Stem => {
                            let (s, e) = name::split_ext_n(&name, *depth);
                            format!("{}{}", case(s), e)
                        }
                        CaseWhat::Ext => {
                            let (s, e) = name::split_ext_n(&name, *depth);
                            format!("{}{}", s, case(e))
                        }
                    };
                    if new != name {
                        name = new;
                        changed = true;
                    }
                }
                Op::Squash => {
                    let new = squash(&name);
                    if new != name {
                        name = new;
                        changed = true;
                    }
                }
            }
            if changed {
                rel_path = None;
            }
        }

        let (dst, hygiene) = name::normalize(&name).map_err(|source| FilterError::Name {
            rel: src.to_string(),
            source,
        })?;
        if dst.contains('/') {
            return Err(FilterError::PathSeparator {
                rel: src.to_string(),
                dst,
            });
        }
        if let Some(w) = name::describe(hygiene, &dst) {
            warnings.push(format!("{src}: {w}"));
        }
        results.push(RenamePair {
            src,
            dst: relpath::RelativePath::new(dir, dst),
        });
    }

    Ok(Filtered { results, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl;

    fn pairs(names: &[&str]) -> Vec<RenamePair> {
        names
            .iter()
            .map(|n| RenamePair {
                src: relpath::split(n),
                dst: relpath::split(n),
            })
            .collect()
    }

    fn run(tokens: &[&str], names: &[&str]) -> Result<Filtered, FilterError> {
        let tokens: Vec<String> = tokens.iter().map(|s| s.to_string()).collect();
        let prog = dsl::parse(&tokens).expect("dsl parses");
        apply(&prog, &pairs(names), false)
    }

    fn dsts(f: &Filtered) -> Vec<&str> {
        f.results.iter().map(|r| r.dst_name()).collect()
    }

    // ---- insert ----

    #[test]
    fn insert_after_dollar_appends() {
        // There is no default position; appending is `after /$/` — a zero-width
        // match at the end of the name, so the text lands past the last char.
        let f = run(&["insert", "-x", "after", "/$/"], &["a.txt"]).unwrap();
        assert_eq!(dsts(&f), vec!["a.txt-x"]);
    }

    #[test]
    fn insert_at_position() {
        let f = run(&["insert", "XX", "@1"], &["abcd"]).unwrap();
        assert_eq!(dsts(&f), vec!["aXXbcd"]);
    }

    #[test]
    fn insert_negative_position_counts_from_end() {
        let f = run(&["insert", "X", "@-1"], &["abcd"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcXd"]);
    }

    #[test]
    fn insert_past_end_skips() {
        // No char 50 exists: the file simply doesn't have the position, so it
        // is skipped — not clamped into an accidental append.
        let f = run(&["insert", "X", "@50"], &["ab"]).unwrap();
        assert_eq!(dsts(&f), vec!["ab"]);
    }

    #[test]
    fn insert_beyond_front_skips() {
        let f = run(&["insert", "X", "@-50"], &["ab"]).unwrap();
        assert_eq!(dsts(&f), vec!["ab"]);
    }

    #[test]
    fn insert_at_exact_end_appends() {
        // Position `n` (one past the last char index) is the boundary the
        // range allows: it appends.
        let f = run(&["insert", "X", "@2"], &["ab"]).unwrap();
        assert_eq!(dsts(&f), vec!["abX"]);
    }

    #[test]
    fn insert_skipped_position_spares_counter() {
        // "ab" lacks position 5 and spends no number; "abcdef" has it and
        // gets 1.
        let f = run(&["insert", "#", "@5"], &["ab", "abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["ab", "abcde1f"]);
    }

    #[test]
    fn insert_every_hash_run_gets_the_counter() {
        // `##` is one run → one counter value, zero-padded to the run width.
        let f = run(&["insert", "pic-##", "@0"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["pic-01a", "pic-02b"]);
        // two separate runs → the same value in both, each at its own width
        let f = run(&["insert", "#-#", "@0"], &["a"]).unwrap();
        assert_eq!(dsts(&f), vec!["1-1a"]);
    }

    #[test]
    fn insert_counter_modifiers() {
        // The run width replaces the old numeric `pad:N`.
        let f = run(&["insert", "###", "@0"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["001a", "002b"]);
        // `pad:C` pads with a character instead of zero.
        let f = run(&["insert", "###", "@0", "pad:_"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["__1a", "__2b"]);
        // `step:M` increments by M.
        let f = run(&["insert", "#", "@0", "step:2"], &["a", "b", "c"]).unwrap();
        assert_eq!(dsts(&f), vec!["1a", "3b", "5c"]);
        let f = run(
            &["insert", "#", "@0", "ord", "from:1"],
            &["a", "b", "c", "d", "e"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["1sta", "2ndb", "3rdc", "4thd", "5the"]);
    }

    #[test]
    fn insert_counter_wider_than_run_expands() {
        // The run width is a minimum: 100 is not truncated to fit `##`.
        let f = run(&["insert", "##", "@0", "from:99"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["99a", "100b"]);
    }

    #[test]
    fn insert_counter_is_per_step() {
        // Two inserts each keep their own counter.
        let f = run(&["insert", "#", "@0", "insert", "#", "@0"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["11a", "22b"]);
    }

    #[test]
    fn insert_after_and_before_match() {
        let f = run(
            &["insert", ".bak", "after", "/photo/"],
            &["photo.jpg", "note.txt"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["photo.bak.jpg", "note.txt"]);
        let f = run(&["insert", "-copy", "before", "/\\.jpg/"], &["photo.jpg"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo-copy.jpg"]);
    }

    #[test]
    fn insert_anchor_first_match_only() {
        // "banana": the first `a` sits at index 1; insert once, after it.
        let f = run(&["insert", "X", "after", "/a/"], &["banana"]).unwrap();
        assert_eq!(dsts(&f), vec!["baXnana"]);
    }

    #[test]
    fn insert_anchor_inline_i_flag() {
        let f = run(&["insert", "x", "after", "/a/i"], &["A"]).unwrap();
        assert_eq!(dsts(&f), vec!["Ax"]);
    }

    #[test]
    fn insert_anchor_no_match_skips_and_spares_counter() {
        // An unmatched file is unchanged and spends no number: the next
        // matching file still gets 1.
        let f = run(&["insert", "#", "after", "/x/"], &["ax", "b", "cx"]).unwrap();
        assert_eq!(dsts(&f), vec!["ax1", "b", "cx2"]);
    }

    // ---- cut ----

    #[test]
    fn cut_span() {
        // `1+2`: anchor 1, remove 2 rightward → drop "bc".
        let f = run(&["cut", "1+2"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["adef"]);
        // `3-2`: anchor 3, remove 2 leftward → same region [1,3) → "adef".
        let f = run(&["cut", "3-2"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["adef"]);
        // `-2+1`: anchor 2-from-end (offset 4 = 'e'), remove 1 → "abcdf".
        let f = run(&["cut", "-2+1"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcdf"]);
    }

    #[test]
    fn cut_span_tag_removal() {
        // Motivating case: anchor 4-from-the-end (the '.' of ".mp3"), cut 6
        // leftward removes "efghij" — works for any title length.
        let f = run(&["cut", "-4-6"], &["abcdefghij.mp3"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcd.mp3"]);
    }

    #[test]
    fn cut_range() {
        // `1..3`: half-open [1,3) → drop "bc".
        let f = run(&["cut", "1..3"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["adef"]);
        // Negative endpoints resolve from the end: [-3,-1) = [3,5) → drop "de".
        let f = run(&["cut", "-3..-1"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcf"]);
    }

    #[test]
    fn cut_clamps_to_name() {
        // anchor past the end → silent no-op
        let f = run(&["cut", "99+5"], &["abc"]).unwrap();
        assert_eq!(dsts(&f), vec!["abc"]);
        // count runs past the end
        let f = run(&["cut", "1+99"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["a"]);
        // anchor beyond the front clamps to 0
        let f = run(&["cut", "-99+1"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["bcdef"]);
        // empty and inverted ranges are no-ops
        let f = run(&["cut", "2..2"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcdef"]);
        let f = run(&["cut", "4..2"], &["abcdef"]).unwrap();
        assert_eq!(dsts(&f), vec!["abcdef"]);
    }

    // ---- update / delete ----

    #[test]
    fn update_backrefs() {
        let f = run(&["update", "/(\\d+)(\\d+)/", "$2-$1"], &["a12b34c"]).unwrap();
        assert_eq!(dsts(&f), vec!["a2-1b4-3c"]);
    }

    #[test]
    fn update_case_insensitive_flag() {
        let f = run(&["update", "/A/i", "z"], &["aA"]).unwrap();
        assert_eq!(dsts(&f), vec!["zz"]);
    }

    #[test]
    fn update_bad_group_ref_is_an_error() {
        let f = run(&["update", "/(\\d+)/", "$5"], &["a1"]);
        assert!(matches!(f, Err(FilterError::Repl { .. })));
        let f = run(&["update", "/(?<x>\\d+)/", "${nope}"], &["a1"]);
        assert!(matches!(f, Err(FilterError::Repl { .. })));
    }

    #[test]
    fn update_valid_refs_pass() {
        // $0 = whole match, $1 = group 1, named group
        let f = run(&["update", "/(\\d+)/", "$0|$1"], &["a1"]).unwrap();
        assert_eq!(dsts(&f), vec!["a1|1"]);
        let f = run(&["update", "/(?<n>\\d+)/", "${n}!"], &["a1"]).unwrap();
        assert_eq!(dsts(&f), vec!["a1!"]);
    }

    #[test]
    fn delete_all_matches() {
        let f = run(&["delete", "/-copy\\d+/"], &["a-copy2.txt", "b.txt"]).unwrap();
        assert_eq!(dsts(&f), vec!["a.txt", "b.txt"]);
    }

    // ---- case filters ----

    #[test]
    fn case_low_upper_unicode() {
        let f = run(&["case", "low"], &["Straße.TXT"]).unwrap();
        assert_eq!(dsts(&f), vec!["straße.txt"]);
        // std maps ß → "SS" (Unicode case mapping, on the allow-list)
        let f = run(&["case", "up"], &["straße"]).unwrap();
        assert_eq!(dsts(&f), vec!["STRASSE"]);
    }

    #[test]
    fn case_title_after_separator_default() {
        let f = run(&["case", "title"], &["hello world_foo-bar (x)"]).unwrap();
        assert_eq!(dsts(&f), vec!["Hello World_Foo-Bar (X)"]);
    }

    #[test]
    fn case_ext_and_stem_targets() {
        // Last dot splits: `.tar` stays in the stem.
        let f = run(&["case", "up", "ext"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo.tar.GZ"]);
        let f = run(&["case", "up", "stem"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["PHOTO.TAR.gz"]);
        let f = run(&["case", "low", "stem"], &["Photo.JPG"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo.JPG"]);
    }

    #[test]
    fn case_depth_option() {
        // depth:2 spans the two-part extension.
        let f = run(&["case", "low", "ext", "depth:2"], &["FILE.TAR.GZ"]).unwrap();
        assert_eq!(dsts(&f), vec!["FILE.tar.gz"]);
        let f = run(&["case", "up", "ext", "depth:2"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo.TAR.GZ"]);
        let f = run(&["case", "up", "stem", "depth:2"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["PHOTO.tar.gz"]);
        // depth:1 is the default.
        let f = run(&["case", "up", "ext", "depth:1"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo.tar.GZ"]);
        // Best effort: one dot → the last dot still forms an extension.
        let f = run(&["case", "up", "ext", "depth:2"], &["notes.txt"]).unwrap();
        assert_eq!(dsts(&f), vec!["notes.TXT"]);
        // Depth past the dot count caps at the first dot: the extension
        // spans all parts.
        let f = run(&["case", "up", "ext", "depth:3"], &["photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["photo.TAR.GZ"]);
        // Leading and trailing dots still mean "no extension" at any depth.
        let f = run(&["case", "up", "ext", "depth:2"], &[".bashrc"]).unwrap();
        assert_eq!(dsts(&f), vec![".bashrc"]);
        let f = run(&["case", "up", "stem", "depth:2"], &[".bashrc"]).unwrap();
        assert_eq!(dsts(&f), vec![".BASHRC"]);
        let f = run(&["case", "up", "ext", "depth:2"], &["README"]).unwrap();
        assert_eq!(dsts(&f), vec!["README"]);
    }

    #[test]
    fn case_inert_options_are_ignored() {
        // `sep:` only means something to `title`, `depth:` only to
        // `stem`/`ext`. Elsewhere they parse and change nothing.
        let f = run(&["case", "up", "sep:_"], &["Hello_World.TXT"]).unwrap();
        assert_eq!(dsts(&f), vec!["HELLO_WORLD.TXT"]);
        let f = run(&["case", "low", "all", "depth:2"], &["FILE.TAR.GZ"]).unwrap();
        assert_eq!(dsts(&f), vec!["file.tar.gz"]);
        // Implicit `all` behaves the same.
        let f = run(&["case", "low", "depth:2"], &["FILE.TAR.GZ"]).unwrap();
        assert_eq!(dsts(&f), vec!["file.tar.gz"]);
    }

    #[test]
    fn case_no_extension_is_no_op_or_whole_name() {
        // No extension: `ext` is a silent no-op, `stem` is the whole name.
        let f = run(&["case", "up", "ext"], &["README"]).unwrap();
        assert_eq!(dsts(&f), vec!["README"]);
        let f = run(&["case", "up", "stem"], &["readme"]).unwrap();
        assert_eq!(dsts(&f), vec!["README"]);
        // A leading dot (hidden file) is not an extension.
        let f = run(&["case", "up", "ext"], &[".hidden"]).unwrap();
        assert_eq!(dsts(&f), vec![".hidden"]);
        let f = run(&["case", "up", "stem"], &[".hidden"]).unwrap();
        assert_eq!(dsts(&f), vec![".HIDDEN"]);
    }

    #[test]
    fn case_title_part_and_sep() {
        // Title respects the part selection.
        let f = run(&["case", "title", "stem"], &["my photo.tar.gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["My Photo.tar.gz"]);
        let f = run(&["case", "title", "ext"], &["my.photo.tar-gz"]).unwrap();
        assert_eq!(dsts(&f), vec!["my.photo.tar-Gz"]);
        // A custom sep set replaces the default (space no longer counts).
        let f = run(&["case", "title", "sep:_-"], &["hello_world-foo"]).unwrap();
        assert_eq!(dsts(&f), vec!["Hello_World-Foo"]);
        let f = run(&["case", "title", "sep:_-"], &["hello world"]).unwrap();
        assert_eq!(dsts(&f), vec!["Hello world"]);
    }

    #[test]
    fn case_feeds_later_scope() {
        // The scoped step sees the name as the preceding case step left
        // it: the cached scope path is invalidated when the name changes.
        let f = run(
            &["case", "up", "for", "/.JPG/", "insert", "!", "@0"],
            &["a.jpg", "b.png"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["!A.JPG", "B.PNG"]);
    }

    // ---- squash ----

    #[test]
    fn squash_table_and_decomposition() {
        let f = run(&["squash"], &["straße"]).unwrap();
        assert_eq!(dsts(&f), vec!["strasse"]);
    }

    #[test]
    fn squash_diacritics() {
        let f = run(&["squash"], &["café-naïve-ñoño-ångström"]).unwrap();
        assert_eq!(dsts(&f), vec!["cafe-naive-nono-angstrom"]);
    }

    #[test]
    fn squash_table_entries() {
        let f = run(&["squash"], &["ÆøŒæþðſı"]).unwrap();
        assert_eq!(dsts(&f), vec!["AEoOEaethdsi"]);
    }

    #[test]
    fn squash_non_latin_unchanged() {
        let f = run(&["squash"], &["ファイル-각-ह"]).unwrap();
        assert_eq!(dsts(&f), vec!["ファイル-각-ह"]);
        // mixed: Latin part squashed, CJK part untouched
        let f = run(&["squash"], &["é文件"]).unwrap();
        assert_eq!(dsts(&f), vec!["e文件"]);
    }

    #[test]
    fn squash_canonical_decomposition() {
        // ǎ/ě have canonical decompositions (base + caron) → "ae"
        let f = run(&["squash"], &["ǎě"]).unwrap();
        assert_eq!(dsts(&f), vec!["ae"]);
        // ǆ (U+01C6) has only a *compatibility* decomposition → NFD leaves
        // it intact → unchanged
        let f = run(&["squash"], &["ǆ"]).unwrap();
        assert_eq!(dsts(&f), vec!["ǆ"]);
    }

    // ---- scopes ----

    #[test]
    fn glob_scope_does_not_cross_slashes() {
        let f = run(
            &["for", "*.jpg", "insert", "x", "@0"],
            &["a.jpg", "docs/b.jpg", "c.txt"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["xa.jpg", "b.jpg", "c.txt"]);
    }

    #[test]
    fn glob_scope_starstar_crosses() {
        let f = run(
            &["for", "**/*.jpg", "insert", "x", "@0"],
            &["a.jpg", "docs/b.jpg"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["xa.jpg", "xb.jpg"]);
    }

    #[test]
    fn regex_scope_matches_full_path() {
        let f = run(&["for", "/docs/", "case", "up"], &["docs/a.jpg", "b.jpg"]).unwrap();
        assert_eq!(dsts(&f), vec!["A.JPG", "b.jpg"]);
    }

    #[test]
    fn scope_counter_is_local() {
        // The counter numbers only the files the scoped filter applies to.
        let f = run(
            &["for", "*.jpg", "insert", "#", "@0"],
            &["a.jpg", "b.txt", "c.jpg", "d.txt"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["1a.jpg", "b.txt", "2c.jpg", "d.txt"]);
    }

    #[test]
    fn scope_tracks_evolving_name() {
        // update changes the name before the scoped filter runs: the scope
        // sees the new name (legacy re-evaluated against the evolving name).
        let f = run(
            &[
                "update", "/old/", "new", "for", "/new/", "insert", "!", "@0",
            ],
            &["old-file", "new-file", "other"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["!new-file", "!new-file", "other"]);
    }

    #[test]
    fn scope_bind_is_single_filter() {
        // `for` binds only the next filter; the second is unscoped.
        let f = run(
            &["for", "*.txt", "case", "up", "insert", "Z", "@0"],
            &["a.txt", "b.jpg"],
        )
        .unwrap();
        assert_eq!(dsts(&f), vec!["ZA.TXT", "Zb.jpg"]);
    }

    #[test]
    fn ignore_case_applies_to_scopes_and_regexes() {
        let tokens: Vec<String> =
            vec!["for".into(), "*.JPG".into(), "case".into(), "up".into()];
        let prog = dsl::parse(&tokens).unwrap();
        let f = apply(&prog, &pairs(&["a.jpg", "b.png"]), true).unwrap();
        assert_eq!(dsts(&f), vec!["A.JPG", "b.png"]);
    }

    // ---- validation ----

    #[test]
    fn path_separator_in_result_is_an_error() {
        let f = run(&["insert", "a/b", "@0"], &["x"]);
        assert!(matches!(f, Err(FilterError::PathSeparator { .. })));
    }

    #[test]
    fn empty_result_is_an_error() {
        let f = run(&["delete", "/./"], &["x"]);
        assert!(matches!(
            f,
            Err(FilterError::Name {
                source: NameError::Empty,
                ..
            })
        ));
    }

    #[test]
    fn hygiene_warnings_collected() {
        // insert trailing space → trimmed + warned
        let f = run(&["insert", " ", "@0"], &["a", "b"]).unwrap();
        assert_eq!(dsts(&f), vec!["a", "b"]);
        assert_eq!(f.warnings.len(), 2);
        assert!(f.warnings[0].starts_with("a: name "));
        // no-change results are still reported (dst == src after trim)
        assert!(!f.results[0].changed());
    }

    #[test]
    fn newline_in_result_is_an_error() {
        // a real newline in the replacement (a literal `\n` token is two
        // characters and produces no error)
        let tokens: Vec<String> = vec!["update".into(), "/a/".into(), "\n".into()];
        let prog = dsl::parse(&tokens).unwrap();
        let f = apply(&prog, &pairs(&["a"]), false);
        assert!(matches!(
            f,
            Err(FilterError::Name {
                source: NameError::Newline,
                ..
            })
        ));
    }

    // ---- output shape ----

    #[test]
    fn results_keep_all_pairs() {
        // Unscoped filter: every pair changes; dirs are preserved in dst.
        let f = run(&["insert", "x", "@0"], &["a.jpg", "docs/b.jpg", "c.txt"]).unwrap();
        assert_eq!(f.results.len(), 3);
        assert_eq!(f.results[0].src.to_string(), "a.jpg");
        assert_eq!(f.results[0].dst.to_string(), "xa.jpg");
        assert!(f.results[0].changed());
        assert_eq!(f.results[1].src.to_string(), "docs/b.jpg");
        assert_eq!(f.results[1].dst.to_string(), "docs/xb.jpg");
        assert_eq!(f.results[2].dst.to_string(), "xc.txt");

        // Scoped: the glob doesn't cross `/`, so docs/b.jpg is unchanged —
        // kept as an identity pair (src == dst).
        let f = run(
            &["for", "*.jpg", "insert", "x", "@0"],
            &["a.jpg", "docs/b.jpg", "c.txt"],
        )
        .unwrap();
        assert_eq!(f.results.len(), 3);
        assert!(f.results[0].changed());
        assert!(!f.results[1].changed());
        assert_eq!(f.results[1].dst.to_string(), "docs/b.jpg");
        assert!(!f.results[2].changed());
    }

    #[test]
    fn step_order_matters() {
        // lowercase then insert: insert sees the lowercased name length
        let f = run(&["case", "low", "insert", "!", "@0"], &["ABC"]).unwrap();
        assert_eq!(dsts(&f), vec!["!abc"]);
    }
}
