//! Multi-root directory listing (non-recursive), entry selection, sorting.
//!
//! Entries are recorded base-relative (`docs/a.jpg`). Default selection:
//! regular files + symlinks→files. `--include-dirs` adds directories and
//! symlinks→dirs. Dot-entries are excluded unless `-H`. Anything whose name
//! starts with `.riff` is always excluded (plan-file namespace), as is the
//! active plan file itself. Broken symlinks are skipped.
//!
//! `on_disk` records *all* names per directory (unfiltered) so foreign-
//! target checks see the true directory contents.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub struct Entry {
    /// Base-relative path, e.g. `docs/a.jpg` or `a.jpg`.
    pub rel: String,
}

impl Entry {
    pub fn dir(&self) -> &str {
        self.rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
    }
    pub fn name(&self) -> &str {
        self.rel
            .rsplit_once('/')
            .map(|(_, n)| n)
            .unwrap_or(&self.rel)
    }
}

pub struct ScanResult {
    /// Sorted (directory order, then name order — natural or byte).
    pub entries: Vec<Entry>,
    /// dir (base-relative, "" = root) → every name present in that dir.
    pub on_disk: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanOpts {
    pub hidden: bool,
    pub include_dirs: bool,
    pub byte_sort: bool,
    /// Base-relative path of the active plan file (always excluded), if it
    /// lies inside the scanned area.
    pub plan_file_rel: Option<String>,
}

#[derive(Debug)]
pub enum ScanError {
    NotADirectory(PathBuf),
    NotFound(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::NotADirectory(p) => {
                write!(f, "scan root is not a directory: {}", p.display())
            }
            ScanError::NotFound(p) => write!(f, "scan root not found: {}", p.display()),
            ScanError::Io { path, source } => write!(f, "reading {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for ScanError {}

/// Scan `roots` (resolved against `base`); returns sorted entries.
pub fn scan(base: &Path, roots: &[PathBuf], opts: &ScanOpts) -> Result<ScanResult, ScanError> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut on_disk: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for root in roots {
        let root = base.join(root);
        let meta = match std::fs::symlink_metadata(&root) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ScanError::NotFound(root.clone()));
            }
            Err(e) => {
                return Err(ScanError::Io {
                    path: root.clone(),
                    source: e,
                });
            }
        };
        if !meta.is_dir() {
            return Err(ScanError::NotADirectory(root));
        }
        let prefix = rel_prefix(base, &root);

        let rd = match std::fs::read_dir(&root) {
            Ok(rd) => rd,
            Err(e) => {
                return Err(ScanError::Io {
                    path: root.clone(),
                    source: e,
                });
            }
        };
        let mut names: BTreeSet<String> = BTreeSet::new();
        for de in rd {
            let de = match de {
                Ok(de) => de,
                Err(e) => {
                    return Err(ScanError::Io {
                        path: root.clone(),
                        source: e,
                    });
                }
            };
            let name = de.file_name().to_string_lossy().into_owned();
            let ft = match de.file_type() {
                Ok(ft) => ft,
                Err(e) => {
                    return Err(ScanError::Io {
                        path: root.clone(),
                        source: e,
                    });
                }
            };
            names.insert(name.clone());
            if !selected(&name, &ft, opts, &root, base) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            entries.push(Entry { rel });
        }
        let dir_key = prefix;
        on_disk.entry(dir_key).or_default().extend(names);
    }

    entries.sort_by(|a, b| {
        let (da, na) = (a.dir(), a.name());
        let (db, nb) = (b.dir(), b.name());
        let c = cmp_key(da, db, opts.byte_sort);
        if c != Ordering::Equal {
            return c;
        }
        cmp_key(na, nb, opts.byte_sort)
    });

    Ok(ScanResult { entries, on_disk })
}

/// Would this directory entry be part of the rename set?
fn selected(name: &str, ft: &std::fs::FileType, opts: &ScanOpts, dir: &Path, base: &Path) -> bool {
    // Plan-file namespace: always excluded, even with --hidden.
    if name.starts_with(".riff") {
        return false;
    }
    if name.starts_with('.') && !opts.hidden {
        return false;
    }
    // The active plan file, even if outside the .riff prefix.
    if let Some(pf) = &opts.plan_file_rel {
        if let Some((pdir, pname)) = pf.split_once('/') {
            let pdir_root = base.join(pdir);
            if pdir_root == dir && pname == name {
                return false;
            }
        } else if base == dir && *pf == name {
            return false;
        }
    }
    if ft.is_dir() {
        return opts.include_dirs;
    }
    if ft.is_symlink() {
        return match std::fs::metadata(dir.join(name)) {
            // follows the link
            Ok(m) if m.is_file() => true,
            Ok(m) if m.is_dir() => opts.include_dirs,
            _ => false, // broken symlink or other target
        };
    }
    ft.is_file()
}

