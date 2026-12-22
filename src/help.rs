//! Help texts for filters
//!
//! See `riff help <filter>` and `riff help filters`.

use crate::dsl::{usage, FILTER_NAMES};

/// A resolved `riff help` topic.
#[derive(Debug)]
pub enum Topic {
    /// A subcommand.
    Subcommand(&'static str),
    /// The all-filters overview.
    Overview,
    /// One help text of a filter.
    Filter(&'static str),
}

/// Subcommand names resolve exactly; filter names also resolve by prefix.
const SUBCOMMANDS: &[&str] = &["exec", "plan", "apply", "help"];

/// One-line descriptions, in overview order. Also the section headers.
const TAGLINES: &[(&str, &str)] = &[
    ("insert", "insert text at a position, with an optional counter"),
    ("cut", "remove a substring by span (A+B) or range (A..B)"),
    ("delete", "remove every match of a regex"),
    ("update", "substitute a regex match with text ($0/$1/$name refs)"),
    ("case", "change capitalization of the name, stem, or extension"),
    ("squash", "transliterate Latin diacritics to ASCII"),
    ("for", "apply the next filter only to matching files (meta filter)"),
];

/// All filter names help cover
fn all_filters() -> Vec<&'static str> {
    let mut names: Vec<&str> = FILTER_NAMES.to_vec();
    names.push("for");
    names.sort();
    names
}

/// Resolve a help topic.
pub fn resolve(topic: &str) -> Result<Topic, String> {
    if let Some(name) = SUBCOMMANDS.iter().find(|n| **n == topic) {
        return Ok(Topic::Subcommand(name));
    }
    let mut pool = all_filters();
    pool.push("filters");
    if let Some(name) = pool.iter().find(|n| **n == topic) {
        return Ok(if *name == "filters" {
            Topic::Overview
        } else {
            Topic::Filter(name)
        });
    }
    let mut matches: Vec<&str> = pool.iter().copied().filter(|n| n.starts_with(topic)).collect();
    match matches.len() {
        1 => {
            let name = matches.remove(0);
            Ok(if name == "filters" {
                Topic::Overview
            } else {
                Topic::Filter(name)
            })
        }
        0 => Err(format!(
            "unknown help topic {topic:?} (filters: {}; subcommands: {})",
            all_filters().join(", "),
            SUBCOMMANDS.join(", ")
        )),
        _ => {
            matches.sort();
            Err(format!(
                "help topic {topic:?} is ambiguous; matches {}",
                matches
                    .iter()
                    .map(|s| format!("{s:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
    }
}

pub fn filter_text(name: &str) -> String {
    let tagline = TAGLINES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
        .unwrap_or("?");
    let body = BODY
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, b)| *b)
        .unwrap_or("");
    format!("{name} — {tagline}\n\nUsage:\n  {}\n\n{body}", usage(name))
}

pub fn overview_text() -> String {
    let mut s = String::from(
        "Filters are applied left to right; positions are 0-based character
indices, and negative values count backward from the end of the filename.
Regex arguments are slash fenced and accept an inline /…/i flag. Patterns
use the syntax of the Rust regex crate.

",
    );
    for (name, tag) in TAGLINES {
        s.push_str(&format!("  {name:<7}  {tag}\n"));
    }
    s.push_str("\nRun `riff help <filter>` for full syntax and examples.\n");
    s
}

const BODY: &[(&str, &str)] = &[
    (
        "insert",
        r#"TEXT is inserted at the required position, one of:
  @POS             a static character offset; @0 is the front, and a
                   negative offset counts from the end
  after /PATTERN/  insert directly after the first regex match
  before /PATTERN/ insert directly before the first regex match

A position which does not exist (static offset) or does not match
(regex) skips the file and spends no counter number. To append at
the end of a filename, use: after /$/

Counter — a run of # in TEXT is replaced by a per-file counter that
increments for each file the insert applies to. Every # run in one
TEXT gets the same value; each insert in a pipeline has its own:
  (default)  a natural number from 1, zero-padded to the run width
  pad:C      pad with character C instead of zero
  from:N     the counter's start value (may be negative)
  step:M     increment per file (may be negative)
  ord        append an ordinal suffix (1st, 2nd, 3rd, ...)

Examples:
  insert . @0                  gitignore → .gitignore
  insert -copy before /\.jpg/  photo.jpg → photo-copy.jpg
  insert .gz after /$/         pack.tar  → pack.tar.gz

  insert ' - ##' @6  artist - song a.txt → artist - 01 - song a.txt
                     artist - song b.txt → artist - 02 - song b.txt"#,
    ),
    (
        "cut",
        r#"Positions are 0-based; any position may be negative, counting
backward from the end of the name.

Span — cut A+B / cut A-B: anchor at A, then remove B characters.
The removed region is the half-open span between the anchor and A+B.
  A  the anchor: where removal begins; may be negative, and is
     clamped to the name before the region is computed
  B  how many characters to remove; positive removes rightward from
     the anchor, negative removes leftward

Range — cut A..B: the half-open region [A, B) — includes A, excludes
B. An empty or inverted region (A >= B after resolution) removes
nothing; that is not an error.

Examples:
  cut 1+2     example.txt     →  emple.txt
  cut 3-2     example.txt     →  emple.txt   (same cut, leftwards)
  cut -2-4    example.txt.gz  →  example.gz
  cut 2..5    example.txt     →  exle.txt
  cut -9..-6  example.txt     →  exle.txt    (same region, negative)
  cut 5..2    inverted.txt    →  inverted.txt  (no-op)"#,
    ),
    (
        "delete",
        r#"Remove every match of the regex. A file with no match is left
unchanged.

Examples:
  delete /-copy\d+/  a-copy2.txt  →  a.txt
                     b-moved.txt  →  b-moved.txt  (unchanged)"#,
    ),
    (
        "update",
        r#"Replace every regex match with REPL. The pattern is applied as
many times as it matches. REPL may reference capture groups:
  $0              the whole match
  $1, $2, ...     captures by index
  $name, ${name}  a named group
  $$              a literal $

An unbraced reference greedily consumes valid group-name characters
([A-Za-z0-9_]): $1a is a group named 1a, not group 1 followed by a.
Use ${...} to disambiguate. Referencing a group the pattern does not
have is an error, caught before any rename, and aborts the run.

Examples:
  update /(\d+)(\d+)/ $2-$1      a12-b34   →  a2-1-b4-3
  update /(ella)/ $0-$1-$1       umbrella  →  umbrella-ella-ella
  update /(?<nro>\d+)/ ${nro}0   file-12   →  file-120
  update /A/i o                  nAan      →  noon"#,
    ),
    (
        "case",
        r#"How (required):
  up / upper    UPPERCASE
  low / lower   lowercase
  title         Title Case

What (default: all):
  all    the whole name
  stem   the filename without its extension
  ext    the extension only

The name splits into a stem and an extension at the last dot. A name
with no extension treats ext as a no-op and stem as the whole name.
A leading dot (a hidden file like .gitignore) is not an extension.

Options:
  depth:N     split at the Nth dot from the end, so the extension
              spans N parts. If the name has fewer dots than N, the
              split lands on the first dot and the extension spans
              all of them.
  sep:<chars> title only: replace the default separator set with
              these characters. The default separators are
              whitespace, _ , : ; ( ) [ ] and -.

Title case uppercases the first character and the character after
every separator. Case uses standard Unicode mapping in Rust (ß →
SS under up).

Examples:
  case up stem         readme.md          →  README.md
                       license            →  LICENSE
  case low ext depth:2 IMG_0007.JPG       →  IMG_0007.jpg
                       Release.TAR.GZ     →  Release.tar.gz
  case title           hi all_foo-bar.txt →  Hi All_Foo-Bar.txt
  case title sep:_-    hello world        →  Hello world"#,
    ),
    (
        "squash",
        r#"Transliterate Latin diacritics to ASCII. Takes no arguments.
Two mechanisms:
  - a curated table for Latin characters with no canonical
    decomposition: ß→ss, æ→ae, Æ→AE, œ→oe, ø→o, Ø→O, þ→th, ð→d,
    ſ→s, ı→i, ƒ→f
  - otherwise, Unicode NFD decomposition with the combining marks
    stripped, keeping the base — but only when the base is Latin

Non-Latin scripts pass through unchanged; in a mixed name only the
Latin parts are squashed.

Examples:
  squash   straße      →  strasse
  squash   café-naïve  →  cafe-naive
  squash   ファイル     →  ファイル  (unchanged)"#,
    ),
    (
        "for",
        r#"Apply the next filter only to filenames matching PATTERN.

PATTERN is either:
  a glob (default)   * and ? do not cross /, but ** does
  a regex in /…/     matched against the file's path relative to
                     the working directory

The scope is evaluated against the name as it evolves, so a for
sees the result of any preceding filter. A counter inside a scoped
filter numbers only the files it actually applies to.

Examples:
  for *.jpg insert '#-' @0   cat.jpg    →  1-cat.jpg
                             dog.jpg    →  2-dog.jpg
                             bunny.txt  →  bunny.txt  (out of scope)
  for /docs/ case up         docs/a.jpg →  docs/A.JPG"#,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[&str] = &["insert", "cut", "delete", "update", "case", "squash", "for"];

    #[test]
    fn resolve_exact_and_prefix() {
        for name in ALL {
            assert!(matches!(resolve(name), Ok(Topic::Filter(n)) if n == *name));
        }
        assert!(matches!(resolve("ins"), Ok(Topic::Filter("insert"))));
        assert!(matches!(resolve("squ"), Ok(Topic::Filter("squash"))));
        assert!(matches!(resolve("up"), Ok(Topic::Filter("update"))));
        assert!(matches!(resolve("filters"), Ok(Topic::Overview)));
        assert!(matches!(resolve("filt"), Ok(Topic::Overview)));
    }

    #[test]
    fn resolve_subcommands_exact_only() {
        for sc in SUBCOMMANDS {
            assert!(matches!(resolve(sc), Ok(Topic::Subcommand(n)) if n == *sc));
        }
        assert!(resolve("exe").is_err());
        assert!(resolve("pl").is_err());
    }

    #[test]
    fn resolve_ambiguous_and_unknown() {
        let e = resolve("c").unwrap_err();
        assert!(e.contains("ambiguous"), "{e}");
        assert!(e.contains("case") && e.contains("cut"), "{e}");
        let e = resolve("nope").unwrap_err();
        assert!(e.contains("unknown help topic"), "{e}");
        assert!(e.contains("insert"), "{e}");
    }

    #[test]
    fn filter_texts_carry_the_usage_line() {
        for name in ALL {
            let t = filter_text(name);
            assert!(t.starts_with(&format!("{name} — ")), "{name}");
            assert!(t.contains(usage(name)), "missing usage line in {name} help");
        }
    }

    #[test]
    fn overview_lists_every_filter() {
        let t = overview_text();
        for name in ALL {
            assert!(t.contains(name), "overview missing {name}");
        }
    }
}
