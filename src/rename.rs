//! Plan-file replay (§9.4) and step execution (§9.5).
//!
//! `replay` classifies each requested pair against the *current* disk state
//! so an interrupted `apply` resumes instead of erroring:
//!
//! - src missing, dst present → already applied → skip (verbose note),
//! - src present, dst present-and-foreign → collision error (normal path),
//! - both present → normal,
//! - both missing → error "plan is stale (line N)".
//!
//! A dst that is itself a pair src is not foreign — the ordered plan vacates
//! it. `force` demotes Collision to Normal (the only overwrite path, D3).
//!
//! `execute` is a dumb loop over `order::Plan` steps: `fs::rename` (same
//! directory ⇒ same filesystem ⇒ atomic, no `mv` fallback), verify
//! (`from` gone, `to` present), next. On failure it stops and reports; the
//! caller keeps the plan file (D7) and exits 1.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use crate::order::{Kind, Plan, Step};
use crate::output::Out;
use crate::planfile::{self, Pair as FilePair};

/// One pair's replay class (§9.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairClass {
    /// Both present (or dst is itself a pair src) — rename as planned.
    Normal,
    /// src missing, dst present: already applied — skip.
    Skipped,
    /// Neither present: the plan is stale for this pair.
    Stale,
    /// src present, dst present and not a pair src: foreign target.
    Collision,
    /// src and dst live in different directories: validation error
    /// (renames never cross boundaries, §9.1).
    CrossBoundary,
}

/// Classify `pairs` against `disk` (base-relative dir → every name present
/// in it, `""` = base). A directory absent from the map counts as empty.
pub fn replay(
    pairs: &[FilePair],
    disk: &BTreeMap<String, BTreeSet<String>>,
    force: bool,
) -> Vec<PairClass> {
    // Every name that is a pair src, per directory: such dsts are vacated
    // by the ordered plan, so a present dst is not a collision.
    let mut srcs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in pairs {
        let (dir, name) = planfile::split_rel(&p.src);
        srcs.entry(dir.to_string())
            .or_default()
            .insert(name.to_string());
    }

    pairs
        .iter()
        .map(|p| {
            let (sdir, sname) = planfile::split_rel(&p.src);
            let (ddir, dname) = planfile::split_rel(&p.dst);
            if sdir != ddir {
                return PairClass::CrossBoundary;
            }
            let on_disk = disk.get(sdir).cloned().unwrap_or_default();
            let s = on_disk.contains(sname);
            let d = on_disk.contains(dname);
            let d_is_src = srcs
                .get(sdir)
                .map(|set| set.contains(dname))
                .unwrap_or(false);
            match (s, d) {
                (false, true) => PairClass::Skipped,
                (false, false) => PairClass::Stale,
                (true, true) if !d_is_src && !force => PairClass::Collision,
                _ => PairClass::Normal,
            }
        })
        .collect()
}

