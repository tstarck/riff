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

Filters are positional arguments, applied left to right. A filter name is matched exactly or by unique prefix e.g. `ins` → `insert`.

| Filter | Syntax | Description |
| ------ | ------ | ----------- |
| `insert` | `TEXT (@POS \| (after\|before) /PATTERN/) [pad:C] [from:N] [step:M] [ord]` | Insert text at position with an optional numerical counter. |
| `cut` | `A±B \| A..B` | Remove a substring by character count (span) or absolute index (range). |
| `delete` | `/PATTERN/` | Remove every match of a regex pattern. |
| `update` | `/PATTERN/ TEXT` | Substitute pattern with text allowing `$0`/`$1`/`$name` group references. |
| `case` | `<up\|upper\|low\|lower\|title> [all\|stem\|ext] [depth:N] [sep:<chars>]` | Change capitalization of the whole filename, its stem, or the extension. |
| `squash` | — | Transliterate Latin diacritics to ASCII (`café` → `cafe`). |
| `for` | `PATTERN FILTER` | A meta filter i.e. the next filter is applied only to filenames matching `PATTERN` — a glob, or a regex. |

Full syntax and examples for every filter are below in the [Filter reference](#filter-reference) section.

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

## Filter reference

Filters are applied in given order on each filename (unless scoped with `for` meta filter). Positions are 0-based character indices. Negative values are supported whenever possible, and they count backward and from the end of the filename.

Regex arguments are slash fenced and accept an inline case-insensitivity flag i.e. (`/…/i`). Patterns use the [syntax of the Rust regex crate](https://docs.rs/regex/latest/regex/#syntax).

### `insert`

```
insert TEXT (@POS | after /PATTERN/ | before /PATTERN/) [pad:C] [from:N] [step:M] [ord]
```

Insert `TEXT` into the name at an explicit position. The position is required and must be one of:

- **`@POS`** — a static character offset. `@0` is the front; a negative offset counts from the end (`@-1` is before the last character). The offset must land within the name i.e. the index does not loop.
- **`after /PATTERN/`** — insert directly after the first regex match.
- **`before /PATTERN/`** — insert directly before the first regex match.

A position which does not exist (static offset) or does not match (regex) skips the file and spends no counter number. To append at the end of a filename, use `after /$/`.

**Counter.** A run of `#` in `TEXT` is replaced by a per-file counter that increments for each file the insert actually applies to. Every `#` run in one `TEXT` gets the same value, and each `insert` in a pipeline keeps its own counter. Modifiers shape it:

- (default) — a natural number counter starting from `1` with step of `1` and zero-padded if needed
- `pad:C` — use character `C` for padding instead of zero
- `from:N` — set the start value of the counter to `N` (may be negative).
- `step:M` — increment the counter by `M` (may be negative).
- `ord` — append an ordinal suffix (`1st`, `2nd`, `3rd`, …).

```
insert . @0                    gitignore  →  .gitignore
insert -copy before /\.jpg/    photo.jpg  →  photo-copy.jpg
insert .gz after /$/           pack.tar   →  pack.tar.gz

insert " - ##" @6    artist - song a.txt  →  artist - 01 - song a.txt
                     artist - song b.txt  →  artist - 02 - song b.txt
```

### `cut`

```
cut A+B | A-B
cut A..B
```

Remove a contiguous run of characters. All positions are 0-based, and any position may be negative, counting backward from the end of the name.

**Span — `cut A+B` / `cut A-B`.** Anchor at `A`, then remove `B` characters. The removed region is the half-open span between the anchor and `A + B`.

- `A` (anchor) — where removal begins; may be negative, and is clamped to the name before the region is computed.
- `B` (count) — how many characters to remove; positive removes rightward from the anchor, negative removes leftward.

```
cut 1+2       example.txt     →  emple.txt
cut 3-2       example.txt     →  emple.txt   (same cut but leftwards)
cut -2-4      example.txt.gz  →  example.gz
cut 1+0       empty.txt       →  empty.txt   (no-op)
```

**Range — `cut A..B`.** The half-open region `[A, B)` — includes `A`, excludes `B`. Both endpoints may be negative. If the region is empty or inverted (`A ≥ B` after resolution), nothing is removed; that is not an error.

```
cut 2..5      example.txt   →  exle.txt
cut -9..-6    example.txt   →  exle.txt
cut 5..2      inverted.txt  →  inverted.txt  (no-op)
cut 3..3      empty.txt     →  empty.txt     (no-op)
```

### `delete`

```
delete /PATTERN/
```

Remove every match of the regex. A file with no match is left unchanged.

```
delete /-copy\d+/    a-copy2.txt  →  a.txt
                     b-moved.txt  →  b-moved.txt
```

### `update`

```
update /PATTERN/ TEXT
```

Replace every regex match with `TEXT`. The pattern is applied as many times as it matches. The `TEXT` is free to use any applicable capture groups, for example:

- `$0` — the whole match
- `$1`, `$2`, … — captures by index
- `$name` or `${name}` — a named group
- `$$` — a literal `$`

An unbraced reference greedily consumes valid group name characters (`[A-Za-z0-9_]`), therefore `$1a` is a group named `1a`, not group `1` followed by `a`. Use `${…}` to disambiguate. Referencing a group the pattern does not have is an error, caught before any rename, and aborting the run.

```
update /(\d+)(\d+)/ $2-$1       a12-b34   →  a2-1-b4-3
update /(ella)/ $0-$1-$1        umbrella  →  umbrella-ella-ella
update /(?<nro>\d+)/ ${nro}0    file-12   →  file-120
update /A/i o                   nAan      →  noon
```

### `case`

```
case <up|upper|low|lower|title> [all|stem|ext] [depth:N] [sep:<chars>]
```

Change filename capitalization using standard Unicode mapping in Rust (thus for example `ß` → `SS` under `upper`).

#### How

- `up`/`upper`: UPPERCASE
- `low`/`lower`: lowercase
- `title`: Title Case

#### What

- `all`: default, the whole name
- `stem`: the filename without its extension
- `ext`: the extension only

The filename splits to a stem and an extension. A name with no extension treats `ext` as a no-op and `stem` as the whole name. A leading dot (a hidden file like `.gitignore`) is not an extension.

#### Options

##### `depth`

By default the extension split is done at the last dot, but multipart extensions are supported with `depth:N`. When set, the split is done at the `N`th dot from the end. If the filename has fewer dots than `N` the split happens at the first dot (i.e. the extension is as long as possible).

##### `sep`

Title case uppercases the first character and the character after every separator. The default separators are whitespace, `_`, `,`, `:`, `;`, `(`, `)`, `[`, `]`, and `-`. Use `sep:<chars>` to replace the default separator set with these characters.

```
case up stem    license            →  LICENSE
                readme.md          →  README.md

case low ext depth:2    IMG_0007.JPG    →  IMG_0007.jpg    (only one dot, one extension applies)
                        Release.TAR.GZ  →  Release.tar.gz

case title           hi all_foo-bar.txt  →  Hi All_Foo-Bar.txt
case title sep:_-    hello world         →  Hello world         (space no longer applies)
```

### `squash`

Transliterate Latin diacritics to ASCII. Takes no arguments. Two mechanisms:

- A curated table for Latin characters with no canonical decomposition: `ß`→`ss`, `æ`→`ae`, `Æ`→`AE`, `œ`→`oe`, `ø`→`o`, `Ø`→`O`, `þ`→`th`, `ð`→`d`, `ſ`→`s`, `ı`→`i`, `ƒ`→`f`.
- Otherwise, Unicode NFD decomposition with the combining marks stripped, keeping the base — but only when the base is Latin.

Non-Latin scripts pass through unchanged; in a mixed name only the Latin parts are squashed.

```
squash    straße      →  strasse
squash    café-naïve  →  cafe-naive
squash    ファイル     →  ファイル  (no change)
```

### `for` — a scoping meta-filter

```
for PATTERN FILTER
```

Apply the filter only to filenames matching `PATTERN`, where the `PATTERN` is either:

- A **glob** (default): `*` and `?` do not cross `/`, but `**` does.
- A **regex**, when wrapped in `/…/`: matched against the path of the file relative to the working directory.

The scope is evaluated against the name as it evolves, so a `for` sees the result of any preceding filter. A counter inside a scoped filter numbers only the files it actually applies to.

```
for *.jpg insert "#-" @0    cat.jpg    →  1-cat.jpg
                            dog.jpg    →  2-dog.jpg
                            bunny.txt  →  bunny.txt  (out of scope)

for /docs/ case up          docs/a.jpg  →  docs/A.JPG
```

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
