//! riff — a collision-safe mass file renamer.
//!
//! Orchestration: scan → filter → validate → order → act. Exit codes:
//! 0 success · 1 validation/operation error · 2 usage error (bad CLI, bad
//! DSL token, bad plan file) · 130 Ctrl-C (SIGINT's default disposition
//! already reports 130; partial state is handled by the kept plan file +
//! idempotent replay classification, §9.4).

mod cli;
mod counter;
mod dsl;
mod filter;
mod fsprobe;
mod name;
mod order;
mod output;
mod planfile;
mod rename;
mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Validation/operation failure (exit 1) or usage failure (exit 2: bad
/// DSL token, bad plan file, no editor).
#[derive(Debug)]
enum MainError {
    Failure(String),
    Usage(String),
}

impl MainError {
    fn fail(msg: impl Into<String>) -> Self {
        MainError::Failure(msg.into())
    }
    fn usage(msg: impl Into<String>) -> Self {
        MainError::Usage(msg.into())
    }
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    use clap::Parser;
    let cli = cli::Cli::parse();
    let level = if cli.global.quiet > 0 {
        0
    } else if cli.global.debug {
        3
    } else {
        (1 + cli.global.verbose).min(3)
    };
    let out = output::Out::new(level, cli.global.no_color);
    match dispatch(&cli, &out) {
        Ok(()) => 0,
        Err(MainError::Failure(msg)) => {
            out.error(&msg);
            1
        }
        Err(MainError::Usage(msg)) => {
            out.error(&msg);
            2
        }
    }
}

fn dispatch(cli: &cli::Cli, out: &output::Out) -> Result<(), MainError> {
    match &cli.cmd {
        cli::Cmd::Plan(p) => cmd_plan(cli, out, p),
        cli::Cmd::Edit(e) => cmd_edit(cli, out, e),
        cli::Cmd::Apply(a) => cmd_apply(cli, out, a),
        cli::Cmd::Exec(x) => cmd_exec(cli, out, x),
    }
}

/// One requested rename: base-relative src/dst plus the plan-file line
/// number (when the pairs came from a plan file) for error messages.
struct Req {
    src: String,
    dst: String,
    line: Option<usize>,
}

impl Req {
    fn new(src: impl Into<String>, dst: impl Into<String>, line: Option<usize>) -> Self {
        Self {
            src: src.into(),
            dst: dst.into(),
            line,
        }
    }
    /// `line N: ` prefix for error messages, empty for scan-based pairs.
    fn site(&self) -> String {
        self.line.map(|l| format!("line {l}: ")).unwrap_or_default()
    }
    fn dir(&self) -> &str {
        self.src.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
    }
    fn sname(&self) -> &str {
        self.src
            .rsplit_once('/')
            .map(|(_, n)| n)
            .unwrap_or(&self.src)
    }
    fn dname(&self) -> &str {
        self.dst
            .rsplit_once('/')
            .map(|(_, n)| n)
            .unwrap_or(&self.dst)
    }
}

/// `dir/name`, or plain `name` in the base dir.
fn relp(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Display of a base-relative dir (`""` = the base dir itself).
fn show_dir(dir: &str) -> &str {
    if dir.is_empty() { "(base dir)" } else { dir }
}

/// The result of the scan-based pipeline (plan/edit/exec).
struct ScanOutcome {
    /// Scan base: CWD (§11).
    base: PathBuf,
    /// Absolute plan-file path (CWD- or absolute-given).
    plan_path: PathBuf,
    scan: scan::ScanResult,
    filtered: filter::Filtered,
}

/// Resolve the plan-file path: `--plan-file` or `.riff-plan`, against CWD.
fn plan_path(base: &Path, global: &cli::Global) -> PathBuf {
    match &global.plan_file {
        Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
        Some(p) => base.join(p),
        None => base.join(".riff-plan"),
    }
}

/// Scan the requested roots, run the hygiene pass on the entries, parse
/// the DSL, apply the filters. §10.1/§10.2.1 failures → 1; bad DSL → 2.
fn pipeline(
    cli: &cli::Cli,
    out: &output::Out,
    scan_args: &cli::ScanArgs,
    filters: &[String],
) -> Result<ScanOutcome, MainError> {
    let base = std::env::current_dir()
        .map_err(|e| MainError::fail(format!("cannot determine CWD: {e}")))?;
    let pp = plan_path(&base, &cli.global);

    let roots: Vec<PathBuf> = if scan_args.dirs.is_empty() {
        vec![base.clone()]
    } else {
        scan_args.dirs.iter().map(|d| base.join(d)).collect()
    };
    // §10.2.1: roots must exist and be directories, before any other work.
    for r in &roots {
        if !r.is_dir() {
            return Err(MainError::fail(format!(
                "scan root not found or not a directory: {}",
                r.display()
            )));
        }
    }
    // The scan excludes the active plan file only when it lies inside the
    // base (a plan file elsewhere cannot collide with scanned names).
    let plan_file_rel = pp
        .strip_prefix(&base)
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned());
    let opts = scan::ScanOpts {
        hidden: scan_args.hidden,
        include_dirs: scan_args.include_dirs,
        byte_sort: cli.global.byte_sort,
        plan_file_rel,
    };
    let sr = scan::scan(&base, &roots, &opts).map_err(|e| MainError::fail(e.to_string()))?;
    out.dbg(&format!(
        "scanned {} file(s) under {}",
        sr.entries.len(),
        base.display()
    ));

    // §10.1 hygiene pass on scan entries (the on-disk names that will be
    // renamed): collect errors, report all together.
    let mut errs = Vec::new();
    for e in &sr.entries {
        match name::check(e.name()) {
            Ok((n, h)) => {
                if let Some(w) = name::describe(h, &n) {
                    out.warn(&w);
                }
            }
            Err(ne) => errs.push(format!("{}: {ne}", e.rel)),
        }
    }
    if !errs.is_empty() {
        for msg in &errs {
            out.error(msg);
        }
        return Err(MainError::fail(format!(
            "{} problematic name(s) found; nothing renamed",
            errs.len()
        )));
    }

    let program = dsl::parse(filters).map_err(|e| MainError::usage(format!("filter: {e}")))?;
    let filtered = filter::apply(&program, &sr.entries, cli.global.ignore_case)
        .map_err(|e| MainError::fail(e.to_string()))?;
    out.dbg(&format!(
        "{} file(s) scanned, {} renamed, {} unchanged",
        filtered.results.len(),
        filtered.results.iter().filter(|r| r.changed()).count(),
        filtered.results.iter().filter(|r| !r.changed()).count()
    ));
    for w in &filtered.warnings {
        out.warn(w);
    }
    Ok(ScanOutcome {
        base,
        plan_path: pp,
        scan: sr,
        filtered,
    })
}

/// Refuse to clobber an existing plan file unless `-f`; on a TTY prompt
/// (default no), off a TTY error.
fn ensure_writable(path: &Path, force: bool) -> Result<(), MainError> {
    if !path.exists() || force {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(MainError::fail(format!(
            "plan file {} exists; use -f to overwrite",
            path.display()
        )));
    }
    eprint!("{} exists — overwrite? [y/N] ", path.display());
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| MainError::fail(format!("reading stdin: {e}")))?;
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(MainError::fail(format!(
            "not overwriting {}; use -f to force",
            path.display()
        ))),
    }
}

