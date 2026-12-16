# riff

Riff is a powerful and safe file batch rename utility using filters and workflows.

## Usage

### Workflows

#### One-shot, no plan

- `riff exec [FILTER...]` — Scan for files, apply filters, and rename the files in one step. Use `-n` for a dry-run mode to see what would happen.

#### Plan file workflow

1. `riff plan [FILTER...]` — Scan for files, apply filters, and write a plan file (default `.riff-plan`). Does not rename anything yet.

2. Open the plan file, review, and make changes as desired.

3. `riff apply` — Rename files as defined in the plan, and drop the plan file on success.

### Filters

Filters are positional arguments, applied left to right to each file name. A filter name is matched exactly or by unique prefix i.e. `ins` → `insert`.

| Filter | Arguments | Effect |
| ------ | ----- | ------ |
| `insert` | `TEXT [@POS] [pad:N] [ord] [roman] [from:N]` | Insert `TEXT` at `@POS` (default: end; negative counts from the end). `#` runs in `TEXT` are replaced by a counter that increments per renamed entry — `for *.jpg insert pic##` yields `pic1.jpg`, `pic2.jpg`, …; `pad:N` zero-pads, `ord` appends `st`/`nd`/`rd`/`th`, `roman` switches to roman numerals, `from:N` sets the start value. |
| `delete` | `/PATTERN/` | Remove every match. |
| `cut` | `A±B \| A..B` | Remove part of the name. Span `A±B`: anchor at 0-based `A` (negative counts from the end), remove `B` characters — a negative `B` removes leftward from the anchor. Range `A..B`: the half-open 0-based region `[A, B)`, endpoints may be negative (counted from the end). Clamped to the name; an empty region removes nothing. |
| `update` | `/PATTERN/ REPL` | Regex substitution. `$1`/`$name` group references are validated at parse time; an invalid reference is an error. |
| `case` | `<up\|upper\|low\|lower\|title> [all\|stem\|ext] [sep:<chars>]` | Change capitalization of the filename `stem`, the `ext` (extension), or all of it (default). Case can be `upper`, `lower`, or `title`. Title case is applied to the first char and the char after every separator (whitespace, `_ , : ; ( ) [ ] -`). Use `sep:<chars>` to replace separator set. |
| `squash` | - | Transliterate Latin diacritics to ASCII (`café` → `cafe`); other scripts pass through unchanged. |

| Keyword | Usage | Effect |
| ------- | ----- | ------ |
| `for` | `PATTERN FILTER` | Apply the next filter only to names matching `PATTERN` — a glob (which does not cross `/`), or a regex when wrapped in `/…/`. |

### Plan file

By default the plan file is written to and read from `.riff-plan` in current working directory. Use `--plan-file PATH` to override.

Format:

```
any line that is not a rename pair is a comment; no particular comment syntax needed
< old name
> new name
```

Rules:

- A rename pair is a line starting with `<` immediately followed by a line starting with `>`
- Any other content in the file is ignored as a comment
- Exactly one space after each marker is stripped and the remainder of the line is used as filename
- Paths are relative to the directory of the plan file i.e. plan file is not limited to current working directory

Behaviour:

- A dangling `<` or orphan `>` prints a warning with a line number
- Empty filenames or NUL-containing names are errors
- Comments are preserved with their positions; the file is rewritten only when the content actually changed
- See **Name hygiene** below for more

### Global options

| Option | Effect |
| ------ | ------ |
| `-d DIR` | Scan root, resolved against the CWD. Multiple roots are allowed. Each root is scanned non-recursively. Optional, default: `.` |
| `-H`, `--hidden` | Include dot-entries (default: excluded). Any `.riff*` names are always excluded. |
| `--include-dirs` | Scan/rename directories too. Default is to ignore anything but regular files. |
| `-a`, `--all` | In `plan` mode: also write unchanged entries into the plan file. Default is to write only changed name pairs. |
| `-e`, `--edit` | In `plan` mode: once the plan file exists, open it in an editor. |
| `--prune-missing` / `--prune-same` | Read the plan file and drop pairs whose source no longer exists or whose rename is a no-op. Rewrites the file in place. |
| `-c`, `--continue` | Continue a _plan_ and apply filters on top of destination filenames in an existing plan file. |
| `-n`, `--dry-run` | Make no changes, rename nothing, keep the plan file, report what would be done. |
| `-k`, `--keep-plan` | In `apply` mode: do not remove the plan file after successful renames. |
| `-f`, `--force` | In `plan` mode: overwrite an existing plan file. In `exec`/`apply` mode: allow overwriting a target that exists on disk but is not part of the plan. |
| `-v` / `-q` / `--debug` | More detail / errors only / full debug output. |
| `--byte-sort` | Byte-wise sort instead of the default natural sort. |
| `--ignore-case` | Case-insensitive regex arguments and `for` scopes. |
| `--no-color` | Disable ANSI colours (also: `NO_COLOR`, `RIFF_NO_COLOR`). |
| `--plan-file PATH` | Plan file location (instead of default `.riff-plan`). |

Exit codes: `0` success, `1` failure, `2` usage error.

## Features

### Collision avoidance

Rename pairs are grouped by directory, and within each directory form a transfer graph from current names to target names. Riff orders the renames so that every file is moved only into a name that is already vacated or free:

- Chains are topologically ordered: `a→b, b→c` runs `b→c` first, then `a→b`.
- Cycles (`a→b, b→a`) are broken through a temporary name in the same directory.
- Two pairs targeting the same name, or a pair whose destination is in a different directory than its source, are plan-time errors.
- A target occupied by a file that is **not** part of the plan is refused.

The `-f` flag can be used to force overwrite existing files, but by default Riff always guards against any data loss.

### Safety model

- The `plan` mode never renames anything.
- The `plan` mode refuses to overwrite an existing plan file (unless `-f` is used).
- Dry-run mode (`exec -n` and `apply -n`) compute and print without changing anything.
- The `apply` mode re-validates every pair against the disk before renaming. A pair whose source has vanished is reported as stale, and the command uses exit value `1`.
- Filenames that cannot be represented (NUL, newline, path separator in a filter result) are rejected before anything runs.

### Case handling

- A rename that only changes letter case can be a no-op on some file systems. Riff detects and prints a warning on case-insensitive file systems.
- On a case-sensitive file system a case-only rename does take effect.
- Two pairs whose destinations differ only by case produces a warning.

### Name hygiene

- Source filenames are permissive: everything except NUL and newlines are accepted verbatim.
- Destination filenames are trimmed of leading/trailing whitespace. Unusual whitespace (tabs, non-breaking spaces) and multiple adjacent spaces also produce a warning.
- A filter result containing a path separator is an error: filters rename within a directory, they never move files between directories.

### Scanning and sorting

- Dot-entries are skipped unless `--hidden` is used. Names beginning with `.riff` are always skipped and therefore that prefix can safely be used as the plan file namespace.
- File lists are natural-sorted by default (`img2` before `img10`). The `--byte-sort` flag gives plain sorting order.

### Output

- Long names are truncated to the terminal width (CJK-width aware) except when `--debug` flag is used.
- Colours are off when stdout is not a TTY, with `--no-color`, or with `NO_COLOR`/`RIFF_NO_COLOR` in the environment.

## Build

```sh
cargo build --release
```

The release profile is tuned for a small binary (`lto = true`, `opt-level = "z"`, stripped, etc).

## Testing

Run the unit and integration test suites:

```sh
cargo test
```

## License

MIT — see `LICENSE`.
