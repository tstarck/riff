//! End-to-end tests against the real binary

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use assert_cmd::Command;
use predicates::prelude::*;
use predicates::str::contains;

static N: AtomicUsize = AtomicUsize::new(0);

fn riff() -> Command {
    Command::cargo_bin("riff").expect("cargo test builds the binary first")
}

/// Fresh scratch dir under the system temp dir.
fn fresh(name: &str) -> PathBuf {
    let i = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("riff-it-{name}-{}-{i}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn touch(p: &Path) {
    std::fs::write(p, b"").unwrap();
}

#[test]
fn exec_dry_run_touches_nothing() {
    let d = fresh("dry");
    touch(&d.join("img1.JPG"));
    riff()
        .args(["exec", "--dry-run", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("img1.JPG"))
        .stdout(contains("img1.jpg"));
    assert!(d.join("img1.JPG").is_file(), "dry run must not rename");
    assert!(!d.join("img1.jpg").exists());
}

#[test]
fn exec_renames_files() {
    let d = fresh("exec");
    touch(&d.join("img1.JPG"));
    touch(&d.join("img2.JPG"));
    riff()
        .args(["exec", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("img1.jpg").is_file());
    assert!(d.join("img2.jpg").is_file());
    assert!(!d.join("img1.JPG").exists());
}

#[test]
fn case_low_ext_scoped_end_to_end() {
    let d = fresh("caseext");
    touch(&d.join("photo.JPG")); // in scope: extension lowercased, stem untouched
    touch(&d.join("photo2.jpg")); // in scope, already lowercase: unchanged
    touch(&d.join("doc.TXT")); // out of scope: untouched
    riff()
        .args(["exec", "for", "*.JPG", "case", "low", "ext"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("photo.jpg").is_file());
    assert!(!d.join("photo.JPG").exists());
    assert!(d.join("photo2.jpg").is_file(), "unchanged name is kept");
    assert!(d.join("doc.TXT").is_file(), "out of scope must be untouched");
}

#[test]
fn case_depth_ext_end_to_end() {
    let d = fresh("casedepth");
    touch(&d.join("File.TAR.GZ")); // two dots: depth:2 spans .TAR.GZ
    touch(&d.join("Notes.TXT")); // one dot: best effort still lowercases
    riff()
        .args(["exec", "case", "low", "ext", "depth:2"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("File.tar.gz").is_file());
    assert!(!d.join("File.TAR.GZ").exists());
    assert!(d.join("Notes.txt").is_file());
    assert!(!d.join("Notes.TXT").exists());
}

#[test]
fn help_filter_topics() {
    riff()
        .args(["help", "cut"])
        .assert()
        .success()
        .stdout(contains("cut A+B | cut A..B"));
    // Unique prefixes resolve like filter names in programs.
    riff()
        .args(["help", "ins"])
        .assert()
        .success()
        .stdout(contains("insert TEXT"));
    riff()
        .args(["help", "for"])
        .assert()
        .success()
        .stdout(contains("for PATTERN FILTER"));
    // The overview names every filter.
    riff()
        .args(["help", "filters"])
        .assert()
        .success()
        .stdout(contains("insert"))
        .stdout(contains("squash"))
        .stdout(contains("riff help <filter>"));
}

#[test]
fn help_keeps_subcommand_and_top_level_help() {
    riff()
        .args(["help"])
        .assert()
        .success()
        .stdout(contains("Usage: riff"))
        .stdout(contains("riff help insert"));
    riff()
        .args(["help", "exec"])
        .assert()
        .success()
        .stdout(contains("Execute renames based on filters"));
}

#[test]
fn help_bad_topic_is_a_usage_error() {
    riff()
        .args(["help", "c"])
        .assert()
        .code(2)
        .stderr(contains("ambiguous"));
    riff()
        .args(["help", "nope"])
        .assert()
        .code(2)
        .stderr(contains("unknown help topic"));
}

#[test]
fn insert_before_match_end_to_end() {
    let d = fresh("insmatch");
    touch(&d.join("photo.jpg"));
    touch(&d.join("notes.txt")); // no match: silently untouched
    riff()
        .args(["exec", "insert", "-copy", "before", "/\\.jpg/"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("photo-copy.jpg").is_file());
    assert!(!d.join("photo.jpg").exists());
    assert!(d.join("notes.txt").is_file(), "unmatched files stay untouched");
}

#[test]
fn whitespace_src_survives_plan_roundtrip() {
    let d = fresh("wsrc");
    // Sources are permissive (item 9): leading/trailing whitespace in a source
    // name is preserved, so such files can still be planned and renamed.
    // Hygiene (trimming) applies to the destination only.
    touch(&d.join("  lead.txt"));
    touch(&d.join("trail.txt "));
    riff()
        .args(["plan", "case", "up"])
        .current_dir(&d)
        .assert()
        .success();
    // Before src names were preserved, apply trimmed them back and failed with
    // "plan is stale"; now it finds the sources and renames them.
    riff().arg("apply").current_dir(&d).assert().success();
    assert!(d.join("LEAD.TXT").is_file());
    assert!(d.join("TRAIL.TXT").is_file());
    assert!(!d.join("  lead.txt").exists());
    assert!(!d.join("trail.txt ").exists());
}

#[test]
fn plan_then_apply_multi_dir() {
    let d = fresh("planapply");
    touch(&d.join("a.JPG"));
    std::fs::create_dir(d.join("docs")).unwrap();
    touch(&d.join("docs").join("b.JPG"));
    riff()
        .args([
            "plan",
            "-v",
            "-d",
            ".",
            "-d",
            "docs",
            "update",
            "/\\.JPG$/",
            ".jpg",
        ])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("a.JPG"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("a.JPG"), "plan: {plan}");
    assert!(plan.contains("docs/b.JPG"), "plan: {plan}");
    riff().arg("apply").current_dir(&d).assert().success();
    assert!(d.join("a.jpg").is_file());
    assert!(d.join("docs").join("b.jpg").is_file());
    assert!(
        !d.join(".riff-plan").exists(),
        "plan file deleted on success"
    );
}

#[test]
fn riff_namespace_always_excluded() {
    let d = fresh("excl");
    touch(&d.join(".riff-plan"));
    touch(&d.join(".riff-foo"));
    touch(&d.join("x.JPG"));
    riff()
        .args([
            "exec",
            "--dry-run",
            "--hidden",
            "update",
            "/\\.JPG$/",
            ".jpg",
        ])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("x.JPG"))
        .stdout(contains(".riff").not());
}

fn plan_file(d: &Path, pairs: &[(&str, &str)]) {
    let mut s = String::new();
    for (a, b) in pairs {
        s.push_str(&format!("< {a}\n> {b}\n"));
    }
    std::fs::write(d.join(".riff-plan"), s).unwrap();
}

#[test]
fn apply_chain_orders_by_dependency() {
    let d = fresh("chain");
    std::fs::write(d.join("a"), "A").unwrap();
    std::fs::write(d.join("b"), "B").unwrap();
    plan_file(&d, &[("a", "b"), ("b", "c")]);
    riff().arg("apply").current_dir(&d).assert().success();
    assert!(!d.join("a").exists());
    assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "A");
    assert_eq!(std::fs::read_to_string(d.join("c")).unwrap(), "B");
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn apply_cycle_via_temp() {
    let d = fresh("cycle");
    std::fs::write(d.join("a"), "A").unwrap();
    std::fs::write(d.join("b"), "B").unwrap();
    plan_file(&d, &[("a", "b"), ("b", "a")]);
    riff().arg("apply").current_dir(&d).assert().success();
    assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "B");
    assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "A");
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn foreign_target_refused_without_force() {
    let d = fresh("collide");
    touch(&d.join("x"));
    touch(&d.join("y"));
    plan_file(&d, &[("y", "x")]);
    riff()
        .arg("apply")
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("use -f"));
    assert!(d.join("y").is_file(), "nothing renamed on failure");
    assert!(d.join(".riff-plan").is_file(), "plan kept on failure");
    riff()
        .args(["apply", "-f"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(!d.join("y").exists());
    assert!(d.join("x").is_file());
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn reapply_after_partial_rename_is_idempotent() {
    let d = fresh("partial");
    touch(&d.join("a"));
    touch(&d.join("b"));
    plan_file(&d, &[("a", "b"), ("b", "c")]);
    // Simulate a crash after the first ordered step (b→c).
    std::fs::rename(d.join("b"), d.join("c")).unwrap();
    riff()
        .args(["apply", "-v"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("skipped"));
    assert!(d.join("b").is_file(), "a took the vacated b");
    assert!(d.join("c").is_file());
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn plan_edit_execs_editor_and_apply_picks_up() {
    let d = fresh("edit");
    touch(&d.join("a.JPG"));
    let script = d.join("ed.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '< a.JPG\\n> a.jpg\\n' > \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    riff()
        .args(["plan", "-e", "update", "/\\.JPG$/", ".jpg"])
        .env("VISUAL", script.to_str().unwrap())
        .current_dir(&d)
        .assert()
        .success();
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("a.jpg"), "plan: {plan}");
    riff().arg("apply").current_dir(&d).assert().success();
    assert!(
        d.join("a.jpg").is_file(),
        "apply must pick up the editor's save"
    );
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn plan_edit_without_editor_continues_as_plain_plan() {
    let d = fresh("noeditor");
    touch(&d.join("a.JPG"));
    riff()
        .args(["plan", "-e", "update", "/\\.JPG$/", ".jpg"])
        .env_remove("VISUAL")
        .env_remove("EDITOR")
        .current_dir(&d)
        .assert()
        .success()
        .stderr(contains("no editor configured"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("a.JPG"), "plan: {plan}");
    assert!(plan.contains("a.jpg"), "plan: {plan}");
}

#[test]
fn plan_edit_spawn_failure_continues_as_plain_plan() {
    let d = fresh("badeditor");
    touch(&d.join("a.JPG"));
    riff()
        .args(["plan", "-e", "update", "/\\.JPG$/", ".jpg"])
        .env("VISUAL", "riff-nonexistent-editor-xyz")
        .current_dir(&d)
        .assert()
        .success()
        .stderr(contains("could not spawn editor"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("a.jpg"), "plan: {plan}");
}

#[test]
fn apply_stale_reports_and_keeps_plan() {
    let d = fresh("stale");
    plan_file(&d, &[("a", "z")]); // neither a nor z exists: truly stale
    riff()
        .arg("apply")
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("stale"));
    assert!(d.join(".riff-plan").is_file(), "plan kept on failure");
}

#[test]
fn plan_refuses_existing_plan_without_force() {
    let d = fresh("refuse");
    touch(&d.join("a.JPG"));
    let args = ["plan", "update", "/\\.JPG$/", ".jpg"];
    riff().args(args).current_dir(&d).assert().success();
    // Non-TTY stdin: the overwrite prompt errors out.
    riff()
        .args(args)
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("use -f"));
    riff()
        .arg("-f")
        .args(args)
        .current_dir(&d)
        .assert()
        .success();
}

#[test]
fn apply_from_other_cwd_via_plan_file() {
    let d = fresh("portable");
    touch(&d.join("a.JPG"));
    riff()
        .args(["plan", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success();
    // Paths in the plan are base-relative; base = plan file's parent.
    let pf = format!("{}/.riff-plan", d.file_name().unwrap().to_str().unwrap());
    riff()
        .args(["apply", "--plan-file", &pf])
        .current_dir(d.parent().unwrap())
        .assert()
        .success();
    assert!(d.join("a.jpg").is_file());
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn apply_keep_plan_retains_file() {
    let d = fresh("keep");
    touch(&d.join("a.JPG"));
    riff()
        .args(["plan", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success();
    riff()
        .args(["apply", "-k"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("a.jpg").is_file());
    assert!(d.join(".riff-plan").is_file(), "-k keeps the plan file");
}

fn sort_fixture() -> PathBuf {
    let d = fresh("sort");
    touch(&d.join("img10.JPG"));
    touch(&d.join("img2.JPG"));
    d
}

#[test]
fn natural_sort_is_default() {
    let d = sort_fixture();
    let out = riff()
        .args(["exec", "-n", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .get_output()
        .stdout
        .to_vec();
    let s = String::from_utf8(out).unwrap();
    // Natural: img2 < img10.
    assert!(s.find("img2.JPG").unwrap() < s.find("img10.JPG").unwrap());
}

#[test]
fn byte_sort_reverses_digit_order() {
    let d = sort_fixture();
    let out = riff()
        .args(["--byte-sort", "exec", "-n", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .get_output()
        .stdout
        .to_vec();
    let s = String::from_utf8(out).unwrap();
    assert!(s.find("img10.JPG").unwrap() < s.find("img2.JPG").unwrap());
}

#[test]
fn case_only_rename_is_silent_on_case_sensitive_fs() {
    let d = fresh("caseonly");
    touch(&d.join("img.JPG"));
    // This test suite runs on a case-sensitive FS, where a case-only rename
    // is a real rename: it executes, with no warning.
    riff()
        .args(["exec", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .stderr(predicates::str::is_empty());
    assert!(d.join("img.jpg").is_file(), "case-only rename must execute");
    assert!(!d.join("img.JPG").exists());
}

#[test]
fn plan_edit_garbage_defers_validation_to_apply() {
    let d = fresh("garbage");
    touch(&d.join("a.JPG"));
    let script = d.join("ed.sh");
    // Editor destroys the dst name: plan -e no longer re-parses, so the
    // call succeeds (exit status is the editor's); apply is what fails.
    std::fs::write(&script, "#!/bin/sh\nprintf '< a.JPG\\n> \\n' > \"$1\"\n").unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    riff()
        .args(["plan", "-e", "update", "/\\.JPG$/", ".jpg"])
        .env("VISUAL", script.to_str().unwrap())
        .current_dir(&d)
        .assert()
        .success();
    assert!(d.join("a.JPG").is_file(), "plan -e must never rename");
    riff().arg("apply").current_dir(&d).assert().code(2);
}

#[test]
fn plan_prune_flags_drop_pairs() {
    let d = fresh("prune");
    touch(&d.join("b.JPG"));
    touch(&d.join("a2"));
    plan_file(
        &d,
        &[("b.JPG", "b.jpg"), ("a2", "a2"), ("ghost", "ghost.jpg")],
    );
    riff()
        .args(["plan", "--prune-missing", "--prune-same"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("dropped 2 pairs"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("b.jpg"), "plan: {plan}");
    assert!(!plan.contains("ghost"), "missing pair kept: {plan}");
    assert!(!plan.contains("> a2"), "same pair kept: {plan}");
    assert!(d.join("a2").is_file(), "prune must never rename");
}

#[test]
fn plan_prune_missing_drops_stale_pairs() {
    let d = fresh("prunemiss");
    touch(&d.join("a"));
    plan_file(&d, &[("a", "z"), ("ghost", "ghost2")]);
    riff()
        .args(["plan", "--prune-missing"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("dropped 1 pair"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("> z"), "kept pair: {plan}");
    assert!(!plan.contains("ghost"), "missing pair kept: {plan}");
}

#[test]
fn plan_prune_dry_run_touches_nothing() {
    let d = fresh("prunedry");
    touch(&d.join("a"));
    plan_file(&d, &[("a", "z"), ("ghost", "ghost2")]);
    let before = std::fs::read(d.join(".riff-plan")).unwrap();
    riff()
        .args(["plan", "--prune-missing", "-n"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("would drop 1 pair"));
    assert_eq!(std::fs::read(d.join(".riff-plan")).unwrap(), before);
}

#[test]
fn plan_prune_no_plan_file_fails() {
    let d = fresh("pruneno");
    riff()
        .args(["plan", "--prune-missing"])
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("plan file not found"));
}

#[test]
fn plan_prune_garbage_plan_is_usage_error() {
    let d = fresh("prunegarb");
    plan_file(&d, &[("a", "")]); // empty dst name does not parse
    riff()
        .args(["plan", "--prune-missing"])
        .current_dir(&d)
        .assert()
        .code(2);
}

#[test]
fn plan_prune_rejects_planning_args() {
    let d = fresh("pruneconf");
    riff()
        .args(["plan", "--prune-missing", "case", "low"])
        .current_dir(&d)
        .assert()
        .code(2)
        .stderr(contains("prune takes no scan or filter arguments"));
}

#[test]
fn plan_edit_conflicts_with_prune() {
    let d = fresh("editconf");
    riff()
        .args(["plan", "-e", "--prune-missing"])
        .current_dir(&d)
        .assert()
        .code(2);
}

#[test]
fn plan_dry_run_outside_prune_is_usage_error() {
    let d = fresh("planndry");
    touch(&d.join("a.JPG"));
    riff()
        .args(["plan", "-n", "case", "low"])
        .current_dir(&d)
        .assert()
        .code(2)
        .stderr(contains("-n only applies to prune mode"));
}

/// `exec --dry-run` stdout for the given args, run in `d` (expect success).
fn dry_run(d: &Path, args: &[&str]) -> String {
    let out = riff()
        .args(args)
        .current_dir(d)
        .assert()
        .success()
        .get_output()
        .stdout
        .to_vec();
    String::from_utf8(out).unwrap()
}

#[test]
fn scan_excludes_riff_namespace_and_active_plan_file() {
    let d = fresh("scanexclude");
    touch(&d.join("a.JPG"));
    touch(&d.join(".Secret.TXT")); // hidden; `case low` would change it
    touch(&d.join(".riff-CACHE")); // plan-file namespace: always excluded
    touch(&d.join("MYPLAN.TXT")); // becomes the active plan file in run 3
    // Default scan: hidden files skipped, `.riff*` namespace skipped.
    // `case low` changes every name here, so anything scanned would print.
    let s = dry_run(&d, &["exec", "--dry-run", "case", "low"]);
    assert!(s.contains("a.JPG"), "{s}");
    assert!(s.contains("MYPLAN.TXT"), "{s}");
    assert!(!s.contains(".Secret"), "hidden excluded by default: {s}");
    assert!(
        !s.contains(".riff-CACHE"),
        ".riff namespace always excluded: {s}"
    );
    // --hidden includes hidden files but the `.riff*` namespace stays out.
    let s = dry_run(&d, &["exec", "--dry-run", "--hidden", "case", "low"]);
    assert!(
        s.contains(".Secret.TXT"),
        "hidden included with --hidden: {s}"
    );
    assert!(
        !s.contains(".riff-CACHE"),
        "still excluded with --hidden: {s}"
    );
    // A custom plan file inside the scanned dir is excluded even though it
    // is visible and would be changed.
    let s = dry_run(
        &d,
        &[
            "exec",
            "--dry-run",
            "--plan-file",
            "MYPLAN.TXT",
            "case",
            "low",
        ],
    );
    assert!(s.contains("a.JPG"), "{s}");
    assert!(!s.contains("MYPLAN.TXT"), "active plan file excluded: {s}");
    // Same exclusion for a plan file in a nested subdirectory (regression:
    // the path was split at the first slash, so plan files below the first
    // level were not excluded).
    let sub = d.join("docs/sub");
    std::fs::create_dir_all(&sub).unwrap();
    touch(&sub.join("n.JPG"));
    touch(&sub.join("NESTPLAN.TXT"));
    let s = dry_run(
        &d,
        &[
            "exec",
            "--dry-run",
            "--plan-file",
            "docs/sub/NESTPLAN.TXT",
            "-d",
            "docs/sub",
            "case",
            "low",
        ],
    );
    assert!(s.contains("n.JPG"), "{s}");
    assert!(
        !s.contains("NESTPLAN.TXT"),
        "nested active plan file excluded: {s}"
    );
}

#[test]
fn force_overwrites_foreign_target_in_chain() {
    let d = fresh("forcechaos");
    std::fs::write(d.join("a"), "A").unwrap();
    std::fs::write(d.join("b"), "B").unwrap();
    std::fs::write(d.join("c"), "C").unwrap(); // foreign target of b→c
    plan_file(&d, &[("a", "b"), ("b", "c")]);
    // b→c collides with the foreign c: refused without -f.
    riff()
        .arg("apply")
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("use -f"));
    assert!(d.join("a").is_file(), "nothing renamed on failure");
    assert_eq!(std::fs::read_to_string(d.join("c")).unwrap(), "C");
    // With -f the ordered chain applies and c is overwritten.
    riff()
        .args(["apply", "-f"])
        .current_dir(&d)
        .assert()
        .success();
    assert!(!d.join("a").exists());
    assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "A");
    assert_eq!(std::fs::read_to_string(d.join("c")).unwrap(), "B");
    assert!(!d.join(".riff-plan").exists());
}

#[test]
fn plan_pair_listing_needs_verbose() {
    let d = fresh("planv");
    touch(&d.join("a.JPG"));
    // Default verbosity: plan file written, no pair listing.
    let out = riff()
        .args(["plan", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .get_output()
        .stdout
        .to_vec();
    let s = String::from_utf8(out).unwrap();
    assert!(!s.contains("a.JPG"), "pair listing needs -v: {s}");
    assert!(d.join(".riff-plan").is_file());
    // -v: the pair listing appears.
    riff()
        .args(["-f", "-v", "plan", "update", "/\\.JPG$/", ".jpg"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("a.JPG"));
}

#[test]
fn plan_continue_updates_dst_only() {
    let d = fresh("cont");
    touch(&d.join("a.jpg"));
    touch(&d.join("b.jpg"));
    riff()
        .args(["plan", "update", "/^a/", "c"])
        .current_dir(&d)
        .assert()
        .success();
    riff()
        .args(["plan", "-c", "update", "/^c/", "d"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("updated 1 pair"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("< a.jpg"), "src untouched: {plan}");
    assert!(plan.contains("> d.jpg"), "dst updated: {plan}");
    assert!(!plan.contains("> c.jpg"), "old dst gone: {plan}");
}

#[test]
fn plan_continue_keeps_untouched_pairs() {
    let d = fresh("contall");
    touch(&d.join("a.jpg"));
    touch(&d.join("b.jpg"));
    riff()
        .args(["plan", "update", "/\\.jpg$/", ".png"])
        .current_dir(&d)
        .assert()
        .success();
    riff()
        .args(["plan", "-c", "update", "/^a/", "x"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("updated 1 pair"));
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("> x.png"), "changed pair: {plan}");
    assert!(plan.contains("> b.png"), "untouched pair survives: {plan}");
    assert!(plan.contains("< b.jpg"), "untouched src: {plan}");
}

#[test]
fn plan_continue_noop_keeps_file_identical() {
    let d = fresh("contnoop");
    touch(&d.join("a.jpg"));
    riff()
        .args(["plan", "update", "/^a/", "c"])
        .current_dir(&d)
        .assert()
        .success();
    let before = std::fs::read(d.join(".riff-plan")).unwrap();
    riff()
        .args(["plan", "-c", "update", "/^z/", "q"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("no pairs changed"));
    assert_eq!(
        before,
        std::fs::read(d.join(".riff-plan")).unwrap(),
        "no-op must be byte-identical"
    );
}

#[test]
fn plan_continue_comments_survive() {
    let d = fresh("contcomment");
    touch(&d.join("a.jpg"));
    riff()
        .args(["plan", "update", "/^a/", "c"])
        .current_dir(&d)
        .assert()
        .success();
    let mut plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    plan.insert_str(0, "# keep me\n");
    std::fs::write(d.join(".riff-plan"), plan).unwrap();
    riff()
        .args(["plan", "-c", "update", "/^c/", "d"])
        .current_dir(&d)
        .assert()
        .success();
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("# keep me"), "comment survives: {plan}");
    assert!(plan.contains("> d.jpg"), "dst updated: {plan}");
}

#[test]
fn plan_continue_dry_run_touches_nothing() {
    let d = fresh("contdry");
    touch(&d.join("a.jpg"));
    riff()
        .args(["plan", "update", "/^a/", "c"])
        .current_dir(&d)
        .assert()
        .success();
    let before = std::fs::read(d.join(".riff-plan")).unwrap();
    riff()
        .args(["plan", "-c", "-n", "update", "/^c/", "d"])
        .current_dir(&d)
        .assert()
        .success()
        .stdout(contains("would update 1 pair"));
    assert_eq!(
        before,
        std::fs::read(d.join(".riff-plan")).unwrap(),
        "dry run must not touch the file"
    );
}

#[test]
fn plan_continue_requires_filter() {
    let d = fresh("contnofilter");
    riff()
        .args(["plan", "-c"])
        .current_dir(&d)
        .assert()
        .code(2)
        .stderr(contains("at least one filter"));
}

#[test]
fn plan_continue_missing_plan_file() {
    let d = fresh("contmissing");
    riff()
        .args(["plan", "-c", "update", "/^x/", "y"])
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("plan file not found"));
}

#[test]
fn plan_continue_conflicts_with_scan_args() {
    let d = fresh("contconflict");
    riff()
        .args(["plan", "-c", "-d", "x", "update", "/^a/", "b"])
        .current_dir(&d)
        .assert()
        .code(2)
        .stderr(contains("cannot be used with"));
}

#[test]
fn plan_continue_duplicate_target_keeps_file() {
    let d = fresh("contdup");
    touch(&d.join("a.jpg"));
    touch(&d.join("b.jpg"));
    riff()
        .args(["plan", "update", "/\\.jpg$/", ".png"])
        .current_dir(&d)
        .assert()
        .success();
    let before = std::fs::read(d.join(".riff-plan")).unwrap();
    riff()
        .args(["plan", "-c", "update", "/^a/", "z", "update", "/^b/", "z"])
        .current_dir(&d)
        .assert()
        .code(1)
        .stderr(contains("duplicate target"));
    assert_eq!(
        before,
        std::fs::read(d.join(".riff-plan")).unwrap(),
        "failed re-validation must not rewrite the file"
    );
}

#[test]
fn plan_continue_with_editor() {
    let d = fresh("contedit");
    touch(&d.join("a.jpg"));
    riff()
        .args(["plan", "update", "/^a/", "c"])
        .current_dir(&d)
        .assert()
        .success();
    let script = d.join("ed.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '< a.jpg\\n> z.jpg\\n' > \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    riff()
        .args(["plan", "-c", "-e", "update", "/^c/", "d"])
        .env("VISUAL", script.to_str().unwrap())
        .current_dir(&d)
        .assert()
        .success();
    let plan = std::fs::read_to_string(d.join(".riff-plan")).unwrap();
    assert!(plan.contains("> z.jpg"), "editor's save wins: {plan}");
}
