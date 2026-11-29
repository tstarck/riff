# riff

Riff is a safe and efficient file mass-rename utility supporting filters and multiple workflows.

## Usage

### Workflows

**One-shot, no plan file**

- `riff exec [FILTER...]` — scan, apply the filters, rename in one step. Add `-n` to compute and print the rename pairs without touching anything.

**Plan-file workflow** (default plan file: `./.riff-plan`)

1. `riff plan [FILTER...]` — scan, apply the filters, write the plan file, print the pairs. Never renames anything.
2. `riff edit [FILTER...]` — like `plan`, then open the plan file in `$VISUAL` (falling back to `$EDITOR`) so you can review, reorder, or hand-write pairs. The saved file is re-parsed and re-validated before it is finalized.
3. `riff apply` — execute the pairs stored in the plan file: no scanning, no filters. The plan file is deleted on success; `-k` keeps it, and `-n` validates and prints without renaming.

Plan-file paths are relative to the plan file's own directory, so a plan written in one place can be applied from any working directory.

### Filters

Filters are positional arguments, applied left to right to each file name. A filter name is matched exactly or by unique prefix (`ins` → `insert`); an ambiguous prefix (`u` → `update`/`uppercase`) is an error.

| Filter | Usage | Effect |
| ------ | ----- | ------ |
| `lowercase` | `lowercase` | Lowercase the name. |
| `uppercase` | `uppercase` | Uppercase the name. |
| `titlecase` | `titlecase [c]` | Uppercase the first char and the char after every separator (whitespace, `_ , : ; - ( ) [ ]`). With `c`, uppercase only the first char of each word. |
| `squash` | `squash` | Transliterate Latin diacritics to ASCII (`café` → `cafe`); other scripts pass through unchanged. |
| `update` | `update /PATTERN/ REPL` | Regex substitution. `$1`/`$name` group references are validated at parse time; an invalid reference is an error. |
| `delete` | `delete /PATTERN/` | Remove every match. |
| `cut` | `cut START LEN` | Keep only the substring from `START` with length `LEN` (1-based). |
| `insert` | `insert TEXT [@POS] [pad:N] [ord] [roman] [from:N]` | Insert `TEXT` at `@POS` (default: end; negative counts from the end). `#` runs in `TEXT` are replaced by a counter that increments per renamed entry — `for *.jpg insert pic##` yields `pic1.jpg`, `pic2.jpg`, …; `pad:N` zero-pads, `ord` appends `st`/`nd`/`rd`/`th`, `roman` switches to roman numerals, `from:N` sets the start value. |
| `for` | `for PATTERN FILTER` | Apply the single next filter only to names matching `PATTERN` — a glob (which does not cross `/`), or a regex when wrapped in `/…/`. |

`--ignore-case` makes regex arguments and `for` scopes case-insensitive.

### Plan file

Default location `./.riff-plan` (override with `--plan-file PATH`). Format:

```
# a line that is not a pair marker is a comment
< old name
> new name
```

- A pair is a line starting with `<` immediately followed by a line starting with `>`; exactly one space after each marker is stripped, the remainder is trimmed (with a warning if anything was trimmed).
- Paths are relative to the plan file's directory, so plans are portable across working directories.
- A dangling `<` or orphan `>` is a warning with a line number, never an error; empty or NUL-containing names are errors.
- Comments are preserved with their positions; the file is rewritten only when the content actually changed.

### Global options

| Option | Effect |
| ------ | ------ |
| `-d DIR` | Scan root, resolved against the CWD; repeatable. Each root is scanned non-recursively (there is no recursive mode in v1). Default: `.` |
| `-H`, `--hidden` | Include dot-entries (default: excluded). `.riff*` names are always excluded. |
| `--include-dirs` | Also scan/rename directories (default: regular files only). |
| `-a`, `--all` | `plan`/`edit`: also write unchanged entries into the plan file. |
| `--prune-missing` / `--prune-same` | `edit`: drop pairs whose source no longer exists on disk / whose rename is a no-op. |
| `-n`, `--dry-run` | `exec`/`apply`: print the plan, rename nothing (apply keeps the plan file). |
| `-k`, `--keep-plan` | `apply`: keep the plan file after success. |
| `-f`, `--force` | `plan`: overwrite an existing plan file. `exec`/`apply`: allow overwriting a target that exists on disk but is not part of the plan. The only data-loss switch. |
| `-v` / `-q` / `--debug` | More detail / errors only / full debug output (also disables truncation). |
| `--byte-sort` | Byte-wise sort instead of the default natural sort. |
| `--ignore-case` | Case-insensitive regex arguments and `for` scopes. |
| `--no-color` | Disable ANSI colours (also: `NO_COLOR`, `RIFF_NO_COLOR`). |
| `--plan-file PATH` | Plan file location (default `./.riff-plan`). |

Exit codes: `0` success, `1` failure, `2` usage error.

## Features

### Collision avoidance

Rename pairs are grouped by directory, and within each directory form a transfer graph from current names to target names. riff orders the renames so that every file is moved only into a name that is already vacated or free:

- Chains are topologically ordered: `a→b, b→c` runs `b→c` first, then `a→b`.
- Cycles (`a→b, b→a`) are broken through a temporary name in the same directory.
- A target occupied by a file that is itself a source in the plan is fine — it is moved out of the way first.
- A target occupied by a file that is **not** part of the plan is refused without `-f`; that overwrite is the one data-loss case the tool guards against.
- Two pairs targeting the same name, or a pair whose destination is in a different directory than its source, are plan-time errors.

### Safety model

- `plan` and `edit` never rename anything; `exec -n` and `apply -n` compute and print without touching the file system.
- `apply` re-validates every pair against the disk before renaming: a pair whose source has vanished is reported as `plan is stale (line N)`, the command exits `1`, and the plan file is kept for inspection.
- `plan` refuses to overwrite an existing plan file without `-f`; with no TTY to prompt on, that is an error rather than a silent overwrite.
- Filenames that cannot be represented (NUL, newline, path separator in a filter result) are rejected before anything runs.

### Case handling

- A rename that only changes letter case is a no-op on a case-insensitive file system; riff detects this per directory (probed once, cached) and warns.
- On a case-sensitive file system a case-only rename does take effect, and riff still warns to flag it.
- Two pairs whose destinations differ only by case also produce a warning.

### Name hygiene

- Filter results and plan-file names are normalized: leading/trailing whitespace is trimmed, with a warning naming the file.
- Unusual whitespace (tabs, non-breaking spaces) and multiple adjacent spaces in a name produce a warning.
- A filter result containing a path separator is an error: filters rename within a directory, they never move files between directories.

### Scanning and sorting

- The default scan root is the CWD; `-d` adds more roots. Scanning is never recursive in v1.
- Dot-entries are skipped unless `-H`; names beginning with `.riff` are always skipped — that prefix is the plan-file namespace — as is the active plan file itself when it lies inside a scanned directory.
- File lists are natural-sorted by default (`img2` before `img10`); `--byte-sort` gives plain byte order.

### Output

- Long names are truncated to the terminal width (CJK-width aware); `--debug` disables truncation.
- Colours are off when stdout is not a TTY, with `--no-color`, or with `NO_COLOR`/`RIFF_NO_COLOR` in the environment.

## Build

```sh
cargo build --release
```

The release profile is tuned for a small binary (LTO, `opt-level = "z"`, stripped, etc).

## Testing

Run the unit and integration test suites:

```sh
cargo test
```

## License

MIT — see `LICENSE`.
