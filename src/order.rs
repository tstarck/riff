//! Per-directory rename ordering (plan §9): transfer graph → Kahn topo sort,
//! cycles broken with one temp name each.
//!
//! Pure — no filesystem access, so the whole plan can be validated against a
//! simulated name set (see tests).
//!
//! Within a directory each name is src at most once and dst at most once
//! (checked defensively here; the same checks run in validation for better
//! error sites). Dropping `src == dst` pairs, the remaining pairs form a
//! functional graph whose components are chains and cycles: pair P depends
//! on the pair Q whose src is P's dst (Q must vacate it first), so each node
//! has in-degree ≤ 1 and at most one dependent. Kahn from the in-degree-0
//! "leaves" gives chain order; what's left is pure cycles.
//!
//! Cycle `n1→n2→…→nk→n1` (pair i is `n_i → n_{i+1}`, cyclically) is executed
//! as:
//! ```text
//! 1.        n1 → T
//! 2..k-1.   for i = k-1 down to 1: n_{i+1} → n_{i+2}   (pair i, 0-based)
//! k+1.      T → n2
//! ```
//! i.e. after moving n1 aside, the pairs run from the end of the cycle back
//! toward the start (each target just vacated), then T lands on n2. For
//! k=2 this is exactly the plan's worked example `A→T, B→A, T→B`.
//!
//! Temp name: `.riff-tmp-<8 hex>` in that directory (inside the always-
//! ignored `.riff` namespace), checked against the directory's node set and
//! on-disk names, regenerated on collision. The hash seed is deterministic
//! in (dir, cycle, counter), so a crashed `apply` replayed after a crash
//! regenerates the same temp names.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// One requested rename within a single directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub src: String,
    pub dst: String,
}

impl Pair {
    pub fn new(src: impl Into<String>, dst: impl Into<String>) -> Self {
        Self {
            src: src.into(),
            dst: dst.into(),
        }
    }
}

/// Step kind, for plan display (temp steps shown dimmed) and replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A regular rename of a requested pair.
    Normal,
    /// Cycle breaking in: `src → temp`.
    TempIn,
    /// Cycle breaking out: `temp → dst`.
    TempOut,
}

/// One execution step of the ordered plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Base-relative directory the rename happens in (`""` = base dir).
    pub dir: String,
    pub from: String,
    pub to: String,
    pub kind: Kind,
}

/// The ordered execution plan plus dry-run annotations.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Cycles broken, across all directories.
    pub cycles: usize,
    /// Directories that had at least one cycle.
    pub cycle_dirs: usize,
    /// Temporary steps inserted (two per cycle).
    pub temp_steps: usize,
}

impl Plan {
    /// The plan §9.2 dry-run note, e.g. `2 cycles in 2 dirs → 3 temporary
    /// steps inserted`. Empty string when nothing to note.
    pub fn note(&self) -> String {
        if self.cycles == 0 {
            String::new()
        } else {
            format!(
                "{} cycle{} in {} dir{} → {} temporary steps inserted",
                self.cycles,
                if self.cycles == 1 { "" } else { "s" },
                self.cycle_dirs,
                if self.cycle_dirs == 1 { "" } else { "s" },
                self.temp_steps
            )
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum OrderError {
    /// Two requested pairs in one directory share a src.
    DuplicateSrc { dir: String, name: String },
    /// Two requested pairs in one directory share a dst.
    DuplicateDst { dir: String, name: String },
    /// A dst exists on disk, is not itself a src, and `force` was not given.
    /// (Enforced here defensively; validation reports it first with a
    /// friendlier message.)
    ForeignTarget { dir: String, dst: String },
    /// Temp-name generation exhausted its retry budget (practically
    /// impossible: 1 MiB of collisions in one directory).
    TempExhausted { dir: String },
}

impl std::fmt::Display for OrderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OrderError::DuplicateSrc { dir, name } => write!(
                f,
                "file {name:?} is renamed twice in {} (each file can be a source only once)",
                show_dir(dir)
            ),
            OrderError::DuplicateDst { dir, name } => write!(
                f,
                "two files in {} would be renamed to {name:?} — duplicate target",
                show_dir(dir)
            ),
            OrderError::ForeignTarget { dir, dst } => write!(
                f,
                "target {dst:?} in {} already exists and is not itself renamed — use --force to overwrite",
                show_dir(dir)
            ),
            OrderError::TempExhausted { dir } => write!(
                f,
                "could not find a free temporary name in {}",
                show_dir(dir)
            ),
        }
    }
}

