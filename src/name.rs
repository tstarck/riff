#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Nul,
    Newline,
    Empty,
}

impl std::fmt::Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NameError::Nul => write!(f, "name contains a NUL byte"),
            NameError::Newline => write!(f, "name contains a newline"),
            NameError::Empty => write!(f, "name is empty after trimming"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Hygiene {
    /// Leading/trailing whitespace is present.
    pub trimmed: bool,
    /// Contains whitespace other than U+0020 (tab, NBSP, U+2000–200A, …).
    pub odd_whitespace: bool,
    /// Contains two or more adjacent U+0020 spaces.
    pub double_space: bool,
}

fn scan(name: &str) -> (Hygiene, String) {
    let trimmed = name.trim();
    let h = Hygiene {
        trimmed: trimmed != name,
        odd_whitespace: trimmed.chars().any(|c| c.is_whitespace() && c != ' '),
        double_space: trimmed.as_bytes().windows(2).any(|w| w == b"  "),
    };
    (h, trimmed.to_string())
}

/// For dst names and plan-file names: errors on NUL/newline/ empty-after-trim,
/// returns the trimmed name plus the diagnostics.
pub fn normalize(name: &str) -> Result<(String, Hygiene), NameError> {
    if name.contains('\0') {
        return Err(NameError::Nul);
    }
    if name.contains('\n') {
        return Err(NameError::Newline);
    }
    let (h, t) = scan(name);
    if t.is_empty() {
        return Err(NameError::Empty);
    }
    Ok((t, h))
}

/// For names that must keep their on-disk form: same diagnostics, the original
/// string is returned unchanged.
pub fn check(name: &str) -> Result<(String, Hygiene), NameError> {
    if name.contains('\0') {
        return Err(NameError::Nul);
    }
    if name.contains('\n') {
        return Err(NameError::Newline);
    }
    let (h, _) = scan(name);
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    Ok((name.to_string(), h))
}

/// Split a name into stem and extension.
///
/// The extension may span up to `depth` dot-separated parts, but less when the
/// name has fewer dots. Extension includes the separating dot, so `stem + ext
/// == name`. Leading or trailing dot does not count as extension separator.
pub fn split_ext_n(name: &str, depth: usize) -> (&str, &str) {
    let dots: Vec<usize> = name.match_indices('.').map(|(i, _)| i).collect();
    // Best effort: never reach past the last dot.
    let n = dots.len().min(depth);
    // The n-th dot from the end; n == 0 finds nothing.
    let Some(&i) = dots.get(dots.len() - n) else {
        return (name, "");
    };
    if i > 0 && i + 1 < name.len() {
        (&name[..i], &name[i..])
    } else {
        (name, "")
    }
}

/// One warning line for a name with any hygiene issues.
pub fn describe(h: Hygiene, name: &str) -> Option<String> {
    let mut issues = Vec::new();
    if h.trimmed {
        issues.push("leading/trailing whitespace".to_string());
    }
    if h.odd_whitespace {
        issues.push("non-space whitespace".to_string());
    }
    if h.double_space {
        issues.push("multiple adjacent spaces".to_string());
    }
    if issues.is_empty() {
        None
    } else {
        Some(format!("name {name:?}: {}", issues.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_name() {
        let (t, h) = normalize("file.txt").unwrap();
        assert_eq!(t, "file.txt");
        assert!(!h.trimmed && !h.odd_whitespace && !h.double_space);
    }

    #[test]
    fn trims_and_warns() {
        let (t, h) = normalize("  file.txt ").unwrap();
        assert_eq!(t, "file.txt");
        assert!(h.trimmed && !h.odd_whitespace && !h.double_space);
    }

    #[test]
    fn odd_whitespace() {
        let (_, h) = normalize("a\tb").unwrap();
        assert!(h.odd_whitespace);
        let (_, h) = normalize("a\u{a0}b").unwrap();
        assert!(h.odd_whitespace);
        let (_, h) = normalize("a\u{2007}b").unwrap();
        assert!(h.odd_whitespace);
    }

    #[test]
    fn double_space() {
        let (_, h) = normalize("a  b").unwrap();
        assert!(h.double_space);
        let (_, h) = normalize("a b").unwrap();
        assert!(!h.double_space);
    }

    #[test]
    fn errors() {
        assert!(matches!(normalize("a\0b"), Err(NameError::Nul)));
        assert!(matches!(normalize("a\nb"), Err(NameError::Newline)));
        assert!(matches!(normalize("   "), Err(NameError::Empty)));
        assert!(matches!(normalize(""), Err(NameError::Empty)));
    }

    #[test]
    fn check_keeps_raw() {
        let (t, h) = check("  raw ").unwrap();
        assert_eq!(t, "  raw ");
        assert!(h.trimmed);
    }

    #[test]
    fn split_ext_n_table() {
        // depth 1 is the classic last-dot split; earlier dots stay in the stem.
        assert_eq!(split_ext_n("file.txt", 1), ("file", ".txt"));
        assert_eq!(split_ext_n("a.TXT", 1), ("a", ".TXT"));
        assert_eq!(split_ext_n("a.b.txt", 1), ("a.b", ".txt"));
        assert_eq!(split_ext_n("archive.tar.gz", 1), ("archive.tar", ".gz"));
        // depth 2 spans the two-part extension.
        assert_eq!(split_ext_n("archive.tar.gz", 2), ("archive", ".tar.gz"));
        // best effort: fewer dots than depth → the last dot.
        assert_eq!(split_ext_n("notes.txt", 2), ("notes", ".txt"));
        // depth beyond the dot count caps at the first dot: the extension
        // spans all parts.
        assert_eq!(split_ext_n("archive.tar.gz", 3), ("archive", ".tar.gz"));
        // no dots → no extension.
        assert_eq!(split_ext_n("noext", 1), ("noext", ""));
        assert_eq!(split_ext_n("README", 2), ("README", ""));
        // leading dot = hidden file, no extension, at any depth.
        assert_eq!(split_ext_n(".hidden", 1), (".hidden", ""));
        assert_eq!(split_ext_n(".bashrc", 2), (".bashrc", ""));
        // trailing dot: nothing after it, no extension.
        assert_eq!(split_ext_n("a.", 1), ("a.", ""));
        assert_eq!(split_ext_n("a.", 2), ("a.", ""));
    }

    #[test]
    fn describe_once() {
        let h = Hygiene {
            trimmed: true,
            odd_whitespace: true,
            double_space: false,
        };
        let d = describe(h, " x ").unwrap();
        assert!(d.contains("leading/trailing whitespace"));
        assert!(d.contains("non-space whitespace"));
        assert!(!d.contains("multiple"));
        assert!(describe(Hygiene::default(), "x").is_none());
    }
}
