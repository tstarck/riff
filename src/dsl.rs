//! Filter DSL: tokenize, name prefix resolution, arg types, precise errors.
//!
//! Grammar (§6–7): `NAME args…` applied left to right; `/…/` regex args
//! (`\/` escapes, optional inline `i` flag); `@N` char positions (negative
//! counts from the end); bare tokens are literals; `pad:N`/`ord`/`roman`/
//! `from:N` modifiers. `for <PATTERN> <FILTER>` binds a scope (regex when
//! the pattern is slash-delimited, glob otherwise) to the single following
//! filter.
//!
//! Argument positions are filter-specific, so a bare token that happens to
//! be a filter name is still taken as an argument when the filter expects
//! one there (`insert update` inserts the literal `update`).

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

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Insert {
        text: String,
        pos: Option<i64>,
        pad: Option<usize>,
        ord: bool,
        roman: bool,
        from: i64,
        scope: Option<Scope>,
    },
    Cut {
        start: i64,
        len: i64,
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
    Lower {
        scope: Option<Scope>,
    },
    Upper {
        scope: Option<Scope>,
    },
    Title {
        per_word: bool,
        scope: Option<Scope>,
    },
    Squash {
        scope: Option<Scope>,
    },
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
    "cut",
    "delete",
    "insert",
    "lowercase",
    "squash",
    "titlecase",
    "update",
    "uppercase",
];

fn usage(name: &str) -> &'static str {
    match name {
        "insert" => "insert TEXT [@POS] [pad:N] [ord] [roman] [from:N]",
        "cut" => "cut START LEN",
        "update" => "update /PATTERN/ REPL",
        "delete" => "delete /PATTERN/",
        "lowercase" => "lowercase",
        "uppercase" => "uppercase",
        "titlecase" => "titlecase [c]",
        "squash" => "squash",
        _ => unreachable!(),
    }
}

/// Exact name wins; otherwise a unique prefix. Ambiguous → error listing
/// candidates (`u` → “matches `update`, `uppercase`”).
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
        || tok == "roman"
        || (tok.starts_with("pad:")
            && tok[4..].bytes().all(|b| b.is_ascii_digit())
            && !tok[4..].is_empty())
        || (tok.starts_with("from:") && {
            let body = &tok[5..];
            let digits = body.strip_prefix('-').unwrap_or(body);
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        })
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
                let mut pos = None;
                if i < tokens.len() && tokens[i].starts_with('@') {
                    pos = Some(parse_pos(&tokens[i])?);
                    i += 1;
                }
                let mut pad = None;
                let mut ord = false;
                let mut roman = false;
                let mut from = 1i64;
                while i < tokens.len() && is_mod(&tokens[i]) {
                    let t = tokens[i].clone();
                    if let Some(p) = t.strip_prefix("pad:") {
                        if pad.is_some() {
                            return Err(DslError::new("insert: pad given twice"));
                        }
                        let n = parse_int(p, "pad:N", false)?;
                        if n < 1 {
                            return Err(DslError::new("insert: pad must be ≥ 1"));
                        }
                        pad = Some(n as usize);
                    } else if t == "ord" {
                        if ord {
                            return Err(DslError::new("insert: ord given twice"));
                        }
                        ord = true;
                    } else if t == "roman" {
                        if roman {
                            return Err(DslError::new("insert: roman given twice"));
                        }
                        roman = true;
                    } else if let Some(f) = t.strip_prefix("from:") {
                        from = parse_int(f, "from:N", true)?;
                    }
                    i += 1;
                }
                steps.push(Step::Insert {
                    text,
                    pos,
                    pad,
                    ord,
                    roman,
                    from,
                    scope,
                });
            }
            "cut" => {
                let have = tokens.len() - i;
                if have < 2 {
                    return Err(DslError::new(format!(
                        "cut needs START and LEN ({}) but got {have} argument{}",
                        usage("cut"),
                        if have == 1 { "" } else { "s" }
                    )));
                }
                let start = parse_int(&tokens[i], "cut START", true)?;
                let len = parse_int(&tokens[i + 1], "cut LEN", false)?;
                if len < 0 {
                    return Err(DslError::new("cut: LEN must be ≥ 0"));
                }
                i += 2;
                steps.push(Step::Cut { start, len, scope });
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
            "lowercase" | "uppercase" | "squash" => {
                if i < tokens.len() && !is_next_filter(&tokens[i]) {
                    return Err(DslError::new(format!(
                        "{canon} takes no arguments; unexpected {}",
                        tokens[i]
                    )));
                }
                steps.push(match canon {
                    "lowercase" => Step::Lower { scope },
                    "uppercase" => Step::Upper { scope },
                    _ => Step::Squash { scope },
                });
            }
            "titlecase" => {
                let per_word = if i < tokens.len() && tokens[i] == "c" {
                    i += 1;
                    true
                } else {
                    false
                };
                steps.push(Step::Title { per_word, scope });
            }
            _ => unreachable!("resolve_name returned a non-canonical name"),
        }
    }
    Ok(Program { steps })
}

