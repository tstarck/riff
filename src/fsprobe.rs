//! Case-sensitivity probe (§10.3).
//!
//! Per involved directory: create a lowercase probe file in the `.riff`
//! namespace, then try to `create_new` its uppercase twin. If the
//! uppercase name is already taken (by the lowercase file), the FS is
//! case-insensitive. Results are cached by `st_dev` — a multi-directory
//! plan can span mounts, but each device is probed at most once. Side
//! effect: one transient file per probed directory, deleted immediately.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct FsProbe {
    /// `st_dev` of the probe directory → case-sensitive or not.
    /// Public for tests.
    pub cache: BTreeMap<u64, bool>,
}

impl FsProbe {
    pub fn new() -> Self {
        Self::default()
    }

    /// True if the filesystem containing `dir` distinguishes case.
    pub fn case_sensitive(&mut self, dir: &Path) -> io::Result<bool> {
        let meta = std::fs::metadata(dir)?;
        let dev = meta.dev();
        if let Some(&cs) = self.cache.get(&dev) {
            return Ok(cs);
        }

        let lo = probe_path(dir, false);
        let up = probe_path(dir, true);
        // Clear any stale probe from a crashed run with the same pid.
        let _ = std::fs::remove_file(&lo);
        let _ = std::fs::remove_file(&up);
        std::fs::write(&lo, b"riff")?;

        let cs = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&up)
        {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => {
                let _ = std::fs::remove_file(&lo);
                return Err(e);
            }
        };

        let _ = std::fs::remove_file(&lo);
        let _ = std::fs::remove_file(&up);
        self.cache.insert(dev, cs);
        Ok(cs)
    }
}

/// Probe file name: `.riff-probe-<pid>` / `.riff-PROBE-<pid>`. Digits only
/// after the marker so the two names differ exactly in the `probe` case.
fn probe_path(dir: &Path, upper: bool) -> PathBuf {
    let marker = if upper { "PROBE" } else { "probe" };
    dir.join(format!(".riff-{marker}-{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Per-test scratch dir: tests run in parallel and share the pid.
    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("riff-fsprobe-test-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn probe_reports_case_sensitive_on_linux() {
        let d = scratch("cs");
        let mut p = FsProbe::new();
        assert!(p.case_sensitive(&d).unwrap());
        // Probe files are cleaned up.
        let left: Vec<_> = fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn second_dir_same_device_served_from_cache() {
        let d = scratch("cache");
        let d2 = d.join("sub");
        fs::create_dir(&d2).unwrap();
        let mut p = FsProbe::new();
        assert!(p.case_sensitive(&d).unwrap());
        assert!(p.case_sensitive(&d2).unwrap());
        assert_eq!(p.cache.len(), 1, "one probe per device");
        let _ = fs::remove_dir_all(&d);
    }
}
