//! Base-relative paths
//!
//! Every internal base-relative path is a flat string separated by `/`
//! (`dir/name`), and the name part never contains `/`. That holds on every
//! platform: `/` is the separator on unix, and file names cannot contain
//! `/` on Windows either (only `\`, which is a legal name byte there). All
//! disk I/O goes through `Path::join`, which accepts `/` on Windows too, so
//! the flat form is portable by construction.
//!
//! `split` is the only flat → structured conversion; `join` and `Display`
//! go the other way. The flat string is the on-disk plan-file form, so the
//! two forms stay byte-compatible.

/// A base-relative path split into its directory and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativePath {
    /// Parent directory (`""` = base), `/`-separated.
    dir: String,
    /// File name. Invariant: never contains `/`.
    name: String,
}

impl RelativePath {
    /// Build from already-split parts. Panics if `name` contains `/`:
    /// callers pass either the unsplit part of a flat path (via `split`)
    /// or a raw directory-entry name, and neither can contain `/`.
    pub fn new(dir: impl Into<String>, name: impl Into<String>) -> Self {
        let name = name.into();
        assert!(!name.contains('/'), "name must not contain '/': {name}");
        Self {
            dir: dir.into(),
            name,
        }
    }

    /// Parent directory (`""` = base).
    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// File name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Split a flat base-relative path at the *last* `/`; no slash → base
/// level. `"a/b/c.jpg"` → dir `"a/b"`, name `"c.jpg"`.
pub fn split(rel: &str) -> RelativePath {
    match rel.rsplit_once('/') {
        Some((dir, name)) => RelativePath::new(dir, name),
        None => RelativePath::new("", rel),
    }
}

/// Join a dir and name into flat form. `join("", name) == name`.
pub fn join(dir: &str, name: &str) -> String {
    match dir.is_empty() {
        true => name.to_string(),
        false => format!("{dir}/{name}"),
    }
}

impl std::fmt::Display for RelativePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&join(&self.dir, &self.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_round_trips() {
        for (flat, dir, name) in [
            ("a.jpg", "", "a.jpg"),
            ("docs/c.jpg", "docs", "c.jpg"),
            ("a/b/c.jpg", "a/b", "c.jpg"),
        ] {
            let sp = split(flat);
            assert_eq!((sp.dir(), sp.name()), (dir, name));
            assert_eq!(sp.to_string(), flat);
        }
    }

    #[test]
    fn split_uses_last_slash() {
        let sp = split("docs/sub/myplan.txt");
        assert_eq!((sp.dir(), sp.name()), ("docs/sub", "myplan.txt"));
    }

    #[test]
    fn backslash_is_a_name_byte() {
        let sp = split(r"docs\odd.jpg");
        assert_eq!((sp.dir(), sp.name()), ("", r"docs\odd.jpg"));
        assert_eq!(sp.to_string(), r"docs\odd.jpg");
    }
}