/// Report one ordered plan step (dry-run printing and `exec`'s
/// pre-rename report share this shape). At level 0 (`-q`) the pair
/// listing is still the payload for `--dry-run` (§10.4); temp steps are
/// level ≥ 2 detail either way.
fn report_step(out: &output::Out, i: usize, s: &order::Step) {
    let (f, t) = (relp(&s.dir, &s.from), relp(&s.dir, &s.to));
    match s.kind {
        order::Kind::Normal => {
            if out.level() >= 1 {
                out.rename_report(Some(i), &f, &t);
            } else {
                println!("{f}\n  → {t}");
            }
        }
        order::Kind::TempIn | order::Kind::TempOut => out.temp_report(i, &f, &t),
    }
}

/// §10.2 checks, all before any rename: name legality, the plan-file
/// guard, duplicate sources/targets, foreign targets (force demotes),
/// case-only warnings. Failures are collected and reported together;
/// on success returns dir → `order::Pair` for `order::order`.
fn validate(
    out: &output::Out,
    base: &Path,
    reqs: &[Req],
    on_disk: &BTreeMap<String, BTreeSet<String>>,
    probe: &mut fsprobe::FsProbe,
    force: bool,
    plan_path: &Path,
) -> Result<BTreeMap<String, Vec<order::Pair>>, MainError> {
    let mut errs: Vec<String> = Vec::new();
    let mut by_dir: BTreeMap<&str, Vec<&Req>> = BTreeMap::new();
    for r in reqs {
        by_dir.entry(r.dir()).or_default().push(r);
    }
    let mut ok: BTreeMap<String, Vec<order::Pair>> = BTreeMap::new();
    for (dir, rs) in &by_dir {
        let dpath = if dir.is_empty() {
            base.to_path_buf()
        } else {
            base.join(dir)
        };
        let cs = probe
            .case_sensitive(&dpath)
            .map_err(|e| MainError::fail(format!("case probe in {}: {e}", show_dir(dir))))?;
        let fold = |s: &str| if cs { s.to_string() } else { s.to_lowercase() };
        let disk = on_disk.get(*dir).cloned().unwrap_or_default();
        let disk_fold: BTreeSet<String> = disk.iter().map(|n| fold(n)).collect();
        let srcs: BTreeSet<String> = rs.iter().map(|r| fold(r.sname())).collect();
        let mut dst_seen: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut src_seen: BTreeSet<String> = BTreeSet::new();
        for r in rs {
            let (s, d) = (r.sname(), r.dname());
            let (sr, dr) = (relp(dir, s), relp(dir, d));
            if s.is_empty() || d.is_empty() || s == "." || s == ".." || d == "." || d == ".." {
                errs.push(format!("{}invalid name: {} → {}", r.site(), sr, dr));
                continue;
            }
            // §9.1: renames never cross directory boundaries.
            let ddir = r.dst.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            if ddir != *dir {
                errs.push(format!(
                    "{}{} and {} are in different directories",
                    r.site(),
                    sr,
                    dr
                ));
                continue;
            }
            if base.join(dir).join(d) == *plan_path {
                errs.push(format!("{}dst is the plan file: {dr}", r.site()));
            }
            if !src_seen.insert(fold(s)) {
                errs.push(format!("{}duplicate source: {sr}", r.site()));
            }
            match dst_seen.get(&fold(d)) {
                Some((pd, os)) => {
                    if cs && d != pd {
                        // legal here; latent collision elsewhere (§10.2.5b)
                        out.warn(&format!(
                            "{}{}: differs from {}'s target only in case",
                            r.site(),
                            dr,
                            os
                        ));
                    } else {
                        errs.push(format!(
                            "{}duplicate target: {dr} (also from {os})",
                            r.site()
                        ));
                    }
                }
                None => {
                    dst_seen.insert(fold(d), (d.to_string(), sr.clone()));
                }
            }
            if cs && s != d && s.to_lowercase() == d.to_lowercase() {
                out.warn(&format!(
                    "{}case-only rename (no-op on a case-insensitive FS): {sr} → {dr}",
                    r.site()
                ));
            }
            if !force && !srcs.contains(&fold(d)) && disk_fold.contains(&fold(d)) {
                errs.push(format!(
                    "{}{} exists and is not a rename source; use -f to overwrite",
                    r.site(),
                    dr
                ));
            }
        }
        let pairs: Vec<order::Pair> = rs
            .iter()
            .map(|r| order::Pair::new(r.sname(), r.dname()))
            .collect();
        ok.insert(dir.to_string(), pairs);
    }
    if !errs.is_empty() {
        for m in &errs {
            out.error(m);
        }
        return Err(MainError::fail(format!(
            "{} problem(s) found; nothing renamed",
            errs.len()
        )));
    }
    Ok(ok)
}