/// Raw name listings of the given base-relative directories (`""` = base),
/// for replay and foreign-target checks. A missing directory counts as
/// empty (its pairs classify as stale, which names the real problem); other
/// read errors propagate.
pub fn dir_names(
    base: &Path,
    dirs: &BTreeSet<String>,
) -> io::Result<BTreeMap<String, BTreeSet<String>>> {
    let mut out = BTreeMap::new();
    for dir in dirs {
        let p = if dir.is_empty() {
            base.to_path_buf()
        } else {
            base.join(dir)
        };
        let mut names = BTreeSet::new();
        match std::fs::read_dir(&p) {
            Ok(rd) => {
                for de in rd {
                    let de = de?;
                    names.insert(de.file_name().to_string_lossy().into_owned());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        out.insert(dir.clone(), names);
    }
    Ok(out)
}

/// `base` + base-relative `dir` + `name` (dir `""` = base itself).
fn full(base: &Path, dir: &str, name: &str) -> PathBuf {
    if dir.is_empty() {
        base.join(name)
    } else {
        base.join(dir).join(name)
    }
}

/// Execution stopped at a step (§9.5). The caller keeps the plan file and
/// exits 1; replay (§9.4) makes a retry resume, not restart.
#[derive(Debug)]
pub enum ExecError {
    /// `fs::rename` failed.
    Io {
        /// 0-based index into `Plan::steps`.
        at: usize,
        step: Step,
        source: io::Error,
    },
    /// `fs::rename` reported success but verification failed: `from` is
    /// still present or `to` is missing (concurrent modification).
    Verify {
        at: usize,
        step: Step,
        from_present: bool,
        to_present: bool,
    },
}

impl ExecError {
    /// 0-based index of the failed step in `Plan::steps`.
    pub fn at(&self) -> usize {
        match self {
            ExecError::Io { at, .. } | ExecError::Verify { at, .. } => *at,
        }
    }

    /// Steps not executed after the failure.
    pub fn remaining(&self, plan: &Plan) -> usize {
        plan.steps.len() - self.at() - 1
    }

    /// The step that failed.
    #[cfg(test)]
    pub fn step(&self) -> &Step {
        match self {
            ExecError::Io { step, .. } | ExecError::Verify { step, .. } => step,
        }
    }
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::Io { step, source, .. } => {
                write!(
                    f,
                    "renaming {} → {}: {source}",
                    rel_path(step),
                    rel_to(step)
                )
            }
            ExecError::Verify {
                step,
                from_present,
                to_present,
                ..
            } => write!(
                f,
                "rename verification failed for {} → {} (from present: {}, to present: {})",
                rel_path(step),
                rel_to(step),
                from_present,
                to_present
            ),
        }
    }
}

impl std::error::Error for ExecError {}

/// Execute the ordered plan on disk (§9.5): rename, verify, next. Stops at
/// the first failure. Returns the number of requested pairs completed:
/// every Normal step plus each cycle's final TempOut (a cycle's first pair
/// is moved by TempIn + TempOut, so its TempIn alone completes nothing).
pub fn execute(base: &Path, plan: &Plan, out: &Out) -> Result<usize, ExecError> {
    let mut renamed = 0usize;
    for (i, step) in plan.steps.iter().enumerate() {
        let from = full(base, &step.dir, &step.from);
        let to = full(base, &step.dir, &step.to);
        // Report before renaming: a failure shows progress (§12).
        match step.kind {
            Kind::Normal => out.rename_report(Some(i), &rel_path(step), &rel_to(step)),
            _ => out.temp_report(i, &rel_path(step), &rel_to(step)),
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => {}
            Err(source) => {
                return Err(ExecError::Io {
                    at: i,
                    step: step.clone(),
                    source,
                });
            }
        }
        let from_present = std::fs::symlink_metadata(&from).is_ok();
        let to_present = std::fs::symlink_metadata(&to).is_ok();
        if from_present || !to_present {
            return Err(ExecError::Verify {
                at: i,
                step: step.clone(),
                from_present,
                to_present,
            });
        }
        match step.kind {
            Kind::Normal | Kind::TempOut => renamed += 1,
            Kind::TempIn => {}
        }
    }
    Ok(renamed)
}

/// Base-relative display of a step's src/dst (dir prefixed when non-base).
fn rel_path(step: &Step) -> String {
    if step.dir.is_empty() {
        step.from.clone()
    } else {
        format!("{}/{}", step.dir, step.from)
    }
}

fn rel_to(step: &Step) -> String {
    if step.dir.is_empty() {
        step.to.clone()
    } else {
        format!("{}/{}", step.dir, step.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order;

    fn pairs(p: &[(&str, &str)]) -> Vec<FilePair> {
        p.iter()
            .enumerate()
            .map(|(i, (s, d))| FilePair::new(i * 2 + 1, *s, *d))
            .collect()
    }

    fn disk(dirs: &[(&str, &[&str])]) -> BTreeMap<String, BTreeSet<String>> {
        dirs.iter()
            .map(|(d, names)| {
                (
                    (*d).to_string(),
                    names.iter().map(|s| s.to_string()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn both_present_dst_not_a_src_is_collision() {
        // `a → b` with b on disk and not vacated by any pair: overwriting
        // b would destroy it — the plain-name collision case.
        let ps = pairs(&[("a", "b")]);
        let d = disk(&[("", &["a", "b"])]);
        assert_eq!(replay(&ps, &d, false), vec![PairClass::Collision]);
        assert_eq!(replay(&ps, &d, true), vec![PairClass::Normal]);
    }

    #[test]
    fn src_missing_dst_present_is_skipped() {
        let ps = pairs(&[("a", "b")]);
        let d = disk(&[("", &["b"])]);
        assert_eq!(replay(&ps, &d, false), vec![PairClass::Skipped]);
    }

    #[test]
    fn both_missing_is_stale() {
        let ps = pairs(&[("a", "b")]);
        let d = disk(&[("", &["other"])]);
        assert_eq!(replay(&ps, &d, false), vec![PairClass::Stale]);
    }

    #[test]
    fn foreign_dst_is_collision_unless_force() {
        let ps = pairs(&[("a", "b")]);
        let d = disk(&[("", &["a", "b"])]);
        // Both present → normal only when the dst is a pair src or forced:
        // here dst "b" is not a src, but the pair itself is `a → b` and
        // "both present" is the collision case.
        assert_eq!(replay(&ps, &d, false), vec![PairClass::Collision]);
        assert_eq!(replay(&ps, &d, true), vec![PairClass::Normal]);
    }

    #[test]
    fn dst_that_is_pair_src_is_not_foreign() {
        // Chain a→b, b→c: b exists on disk but pair 2 vacates it.
        let ps = pairs(&[("a", "b"), ("b", "c")]);
        let d = disk(&[("", &["a", "b"])]);
        assert_eq!(
            replay(&ps, &d, false),
            vec![PairClass::Normal, PairClass::Normal]
        );
    }

    #[test]
    fn chain_resume_after_partial_apply() {
        // a→b, b→c; crashed after b→c: b gone, c present.
        let ps = pairs(&[("a", "b"), ("b", "c")]);
        let d = disk(&[("", &["a", "c"])]);
        assert_eq!(
            replay(&ps, &d, false),
            vec![PairClass::Normal, PairClass::Skipped]
        );
    }

    #[test]
    fn cross_boundary_is_flagged() {
        let ps = pairs(&[("a/x", "b/x")]);
        assert_eq!(
            replay(&ps, &BTreeMap::new(), false),
            vec![PairClass::CrossBoundary]
        );
    }

    #[test]
    fn per_directory_isolation() {
        let ps = pairs(&[("d1/a", "d1/b"), ("d2/a", "d2/b")]);
        let d = disk(&[("d1", &["a", "b"]), ("d2", &["a"])]);
        assert_eq!(
            replay(&ps, &d, false),
            vec![PairClass::Collision, PairClass::Normal]
        );
    }

    #[test]
    fn absent_dir_counts_as_empty() {
        let ps = pairs(&[("gone/a", "gone/b")]);
        assert_eq!(replay(&ps, &BTreeMap::new(), false), vec![PairClass::Stale]);
    }

    #[test]
    fn dir_names_lists_and_tolerates_missing() {
        let dir =
            std::env::temp_dir().join(format!("riff-rename-test-dirnames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::write(dir.join("b.txt"), b"x").unwrap();
        let mut dirs = BTreeSet::new();
        dirs.insert(String::new());
        dirs.insert("sub".to_string()); // does not exist → empty
        let got = dir_names(&dir, &dirs).unwrap();
        assert_eq!(
            got[""],
            BTreeSet::from(["a.txt".to_string(), "b.txt".to_string()])
        );
        assert_eq!(got["sub"], BTreeSet::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("riff-rename-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn out() -> Out {
        Out::test(0, false, false, false, 80) // quiet: no reporting noise
    }

    #[test]
    fn execute_simple_chain_on_disk() {
        let d = scratch("chain");
        std::fs::write(d.join("a"), b"1").unwrap();
        std::fs::write(d.join("b"), b"2").unwrap();
        std::fs::write(d.join("c"), b"3").unwrap();
        // Chain a→b, b→c, c→d: order must emit c→d, b→c, a→b.
        let mut pairs = BTreeMap::new();
        pairs.insert(
            String::new(),
            vec![
                order::Pair::new("a", "b"),
                order::Pair::new("b", "c"),
                order::Pair::new("c", "d"),
            ],
        );
        let disk = dir_names(&d, &["".to_string()].into_iter().collect()).unwrap();
        let plan = order::order(&pairs, &disk, false).unwrap();
        assert_eq!(
            execute(&d, &plan, &out()).unwrap(),
            3,
            "three requested pairs renamed"
        );
        assert!(!d.join("a").exists());
        assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(d.join("c")).unwrap(), "2");
        assert_eq!(std::fs::read_to_string(d.join("d")).unwrap(), "3");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn execute_two_cycle_via_temp() {
        let d = scratch("cycle");
        std::fs::write(d.join("a"), b"A").unwrap();
        std::fs::write(d.join("b"), b"B").unwrap();
        let mut pairs = BTreeMap::new();
        pairs.insert(
            String::new(),
            vec![order::Pair::new("a", "b"), order::Pair::new("b", "a")],
        );
        let disk = dir_names(&d, &["".to_string()].into_iter().collect()).unwrap();
        let plan = order::order(&pairs, &disk, false).unwrap();
        assert_eq!(execute(&d, &plan, &out()).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "A");
        // No temp names left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".riff"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn execute_subdir_paths() {
        let d = scratch("subdir");
        std::fs::create_dir(d.join("docs")).unwrap();
        std::fs::write(d.join("docs/x"), b"x").unwrap();
        let plan = Plan {
            steps: vec![Step {
                dir: "docs".to_string(),
                from: "x".to_string(),
                to: "y".to_string(),
                kind: Kind::Normal,
            }],
            ..Default::default()
        };
        assert_eq!(execute(&d, &plan, &out()).unwrap(), 1);
        assert!(!d.join("docs/x").exists());
        assert_eq!(std::fs::read_to_string(d.join("docs/y")).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn execute_missing_src_is_io_error_at_step() {
        let d = scratch("fail");
        std::fs::write(d.join("b"), b"2").unwrap();
        let plan = Plan {
            steps: vec![
                Step {
                    dir: String::new(),
                    from: "ghost".to_string(),
                    to: "h".to_string(),
                    kind: Kind::Normal,
                },
                Step {
                    dir: String::new(),
                    from: "b".to_string(),
                    to: "c".to_string(),
                    kind: Kind::Normal,
                },
            ],
            ..Default::default()
        };
        let e = execute(&d, &plan, &out()).unwrap_err();
        assert!(matches!(e, ExecError::Io { .. }), "{e:?}");
        assert_eq!(e.at(), 0);
        assert_eq!(e.remaining(&plan), 1);
        assert_eq!(e.step().from, "ghost");
        // The second step never ran.
        assert!(d.join("b").exists());
        assert!(!d.join("c").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn execute_counts_only_normal_steps() {
        let d = scratch("count");
        std::fs::write(d.join("a"), b"A").unwrap();
        std::fs::write(d.join("b"), b"B").unwrap();
        // One cycle (a⇄b): steps = TempIn, Normal, TempOut.
        let mut pairs = BTreeMap::new();
        pairs.insert(
            String::new(),
            vec![order::Pair::new("a", "b"), order::Pair::new("b", "a")],
        );
        let disk = dir_names(&d, &["".to_string()].into_iter().collect()).unwrap();
        let plan = order::order(&pairs, &disk, false).unwrap();
        assert_eq!(plan.temp_steps, 2);
        assert_eq!(execute(&d, &plan, &out()).unwrap(), 2, "both pairs renamed");
        let _ = std::fs::remove_dir_all(&d);
    }
}
