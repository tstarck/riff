use clap::{Args, Parser, Subcommand};

/// The top-level CLI structure for `riff`.
#[derive(Debug, Parser)]
#[command(
    name = "riff",
    version,
    about = "A powerful and safe file batch renamer",
    arg_required_else_help = true,
    subcommand_required = true,
    // The custom subcommand replaces the built-in `help`, which only knows
    // subcommand names.
    disable_help_subcommand = true,
    after_help = "EXAMPLES:
  # preview: print the renames, change nothing
  riff exec --dry-run case low
  # two-step: write a plan, review it in editor, then apply
  riff plan delete /./ insert 'image-##.jpg' @0
  riff apply
  # help: filter reference
  riff help update"
)]
pub struct Cli {
    /// Global arguments applicable to all commands.
    #[command(flatten)]
    pub global: Global,
    /// The subcommand to execute.
    #[command(subcommand)]
    pub cmd: Cmd,
}

/// Global arguments shared by all `riff` commands.
#[derive(Debug, Clone, Args)]
pub struct Global {
    /// Decrease output verbosity.
    #[arg(short = 'q', long = "quiet", global = true, action = clap::ArgAction::Count, conflicts_with = "verbose")]
    pub quiet: u8,

    /// Increase output verbosity.
    #[arg(short = 'v', long = "verbose", global = true, action = clap::ArgAction::Count, conflicts_with = "quiet")]
    pub verbose: u8,

    /// Enable debug mode with maximum verbosity.
    #[arg(long = "debug", global = true)]
    pub debug: bool,

    /// Disable color output in the terminal.
    #[arg(long = "no-color", global = true)]
    pub no_color: bool,

    /// Force operations (e.g., overwriting existing plan files).
    #[arg(short = 'f', long = "force", global = true)]
    pub force: bool,

    /// Sort output by byte order.
    #[arg(long = "byte-sort", global = true)]
    pub byte_sort: bool,

    /// Ignore case in filters and matches.
    #[arg(long = "ignore-case", global = true)]
    pub ignore_case: bool,

    /// Path to a custom plan file.
    #[arg(long = "plan-file", global = true, value_name = "PATH")]
    pub plan_file: Option<String>,
}

/// Available subcommands for `riff`.
#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Execute renames based on filters or a scan.
    Exec(Exec),
    /// Create or modify a plan file.
    Plan(Plan),
    /// Apply the changes described in a plan file.
    Apply(Apply),
    /// Print help for a filter or a subcommand.
    Help(Help),
}

/// Arguments for the `help` subcommand.
#[derive(Debug, Args)]
pub struct Help {
    /// The topic i.e. a filter name or a subcommand.
    pub topic: Option<String>,
}

/// Arguments for scanning files.
#[derive(Debug, Clone, Args)]
pub struct ScanArgs {
    /// Directories to scan.
    #[arg(short = 'd', long = "dir", value_name = "DIR")]
    pub dirs: Vec<String>,

    /// Include hidden files in the scan.
    #[arg(short = 'H', long = "hidden")]
    pub hidden: bool,

    /// Include subdirectories in the scan.
    #[arg(long = "include-dirs")]
    pub include_dirs: bool,
}

/// Arguments for the `plan` subcommand.
#[derive(Debug, Args)]
pub struct Plan {
    /// Scan configuration.
    #[command(flatten)]
    pub scan: ScanArgs,

    /// Include all files in the scan, even those that wouldn't be changed.
    #[arg(short = 'a', long = "all")]
    pub all: bool,

    /// Open the plan file in the configured editor.
    #[arg(short = 'e', conflicts_with = "prune_missing")]
    #[arg(conflicts_with = "prune_same")]
    pub edit: bool,

    /// Remove pairs from the plan if the source file is missing on disk.
    #[arg(long = "prune-missing")]
    pub prune_missing: bool,

    /// Remove pairs from the plan if they result in no change.
    #[arg(long = "prune-same")]
    pub prune_same: bool,

    /// Continue from an existing plan file.
    #[arg(id = "continue", short = 'c', long = "continue")]
    #[arg(conflicts_with = "prune_missing")]
    #[arg(conflicts_with = "prune_same")]
    #[arg(conflicts_with = "all")]
    #[arg(conflicts_with = "dirs")]
    #[arg(conflicts_with = "hidden")]
    #[arg(conflicts_with = "include_dirs")]
    pub continue_: bool,

    /// Perform a dry run (print changes without acting).
    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,

    /// Filter configuration.
    #[command(flatten)]
    pub filters: Filters,
}

/// Arguments for the `exec` subcommand.
#[derive(Debug, Args)]
pub struct Exec {
    /// Scan configuration.
    #[command(flatten)]
    pub scan: ScanArgs,

    /// Perform a dry run (print changes without acting).
    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,

    /// Filter configuration.
    #[command(flatten)]
    pub filters: Filters,
}

/// Arguments for the `apply` subcommand.
#[derive(Debug, Args)]
pub struct Apply {
    /// Keep the plan file after successful application.
    #[arg(short = 'k', long = "keep-plan")]
    pub keep_plan: bool,

    /// Perform a dry run (print changes without acting).
    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,
}

/// Configuration for name filters.
#[derive(Debug, Args)]
pub struct Filters {
    /// A list of filters to apply to the filenames.
    #[arg(trailing_var_arg = true, num_args = 0.., value_name = "FILTER")]
    pub filters: Vec<String>,
}