/// A filter result as a requested rename: base-relative src and dst.
fn req_from_renamed(r: &filter::Renamed) -> Req {
    let dir = r.rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    Req::new(r.rel.clone(), relp(dir, &r.dst), None)
}

/// `plan`: pipeline → validate → write plan file
fn cmd_plan(cli: &cli::Cli, out: &output::Out, p: &cli::Plan) -> Result<(), MainError> {
    let so = pipeline(cli, out, &p.scan, &p.filters.filters)?;
    let reqs: Vec<Req> = so
        .filtered
        .results
        .iter()
        .filter(|r| p.all || r.changed())
        .map(req_from_renamed)
        .collect();
    let mut probe = fsprobe::FsProbe::new();
    validate(
        out,
        &so.base,
        &reqs,
        &so.scan.on_disk,
        &mut probe,
        cli.global.force,
        &so.plan_path,
    )?;
    let mut pf = planfile::PlanFile::new(
        so.plan_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default(),
    );
    for r in &reqs {
        pf.push_pair(&r.src, &r.dst);
    }
    ensure_writable(&so.plan_path, cli.global.force)?;
    std::fs::write(&so.plan_path, pf.render()).map_err(|e| {
        MainError::fail(format!("writing plan file {}: {e}", so.plan_path.display()))
    })?;

    if out.level() >= 2 {
        for (i, r) in reqs.iter().enumerate() {
            report_step(
                out,
                i + 1,
                &order::Step {
                    dir: r.dir().to_string(),
                    from: r.sname().to_string(),
                    to: r.dname().to_string(),
                    kind: order::Kind::Normal,
                },
            );
        }
    }

    if reqs.is_empty() {
        out.info("no files to rename");
    }
    out.info2(&format!("plan file: {}", so.plan_path.display()));
    Ok(())
}