impl std::error::Error for OrderError {}

fn show_dir(dir: &str) -> String {
    if dir.is_empty() {
        String::from("(base dir)")
    } else {
        dir.to_string()
    }
}

/// Order the requested pairs. `pairs_by_dir`: base-relative dir
/// (`""` = base) → pairs for that directory; `on_disk`: dir → every name
/// currently present (unfiltered scan). Directories are independent and are
/// emitted in sorted base-relative order.
pub fn order(
    pairs_by_dir: &BTreeMap<String, Vec<Pair>>,
    on_disk: &BTreeMap<String, BTreeSet<String>>,
    force: bool,
) -> Result<Plan, OrderError> {
    let mut plan = Plan::default();
    for (dir, pairs) in pairs_by_dir {
        let disk = on_disk.get(dir).cloned().unwrap_or_default();
        order_dir(dir, pairs, &disk, force, &mut plan)?;
    }
    Ok(plan)
}

fn order_dir(
    dir: &str,
    pairs: &[Pair],
    on_disk: &BTreeSet<String>,
    force: bool,
    plan: &mut Plan,
) -> Result<(), OrderError> {
    // No-ops don't take part in the graph.
    let pairs: Vec<&Pair> = pairs.iter().filter(|p| p.src != p.dst).collect();
    if pairs.is_empty() {
        return Ok(());
    }

    // Defensive invariant checks (validation runs these first, with more
    // context).
    let mut by_src: HashMap<&str, usize> = HashMap::new();
    let mut by_dst: HashMap<&str, usize> = HashMap::new();
    for (i, p) in pairs.iter().enumerate() {
        if let Some(&j) = by_src.get(p.src.as_str()) {
            return Err(OrderError::DuplicateSrc {
                dir: dir.to_string(),
                name: pairs[j].src.clone(),
            });
        }
        if let Some(&j) = by_dst.get(p.dst.as_str()) {
            return Err(OrderError::DuplicateDst {
                dir: dir.to_string(),
                name: pairs[j].dst.clone(),
            });
        }
        by_src.insert(p.src.as_str(), i);
        by_dst.insert(p.dst.as_str(), i);
    }

    // Safety: a dst must be vacated by its own pair, or be a foreign target
    // allowed by --force.
    for p in &pairs {
        if on_disk.contains(&p.dst) && !by_src.contains_key(p.dst.as_str()) && !force {
            return Err(OrderError::ForeignTarget {
                dir: dir.to_string(),
                dst: p.dst.clone(),
            });
        }
    }

    // Dependency graph: pair i is blocked by the unique pair whose src is
    // i's dst. Kahn from the unblocked, in input order (deterministic; the
    // input comes natural-sorted, so this prefers earlier files when free).
    let n = pairs.len();
    let mut emitted = vec![false; n];
    let mut ready: VecDeque<usize> = (0..n)
        .filter(|&i| !by_src.contains_key(pairs[i].dst.as_str()))
        .collect();
    let mut out: Vec<usize> = Vec::new();
    while let Some(i) = ready.pop_front() {
        if emitted[i] {
            continue;
        }
        emitted[i] = true;
        out.push(i);
        if let Some(&j) = by_dst.get(pairs[i].src.as_str()) {
            // i vacated its src; the pair renaming into it is unblocked.
            if !emitted[j] {
                ready.push_back(j);
            }
        }
    }
    for &i in &out {
        plan.steps
            .push(step(dir, &pairs[i].src, &pairs[i].dst, Kind::Normal));
    }

    // What remains: every node still has its blocker unemitted, so the
    // remainder is a disjoint union of pure cycles (in-degree = 1, at most
    // one dependent). Walk blocker chains from input order.
    let mut on_cycle = vec![false; n];
    let mut cycles_here = 0usize;
    for start in 0..n {
        if emitted[start] || on_cycle[start] {
            continue;
        }
        // A node remains unemitted iff its blocker remains unemitted (a
        // node is queued exactly when its blocker is emitted), and every
        // remaining node has exactly one blocker and at most one
        // dependent — so the remainder is a pure cycle and the walk closes
        // on the start.
        let mut path = vec![start];
        let mut cur = start;
        loop {
            let b = by_src[&pairs[cur].dst.as_str()];
            if b == start {
                break;
            }
            debug_assert!(
                !emitted[b] && !on_cycle[b],
                "remaining node {b} left the cycle"
            );
            path.push(b);
            cur = b;
            if path.len() > n {
                unreachable!("cycle walk of {n} nodes did not close");
            }
        }
        for &i in &path {
            on_cycle[i] = true;
        }
        emit_cycle(dir, &pairs, &path, on_disk, plan)?;
        cycles_here += 1;
    }
    if cycles_here > 0 {
        plan.cycle_dirs += 1;
    }
    plan.cycles += cycles_here;
    Ok(())
}