/// Is this token the start of the *next* filter (used to stop argument
/// consumption for zero-arg filters)? A bare token that resolves to a
/// filter name ends the previous filter — but `insert`'s TEXT is consumed
/// positionally, so this only guards the no-arg filters, where any
/// following token is a stray argument.
fn is_next_filter(tok: &str) -> bool {
    FILTER_NAMES.contains(&tok) || FILTER_NAMES.iter().any(|n| n.starts_with(tok))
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
        assert_eq!(resolve_name("l"), Ok("lowercase"));
        assert_eq!(resolve_name("t"), Ok("titlecase"));
        assert_eq!(resolve_name("i"), Ok("insert"));
        assert_eq!(resolve_name("c"), Ok("cut"));
        assert!(resolve_name("up").is_err()); // ambiguous: update/uppercase
        assert!(resolve_name("nope").is_err());
    }

    #[test]
    fn name_ambiguity() {
        let e = resolve_name("u").unwrap_err();
        assert!(e.to_string().contains("update"), "{}", e);
        assert!(e.to_string().contains("uppercase"), "{}", e);
        let e = resolve_name("up").unwrap_err();
        assert!(e.to_string().contains("ambiguous"), "{}", e);
        assert_eq!(resolve_name("uppe"), Ok("uppercase"));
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
        let p = parse(&toks("insert pic#")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Insert {
                text: "pic#".into(),
                pos: None,
                pad: None,
                ord: false,
                roman: false,
                from: 1,
                scope: None,
            }]
        );
        let p = parse(&toks("insert pic# @-1 pad:2 ord from:3")).unwrap();
        match &p.steps[0] {
            Step::Insert {
                text,
                pos,
                pad,
                ord,
                roman,
                from,
                scope,
            } => {
                assert_eq!(text, "pic#");
                assert_eq!(*pos, Some(-1));
                assert_eq!(*pad, Some(2));
                assert!(*ord && !*roman && *from == 3);
                assert!(scope.is_none());
            }
            _ => panic!(),
        }
        // Bare token that is a filter name is still TEXT (positional).
        let p = parse(&toks("insert update")).unwrap();
        match &p.steps[0] {
            Step::Insert { text, .. } => assert_eq!(text, "update"),
            _ => panic!(),
        }
        // Stray bare token after the modifiers → next (unknown) filter.
        assert!(parse(&toks("insert x y")).is_err());
        assert!(parse(&toks("insert")).is_err());
        assert!(parse(&toks("insert x pad:2 pad:3")).is_err());
        assert!(parse(&toks("insert x pad:0")).is_err());
    }

    #[test]
    fn for_scopes() {
        let p = parse(&toks("for *.jpg insert pic# pad:2 delete /-copy/")).unwrap();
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
        let p = parse(&toks("cut 3 2")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Cut {
                start: 3,
                len: 2,
                scope: None
            }]
        );
        assert!(parse(&toks("cut 3")).is_err());
        assert!(parse(&toks("cut a 2")).is_err());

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
            parse(&toks("lowercase")).unwrap().steps,
            vec![Step::Lower { scope: None }]
        );
        assert_eq!(
            parse(&toks("uppercase")).unwrap().steps,
            vec![Step::Upper { scope: None }]
        );
        assert_eq!(
            parse(&toks("squash")).unwrap().steps,
            vec![Step::Squash { scope: None }]
        );
        assert!(parse(&toks("squash x")).is_err());

        let p = parse(&toks("titlecase")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Title {
                per_word: false,
                scope: None
            }]
        );
        let p = parse(&toks("titlecase c")).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Title {
                per_word: true,
                scope: None
            }]
        );
        assert!(parse(&toks("titlecase x")).is_err());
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