/// Open the plan file in $VISUAL or $EDITOR; Usage (exit 2) if neither.
fn run_editor(path: &Path) -> Result<(), MainError> {
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .ok_or_else(|| MainError::usage("no editor configured (set $VISUAL or $EDITOR)"))?;
    let mut it = editor.split_whitespace();
    let prog = it.next().unwrap_or(&editor);
    let mut cmd = std::process::Command::new(prog);
    for a in it {
        cmd.arg(a);
    }
    cmd.arg(path);
    let status = cmd
        .status()
        .map_err(|e| MainError::fail(format!("running editor {prog}: {e}")))?;
    if !status.success() {
        return Err(MainError::fail(format!(
            "editor exited with {status}; plan file left as-is"
        )));
    }
    Ok(())
}

/// `edit`: plan flow → editor → re-parse + re-validate → rewrite only if
/// pruning/trimming changed the file. Never renames.
fn cmd_edit(cli: &cli::Cli, out: &output::Out, e: &cli::Edit) -> Result<(), MainError> {
    let so = pipeline(cli, out, &e.scan, &e.filters.filters)?;
    let reqs: Vec<Req> = so
        .filtered
        .results
        .iter()
        .filter(|r| e.all || r.changed())
        .map(req_from_renamed)
        .collect();
    let mut probe = fsprobe::FsProbe::new();
    validate(
        out,
        &so.base,
        &reqs,
        &so.scan.on_disk,
        &mut probe,
        cli.global.force,
        &so.plan_path,
    )?;
    let base_dir = so
        .plan_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut pf = planfile::PlanFile::new(base_dir.clone());
    for r in &reqs {
        pf.push_pair(&r.src, &r.dst);
    }
    ensure_writable(&so.plan_path, cli.global.force)?;
    std::fs::write(&so.plan_path, pf.render()).map_err(|e| {
        MainError::fail(format!("writing plan file {}: {e}", so.plan_path.display()))
    })?;
    run_editor(&so.plan_path)?;
    // Re-read what the editor saved and re-validate against disk.
    let text = std::fs::read_to_string(&so.plan_path).map_err(|e| {
        MainError::fail(format!("reading plan file {}: {e}", so.plan_path.display()))
    })?;
    let po =
        planfile::parse(&text, base_dir.clone()).map_err(|e| MainError::usage(e.to_string()))?;
    for w in &po.warnings {
        out.warn(w);
    }
    let mut pf2 = po.file;
    let dirs: BTreeSet<String> = pf2
        .pairs
        .iter()
        .map(|p| {
            p.src
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default()
        })
        .collect();
    let disk = rename::dir_names(&base_dir, &dirs)
        .map_err(|e| MainError::fail(format!("reading directories: {e}")))?;
    let rep = pf2.prune(&disk, e.prune_missing, e.prune_same);
    for n in &rep.notes {
        out.info(n);
    }
    let reqs2: Vec<Req> = pf2
        .pairs
        .iter()
        .map(|p| Req::new(p.src.clone(), p.dst.clone(), Some(p.line)))
        .collect();
    let mut probe2 = fsprobe::FsProbe::new();
    validate(
        out,
        &base_dir,
        &reqs2,
        &disk,
        &mut probe2,
        cli.global.force,
        &so.plan_path,
    )?;
    if pf2.changed() {
        std::fs::write(&so.plan_path, pf2.render()).map_err(|e| {
            MainError::fail(format!("writing plan file {}: {e}", so.plan_path.display()))
        })?;
        out.info(&format!("plan file updated: {}", so.plan_path.display()));
    } else {
        out.info("plan file unchanged");
    }
    Ok(())
}

