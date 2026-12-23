//! Topic documents served by `forkctl skill <topic>`.

use ctl_core::prelude::*;
use indoc::indoc;

/// Patch workflow, remove/disable/enable transitions, declared checks, and
/// commit trailers.
pub(super) fn patches() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("patches") },
        "Patch workflow (create/select/refresh/finish), remove/disable/enable transitions, declared checks, and commit trailers",
        doc! {
            (capturing_changes_section())
            (patch_transitions_section())
            (declared_checks_section())
            (commit_trailers_section())
        },
    )
    .alias("workflow")
    .alias("capture")
    .keyword("refresh")
    .keyword("checks")
    .keyword("trailers")
}

fn capturing_changes_section() -> Document {
    doc! {
        section("Capturing downstream changes") {
            p {
                "The operator chooses patch intent; " code { "forkctl" }
                " never routes changes by filename."
            }
            ol {
                li {
                    "Create metadata-only intent: "
                    code { "mise run fork patch create NAME -l source|tooling -p PURPOSE -u STATUS -d DROP_CONDITION -s SCOPE..." }
                    " (or select an existing patch with " code { "patch select NAME" } ")."
                }
                li {
                    "Edit files normally and stage with " code { "git add -- path/to/file" } "."
                }
                li {
                    code { "mise run fork check -s" }
                    " validates the index against the active or " code { "--patch" }
                    "-named patch without mutation."
                }
                li {
                    code { "mise run fork patch refresh" }
                    " captures staged files by default, refreshes the StGit patch, runs hooks, regenerates exports and "
                    code { "PATCHES.md" } ", and refreshes bookkeeping."
                }
                li {
                    "Repeat edit, stage, check, and refresh as needed, then run "
                    code { "mise run fork patch finish" }
                    " once settled to run the full check and clear active state."
                }
            }
            ul {
                li {
                    code { "patch refresh -a" } " (" code { "--all" }
                    ") stages all changed paths owned by the patch; repeatable "
                    code { "-p PATHSPEC" } " (" code { "--path" }
                    ") limits capture to explicit Git pathspecs."
                }
                li {
                    code { "patch refresh" } " on a non-top patch is refused unless "
                    code { "--rewrite-below" }
                    " is passed, which unapplies patches above it (recoverable via "
                    code { "operation continue" } " or " code { "abort" } ")."
                }
                li {
                    "Inspect or update intent with " code { "patch show" } ", "
                    code { "patch list" } ", and " code { "patch edit" } "; use "
                    code { "-n" } ", " code { "--dry-run" } ", or " code { "--preview" }
                    " on mutations to inspect the plan."
                }
                li {
                    "Never edit generated exports or " code { "PATCHES.md" }
                    " by hand; update intent through " code { "forkctl" }
                    " and let refresh regenerate them."
                }
            }
        }
    }
}

fn patch_transitions_section() -> Document {
    doc! {
        section("Removing, disabling, or enabling patches") {
            p {
                "Use " code { "forkctl" } " transitions, never raw " code { "stg delete" }
                ", " code { "stg pop" } ", or manual manifest edits:"
            }
            code("sh") {
                indoc! {"
                    mise run fork patch remove PATCH --reason 'Why this patch is permanently obsolete'
                    mise run fork patch disable PATCH --reason 'Why this patch is temporarily excluded'
                    mise run fork patch enable PATCH
                "}
            }
            p {
                "Each transition requires a clean checked stack, writes immutable recovery evidence, regenerates exports and the ledger, and stops at the atomic exact-lease publication gate. A disabled patch is absent from the source tree but kept in manifest "
                code { "disabled_patches" }
                " with its former commit and recovery tag; the bookkeeping patch can never be removed or disabled."
            }
        }
    }
}

fn declared_checks_section() -> Document {
    doc! {
        section("Declared checks") {
            p {
                "A patch may declare commands that must exit 0 for the patch to still hold across rebases and refactors:"
            }
            code("sh") {
                indoc! {r"
                    mise run fork patch edit PATCH \
                      -C 'lint=ast-grep scan --rule .ast-grep/rules/lint.yml {files}' \
                      -g 'lint=src/**/*.ts' \
                      --check-at lint=patch
                "}
            }
            ul {
                li {
                    code { "-C NAME=COMMAND" } " runs through " code { "sh -c" }
                    " with repository-local Git variables cleared; " code { "{files}" }
                    " expands to matched tracked files, shell-quoted."
                }
                li {
                    code { "-g NAME=GLOB" }
                    " restricts matched files (repeatable; defaults to the patch's scope, and may be repository-wide to catch unhandled call sites). A check whose globs match zero tracked files fails as stale."
                }
                li {
                    code { "--check-at NAME=stack|patch" }
                    " runs on the applied stack (default) or on the patch's own commit in a disposable clone with no origin remote."
                }
                li {
                    code { "--clear-checks" } " replaces the complete check set. Checks run during "
                    code { "check" } " after structural validation and gate "
                    code { "patch refresh" } ", " code { "patch finish" } ", "
                    code { "rebase" } ", and both Git hooks."
                }
            }
        }
    }
}

fn commit_trailers_section() -> Document {
    doc! {
        section("Commit trailers") {
            ul {
                li {
                    code { "--trailer KEY=VALUE" } " on " code { "patch create" } " or "
                    code { "patch edit" } " appends extra commit trailers (such as "
                    code { "Co-authored-by" } ") after " code { "Drop-When" }
                    " in the order given; keys may repeat with different values."
                }
                li {
                    "On " code { "patch edit" } ", " code { "--trailer" }
                    " replaces the full list and " code { "--clear-trailers" } " removes it."
                }
                li {
                    "Keys are ASCII letters, digits, and hyphens starting with a letter, never "
                    code { "Downstream-Reason" } ", " code { "Upstream-Status" } ", or "
                    code { "Drop-When" } "; values are one non-empty line."
                }
                li {
                    code { "check" }
                    " verifies that commit trailer values match the manifest in order for every declared key and ignores undeclared keys (such as "
                    code { "Signed-off-by" } ")."
                }
            }
        }
    }
}

/// Bootstrap/clone hydration (`init`), schema upgrades, rebase, atomic publish,
/// and hooks.
pub(super) fn lifecycle() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("lifecycle") },
        "Bootstrap/clone hydration (init), schema upgrades, rebase, atomic publish modes (rewrite/append/propose), and Git hooks",
        doc! {
            (bootstrap_section())
            (rebase_and_publish_section())
            (hooks_section())
        },
    )
    .alias("rebase")
    .alias("publish")
    .keyword("init")
    .keyword("lease")
    .keyword("hooks")
}

