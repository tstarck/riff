//! Filter DSL: tokenize, name prefix resolution, arg types, precise errors
//!
//! Argument positions are filter-specific, so a bare token that happens to be a
//! filter name is still taken as an argument when the filter expects one there
//! (`insert update @0` inserts the literal `update`).

#[derive(Debug, Clone, PartialEq)]
pub struct Re {
    pub pat: String,
    /// Inline `i` flag after the closing slash.
    pub inline_ci: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Scope {
    Re(Re),
    Glob(String),
}

/// Letter case method for `case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseHow {
    Upper,
    Lower,
    Title,
}

/// Which part of the name `case` acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseWhat {
    All,
    Stem,
    Ext,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Insert {
        text: String,
        at: InsertAt,
        pad: Option<char>,
        ord: bool,
        from: i64,
        step: i64,
        scope: Option<Scope>,
    },
    Cut {
        spec: CutSpec,
        scope: Option<Scope>,
    },
    Update {
        re: Re,
        repl: String,
        scope: Option<Scope>,
    },
    Delete {
        re: Re,
        scope: Option<Scope>,
    },
    Case {
        how: CaseHow,
        what: CaseWhat,
        /// Separator character set replacing the default.
        sep: Option<String>,
        /// Number of dot-separated parts the extension spans.
        depth: usize,
        scope: Option<Scope>,
    },
    Squash {
        scope: Option<Scope>,
    },
}

/// Where `insert` happens.
#[derive(Debug, Clone, PartialEq)]
pub enum InsertAt {
    /// Static 0-based char offset; negative counts from the end.
    Static(i64),
    /// Right after the first match of the pattern.
    After(Re),
    /// Right before the first match of the pattern.
    Before(Re),
}

/// The continuous string of characters a `cut` removes — one of the two token forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutSpec {
    /// `[-]A+/-B`: anchor at `A`; remove `B` `count` characters. Either can be
    /// a negative value in which case `A` begins from the end and `B` counts
    /// leftwards.
    Span { anchor: i64, count: i64 },
    /// `A..B`: a half-open region `[A, B)`, each number an absolute index,
    /// negative values supported. Empty if `A` ≥ `B`.
    Range { from: i64, to: i64 },
}

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub steps: Vec<Step>,
}

#[derive(Debug, PartialEq)]
pub struct DslError(String);

impl std::fmt::Display for DslError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DslError {}

impl DslError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

pub const FILTER_NAMES: &[&str] = &[
    "case",
    "cut",
    "delete",
    "insert",
    "squash",
    "update",
];

/// Syntax line for a filter name; shared by parse-error hints and the
/// `riff help` texts so the two cannot drift.
pub(crate) fn usage(name: &str) -> &'static str {
    match name {
        "insert" => {
            "insert TEXT (@POS | (after|before) /PATTERN/) [pad:C] [from:N] [step:M] [ord]"
        }
        "cut" => "cut A+B | cut A..B",
        "update" => "update /PATTERN/ REPL",
        "delete" => "delete /PATTERN/",
        "case" => {
            "case <up|upper|low|lower|title> [all|stem|ext] [depth:N] [sep:<chars>]"
        }
        "squash" => "squash",
        "for" => "for PATTERN FILTER",
        _ => unreachable!(),
    }
}