fn step(dir: &str, from: &str, to: &str, kind: Kind) -> Step {
    Step {
        dir: dir.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        kind,
    }
}

/// Emit one cycle's steps (see module docs for the scheme). `path` is the
/// cycle in walk order: pair i renames `n_{i+1} → n_{i+2}`… i.e.
/// `path[i].dst == path[(i+1) % k].src`.
fn emit_cycle(
    dir: &str,
    pairs: &[&Pair],
    path: &[usize],
    on_disk: &BTreeSet<String>,
    plan: &mut Plan,
) -> Result<(), OrderError> {
    let k = path.len();
    debug_assert!(k >= 2, "a self-loop pair was dropped upstream");

    // Temp name, checked against the directory's node set, on-disk names
    // and any temp names already emitted here.
    let mut taken: BTreeSet<String> = on_disk.clone();
    for p in pairs {
        taken.insert(p.src.clone());
        taken.insert(p.dst.clone());
    }
    taken.extend(
        plan.steps
            .iter()
            .filter(|s| s.dir == dir)
            .map(|s| s.to.clone()),
    );
    let seed = pairs[path[0]].src.clone();
    let mut seq = 0u64;
    let temp = loop {
        let h = fnv1a64(format!("{dir}\0{}\0{seq}", seed).as_bytes());
        let temp = format!(".riff-tmp-{:08x}", h & 0xFFFF_FFFF);
        if !taken.contains(&temp) {
            break temp;
        }
        seq += 1;
        if seq >= (1u64 << 20) {
            return Err(OrderError::TempExhausted {
                dir: dir.to_string(),
            });
        }
    };

    let first = &pairs[path[0]];
    plan.steps.push(step(dir, &first.src, &temp, Kind::TempIn));
    // The remaining k-1 pairs, from the end of the cycle toward the start:
    // each target was just vacated by the step before it.
    for &i in path[1..].iter().rev() {
        let p = &pairs[i];
        plan.steps.push(step(dir, &p.src, &p.dst, Kind::Normal));
    }
    plan.steps.push(step(dir, &temp, &first.dst, Kind::TempOut));
    plan.temp_steps += 2;
    Ok(())
}