fn bootstrap_section() -> Document {
    doc! {
        section("Bootstrap, clone hydration, and upgrades") {
            ul {
                li {
                    code { "mise run fork init" }
                    " hydrates a fresh clone with StGit metadata and exact historical recovery refs."
                }
                li {
                    "Without a manifest, " code { "init" }
                    " requires explicit bootstrap arguments and " code { "HEAD" }
                    " exactly at the selected base (which may be a release tag outside the upstream branch, recording where it meets that branch and checking "
                    code { "--allow-base" } " before writing)."
                }
                li {
                    "Bootstrap adds untracked files inside the bookkeeping scope (such as "
                    code { "mise.toml" }
                    ") to the bookkeeping patch, refuses all other dirty changes, creates a missing downstream branch at the base under an absent lease, and configures upstream tracking."
                }
                li {
                    "Schema 2 manifests name a patch's " code { "layer" }
                    ", a base target's " code { "type" } ", and a history entry's "
                    code { "event" } " (where schema 1 named each " code { "kind" }
                    "). When " code { "status" }
                    " reports schema 1, finish or abort any operation with the earlier release, clean the worktree, and run "
                    code { "mise run fork upgrade" } " (" code { "upgrade -n" }
                    " previews; no-op on schema 2)."
                }
            }
        }
    }
}

