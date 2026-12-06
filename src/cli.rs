use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "riff",
    version,
    about = "A powerful and safe file batch renamer",
    arg_required_else_help = true,
    subcommand_required = true,
    after_help = "EXAMPLES:
  # preview: print the renames, change nothing
  riff exec --dry-run lowercase
  # two-step: write a plan, review it in editor, then apply
  riff plan delete /./ insert 'image-#.jpg' @0 pad:2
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
    #[arg(short = 'q', long = "quiet", global = true, action = clap::ArgAction::Count, conflicts_with = "verbose")]
    pub quiet: u8,

    #[arg(short = 'v', long = "verbose", global = true, action = clap::ArgAction::Count, conflicts_with = "quiet")]
    pub verbose: u8,

    #[arg(long = "debug", global = true)]
    pub debug: bool,

    #[arg(long = "no-color", global = true)]
    pub no_color: bool,

    #[arg(short = 'f', long = "force", global = true)]
    pub force: bool,

    #[arg(long = "byte-sort", global = true)]
    pub byte_sort: bool,

    #[arg(long = "ignore-case", global = true)]
    pub ignore_case: bool,

    #[arg(long = "plan-file", global = true, value_name = "PATH")]
    pub plan_file: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    Exec(Exec),
    Plan(Plan),
    Apply(Apply),
}

#[derive(Debug, Clone, Args)]
pub struct ScanArgs {
    #[arg(short = 'd', long = "dir", value_name = "DIR")]
    pub dirs: Vec<String>,

    #[arg(short = 'H', long = "hidden")]
    pub hidden: bool,

    #[arg(long = "include-dirs")]
    pub include_dirs: bool,
}

#[derive(Debug, Args)]
pub struct Plan {
    #[command(flatten)]
    pub scan: ScanArgs,

    #[arg(short = 'a', long = "all")]
    pub all: bool,

    #[arg(short = 'e', long = "edit", conflicts_with = "prune_missing")]
    #[arg(conflicts_with = "prune_same")]
    pub edit: bool,

    #[arg(long = "prune-missing")]
    pub prune_missing: bool,

    #[arg(long = "prune-same")]
    pub prune_same: bool,

    #[arg(id = "continue", short = 'c', long = "continue")]
    #[arg(conflicts_with = "prune_missing")]
    #[arg(conflicts_with = "prune_same")]
    #[arg(conflicts_with = "all")]
    #[arg(conflicts_with = "dirs")]
    #[arg(conflicts_with = "hidden")]
    #[arg(conflicts_with = "include_dirs")]
    pub continue_: bool,

    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,

    #[command(flatten)]
    pub filters: Filters,
}

#[derive(Debug, Args)]
pub struct Exec {
    #[command(flatten)]
    pub scan: ScanArgs,

    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,

    #[command(flatten)]
    pub filters: Filters,
}

#[derive(Debug, Args)]
pub struct Apply {
    #[arg(short = 'k', long = "keep-plan")]
    pub keep_plan: bool,

    #[arg(short = 'n', long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Filters {
    #[arg(trailing_var_arg = true, num_args = 0.., value_name = "FILTER")]
    pub filters: Vec<String>,
}