/// `apply`: parse the plan file, classify pairs by replay (§9.4), order,
/// execute. Deletes the plan file on success (unless `-k`).
fn cmd_apply(cli: &cli::Cli, out: &output::Out, a: &cli::Apply) -> Result<(), MainError> {
    let cwd = std::env::current_dir()
        .map_err(|e| MainError::fail(format!("cannot determine CWD: {e}")))?;
    let pp = plan_path(&cwd, &cli.global);
    if !pp.is_file() {
        return Err(MainError::fail(format!(
            "plan file not found: {}",
            pp.display()
        )));
    }
    let base = pp.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    if !base.is_dir() {
        return Err(MainError::fail(format!(
            "plan file's directory not found: {}",
            base.display()
        )));
    }
    let text = std::fs::read_to_string(&pp)
        .map_err(|e| MainError::fail(format!("reading plan file {}: {e}", pp.display())))?;
    let po = planfile::parse(&text, base.clone()).map_err(|e| MainError::usage(e.to_string()))?;
    for w in &po.warnings {
        out.warn(w);
    }
    if po.file.pairs.is_empty() {
        out.info("plan file has no pairs; nothing to do");
        return Ok(());
    }
    let plan_name = pp
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // `""` (the base dir) is always listed: base-relative paths without a
    // slash name it implicitly.
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    dirs.insert(String::new());
    for p in &po.file.pairs {
        if let Some((d, _)) = p.src.rsplit_once('/') {
            dirs.insert(d.to_string());
        }
        if let Some((d, _)) = p.dst.rsplit_once('/') {
            dirs.insert(d.to_string());
        }
    }
    let disk = rename::dir_names(&base, &dirs)
        .map_err(|e| MainError::fail(format!("reading directories: {e}")))?;
    let classes = rename::replay(&po.file.pairs, &disk, cli.global.force);
    let mut errs: Vec<String> = Vec::new();
    let mut kept: Vec<planfile::Pair> = Vec::new();
    for (p, c) in po.file.pairs.iter().zip(&classes) {
        match c {
            rename::PairClass::Normal => kept.push(p.clone()),
            rename::PairClass::Skipped => out.info2(&format!(
                "skipped (already applied): {} (line {})",
                p.src, p.line
            )),
            rename::PairClass::Stale => errs.push(format!(
                "plan is stale (line {}): {} no longer exists",
                p.line, p.src
            )),
            rename::PairClass::Collision => errs.push(format!(
                "line {}: {} exists and is not a rename source; use -f to overwrite",
                p.line, p.dst
            )),
            rename::PairClass::CrossBoundary => errs.push(format!(
                "line {}: {} and {} are in different directories",
                p.line, p.src, p.dst
            )),
        }
        let (ddir, dname) = planfile::split_rel(&p.dst);
        if ddir.is_empty() && dname == plan_name {
            errs.push(format!("line {}: dst is the plan file: {}", p.line, p.dst));
        }
    }
    if !errs.is_empty() {
        for m in &errs {
            out.error(m);
        }
        return Err(MainError::fail(format!(
            "{} problem(s) found; nothing renamed",
            errs.len()
        )));
    }
    let mut pairs_by_dir: BTreeMap<String, Vec<order::Pair>> = BTreeMap::new();
    for p in &kept {
        let (dir, sname) = planfile::split_rel(&p.src);
        let (_, dname) = planfile::split_rel(&p.dst);
        pairs_by_dir
            .entry(dir.to_string())
            .or_default()
            .push(order::Pair::new(sname, dname));
    }
    let plan = order::order(&pairs_by_dir, &disk, cli.global.force)
        .map_err(|e| MainError::fail(e.to_string()))?;
    if a.dry_run {
        if !plan.note().is_empty() {
            out.info2(&plan.note());
        }
        for (i, s) in plan.steps.iter().enumerate() {
            report_step(out, i + 1, s);
        }
        out.info("dry run: nothing renamed");
        return Ok(());
    }
    let n = match rename::execute(&base, &plan, out) {
        Ok(n) => n,
        Err(e) => {
            out.info(&format!(
                "{} step(s) not executed; plan file kept: {}",
                e.remaining(&plan),
                pp.display()
            ));
            return Err(MainError::fail(e.to_string()));
        }
    };
    if a.keep_plan {
        out.info2(&format!("plan file kept: {}", pp.display()));
    } else {
        std::fs::remove_file(&pp)
            .map_err(|e| MainError::fail(format!("removing plan file {}: {e}", pp.display())))?;
    }
    out.info(&format!("{n} file(s) renamed"));
    Ok(())
}