fn rebase_and_publish_section() -> Document {
    doc! {
        section("Rebase and publication") {
            p { "Rebase and publication are deliberately separate:" }
            code("sh") {
                indoc! {"
                    mise run fork rebase --onto refs/heads/main --dry-run
                    mise run fork rebase --onto refs/heads/main
                    # review status, range-diff report, and repository tests
                    mise run fork publish --dry-run
                    mise run fork publish
                "}
            }
            ul {
                li {
                    code { "rebase --onto REF" }
                    " requires a clean declared branch, no active patch, no open operation, and a passing "
                    code { "check" }
                    ". It records immutable recovery evidence and lease, delegates replay to StGit, drops upstream-merged patches, reports "
                    code { "path_changed_patches" }
                    " when a surviving patch touches fewer paths, and never publishes."
                }
                li {
                    "Publish only when remote mutation is explicitly requested and the report has been reviewed. "
                    code { "publish" } " uses " code { "downstream.publish" } " (shown by "
                    code { "status" } ", persisted with " code { "init --publish MODE" } ", "
                    code { "contract edit --publish-mode MODE" } ", or "
                    code { "publish --set-default MODE" } "):"
                    ul {
                        li {
                            code { "rewrite" }
                            " (default): atomic exact-lease push of the managed branch plus a recovery tag at the overwritten tip."
                        }
                        li {
                            code { "append" }
                            ": keeps the previous tip as an ancestor and fast-forwards."
                        }
                        li {
                            code { "propose" } ": pushes "
                            code { "forkctl/proposal/<branch>" }
                            " (net tree vs current tip) under a lease and opens or updates a draft PR via "
                            code { "gh --repo" }
                            ". Do not merge the proposal PR directly; run "
                            code { "publish --promote" } " from a clone whose " code { "HEAD" }
                            " matches the proposal tree (" code { "--proposal" }
                            " overrides the ref or URL)."
                        }
                    }
                }
                li {
                    "Publish is one atomic explicit-ref push with an exact lease and zero fallback. If the remote advanced or rejects the push, tag, or policy, stop, keep the operation and evidence, and never retry with "
                    code { "--force" } ", implicit leases, " code { "+" }
                    " refspecs, or non-atomic pushes."
                }
            }
        }
    }
}

fn hooks_section() -> Document {
    doc! {
        section("Hook integration") {
            p {
                code { "forkctl" }
                " exposes commands rather than owning a hook manager:"
            }
            ul {
                li { code { "pre-commit" } ": " code { "mise run fork check -s" } }
                li { code { "pre-push" } ": " code { "mise run fork check -q" } }
            }
            p {
                "Checks never stage or rewrite. When StGit refresh invokes a "
                code { "pre-commit" }
                " hook that dirties files (such as a regenerated lockfile), the post-commit check fails:"
            }
            ul {
                li {
                    code { "patch refresh" } " or " code { "patch edit" }
                    " stays in operation phase " code { "checking" }
                    ": stage the paths the patch owns (for example " code { "mise.lock" }
                    "), restore or remove unrelated files, and run "
                    code { "mise run fork operation continue" } " (or "
                    code { "operation abort -y" } " to discard)."
                }
                li {
                    code { "patch remove" } ", " code { "disable" } ", " code { "enable" }
                    ", or " code { "rebase" } " stays in " code { "ready_to_publish" }
                    ": restore dirty paths and run " code { "mise run fork publish" }
                    " (which re-checks) or abort. " code { "patch finish" }
                    " refuses while any operation is in flight."
                }
            }
        }
    }
}

/// Git-private operation journal, conflict recovery, mise snapshots, and safety
/// invariants.
pub(super) fn operations() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("operations") },
        "Git-private operation journal, conflict recovery (status/continue/abort), mise snapshots, and safety invariants",
        doc! {
            section("Operation journal and conflict recovery") {
                p {
                    "Mutations that can stop partway track state in one Git-private operation journal:"
                }
                code("sh") {
                    indoc! {"
                        mise run fork operation status
                        mise run fork operation continue
                        mise run fork operation abort --dry-run
                        mise run fork operation abort --yes
                    "}
                }
                ol {
                    li {
                        "Run " code { "operation status" }
                        " and follow its reported phase and next actions (usable even when a conflict leaves the tracked manifest unreadable)."
                    }
                    li {
                        "Resolve the Git or StGit conflict without deleting " code { "forkctl" }
                        " state or recovery refs."
                    }
                    li {
                        "Run " code { "operation continue" } " so " code { "forkctl" }
                        " regenerates exports and ledger and runs " code { "check" } "."
                    }
                    li {
                        "To abandon, inspect " code { "operation abort --dry-run" }
                        " before running " code { "operation abort --yes" }
                        ". Abort closes the operation once the restored stack matches the journal; if the restored stack then fails "
                        code { "check" } ", abort reports that and the operation is still closed."
                    }
                }
                p {
                    code { "forkctl" } " snapshots " code { "mise.toml" } " and "
                    code { "mise.lock" } " into " code { ".git/forkctl/workspace/" }
                    " at operation start and restores them as temporary files if a mid-stack refresh pops them so "
                    code { "mise run fork" } " keeps working; " code { "continue" } " and "
                    code { "abort" }
                    " remove those temporaries before StGit reapplies later patches."
                }
            }
            section("Safety invariants") {
                ul {
                    li {
                        code { "forkctl" }
                        " never guesses patch intent, stashes changes, edits hook configuration, or administers remote branch policy or GitHub rulesets."
                    }
                    li {
                        "The upstream push URL must remain " code { "DISABLED" } "."
                    }
                    li {
                        "Do not delete, retarget, recreate, or substitute recovery tags, and do not delete Git-private operation files by hand."
                    }
                    li {
                        "Dirty worktrees, incomplete active patches, unresolved operations, scope drift, evidence drift, stale leases, and non-atomic publication all fail closed."
                    }
                    li {
                        "Consumer build, packaging, signing, hosting, and semantic test verification stay outside "
                        code { "forkctl" } "."
                    }
                }
            }
        },
    )
    .alias("conflicts")
    .alias("recovery")
    .keyword("abort")
    .keyword("continue")
    .keyword("journal")
}

