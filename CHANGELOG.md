# Changelog

## forkctl [0.1.12](https://github.com/victor-software-house/forkctl/compare/v0.1.11...v0.1.12) - 2026-12-30

- Honor the manifest's `downstream.publish` mode during `publish --promote` so `append` repositories promote proposals via a fast-forward append bridge instead of force-pushing ([#247](https://github.com/victor-software-house/forkctl/pull/247)).

## forkctl [0.1.11](https://github.com/victor-software-house/forkctl/compare/v0.1.10...v0.1.11) - 2026-12-30

- Upgrade `ctl-core` to `0.9.0-rc.31` so `forkctl skill` omits the repeated description below the heading ([#244](https://github.com/victor-software-house/forkctl/pull/244)).

## forkctl [0.1.10](https://github.com/victor-software-house/forkctl/compare/v0.1.9...v0.1.10) - 2026-12-29

- Upgrade `ctl-core` to `0.9.0-rc.19` ([#237](https://github.com/victor-software-house/forkctl/pull/237)).
- Cache `FORKCTL_GITHUB_TOKEN_CMD` results with a 5-minute default TTL overridable via `FORKCTL_GITHUB_TOKEN_CMD_TTL`, and adopt `ctl-core`'s host URL, `GitHubError`, and `StrExt` helpers ([#231](https://github.com/victor-software-house/forkctl/pull/231)).
- Upgrade `ctl-core` to `0.9.0-rc.16` (backed by `bok` `0.0.1`), removing `bon` and `bon-macros` from `Cargo.lock` ([#235](https://github.com/victor-software-house/forkctl/pull/235)).

## forkctl [0.1.9](https://github.com/victor-software-house/forkctl/compare/v0.1.8...v0.1.9) - 2026-12-24

- Upgrade `ctl-core` to `0.9.0-rc.13`.
  Align skill tables, register command metadata fluently, and add CLI surface snapshots ([#229](https://github.com/victor-software-house/forkctl/pull/229)).
- Replace `gh` and `git push` on GitHub remotes in bootstrap `init` and `publish --propose`/`--promote <pr-url>` with native `ctl-git` Smart HTTP v1 push and `ctl-forge` GitHub REST (`2026-03-10`) calls, add `--github-token-cmd`, `--github-host`, and `--no-set-default-branch`, and set the repository default branch on GitHub bootstrap unless opted out ([#227](https://github.com/victor-software-house/forkctl/pull/227)).

## forkctl [0.1.8](https://github.com/victor-software-house/forkctl/compare/v0.1.7...v0.1.8) - 2026-12-23

### Breaking

- Replace `forkctl instructions` and Askama skill templates with `ctl-core` 0.9.0-rc.9 native `forkctl skill` and `forkctl describe`, and pack `share/skills/forkctl/SKILL.md` into release tarballs via packslip.
  `forkctl skill` serves a short stub, a compact guide, and structured topic pages for patches, lifecycle, operations, and protocol.
  Help output adapts for coding agents, and bad flags suggest close matches ([#222](https://github.com/victor-software-house/forkctl/pull/222)).

## forkctl [0.1.7](https://github.com/victor-software-house/forkctl/compare/v0.1.6...v0.1.7) - 2026-12-22

- Build on `ctl-core` 0.9.0-rc.7: error text on a piped stderr is no longer wrapped, the `Usage:` line of a parse error no longer lists optional flags as required, and a failed run under GitHub Actions also writes an `::error::` annotation unless the output is JSON ([#219](https://github.com/victor-software-house/forkctl/pull/219)).

## forkctl [0.1.6](https://github.com/victor-software-house/forkctl/compare/v0.1.5...v0.1.6) - 2026-12-21

- Use `mimalloc` on static `musl` Linux builds instead of the default `musl` heap ([#207](https://github.com/victor-software-house/forkctl/pull/207)).

## forkctl 0.1.5

- Upgrade `ctl-core` to `0.8.0-rc.7`, moving repository input-limits discovery from `.ctl/input.yaml` to `.config/input.<ext>` (default `.config/input.toml`, also `.yaml`, `.yml`, `.jsonc`, and `.json`) and picking up OSC 8 terminal hyperlinks ([#202](https://github.com/victor-software-house/forkctl/pull/202)).
- Upgrade `ctl-core` from `0.8.0-rc.7` to stable `0.8.0` ([#203](https://github.com/victor-software-house/forkctl/pull/203)).

## forkctl 0.1.4

- The served `fork` task installs forkctl through mise's `packslip:` backend, so mise reads the signed manifest, picks the glibc or musl build, and verifies the signature.
  The recovery command forkctl prints and its instructions and skill name `mise x packslip:victor-software-house/forkctl -- forkctl …` ([#196](https://github.com/victor-software-house/forkctl/pull/196)).

## forkctl 0.1.3

- Releases now carry five tarballs and a signed packslip, so `mise use packslip:victor-software-house/forkctl` installs, locks, and completes forkctl and links its skill: ([#194](https://github.com/victor-software-house/forkctl/pull/194)).

  - `forkctl_<version>_linux_x64.tar.gz` and `forkctl_<version>_linux_arm64.tar.gz` are now glibc builds, the arm64 one built natively on an arm64 runner.
  - The static musl builds move to `forkctl_<version>_linux_x64_musl.tar.gz` and `forkctl_<version>_linux_arm64_musl.tar.gz`. Anything that downloads `_linux_x64` or `_linux_arm64` for a static binary must take the `_musl` name. mise picks the glibc build on a glibc host and falls back to musl when the host's glibc is older or absent.
  - `packslip.sigstore.json` signs the tarballs and `.ctl/packslip.toml`, which names the executable, the completions for bash, zsh, fish, powershell, elvish, and nushell, and the skill.

  `forkctl completion` takes `nushell` as an alias of `nu` and `pwsh` as an alias of `powershell`, the names packslip and mise use.
  forkctl now builds on ctl-core 0.8.0-rc.3.

## forkctl 0.1.2

- forkctl now builds on ctl-core 0.8.0-rc.2, vsh-serde-saphyr 0.0.6, and yamled 0.0.14.
  Every command takes its arguments from a document: `--input FILE`, or `--input -` for stdin, and `--input-format NAME` (`FORKCTL_INPUT`, `FORKCTL_INPUT_FORMAT`).
  A document's keys are long option names and positional ids, and each value passes the argument's own parser.
  The command line wins over the environment, the environment over the document, and the document over the default, and a key that loses is dropped.
  The JSON protocol is unchanged: every response, success or error, is still the one document on stdout under `--format json` and in `api call`, with the same exit codes.
  ctl-core 0.8 also changes the output around it: ([#190](https://github.com/victor-software-house/forkctl/pull/190)).

  - Piped output now defaults to `tsv`. `--format pretty` or `FORKCTL_FORMAT=pretty` gives the table, and `--json` is `--format json`.
  - A parse error under `--format json` goes to stderr, and a parse error no longer starts with `error:`.
  - A table narrows no column below its floor of 8 cells or its header width, and a table that cannot fit at its floors stacks each row as a record.
  - Help gains `--json`, `--stream`, `--input`, and `--input-format`, and `--format` no longer shows `[default: pretty]`.
  - An input problem in a manifest or a document uses ctl-core's new wording and positions.
  - A pretty run streams the output of a publication's `git push` and hooks to stderr only when its format is `pretty`, so a piped run no longer does.

## forkctl 0.1.1

- A patch can declare extra commit trailers, such as `Co-authored-by` to credit the author of upstream code it carries. `patch create` and `patch edit` take a repeatable `--trailer KEY=VALUE` (`FORKCTL_TRAILER`), and `patch edit --clear-trailers` (`FORKCTL_CLEAR_TRAILERS`) removes them. forkctl writes each trailer after `Drop-When` in manifest order, and `check` fails when the commit's values for a declared key differ from the manifest's. Trailers under keys a patch does not declare are not compared. The manifest field is `patches[].trailers`, a list of `key` and `value`; the JSON API takes `trailers` on `patch.create` and a replacement list on `patch.edit`. `patch show` prints the trailers, and `PATCHES.md` lists them in a `Trailers` section only when a patch declares one, so existing manifests and ledgers are unchanged ([#182](https://github.com/victor-software-house/forkctl/pull/182)).

## forkctl 0.1.0

### Changed

- forkctl now builds on ctl-core 0.7.0, vsh-serde-saphyr 0.0.3, and yamled 0.0.12, so it links one serde-saphyr with ctl-core.
The help of `--color` and its values, `--no-color`, and the `pretty` format takes ctl-core's colour wording, and in help tables an empty column is 2 cells wide and a wrapped column narrows to its widest line ([#165](https://github.com/victor-software-house/forkctl/pull/165)).
- Releases now carry a `linux_arm64` tarball: a static aarch64 musl binary, cross-built on the x64 runner ([#169](https://github.com/victor-software-house/forkctl/pull/169)).
- forkctl no longer names anything `kind`. This breaks the manifest, the command line, the environment, and the JSON API, so manifest schema 2 and protocol version 2 replace schema 1 and protocol version 1. Run `mise run fork upgrade` once after taking this release, on a clean worktree with no operation in progress: it rewrites the manifest in place, regenerates the ledger, and refreshes the bookkeeping patch. Finish or abort an operation in progress with the release that started it first.

- Manifest: `schema: 1` → `schema: 2`; `patches[].kind` → `layer`; `base.target.kind` → `type`; `history[].kind` → `event`; inside `disabled_patches` and `history`, each patch record's `kind` → `layer` and each target's `kind` → `type`.
- `patch create` and `patch edit`: `-k/--kind` → `-l/--layer`; `FORKCTL_KIND` → `FORKCTL_LAYER`.
- `api schema`: `-k/--kind` → `-d/--document`; `FORKCTL_KIND` → `FORKCTL_DOCUMENT`.
- JSON API: `protocol_version: 1` → `2`; patch results' `kind` → `layer`; `operation.kind` → `operation.command`; error details' `kind` → `command`.
- Git-private state: the operation journal's `kind` → `command`, and its intent tag `kind` → `action`; the active patch's `metadata.kind` → `metadata.layer`.
- JSON Schema definitions: `PatchKind` → `PatchLayer`, `TargetKind` → `TargetType`, `OperationKind` → `JournalCommand`.
- Output: `patch list` and `patch show` print `layer` for `kind`, `operation status` prints `command` for `kind`, and the generated ledger's `Kind` column is `Layer`.
- Added: `upgrade`, which rewrites a schema 1 manifest as schema 2 ([#161](https://github.com/victor-software-house/forkctl/pull/161)).
- forkctl builds on usage-lib 7.3.0 and askama 0.16.1, so its dependency tree holds one version of each crate ([#172](https://github.com/victor-software-house/forkctl/pull/172)).

### Fixed

- The detached HEAD error now lists the failed `git symbolic-ref` as its cause instead of dropping it ([#163](https://github.com/victor-software-house/forkctl/pull/163)).

## forkctl 0.0.48

### Fixed

- `operation abort --yes` restores every patch under its full name. It used to let StGit name patches from commit subjects cut to `stgit.namelength` characters, so a patch name over 30 characters failed the abort unless `stgit.namelength` was 0 ([#154](https://github.com/victor-software-house/forkctl/pull/154)).

## forkctl 0.0.47

### Fixed

- The mounted task now requests Rust's minimal profile explicitly. It no longer inherits a machine's default profile or tries adding `rust-docs` during completion against a minimal toolchain ([#151](https://github.com/victor-software-house/forkctl/pull/151)).

## forkctl 0.0.46

### Fixed

- The skill's declared-check example names `.ast-grep/rules/lint.yml` where it named `rules/lint.yml`, a path that reads as a file the skill ships and that skill reference checkers report as missing ([#149](https://github.com/victor-software-house/forkctl/pull/149)).

## forkctl 0.0.45

### Fixed

- `operation abort --yes` no longer fails when a hook rewrote a tracked file, such as `mise.lock` after a pin change; it discards that change, as its plan says. An operation stopped by its final check now names the fix: stage paths a hook rewrote that the patch owns, then `operation continue`, or restore the others ([#147](https://github.com/victor-software-house/forkctl/pull/147)).

## forkctl 0.0.44

### Fixed

- No operation can stop without a way forward. `patch edit` refuses a scope that no longer covers the paths the patch changes before it writes anything, and a `patch edit` whose final check fails stays resumable in phase `checking`, as `patch refresh` does. `patch remove`, `disable`, `enable` and `rebase` name the fix, `publish` and `operation abort --yes` when their final check fails. `operation abort` ends the operation once the stack is restored, even when the restored stack fails `check`, and says so. `contract edit` now regenerates every export, like every other command that writes the bookkeeping patch ([#145](https://github.com/victor-software-house/forkctl/pull/145)).

## forkctl 0.0.43

### Fixed

- Source patch exports are now the same in every clone. Their `index` lines carry full blob ids, where git's automatic abbreviation grew from 8 to 9 characters once a clone held more objects, so `check` failed with `export differs` on a clone that had fetched more of upstream. A `stgit.diff-opts` setting in the clone's or the user's Git configuration no longer changes an export either. The first `patch refresh` after the upgrade rewrites the `index` lines of every export, so make it the refresh that moves the forkctl pin ([#143](https://github.com/victor-software-house/forkctl/pull/143)).

## forkctl 0.0.42

- `publish --promote --proposal` takes the proposal pull request's URL, as its help says: forkctl reads the pull request's head with `gh`, fetches it from the downstream remote, and refuses a URL of another repository or a proposal that moved after `gh` read it ([#125](https://github.com/victor-software-house/forkctl/pull/125)).

## forkctl 0.0.41

- The shared verify runs verctl's version guard: ctl-core's Rust tasks at 0.6.27 and verctl at 0.5.1, so a manifest version changes only on the Version PR ([#122](https://github.com/victor-software-house/forkctl/pull/122)).

## forkctl 0.0.40

- Releases run through verctl's reusable release workflow at 0.5.0: each push to `main` publishes any version commit not yet fully released, builds its tarballs, and opens or updates the Version PR on `verctl/release/main`. The macOS gates and the mounted task still run against each new release tag ([#120](https://github.com/victor-software-house/forkctl/pull/120)).

## forkctl 0.0.39

- forkctl now builds on ctl-core 0.6.23, serde-saphyr 2.0.0, and yamled 0.0.7 ([#114](https://github.com/victor-software-house/forkctl/pull/114)).

## forkctl 0.0.38

- `--check-at` help now names both values, `NAME=stack|patch`, where it named only `patch`. The bundled skill now covers declared patch checks, the `append`, `propose`, and `promote` publish modes, `publish --set-default`, and the `FORKCTL_<LONG>` variables ([#107](https://github.com/victor-software-house/forkctl/pull/107)).

## forkctl 0.0.37

- Every long option now reads `FORKCTL_<LONG>`, such as `FORKCTL_FORMAT=json`, and a flag on the command line wins over its variable. `FORK_MANIFEST` is renamed to `FORKCTL_MANIFEST`, with no alias: set `FORKCTL_MANIFEST` in place of `FORK_MANIFEST`, for example under `[env]` in `mise.toml`. `api call` falls back to `--manifest` or `FORKCTL_MANIFEST` when the invocation names no manifest ([#105](https://github.com/victor-software-house/forkctl/pull/105)).

## forkctl 0.0.36

- The mounted `fork` task is now `raw`, so `mise run fork --format json status | jq` receives exactly what forkctl wrote. Before, in `prefix` output mode (several tasks, or `MISE_TASK_OUTPUT=prefix`), mise relayed each output line with a `[fork]` prefix and wrapped it in colour whenever its own colour was on, which `CLICOLOR_FORCE=1` turns on even into a pipe ([#99](https://github.com/victor-software-house/forkctl/pull/99)).

## forkctl 0.0.35

- A parse error under `--format json` is now a JSON error even when the bad argument comes before the flag, as in `forkctl status --bogus --format json`. It printed as text, coloured when `CLICOLOR_FORCE` or `FORCE_COLOR` was set, to a caller that asked for JSON. JSON output stays plain whatever the colour environment says ([#96](https://github.com/victor-software-house/forkctl/pull/96)).

## forkctl 0.0.34

- Raise `rust-version` to 1.99.0. forkctl now builds, lints, and tests on the pinned stable 1.99.0, and the mounted `fork` task builds StGit with it. Installing forkctl from source needs Rust 1.99.0 or later.

## forkctl 0.0.33

- forkctl now applies a repository's YAML reader limits from `limits:` in `.ctl/input.yaml`, and prints `forkctl: warning: .ctl/input.yaml raises … above the default …` to stderr on every run for each limit raised above serde-saphyr's default. A malformed `.ctl/input.yaml` fails commands that need a YAML manifest with `manifest_invalid`; `operation status`, `continue`, and `abort` still work.

## forkctl 0.0.32

- Commands that change a YAML manifest now edit only the nodes they change, so comments, key order, and formatting elsewhere in `patches/fork.yaml` survive `patch refresh`, `patch edit`, `patch disable`, `patch enable`, `patch remove`, `contract edit`, `publish --set-default`, and `rebase`.
The manifest is read through ctl-core's input reader: anchors, aliases, and any consistent indentation are accepted, and duplicate keys and merge keys are still refused. An edit that would go through an anchor or alias fails with `manifest_invalid` and leaves the file unchanged.

## forkctl 0.0.31

- A `patch refresh` whose final check fails after the commit is written, for example because a pre-commit hook regenerated a lockfile, now stays an operation in phase `checking` and names its recovery: fix the reported problem and run `operation continue`, or `operation abort --yes`.
`patch finish` now refuses with `operation_in_progress` while an operation is in flight, so it can no longer clear the active patch in the middle of a refresh.

## forkctl 0.0.30

- Release assets are built and published from CI.
Each release carries `forkctl_<version>_macos_arm64.tar.gz` and a static `x86_64-unknown-linux-musl` `forkctl_<version>_linux_x64.tar.gz`, and CI runs the documented mounted `fork` task against the released binary.

