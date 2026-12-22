mod cli;
mod counter;
mod dsl;
mod filter;
mod fsprobe;
mod help;
mod name;
mod order;
mod output;
mod planfile;
mod relpath;
mod rename;
mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

/// Validation/operation failure (exit 1) or usage failure (exit 2: bad
/// DSL token, bad plan file, bad CLI combination).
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
        cli::Cmd::Apply(a) => cmd_apply(cli, out, a),
        cli::Cmd::Exec(x) => cmd_exec(cli, out, x),
        cli::Cmd::Help(h) => cmd_help(h.topic.as_deref()),
    }
}

/// `help [topic]`: topic can be a subcommand or a filter name; no topic prints
/// the top-level help.
fn cmd_help(topic: Option<&str>) -> Result<(), MainError> {
    use clap::Parser;
    let Some(topic) = topic else {
        cli::Cli::parse_from(["riff", "--help"]);
        unreachable!("clap exits while printing help");
    };
    match help::resolve(topic).map_err(MainError::usage)? {
        help::Topic::Subcommand(name) => {
            cli::Cli::parse_from(["riff", name, "--help"]);
            unreachable!("clap exits while printing help");
        }
        help::Topic::Overview => {
            println!("{}", help::overview_text());
            Ok(())
        }
        help::Topic::Filter(name) => {
            println!("{}", help::filter_text(name));
            Ok(())
        }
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

/// Display of a base-relative dir (`""` = the base dir itself).
fn show_dir(dir: &str) -> &str {
    if dir.is_empty() { "(base dir)" } else { dir }
}

/// The result of the scan pipeline
struct ScanOutcome {
    /// Scan base: CWD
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

/// Scan requested roots, run hygiene pass on the entries, parse DSL, and apply
/// filters.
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
    // Roots must exist and be directories, before any other work.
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
        sr.pairs.len(),
        base.display()
    ));

    // Hygiene pass on scan pairs (the on-disk names that will be renamed):
    // collect errors, report all together.
    let mut errs = Vec::new();
    for p in &sr.pairs {
        match name::check(p.src_name()) {
            Ok((n, h)) => {
                if let Some(w) = name::describe(h, &n) {
                    out.warn(&w);
                }
            }
            Err(ne) => errs.push(format!("{}: {ne}", p.src)),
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
    let filtered = filter::apply(&program, &sr.pairs, cli.global.ignore_case)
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

/// Report one ordered plan step (dry-run printing and pre-rename report share
/// this shape). At level 0 (`-q`) the pair listing is still the payload for
/// `--dry-run`.
fn report_step(out: &output::Out, i: usize, s: &order::Step) {
    let (f, t) = (relpath::join(&s.dir, &s.from), relpath::join(&s.dir, &s.to));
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

/// Returns `true` when a rename changes only the letter case: on a
/// case-insensitive file system rename would be a no-op.
fn case_only_rename(s: &str, d: &str) -> bool {
    s != d && s.to_lowercase() == d.to_lowercase()
}

/// Check before any rename: name legality, the plan-file guard, duplicate
/// sources/targets, foreign targets (force demotes), case-only warnings.
/// Failures are collected and reported together; on success returns dir →
/// `order::Pair` for `order::order`.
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
            let (sr, dr) = (relpath::join(dir, s), relpath::join(dir, d));
            if s.is_empty() || d.is_empty() || s == "." || s == ".." || d == "." || d == ".." {
                errs.push(format!("{}invalid name: {} → {}", r.site(), sr, dr));
                continue;
            }
            // Renames must never cross directory boundaries.
            if relpath::split(&r.dst).dir() != *dir {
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
                        // Legal here; latent collision elsewhere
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
            if !cs && case_only_rename(s, d) {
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
fn req_from_pair(p: &filter::RenamePair) -> Req {
    Req::new(p.src.to_string(), p.dst.to_string(), None)
}

/// plan: pipeline → validate → write plan file → exec editor
fn cmd_plan(cli: &cli::Cli, out: &output::Out, p: &cli::Plan) -> Result<(), MainError> {
    if p.prune_missing || p.prune_same {
        return cmd_prune(cli, out, p);
    }
    if p.continue_ {
        return cmd_plan_continue(cli, out, p);
    }

    // TODO This should not error; the -n should be harmless even if useless
    if p.dry_run {
        return Err(MainError::usage(
            "-n only applies to prune mode (plan --prune-missing -n)",
        ));
    }

    let so = pipeline(cli, out, &p.scan, &p.filters.filters)?;
    let reqs: Vec<Req> = so
        .filtered
        .results
        .iter()
        .filter(|r| p.all || r.changed())
        .map(req_from_pair)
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
    let mut pf = planfile::PlanFile::new(base_dir);
    for r in &reqs {
        pf.push_pair(&r.src, &r.dst);
    }
    let editor = if p.edit { editor_or_warn(out) } else { None };
    ensure_writable(&so.plan_path, cli.global.force)?;
    std::fs::write(&so.plan_path, pf.render()).map_err(|e| {
        MainError::fail(format!("writing plan file {}: {e}", so.plan_path.display()))
    })?;
    if let Some(editor) = editor {
        exec_editor(out, &editor, &so.plan_path);
    }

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

/// The editor for `-e`, or None after a warning (best-effort: a missing
/// editor never fails the plan).
fn editor_or_warn(out: &output::Out) -> Option<String> {
    match resolve_editor() {
        Some(e) => Some(e),
        None => {
            out.warn("no editor configured (set $VISUAL or $EDITOR); continuing as a plain plan");
            None
        }
    }
}

fn resolve_editor() -> Option<String> {
    std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// Replace current process with an editor, or warn and return if editor cannot
/// be spawned
fn exec_editor(out: &output::Out, editor: &str, path: &Path) {
    let mut it = editor.split_whitespace();
    let prog = it.next().unwrap_or(editor);
    let mut cmd = std::process::Command::new(prog);
    for a in it {
        cmd.arg(a);
    }
    cmd.arg(path);
    let e = cmd.exec();
    out.warn(&format!(
        "could not spawn editor {prog}: {e}; continuing as a plain plan"
    ));
}

/// Prune actions: read plan file, drop flagged pairs, rewrite in place on change
fn cmd_prune(cli: &cli::Cli, out: &output::Out, p: &cli::Plan) -> Result<(), MainError> {
    if !p.filters.filters.is_empty()
        || p.all
        || !p.scan.dirs.is_empty()
        || p.scan.hidden
        || p.scan.include_dirs
    {
        return Err(MainError::usage("prune takes no scan or filter arguments"));
    }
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
    let mut pf = po.file;
    let dirs: BTreeSet<String> = pf
        .pairs
        .iter()
        .map(|p| relpath::split(&p.src).dir().to_string())
        .collect();
    let disk = rename::dir_names(&base, &dirs)
        .map_err(|e| MainError::fail(format!("reading directories: {e}")))?;
    let rep = pf.prune(&disk, p.prune_missing, p.prune_same);
    for n in &rep.notes {
        out.info(n);
    }
    let dropped = rep.missing + rep.same;
    let plural = if dropped == 1 { "" } else { "s" };
    if p.dry_run {
        if dropped > 0 {
            out.info(&format!(
                "would drop {dropped} pair{plural} from {}",
                pp.display()
            ));
        } else {
            out.info("nothing to prune");
        }
        return Ok(());
    }
    if pf.changed() {
        std::fs::write(&pp, pf.render())
            .map_err(|e| MainError::fail(format!("writing plan file {}: {e}", pp.display())))?;
        if dropped > 0 {
            out.info(&format!("dropped {dropped} pair{plural}"));
        }
        out.info(&format!("plan file updated: {}", pp.display()));
    } else {
        out.info("nothing to prune");
    }
    Ok(())
}

/// `plan -c`: continue from the existing plan file. Pairs come from the
/// plan file, not the disk; the filters run against each pair's evolving
/// destination name, leaving `src` untouched so it still matches the disk
/// at `apply` time. The result is re-validated and written back in place;
/// comments and layout survive, and a no-op stays byte-identical.
fn cmd_plan_continue(cli: &cli::Cli, out: &output::Out, p: &cli::Plan) -> Result<(), MainError> {
    if p.filters.filters.is_empty() {
        return Err(MainError::usage("-c requires at least one filter"));
    }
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
    let pairs: Vec<filter::RenamePair> = po
        .file
        .pairs
        .iter()
        .map(|p| filter::RenamePair {
            src: relpath::split(&p.src),
            dst: relpath::split(&p.dst),
        })
        .collect();
    let program =
        dsl::parse(&p.filters.filters).map_err(|e| MainError::usage(format!("filter: {e}")))?;
    let filtered = filter::apply(&program, &pairs, cli.global.ignore_case)
        .map_err(|e| MainError::fail(e.to_string()))?;
    for w in &filtered.warnings {
        out.warn(w);
    }
    // Re-validate against the disk like a fresh plan (duplicate targets,
    // foreign-occupied names, cross-boundary, plan-file guard, case-only
    // warnings).
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    dirs.insert(String::new());
    for r in &filtered.results {
        dirs.insert(r.src.dir().to_string());
        dirs.insert(r.dst.dir().to_string());
    }
    let disk = rename::dir_names(&base, &dirs)
        .map_err(|e| MainError::fail(format!("reading directories: {e}")))?;
    let reqs: Vec<Req> = filtered
        .results
        .iter()
        .zip(&po.file.pairs)
        .map(|(r, p)| Req::new(r.src.to_string(), r.dst.to_string(), Some(p.line)))
        .collect();
    let mut probe = fsprobe::FsProbe::new();
    validate(out, &base, &reqs, &disk, &mut probe, cli.global.force, &pp)?;
    // Write the new dsts back into the parsed file: comments, line
    // numbers and layout survive untouched.
    let mut pf = po.file;
    for (p, r) in pf.pairs.iter_mut().zip(&filtered.results) {
        p.dst = r.dst.to_string();
    }
    let editor = if p.edit { editor_or_warn(out) } else { None };
    let changed = filtered
        .results
        .iter()
        .zip(&pairs)
        .filter(|(r, q)| r.dst != q.dst)
        .count();
    let plural = if changed == 1 { "" } else { "s" };
    if p.dry_run {
        if changed > 0 {
            out.info(&format!(
                "would update {changed} pair{plural} in {}",
                pp.display()
            ));
        } else {
            out.info("no pairs changed");
        }
        return Ok(());
    }
    if pf.changed() {
        std::fs::write(&pp, pf.render())
            .map_err(|e| MainError::fail(format!("writing plan file {}: {e}", pp.display())))?;
        out.info(&format!(
            "updated {changed} pair{plural} in {}",
            pp.display()
        ));
    } else {
        out.info("no pairs changed");
    }
    if let Some(editor) = editor {
        exec_editor(out, &editor, &pp);
    }
    Ok(())
}

/// `apply`: parse the plan file, classify pairs by replay, order, execute.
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
        dirs.insert(relpath::split(&p.src).dir().to_string());
        dirs.insert(relpath::split(&p.dst).dir().to_string());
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
        let dp = relpath::split(&p.dst);
        if dp.dir().is_empty() && dp.name() == plan_name {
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
        let sp = relpath::split(&p.src);
        let dp = relpath::split(&p.dst);
        pairs_by_dir
            .entry(sp.dir().to_string())
            .or_default()
            .push(order::Pair::new(sp.name(), dp.name()));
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
        .map(req_from_pair)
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

#[cfg(test)]
mod tests {
    use super::case_only_rename;

    #[test]
    fn case_only_predicate() {
        assert!(case_only_rename("img.JPG", "img.jpg"));
        assert!(case_only_rename("IMG", "img"));
        // No change: not a rename at all.
        assert!(!case_only_rename("img.JPG", "img.JPG"));
        // A real rename: not case-only.
        assert!(!case_only_rename("img.txt", "img.jpg"));
        assert!(!case_only_rename("img.JPG", "photo.jpg"));
    }
}