/// `root` (absolute) relative to `base` (absolute): "" when equal, a
/// subpath when below, a `../`-style path otherwise.
pub fn rel_prefix(base: &Path, root: &Path) -> String {
    if let Ok(r) = root.strip_prefix(base) {
        return r.to_string_lossy().into_owned();
    }
    // Path from `base` down to the common ancestor and then into `root`:
    // the common part cancels out.
    let root_c: Vec<_> = root.components().collect();
    let base_c: Vec<_> = base.components().collect();
    let mut i = 0;
    while i < root_c.len() && i < base_c.len() && root_c[i] == base_c[i] {
        i += 1;
    }
    let mut out = String::new();
    for _ in i..base_c.len() {
        out.push_str("../");
    }
    for c in &root_c[i..] {
        if matches!(c, std::path::Component::RootDir) {
            continue;
        }
        out.push_str(&c.as_os_str().to_string_lossy());
        out.push('/');
    }
    out.pop();
    out
}

/// Natural comparison: digit runs compare numerically, everything else
/// byte-wise (code-point order for chars == UTF-8 byte order).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    while i < ca.len() && j < cb.len() {
        let (x, y) = (ca[i], cb[j]);
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (va, la, na) = digit_run(&ca, i);
            let (vb, lb, nb) = digit_run(&cb, j);
            match cmp_digits(&va, &vb) {
                Ordering::Equal => match la.cmp(&lb) {
                    Ordering::Equal => {
                        i += na;
                        j += nb;
                        continue;
                    }
                    other => return other,
                },
                other => return other,
            }
        } else {
            match x.cmp(&y) {
                Ordering::Equal => {
                    i += 1;
                    j += 1;
                }
                other => return other,
            }
        }
    }
    ca.len().cmp(&cb.len())
}

fn cmp_key(a: &str, b: &str, byte_sort: bool) -> Ordering {
    if byte_sort {
        a.cmp(b)
    } else {
        natural_cmp(a, b)
    }
}

/// Digit run at `chars[start]`: (value bytes without leading zeros,
/// original run length, consumed length).
fn digit_run(chars: &[char], start: usize) -> (Vec<u8>, usize, usize) {
    let mut end = start;
    while end < chars.len() && chars[end].is_ascii_digit() {
        end += 1;
    }
    let run: String = chars[start..end].iter().collect();
    let stripped = run.trim_start_matches('0');
    (stripped.as_bytes().to_vec(), run.len(), end - start)
}

fn cmp_digits(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ord(a: &str, b: &str) -> Ordering {
        natural_cmp(a, b)
    }

    #[test]
    fn natural_basics() {
        assert_eq!(ord("img2", "img10"), Ordering::Less);
        assert_eq!(ord("a2", "a10"), Ordering::Less);
        assert_eq!(ord("img10", "img2"), Ordering::Greater);
        assert_eq!(ord("img2", "img2"), Ordering::Equal);
        assert_eq!(ord("a", "aa"), Ordering::Less);
        assert_eq!(ord("aa", "a"), Ordering::Greater);
    }

    #[test]
    fn natural_digits_vs_letters() {
        // Byte-wise elsewhere: '1' (0x31) < 'b' (0x62).
        assert_eq!(ord("a1", "ab"), Ordering::Less);
        assert_eq!(ord("ab", "a1"), Ordering::Greater);
    }

    #[test]
    fn natural_leading_zeros() {
        assert_eq!(ord("a1", "a01"), Ordering::Less); // same value, shorter first
        assert_eq!(ord("a0", "a00"), Ordering::Less);
        assert_eq!(ord("a00", "a00"), Ordering::Equal);
    }

    #[test]
    fn natural_unicode() {
        assert_eq!(ord("café", "cafe2"), Ordering::Greater); // 'é' > 'f'
        assert_eq!(ord("z", "ä"), Ordering::Less); // 'z' (0x7A) < 'ä' multibyte
    }

    #[test]
    fn natural_large_numbers() {
        // No overflow: 20-digit runs.
        let big = "9".repeat(25);
        let small = "10".repeat(25);
        assert_eq!(
            ord(&format!("n{big}"), &format!("n{small}")),
            Ordering::Less
        );
    }

    #[test]
    fn rel_prefix_cases() {
        let base = Path::new("/home/u/base");
        assert_eq!(rel_prefix(base, base), "");
        assert_eq!(rel_prefix(base, &base.join("docs")), "docs");
        assert_eq!(rel_prefix(base, &base.join("docs/deep")), "docs/deep");
        assert_eq!(rel_prefix(base, Path::new("/home/u/other")), "../other");
        assert_eq!(rel_prefix(base, Path::new("/tmp/x")), "../../../tmp/x");
    }
}