/// `exec`: pipeline → validate → order → execute. No plan file involved.
fn cmd_exec(cli: &cli::Cli, out: &output::Out, x: &cli::Exec) -> Result<(), MainError> {
    let so = pipeline(cli, out, &x.scan, &x.filters.filters)?;
    let reqs: Vec<Req> = so
        .filtered
        .results
        .iter()
        .filter(|r| r.changed())
        .map(req_from_renamed)
        .collect();
    let mut probe = fsprobe::FsProbe::new();
    let pairs_by_dir = validate(
        out,
        &so.base,
        &reqs,
        &so.scan.on_disk,
        &mut probe,
        cli.global.force,
        &so.plan_path,
    )?;
    let plan = order::order(&pairs_by_dir, &so.scan.on_disk, cli.global.force)
        .map_err(|e| MainError::fail(e.to_string()))?;
    if reqs.is_empty() {
        out.info("no files to rename");
        return Ok(());
    }
    if x.dry_run {
        if !plan.note().is_empty() {
            out.info2(&plan.note());
        }
        for (i, s) in plan.steps.iter().enumerate() {
            report_step(out, i + 1, s);
        }
        out.info("dry run: nothing renamed");
        return Ok(());
    }
    if !plan.note().is_empty() {
        out.info2(&plan.note());
    }
    let n = match rename::execute(&so.base, &plan, out) {
        Ok(n) => n,
        Err(e) => {
            out.info(&format!("{} step(s) not executed", e.remaining(&plan)));
            return Err(MainError::fail(e.to_string()));
        }
    };
    out.info(&format!("{n} file(s) renamed"));
    Ok(())
}