/// Exact name wins; otherwise a unique prefix. Ambiguous → error listing
/// candidates (`c` → “matches `case`, `cut`”).
fn resolve_name(tok: &str) -> Result<&'static str, DslError> {
    if let Some(n) = FILTER_NAMES.iter().find(|n| **n == tok) {
        return Ok(*n);
    }
    let mut matches: Vec<&str> = FILTER_NAMES
        .iter()
        .copied()
        .filter(|n| n.starts_with(tok))
        .collect();
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(DslError::new(format!(
            "unknown filter {tok:?} (available: {})",
            FILTER_NAMES.join(", ")
        ))),
        _ => {
            matches.sort();
            Err(DslError::new(format!(
                "filter name {tok:?} is ambiguous; matches {}",
                matches
                    .iter()
                    .map(|s| format!("{s:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )))
        }
    }
}

/// Split `/pat/flags`: `\/` does not close; a lone backslash skips its
/// following char. Returns `(pat, flags)` or `None` when there is no
/// unescaped closing slash.
fn split_regex(tok: &str) -> Option<(&str, &str)> {
    let b = tok.as_bytes();
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'/' => return Some((&tok[1..i], &tok[i + 1..])),
            _ => i += 1,
        }
    }
    None
}

fn parse_re(tok: &str, what: &str) -> Result<Re, DslError> {
    let (pat, flags) = split_regex(tok).ok_or_else(|| {
        DslError::new(format!(
            "{what} {tok:?} starts with `/` but has no unescaped closing `/`"
        ))
    })?;
    let mut ci = false;
    for c in flags.chars() {
        match c {
            'i' => ci = true,
            _ => {
                return Err(DslError::new(format!(
                    "unsupported regex flag {c:?} in {tok:?} (only `i` is supported)"
                )));
            }
        }
    }
    // `\/` was the user's escaped literal slash; `/` is not special to the
    // regex crate. (The scanner guarantees a `\/` in the body is a written
    // escape — an unescaped slash would have closed the token.)
    let pat = pat.replace("\\/", "/");
    Ok(Re { pat, inline_ci: ci })
}

/// An argument that *must* be a regex (filter args, `for` patterns).
fn parse_re_required(tok: &str, what: &str) -> Result<Re, DslError> {
    if !tok.starts_with('/') {
        return Err(DslError::new(format!(
            "{what} expects a /PATTERN/, got bare token {tok:?}"
        )));
    }
    parse_re(tok, what)
}

fn parse_int(tok: &str, what: &str, allow_neg: bool) -> Result<i64, DslError> {
    let body = if allow_neg {
        tok.strip_prefix('-').unwrap_or(tok)
    } else {
        tok
    };
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DslError::new(format!(
            "{what} must be an integer, got {tok:?}"
        )));
    }
    tok.parse::<i64>()
        .map_err(|_| DslError::new(format!("{what} is out of range: {tok:?}")))
}

/// Parse a single `cut` token: the span form `A+B`/`A-B` (anchor plus a
/// signed count) or the range form `A..B`. Integers are signed; no spaces.
fn parse_cut_spec(tok: &str) -> Result<CutSpec, DslError> {
    if let Some((anchor, count)) = parse_span_token(tok) {
        return Ok(CutSpec::Span { anchor, count });
    }
    if let Some((from, to)) = parse_range_token(tok) {
        return Ok(CutSpec::Range { from, to });
    }
    Err(DslError::new(format!(
        "cut: cannot read {tok:?} (want a span like 2+3 or -4-6, or a range like 0..2)"
    )))
}

/// Span form `[sign]?digits[sign]digits`: the first number is the anchor (sign
/// optional) and the second the count (sign required).
fn parse_span_token(tok: &str) -> Option<(i64, i64)> {
    let b = tok.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let digits_at = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_at {
        return None; // the anchor needs at least one digit
    }
    let (anchor, count) = tok.split_at(i);
    Some((parse_i64(anchor)?, parse_i64(count)?))
}

/// Range form `A..B`: split on the first `..`, each side a signed integer.
fn parse_range_token(tok: &str) -> Option<(i64, i64)> {
    let (a, b) = tok.split_once("..")?;
    Some((parse_i64(a)?, parse_i64(b)?))
}

fn parse_i64(s: &str) -> Option<i64> {
    s.parse().ok()
}

fn parse_pos(tok: &str) -> Result<i64, DslError> {
    let body = tok.strip_prefix('@').unwrap_or(tok);
    parse_int(body, "position @N", true)
}

fn parse_scope(tok: &str) -> Result<Scope, DslError> {
    if tok.starts_with('/') {
        Ok(Scope::Re(parse_re_required(tok, "scope pattern")?))
    } else {
        Ok(Scope::Glob(tok.to_string()))
    }
}

/// Modifier-shaped token check (used to decide where `insert` args end).
fn is_mod(tok: &str) -> bool {
    tok == "ord"
        || tok.starts_with("pad:")
        || ((tok.starts_with("from:") || tok.starts_with("step:"))
            && signed_int_shaped(&tok[5..]))
}