/// FNV-1a 64-bit — tiny, stable across builds and platforms (unlike the
/// std DefaultHasher, whose keys are not guaranteed stable).
fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(dir: &str, pairs: &[(&str, &str)]) -> BTreeMap<String, Vec<Pair>> {
        let mut m = BTreeMap::new();
        m.insert(
            dir.to_string(),
            pairs.iter().map(|(s, d)| Pair::new(*s, *d)).collect(),
        );
        m
    }

    /// Simulate the steps on a set of contents seeded with one per requested
    /// src (plus any foreign on-disk names, content "·name·"). Checks at
    /// every step: the source exists and the target is empty — except a
    /// foreign (non-src) target, which may be occupied when `force`; at the
    /// end: every src's content sits at its dst and no temp names remain.
    fn simulate(
        pairs: &[Pair],
        steps: &[Step],
        on_disk: &BTreeSet<String>,
        force: bool,
    ) -> Result<(), String> {
        let mut names: BTreeSet<String> = on_disk.clone();
        let mut content: HashMap<String, String> = HashMap::new();
        for f in on_disk.iter() {
            content.insert(f.clone(), format!("·{f}·"));
        }
        for p in pairs {
            // A src is always on disk (it is the file being renamed); the
            // on_disk set may or may not have listed it.
            names.insert(p.src.clone());
            content.insert(p.src.clone(), p.src.clone());
        }
        for s in steps {
            if !names.remove(&s.from) {
                return Err(format!("step {:?}→{:?}: source missing", s.from, s.to));
            }
            if names.contains(&s.to) {
                // Only legal: force overwriting a file no pair vacates.
                if !force || pairs.iter().any(|p| p.src == s.to) {
                    return Err(format!("step {:?}→{:?}: target occupied", s.from, s.to));
                }
            }
            names.insert(s.to.clone());
            let c = content.remove(&s.from).unwrap();
            content.insert(s.to.clone(), c);
        }
        for p in pairs {
            if content.get(&p.dst).map(|c| c.as_str()) != Some(p.src.as_str()) {
                return Err(format!(
                    "content at {} is {:?}, wanted {:?}",
                    p.dst,
                    content.get(&p.dst),
                    p.src
                ));
            }
        }
        let temps: BTreeSet<String> = steps
            .iter()
            .filter(|s| s.kind == Kind::TempIn)
            .map(|s| s.to.clone())
            .collect();
        if temps.iter().any(|t| names.contains(t)) {
            return Err("temporary names left behind".into());
        }
        Ok(())
    }

    #[test]
    fn identity_pairs_dropped() {
        let m = dir("", &[("a", "a"), ("b", "c")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.note(), "");
    }

    #[test]
    fn chain_runs_from_the_end() {
        let m = dir("", &[("a", "b"), ("b", "c"), ("c", "d")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        let names: Vec<_> = p
            .steps
            .iter()
            .map(|s| format!("{:?}", (s.from.as_str(), s.to.as_str())))
            .collect();
        assert_eq!(
            names,
            vec![r#"("c", "d")"#, r#"("b", "c")"#, r#"("a", "b")"#]
        );
        assert!(p.steps.iter().all(|s| s.kind == Kind::Normal));
    }

    #[test]
    fn two_cycle_matches_plan_example() {
        let m = dir("", &[("a", "b"), ("b", "a")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        assert_eq!(p.steps.len(), 3);
        assert_eq!(p.steps[0].kind, Kind::TempIn);
        assert_eq!(p.steps[1].kind, Kind::Normal);
        assert_eq!(p.steps[2].kind, Kind::TempOut);
        assert_eq!(p.steps[1].from, "b");
        assert_eq!(p.steps[1].to, "a");
        assert!(p.steps[0].to.starts_with(".riff-tmp-"));
        assert_eq!(p.steps[2].from, p.steps[0].to);
        assert_eq!(p.steps[2].to, "b");
        assert_eq!(p.cycles, 1);
        assert_eq!(p.cycle_dirs, 1);
        assert_eq!(p.temp_steps, 2);
        assert_eq!(p.note(), "1 cycle in 1 dir → 2 temporary steps inserted");
        let pairs: Vec<Pair> = vec![Pair::new("a", "b"), Pair::new("b", "a")];
        assert_eq!(simulate(&pairs, &p.steps, &BTreeSet::new(), false), Ok(()));
    }

    #[test]
    fn three_cycle_is_safe_and_correct() {
        let m = dir("", &[("a", "b"), ("b", "c"), ("c", "a")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        assert_eq!(p.steps.len(), 4);
        let pairs: Vec<Pair> = vec![
            Pair::new("a", "b"),
            Pair::new("b", "c"),
            Pair::new("c", "a"),
        ];
        assert_eq!(simulate(&pairs, &p.steps, &BTreeSet::new(), false), Ok(()));
    }

    #[test]
    fn long_chain_and_cycle_mixed() {
        // chain d→e, e→f plus 2-cycle a↔b in one dir.
        let m = dir("", &[("a", "b"), ("b", "a"), ("d", "e"), ("e", "f")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        assert_eq!(p.cycles, 1);
        assert_eq!(p.temp_steps, 2);
        let pairs: Vec<Pair> = m[""].clone();
        assert_eq!(simulate(&pairs, &p.steps, &BTreeSet::new(), false), Ok(()));
    }

    #[test]
    fn independent_dirs_sorted_and_independent() {
        let mut m = BTreeMap::new();
        m.insert(
            "docs".to_string(),
            vec![Pair::new("a", "b"), Pair::new("b", "a")],
        );
        m.insert("zoo".to_string(), vec![Pair::new("x", "y")]);
        let p = order(&m, &BTreeMap::new(), false).unwrap();
        let dirs: Vec<&str> = p.steps.iter().map(|s| s.dir.as_str()).collect();
        assert_eq!(dirs, vec!["docs", "docs", "docs", "zoo"]);
    }

    #[test]
    fn temp_name_avoids_collisions() {
        // Pre-seed the directory with the name that seq 0 would produce,
        // forcing regeneration to seq 1.
        let seed_name = "a";
        let h0 = fnv1a64(format!("\0{seed_name}\00").as_bytes());
        let blocked = format!(".riff-tmp-{:08x}", h0 & 0xFFFF_FFFF);
        let mut on_disk = BTreeMap::new();
        on_disk.insert(String::new(), BTreeSet::from([blocked.clone()]));
        let m = dir("", &[("a", "b"), ("b", "a")]);
        let p = order(&m, &on_disk, false).unwrap();
        let temp = p.steps[0].to.clone();
        assert_ne!(temp, blocked);
        assert!(temp.starts_with(".riff-tmp-"));
        let pairs: Vec<Pair> = m[""].clone();
        assert_eq!(simulate(&pairs, &p.steps, &on_disk[""], false), Ok(()));
    }

    #[test]
    fn temp_names_deterministic() {
        let m = dir("", &[("a", "b"), ("b", "a"), ("c", "d"), ("d", "c")]);
        let p1 = order(&m, &BTreeMap::new(), false).unwrap();
        let p2 = order(&m, &BTreeMap::new(), false).unwrap();
        assert_eq!(p1.steps, p2.steps);
        assert_eq!(p1.cycles, 2);
        assert_eq!(p1.temp_steps, 4);
        assert_eq!(p1.note(), "2 cycles in 1 dir → 4 temporary steps inserted");
        let pairs: Vec<Pair> = m[""].clone();
        assert_eq!(simulate(&pairs, &p1.steps, &BTreeSet::new(), false), Ok(()));
    }

    #[test]
    fn foreign_target_requires_force() {
        let m = dir("", &[("a", "b")]);
        let mut on_disk = BTreeMap::new();
        on_disk.insert(String::new(), BTreeSet::from(["b".to_string()]));
        let e = order(&m, &on_disk, false).unwrap_err();
        assert_eq!(
            e,
            OrderError::ForeignTarget {
                dir: "".into(),
                dst: "b".into()
            }
        );
        assert!(order(&m, &on_disk, true).is_ok());
    }

    #[test]
    fn dst_vacated_by_chain_is_not_foreign() {
        // b is on disk but a pair vacates it — that is not a foreign
        // target. (c is a brand-new name, absent from disk.)
        let m = dir("", &[("a", "b"), ("b", "c")]);
        let mut on_disk = BTreeMap::new();
        on_disk.insert(
            String::new(),
            BTreeSet::from(["a".to_string(), "b".to_string()]),
        );
        let p = order(&m, &on_disk, false).unwrap();
        let pairs: Vec<Pair> = m[""].clone();
        assert_eq!(simulate(&pairs, &p.steps, &on_disk[""], false), Ok(()));
    }

    #[test]
    fn duplicate_src_and_dst_detected() {
        let m = dir("", &[("a", "c"), ("a", "d")]);
        let e = order(&m, &BTreeMap::new(), false).unwrap_err();
        assert!(matches!(e, OrderError::DuplicateSrc { .. }), "{e}");
        let m = dir("", &[("a", "c"), ("b", "c")]);
        let e = order(&m, &BTreeMap::new(), false).unwrap_err();
        assert!(matches!(e, OrderError::DuplicateDst { .. }), "{e}");
    }

    /// Property check: random pair sets over a small name alphabet (so
    /// collisions are frequent) — every generated plan must simulate
    /// cleanly to exactly the requested mapping.
    #[test]
    fn property_random_plans() {
        // Deterministic LCG so the test is reproducible.
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 33
        };
        let alphabet: Vec<String> = (0..6).map(|i| format!("f{i}")).collect();

        for trial in 0..300 {
            let n_dirs = 1 + (next() % 3) as usize;
            let mut pairs_by_dir: BTreeMap<String, Vec<Pair>> = BTreeMap::new();
            let mut on_disk: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for d in 0..n_dirs {
                let dir = if d == 0 {
                    String::new()
                } else {
                    format!("dir{d}")
                };
                let n_pairs = (next() % 8) as usize;
                let mut used_src = BTreeSet::new();
                let mut used_dst = BTreeSet::new();
                let mut pairs = Vec::new();
                for _ in 0..n_pairs {
                    let s = alphabet[(next() % alphabet.len() as u64) as usize].clone();
                    let dname = alphabet[(next() % alphabet.len() as u64) as usize].clone();
                    // Avoid identity pairs here (dropped anyway) and dup
                    // srcs/dsts (rejected by order).
                    if s == dname || !used_src.insert(s.clone()) || !used_dst.insert(dname.clone())
                    {
                        continue;
                    }
                    pairs.push(Pair::new(s, dname));
                }
                // Scatter foreign on-disk names (never a src of this dir).
                for name in &alphabet {
                    if next() % 4 == 0 && !used_src.contains(name) {
                        on_disk.entry(dir.clone()).or_default().insert(name.clone());
                    }
                }
                pairs_by_dir.insert(dir, pairs);
            }
            let force = next() % 2 == 0;
            let plan = match order(&pairs_by_dir, &on_disk, force) {
                Ok(p) => p,
                Err(e) => {
                    // With force, foreign targets are fine; duplicates are
                    // ruled out by construction. Any error here is a bug.
                    if force {
                        panic!("trial {trial}: unexpected error: {e}");
                    }
                    continue; // legitimate ForeignTarget
                }
            };
            // Simulate per directory.
            for (d, ps) in &pairs_by_dir {
                let steps: Vec<Step> = plan.steps.iter().filter(|s| &s.dir == d).cloned().collect();
                let disk = on_disk.get(d).cloned().unwrap_or_default();
                if let Err(msg) = simulate(ps, &steps, &disk, force) {
                    panic!("trial {trial}: dir {d:?}: {msg}\npairs: {ps:?}\nsteps: {steps:?}");
                }
            }
        }
    }
}