/// Sources of truth, output formats, `FORKCTL_*` env vars, `--input`, and typed
/// JSON API.
pub(super) fn protocol() -> SkillTopic {
    SkillTopic::new(
        const { TopicSlug::from_static("protocol") },
        "Sources of truth, output formats (pretty/tsv/json), FORKCTL_* env vars, --input documents, and typed JSON api call/schema",
        doc! {
            section("Sources of truth") {
                ul {
                    li { "Git commits and refs are canonical repository history." }
                    li {
                        "The manifest selected by " code { "--manifest" } " or "
                        code { "FORKCTL_MANIFEST" } " (default " code { "patches/fork.yaml" }
                        ") is canonical policy, target provenance, patch metadata, and recovery-bound history."
                    }
                    li {
                        code { ".config/input.<ext>" } " (default " code { ".config/input.toml" }
                        ", also " code { ".yaml" } ", " code { ".yml" } ", " code { ".jsonc" }
                        ", " code { ".json" } ") may set " code { "limits:" }
                        " to adjust YAML size and nesting limits; each raised limit prints "
                        code { "forkctl: warning: ..." }
                        " on stderr on every run, and a malformed file blocks the manifest with "
                        code { "manifest_invalid" } "."
                    }
                    li {
                        code { "PATCHES.md" } " and " code { "<exports>/<order>-<name>.patch" }
                        " are generated evidence; edit metadata via " code { "forkctl" }
                        ", never by hand."
                    }
                    li {
                        "Active patch and current operation are typed Git-private clone state."
                    }
                }
            }
            section("Formats, environment variables, and --input") {
                ul {
                    li {
                        code { "--format NAME" } " selects output (" code { "--json" } " is "
                        code { "--format json" } "). Without it, a terminal gets "
                        code { "pretty" } " and a pipe gets " code { "tsv" } "; pass "
                        code { "--format pretty" } " or " code { "FORKCTL_FORMAT=pretty" }
                        " to read tables in a pipe."
                    }
                    li {
                        code { "--no-color" } " disables colour, and " code { "--quiet" }
                        " suppresses successful " code { "pretty" }
                        "/piped output (conflicting with " code { "--format json" } ")."
                    }
                    li {
                        "JSON stdout never contains subprocess text or ANSI escapes (regardless of "
                        code { "CLICOLOR_FORCE" } " or " code { "FORCE_COLOR" }
                        "); parse errors under " code { "--format json" }
                        " emit one JSON error on stderr."
                    }
                    li {
                        "Every long option reads " code { "FORKCTL_<LONG>" } " ("
                        code { "FORKCTL_FORMAT" } ", " code { "FORKCTL_MANIFEST" } ", "
                        code { "FORKCTL_INPUT" } ", " code { "FORKCTL_INPUT_FORMAT" }
                        "); CLI flags beat env vars, env vars beat " code { "--input" }
                        " documents, and empty variables count as unset."
                    }
                    li {
                        "Every command accepts " code { "--input FILE" } " (or "
                        code { "--input -" } " with " code { "--input-format NAME" }
                        ") in YAML or JSON whose keys are long option names and positional IDs (lists for repeatable options):"
                    }
                }
                code("yaml") {
                    indoc! {"
                        name: tls-fix
                        layer: source
                        purpose: Keep the downstream TLS fix.
                        upstream-status: not-submitted
                        drop-when: Upstream takes the change.
                        scope:
                          - src/tls/**
                          - tests/tls/**
                    "}
                }
                p {
                    "Run " code { "mise run fork patch create --input patch.yaml" }
                    " identically to passing flags."
                }
            }
            section("Typed JSON API and shell integration") {
                code("sh") {
                    indoc! {r#"
                        mise run fork status --format json
                        mise run fork api schema --document bundle
                        printf '%s' '{"protocol_version":3,"mode":"execute","request":{"command":"check","arguments":{"scope":"repository"}}}' \
                          | mise run fork api call
                    "#}
                }
                ul {
                    li {
                        code { "api schema -d bundle|manifest|invocation|response|active-state|operation" }
                        " emits JSON Schema 2020-12."
                    }
                    li {
                        "Every response, success or error, is one JSON document on stdout under "
                        code { "--format json" } " and " code { "api call" } "; use "
                        code { r#"mode: "plan""# } " (or " code { "-n" } " / "
                        code { "--dry-run" }
                        ") to plan mutations (read-only commands reject plan mode)."
                    }
                    li {
                        code { "--usage-spec=fork" } " emits the mounted mise grammar; "
                        code { "completion SHELL" } " supports " code { "bash" } ", "
                        code { "elvish" } ", " code { "fish" } ", " code { "nu" } " ("
                        code { "nushell" } "), " code { "powershell" } " (" code { "pwsh" }
                        "), and " code { "zsh" } "."
                    }
                }
            }
        },
    )
    .alias("api")
    .alias("io")
    .keyword("json")
    .keyword("input")
    .keyword("schema")
}