/// Digits with an optional leading `-`.
fn signed_int_shaped(body: &str) -> bool {
    let digits = body.strip_prefix('-').unwrap_or(body);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

pub fn parse(tokens: &[String]) -> Result<Program, DslError> {
    let mut steps = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];

        // `for <PATTERN> <FILTER>`: scope binds to the single next filter.
        let scope = if tok == "for" {
            i += 1;
            if i >= tokens.len() {
                return Err(DslError::new(
                    "for requires a pattern and a filter: for <PATTERN> <FILTER>",
                ));
            }
            let pat = tokens[i].clone();
            i += 1;
            if i >= tokens.len() {
                return Err(DslError::new(format!(
                    "for {pat:?} requires a filter after the pattern"
                )));
            }
            Some(parse_scope(&pat)?)
        } else {
            None
        };

        let name = tokens[i].clone();
        i += 1;
        let canon = resolve_name(&name)?;

        match canon {
            "insert" => {
                if i >= tokens.len() {
                    return Err(DslError::new(format!(
                        "insert requires TEXT ({})",
                        usage("insert")
                    )));
                }
                let text = tokens[i].clone();
                i += 1;
                let at = if i < tokens.len() && tokens[i].starts_with('@') {
                    let p = parse_pos(&tokens[i])?;
                    i += 1;
                    InsertAt::Static(p)
                } else if i < tokens.len() && (tokens[i] == "after" || tokens[i] == "before") {
                    let before = tokens[i] == "before";
                    let dir = if before { "before" } else { "after" };
                    i += 1;
                    if i >= tokens.len() || !tokens[i].starts_with('/') {
                        return Err(DslError::new(format!(
                            "insert: {dir} needs a /PATTERN/ ({})",
                            usage("insert")
                        )));
                    }
                    let re = parse_re_required(&tokens[i], &format!("insert {dir} pattern"))?;
                    i += 1;
                    if before {
                        InsertAt::Before(re)
                    } else {
                        InsertAt::After(re)
                    }
                } else {
                    return Err(DslError::new(format!(
                        "insert requires a position ({})",
                        usage("insert")
                    )));
                };
                let mut pad = None;
                let mut ord = false;
                let mut from = 1i64;
                let mut step = None;
                while i < tokens.len() && is_mod(&tokens[i]) {
                    let t = tokens[i].clone();
                    if let Some(p) = t.strip_prefix("pad:") {
                        if pad.is_some() {
                            return Err(DslError::new("insert: pad given twice"));
                        }
                        let mut cs = p.chars();
                        match (cs.next(), cs.next()) {
                            (Some(c), None) => pad = Some(c),
                            _ => {
                                return Err(DslError::new(format!(
                                    "insert: pad takes exactly one character, got {t:?}"
                                )))
                            }
                        }
                    } else if t == "ord" {
                        if ord {
                            return Err(DslError::new("insert: ord given twice"));
                        }
                        ord = true;
                    } else if let Some(f) = t.strip_prefix("from:") {
                        from = parse_int(f, "from:N", true)?;
                    } else if let Some(s) = t.strip_prefix("step:") {
                        if step.is_some() {
                            return Err(DslError::new("insert: step given twice"));
                        }
                        step = Some(parse_int(s, "step:M", true)?);
                    }
                    i += 1;
                }
                steps.push(Step::Insert {
                    text,
                    at,
                    pad,
                    ord,
                    from,
                    step: step.unwrap_or(1),
                    scope,
                });
            }
            "cut" => {
                if i >= tokens.len() {
                    return Err(DslError::new(format!(
                        "cut needs an argument ({})",
                        usage("cut")
                    )));
                }
                let spec = parse_cut_spec(&tokens[i])?;
                i += 1;
                steps.push(Step::Cut { spec, scope });
            }
            "update" => {
                if i + 1 >= tokens.len() {
                    return Err(DslError::new(format!(
                        "update needs /PATTERN/ and REPL ({})",
                        usage("update")
                    )));
                }
                let re = parse_re_required(&tokens[i], "update PATTERN")?;
                let repl = tokens[i + 1].clone();
                i += 2;
                steps.push(Step::Update { re, repl, scope });
            }
            "delete" => {
                if i >= tokens.len() {
                    return Err(DslError::new(format!(
                        "delete needs a /PATTERN/ ({})",
                        usage("delete")
                    )));
                }
                let re = parse_re_required(&tokens[i], "delete PATTERN")?;
                i += 1;
                if i < tokens.len() && !is_next_filter(&tokens[i]) {
                    return Err(DslError::new(format!(
                        "delete takes exactly one argument ({}); unexpected {}",
                        usage("delete"),
                        tokens[i]
                    )));
                }
                steps.push(Step::Delete { re, scope });
            }
            "squash" => {
                if i < tokens.len() && !is_next_filter(&tokens[i]) {
                    return Err(DslError::new(format!(
                        "squash takes no arguments; unexpected {}",
                        tokens[i]
                    )));
                }
                steps.push(Step::Squash { scope });
            }
            "case" => {
                if i >= tokens.len() {
                    return Err(DslError::new(format!(
                        "case requires a method ({})",
                        usage("case")
                    )));
                }
                let how = match tokens[i].as_str() {
                    "up" => CaseHow::Upper,
                    "upper" => CaseHow::Upper,
                    "low" => CaseHow::Lower,
                    "lower" => CaseHow::Lower,
                    "title" => CaseHow::Title,
                    other => {
                        return Err(DslError::new(format!(
                            "case method must be up/upper, low/lower, or title, got {other:?}"
                        )))
                    }
                };
                i += 1;
                let what = if i < tokens.len() {
                    match tokens[i].as_str() {
                        "all" => {
                            i += 1;
                            CaseWhat::All
                        }
                        "stem" => {
                            i += 1;
                            CaseWhat::Stem
                        }
                        "ext" => {
                            i += 1;
                            CaseWhat::Ext
                        }
                        _ => CaseWhat::All,
                    }
                } else {
                    CaseWhat::All
                };
                let mut sep: Option<String> = None;
                let mut depth: Option<usize> = None;
                while i < tokens.len() {
                    let t = tokens[i].clone();
                    // A token that starts the next filter ends the options.
                    if is_next_filter(&t) {
                        break;
                    }
                    if let Some(s) = t.strip_prefix("sep:") {
                        if s.is_empty() {
                            return Err(DslError::new(
                                "case sep: needs at least one character",
                            ));
                        }
                        if sep.is_some() {
                            return Err(DslError::new("case: sep: given twice"));
                        }
                        sep = Some(s.to_string());
                    } else if let Some(d) = t.strip_prefix("depth:") {
                        let n = parse_int(d, "depth:N", false)?;
                        if n < 1 {
                            return Err(DslError::new("case: depth must be ≥ 1"));
                        }
                        if depth.is_some() {
                            return Err(DslError::new("case: depth: given twice"));
                        }
                        depth = Some(n as usize);
                    } else {
                        return Err(DslError::new(format!(
                            "case: unknown option {t:?} (options: sep:<chars>, depth:N)"
                        )));
                    }
                    i += 1;
                }
                steps.push(Step::Case {
                    how,
                    what,
                    sep,
                    depth: depth.unwrap_or(1),
                    scope,
                });
            }
            _ => unreachable!("resolve_name returned a non-canonical name"),
        }
    }
    Ok(Program { steps })
}

