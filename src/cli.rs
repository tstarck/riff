//! clap model: global options + plan / edit / apply / exec subcommands.
//!
//! Filters are captured as free-form tokens; `dsl.rs` does the real parsing
//! so errors can name the offending token.

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "riff",
    version,
    about = "A collision-safe mass file renamer.",
    arg_required_else_help = true,
    subcommand_required = true,
    after_help = "EXAMPLES:
  # preview: print the rename pairs, change nothing
  riff exec --dry-run lowercase
  # two-step: write a plan, review it in $VISUAL, then apply
  riff plan update /\\.JPG$/ .jpg
  riff edit update /\\.JPG$/ .jpg
  riff apply"
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Debug, Clone, Args)]
pub struct Global {
    /// Errors only.
    #[arg(short = 'q', long = "quiet", global = true, action = clap::ArgAction::Count, conflicts_with = "verbose")]
    pub quiet: u8,
    /// Extra detail: plan file path, execution order, cycle/temp notes.
    #[arg(short = 'v', long = "verbose", global = true, action = clap::ArgAction::Count, conflicts_with = "quiet")]
    pub verbose: u8,
    /// Full debug output; implies -v and disables truncation.
    #[arg(long = "debug", global = true)]
    pub debug: bool,
    /// Disable ANSI colours (also: RIFF_NO_COLOR, NO_COLOR).
    #[arg(long = "no-color", global = true)]
    pub no_color: bool,
    /// plan: overwrite an existing plan file. exec/apply: allow overwriting
    /// foreign targets. The only data-loss switch.
    #[arg(short = 'f', long = "force", global = true)]
    pub force: bool,
    /// Byte-wise sort instead of the default natural sort.
    #[arg(long = "byte-sort", global = true)]
    pub byte_sort: bool,
    /// Case-insensitive regex arguments and `for` scopes.
    #[arg(long = "ignore-case", global = true)]
    pub ignore_case: bool,
    /// Plan file path (default: ./.riff-plan).
    #[arg(long = "plan-file", global = true, value_name = "PATH")]
    pub plan_file: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Scan + filter + validate, write the plan file, print the pairs.
    Plan(Plan),
    /// Like `plan`, then open the plan file in $VISUAL/$EDITOR, re-parse and
    /// re-validate. Rewrites the file only if pruning/trimming changed it.
    /// Never renames anything.
    Edit(Edit),
    /// Read the plan file, validate against disk, order, rename. Deletes the
    /// plan file on success (unless -k).
    Apply(Apply),
    /// Scan + filter + validate + order + rename. No plan file involved.
    Exec(Exec),
}

/// Options shared by the scan-based subcommands (plan, edit, exec).
#[derive(Debug, Clone, Args)]
pub struct ScanArgs {
    /// Scan roots, resolved against CWD (default: .). Each root is scanned
    /// non-recursively; there is no recursive mode in v1.
    #[arg(short = 'd', long = "dir", value_name = "DIR")]
    pub dirs: Vec<String>,
    /// Include dot-entries (default: excluded). `.riff*` names are always
    /// excluded: they are the plan-file namespace.
    #[arg(short = 'H', long = "hidden")]
    pub hidden: bool,
    /// Also scan/rename directories (default: regular files only).
    #[arg(long = "include-dirs")]
    pub include_dirs: bool,
}

#[derive(Debug, Args)]
pub struct Plan {
    #[command(flatten)]
    pub scan: ScanArgs,
    /// Also write unchanged entries into the plan file.
    #[arg(short = 'a', long = "all")]
    pub all: bool,
    #[command(flatten)]
    pub filters: Filters,
}

#[derive(Debug, Args)]
pub struct Edit {
    #[command(flatten)]
    pub scan: ScanArgs,
    /// Also write unchanged entries into the plan file.
    #[arg(short = 'a', long = "all")]
    pub all: bool,
    /// Drop pairs whose source no longer exists on disk.
    #[arg(long = "prune-missing")]
    pub prune_missing: bool,
    /// Drop pairs whose source and destination are identical.
    #[arg(long = "prune-same")]
    pub prune_same: bool,
    #[command(flatten)]
    pub filters: Filters,
}

#[derive(Debug, Args)]
pub struct Exec {
    #[command(flatten)]
    pub scan: ScanArgs,
    /// Compute and print the plan, rename nothing.
    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,
    #[command(flatten)]
    pub filters: Filters,
}

#[derive(Debug, Args)]
pub struct Apply {
    /// Keep the plan file after a successful apply.
    #[arg(short = 'k', long = "keep-plan")]
    pub keep_plan: bool,
    /// Validate and print the plan, rename nothing.
    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Filters {
    /// Filters, applied left to right, e.g. `delete /mlem/ squash` or
    /// `for *.jpg insert pic# pad:2`.
    #[arg(trailing_var_arg = true, num_args = 0.., value_name = "FILTER")]
    pub filters: Vec<String>,
}