/// Is this token the start of the *next* filter step (used to stop
/// argument consumption)? Zero-arg filters reject any following token,
/// and `case` options end where the next step begins — including `for`,
/// which starts a scoped step. A bare token that resolves to a filter
/// name ends the previous filter — but `insert`'s TEXT is consumed
/// positionally, so it is still taken as an argument there.
fn is_next_filter(tok: &str) -> bool {
    tok == "for"
        || FILTER_NAMES.contains(&tok)
        || FILTER_NAMES.iter().any(|n| n.starts_with(tok))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<String> {
        s.split_whitespace().map(|t| t.to_string()).collect()
    }

    #[test]
    fn name_prefix_resolution() {
        assert_eq!(resolve_name("delete"), Ok("delete"));
        assert_eq!(resolve_name("del"), Ok("delete"));
        assert_eq!(resolve_name("squash"), Ok("squash"));
        assert_eq!(resolve_name("sq"), Ok("squash"));
        assert_eq!(resolve_name("case"), Ok("case"));
        assert_eq!(resolve_name("ca"), Ok("case"));
        assert_eq!(resolve_name("i"), Ok("insert"));
        assert_eq!(resolve_name("cu"), Ok("cut"));
        assert_eq!(resolve_name("u"), Ok("update")); // unique now that uppercase is gone
        assert!(resolve_name("c").is_err()); // ambiguous: case/cut
        assert!(resolve_name("l").is_err()); // lowercase is gone
        assert!(resolve_name("t").is_err()); // titlecase is gone
        assert!(resolve_name("nope").is_err());
    }

    #[test]
    fn name_ambiguity() {
        let e = resolve_name("c").unwrap_err();
        assert!(e.to_string().contains("case"), "{}", e);
        assert!(e.to_string().contains("cut"), "{}", e);
        // `u` was ambiguous (update/uppercase); only update remains.
        assert_eq!(resolve_name("u"), Ok("update"));
        assert_eq!(resolve_name("up"), Ok("update"));
        assert_eq!(resolve_name("upd"), Ok("update"));
        assert!(resolve_name("nope").is_err());
    }

    #[test]
    fn regex_splitting() {
        assert_eq!(split_regex("/abc/"), Some(("abc", "")));
        assert_eq!(split_regex("/a\\/b/i"), Some(("a\\/b", "i")));
        // "a\/": the closing slash is escaped → unterminated.
        assert_eq!(split_regex("/a\\/"), None);
        // "a\\/": pattern ends with an escaped backslash; last slash closes.
        assert_eq!(split_regex("/a\\\\/"), Some(("a\\\\", "")));
        assert_eq!(split_regex("/unclosed"), None);
        assert_eq!(split_regex("/a//b/"), Some(("a", "/b/"))); // first close wins
    }

    #[test]
    fn insert_variants() {
        let p = parse(&toks("insert pic# @0")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Insert {
                text: "pic#".into(),
                at: InsertAt::Static(0),
                pad: None,
                ord: false,
                from: 1,
                step: 1,
                scope: None,
            }]
        );
        let p = parse(&toks("insert pic# @-1 pad:_ ord from:3 step:2")).unwrap();
        match &p.steps[0] {
            Step::Insert {
                text,
                at,
                pad,
                ord,
                from,
                step,
                scope,
            } => {
                assert_eq!(text, "pic#");
                assert_eq!(*at, InsertAt::Static(-1));
                assert_eq!(*pad, Some('_'));
                assert!(*ord && *from == 3 && *step == 2);
                assert!(scope.is_none());
            }
            _ => panic!(),
        }
        // Bare token that is a filter name is still TEXT (positional).
        let p = parse(&toks("insert update @0")).unwrap();
        match &p.steps[0] {
            Step::Insert { text, .. } => assert_eq!(text, "update"),
            _ => panic!(),
        }
        // Stray bare token after the modifiers → next (unknown) filter.
        assert!(parse(&toks("insert x y")).is_err());
        assert!(parse(&toks("insert")).is_err());
        assert!(parse(&toks("insert x pad:_ pad:*")).is_err());
    }

    #[test]
    fn insert_pad_char() {
        // `pad:C` takes exactly one character; anything else is an error.
        let p = parse(&toks("insert x @0 pad:_")).unwrap();
        match &p.steps[0] {
            Step::Insert { pad, .. } => assert_eq!(*pad, Some('_')),
            _ => panic!(),
        }
        assert!(parse(&toks("insert x @0 pad:0")).is_ok()); // digit chars are fine
        assert!(parse(&toks("insert x @0 pad:ab")).is_err());
        assert!(parse(&toks("insert x @0 pad:")).is_err());
    }

    #[test]
    fn insert_step() {
        let p = parse(&toks("insert x @0 step:2")).unwrap();
        match &p.steps[0] {
            Step::Insert { step, .. } => assert_eq!(*step, 2),
            _ => panic!(),
        }
        let p = parse(&toks("insert x @0 step:-3")).unwrap();
        match &p.steps[0] {
            Step::Insert { step, .. } => assert_eq!(*step, -3),
            _ => panic!(),
        }
        // step:0 is allowed — a constant counter.
        let p = parse(&toks("insert x @0 step:0")).unwrap();
        match &p.steps[0] {
            Step::Insert { step, .. } => assert_eq!(*step, 0),
            _ => panic!(),
        }
        assert!(parse(&toks("insert x @0 step:2 step:3")).is_err());
    }

    #[test]
    fn insert_requires_position() {
        // No default position: TEXT alone, or TEXT followed straight into a
        // modifier, is an error that points at the usage.
        assert!(parse(&toks("insert pic#")).is_err());
        assert!(parse(&toks("insert x pad:2")).is_err());
        assert!(parse(&toks("insert x ord")).is_err());
    }

    #[test]
    fn insert_anchor_positions() {
        let p = parse(&toks("insert x after /P/i")).unwrap();
        match &p.steps[0] {
            Step::Insert { at, .. } => assert_eq!(
                *at,
                InsertAt::After(Re {
                    pat: "P".into(),
                    inline_ci: true
                })
            ),
            _ => panic!(),
        }
        let p = parse(&toks("insert -copy before /\\.jpg/ pad:_")).unwrap();
        match &p.steps[0] {
            Step::Insert { at, pad, .. } => {
                assert_eq!(
                    *at,
                    InsertAt::Before(Re {
                        pat: "\\.jpg".into(),
                        inline_ci: false
                    })
                );
                assert_eq!(*pad, Some('_'));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn insert_anchor_needs_pattern() {
        // A written after/before keyword demands its /PATTERN/; a bare token
        // or end of input is a mistake, not the start of the next filter.
        assert!(parse(&toks("insert x after")).is_err());
        assert!(parse(&toks("insert x after bare")).is_err());
        assert!(parse(&toks("insert x before")).is_err());
        assert!(parse(&toks("insert x before cut")).is_err());
    }

    #[test]
    fn for_scopes() {
        let p = parse(&toks("for *.jpg insert pic# @0 pad:_ delete /-copy/")).unwrap();
        assert_eq!(p.steps.len(), 2);
        match &p.steps[0] {
            Step::Insert { scope, text, .. } => {
                assert_eq!(scope.as_ref(), Some(&Scope::Glob("*.jpg".into())));
                assert_eq!(text, "pic#");
            }
            _ => panic!(),
        }
        match &p.steps[1] {
            Step::Delete { scope, .. } => assert!(scope.is_none()),
            _ => panic!(),
        }
        let p = parse(&toks("for /IMG_/ update /IMG_/ shot")).unwrap();
        match &p.steps[0] {
            Step::Update { re, repl, scope } => {
                assert_eq!(
                    scope.as_ref(),
                    Some(&Scope::Re(Re {
                        pat: "IMG_".into(),
                        inline_ci: false
                    }))
                );
                assert_eq!(re.pat, "IMG_");
                assert_eq!(repl, "shot");
            }
            _ => panic!(),
        }
        assert!(parse(&toks("for")).is_err());
        assert!(parse(&toks("for *.jpg")).is_err());
    }

    #[test]
    fn other_filters() {
        // cut: span form A±B and range form A..B, one token each.
        assert_eq!(
            parse(&toks("cut 3+2")).unwrap().steps,
            vec![Step::Cut {
                spec: CutSpec::Span {
                    anchor: 3,
                    count: 2
                },
                scope: None
            }]
        );
        assert_eq!(
            parse(&toks("cut -4-6")).unwrap().steps[0],
            Step::Cut {
                spec: CutSpec::Span {
                    anchor: -4,
                    count: -6
                },
                scope: None
            }
        );
        assert_eq!(
            parse(&toks("cut 0..2")).unwrap().steps[0],
            Step::Cut {
                spec: CutSpec::Range { from: 0, to: 2 },
                scope: None
            }
        );
        assert_eq!(
            parse(&toks("cut -3..-1")).unwrap().steps[0],
            Step::Cut {
                spec: CutSpec::Range { from: -3, to: -1 },
                scope: None
            }
        );
        // Old two-token form and malformed specs are rejected.
        assert!(parse(&toks("cut 3 2")).is_err());
        assert!(parse(&toks("cut")).is_err());
        assert!(parse(&toks("cut 3")).is_err());
        assert!(parse(&toks("cut a 2")).is_err());
        assert!(parse(&toks("cut 2+")).is_err());
        assert!(parse(&toks("cut -46")).is_err());
        assert!(parse(&toks("cut 0..")).is_err());

        let p = parse(&toks("delete /mlem/i")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Delete {
                re: Re {
                    pat: "mlem".into(),
                    inline_ci: true
                },
                scope: None,
            }]
        );
        assert!(parse(&toks("delete")).is_err());
        assert!(parse(&toks("delete mlem")).is_err());
        assert!(parse(&toks("delete /mlem")).is_err());
        assert!(parse(&toks("delete /mlem/x/")).is_err());

        assert_eq!(
            parse(&toks("case low")).unwrap().steps,
            vec![Step::Case {
                how: CaseHow::Lower,
                what: CaseWhat::All,
                sep: None,
                depth: 1,
                scope: None
            }]
        );
        assert!(parse(&toks("case")).is_err()); // method missing

        assert_eq!(
            parse(&toks("squash")).unwrap().steps,
            vec![Step::Squash { scope: None }]
        );
        assert!(parse(&toks("squash x")).is_err());
    }

    #[test]
    fn case_parse_matrix() {
        // Method aliases; part and options default.
        for (tok, how) in [
            ("up", CaseHow::Upper),
            ("upper", CaseHow::Upper),
            ("low", CaseHow::Lower),
            ("lower", CaseHow::Lower),
            ("title", CaseHow::Title),
        ] {
            let p = parse(&toks(&format!("case {tok}"))).unwrap();
            match &p.steps[0] {
                Step::Case {
                    how: h,
                    what,
                    sep,
                    depth,
                    scope,
                } => {
                    assert_eq!(*h, how, "case {tok}");
                    assert_eq!(*what, CaseWhat::All, "case {tok}");
                    assert!(sep.is_none(), "case {tok}");
                    assert_eq!(*depth, 1, "case {tok}");
                    assert!(scope.is_none(), "case {tok}");
                }
                _ => panic!("case {tok}"),
            }
        }
        // Missing/bad method; methods are exact.
        assert!(parse(&toks("case")).is_err());
        assert!(parse(&toks("case shout")).is_err());
        assert!(parse(&toks("case UP")).is_err());
        // Part is positional.
        let p = parse(&toks("case low stem")).unwrap();
        match &p.steps[0] {
            Step::Case { what, .. } => assert_eq!(*what, CaseWhat::Stem),
            _ => panic!(),
        }
        let p = parse(&toks("case up ext")).unwrap();
        match &p.steps[0] {
            Step::Case { what, .. } => assert_eq!(*what, CaseWhat::Ext),
            _ => panic!(),
        }
        let p = parse(&toks("case title all")).unwrap();
        match &p.steps[0] {
            Step::Case { what, sep, .. } => {
                assert_eq!(*what, CaseWhat::All);
                assert!(sep.is_none());
            }
            _ => panic!(),
        }
        // Title option.
        let p = parse(&toks("case title sep:_-")).unwrap();
        match &p.steps[0] {
            Step::Case { sep, .. } => assert_eq!(sep.as_deref(), Some("_-")),
            _ => panic!(),
        }
        let p = parse(&toks("case title stem sep:_")).unwrap();
        match &p.steps[0] {
            Step::Case { what, sep, .. } => {
                assert_eq!(*what, CaseWhat::Stem);
                assert_eq!(sep.as_deref(), Some("_"));
            }
            _ => panic!(),
        }
        // Unknown options are rejected on any method.
        assert!(parse(&toks("case low word")).is_err());
        assert!(parse(&toks("case lower foo")).is_err());
        // Options the method cannot use parse and are stored; the apply
        // side ignores them (`sep:` only means something to `title`).
        let p = parse(&toks("case up sep:_")).unwrap();
        match &p.steps[0] {
            Step::Case { what, sep, .. } => {
                assert_eq!(*what, CaseWhat::All);
                assert_eq!(sep.as_deref(), Some("_"));
            }
            _ => panic!(),
        }
        // Option errors.
        assert!(parse(&toks("case title sep:_ sep:_")).is_err());
        assert!(parse(&toks("case title sep:")).is_err());
        assert!(parse(&toks("case title word")).is_err()); // removed option
        assert!(parse(&toks("case title foo")).is_err());
        // Options stop at the next step, `for` included.
        let p = parse(&toks("case title sep:_ squash")).unwrap();
        assert_eq!(p.steps.len(), 2);
        match &p.steps[0] {
            Step::Case { sep, .. } => assert_eq!(sep.as_deref(), Some("_")),
            _ => panic!(),
        }
        let p = parse(&toks("case up for /x/ insert ! @0")).unwrap();
        assert_eq!(p.steps.len(), 2);
        match &p.steps[1] {
            Step::Insert { scope, .. } => assert!(scope.is_some()),
            _ => panic!(),
        }
        // Scope binds to case like any filter.
        let p = parse(&toks("for /x/ case up")).unwrap();
        match &p.steps[0] {
            Step::Case { scope, .. } => assert!(scope.is_some()),
            _ => panic!(),
        }
    }

    #[test]
    fn case_depth_option() {
        // depth:N parses on a stem/ext target.
        let p = parse(&toks("case low ext depth:2")).unwrap();
        match &p.steps[0] {
            Step::Case { what, depth, .. } => {
                assert_eq!(*what, CaseWhat::Ext);
                assert_eq!(*depth, 2);
            }
            _ => panic!(),
        }
        let p = parse(&toks("case up stem depth:3")).unwrap();
        match &p.steps[0] {
            Step::Case { what, depth, .. } => {
                assert_eq!(*what, CaseWhat::Stem);
                assert_eq!(*depth, 3);
            }
            _ => panic!(),
        }
        // Default is 1.
        let p = parse(&toks("case low ext")).unwrap();
        match &p.steps[0] {
            Step::Case { depth, .. } => assert_eq!(*depth, 1),
            _ => panic!(),
        }
        // depth and sep coexist (title + stem/ext).
        let p = parse(&toks("case title ext depth:2 sep:_")).unwrap();
        match &p.steps[0] {
            Step::Case { sep, depth, .. } => {
                assert_eq!(sep.as_deref(), Some("_"));
                assert_eq!(*depth, 2);
            }
            _ => panic!(),
        }
        // Options without a stem/ext target parse and are stored; the apply
        // side ignores them (`depth:` only means something to stem/ext).
        for toks_str in ["case low depth:2", "case low all depth:2"] {
            let p = parse(&toks(toks_str)).unwrap();
            match &p.steps[0] {
                Step::Case { what, depth, .. } => {
                    assert_eq!(*what, CaseWhat::All, "{toks_str}");
                    assert_eq!(*depth, 2, "{toks_str}");
                }
                _ => panic!(),
            }
        }
        // Value rules.
        assert!(parse(&toks("case low ext depth:0")).is_err());
        assert!(parse(&toks("case low ext depth:-1")).is_err());
        assert!(parse(&toks("case low ext depth:ab")).is_err());
        assert!(parse(&toks("case low ext depth:")).is_err());
        assert!(parse(&toks("case low ext depth:2 depth:3")).is_err());
        // Options stop at the next step.
        let p = parse(&toks("case low ext depth:2 squash")).unwrap();
        assert_eq!(p.steps.len(), 2);
    }

    #[test]
    fn mixed_program() {
        let p = parse(&toks("delete /mlem/ squash")).unwrap();
        assert_eq!(p.steps.len(), 2);
        let p = parse(&toks("for /IMG_/i update /IMG_/i shot")).unwrap();
        match &p.steps[0] {
            Step::Update { re, scope, .. } => {
                assert!(re.inline_ci);
                assert_eq!(
                    scope.as_ref().unwrap(),
                    &Scope::Re(Re {
                        pat: "IMG_".into(),
                        inline_ci: true
                    })
                );
            }
            _ => panic!(),
        }
    }
}
