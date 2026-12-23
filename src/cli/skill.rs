//! Progressive `SKILL.md` declaration and command metadata for `forkctl`.

mod topics;

use ctl_core::App as Chassis;
use ctl_core::catalog::{CommandHints, CommandMeta};
use ctl_core::prelude::*;
use indoc::indoc;

use crate::cli::Cli;

/// Builds the three-tier progressive skill document served by `forkctl skill`.
#[must_use]
pub(crate) fn doc() -> SkillDoc {
    SkillDoc::new()
        .description(const {
            SkillDescription::from_static(
                "Operate forkctl audited Git/StGit downstream patch stacks: inspect status, create/select/edit/refresh/finish patches, run staged or repository checks, recover interrupted operations, rebase onto upstream, and publish under an exact lease. Use when a repository has a forkctl manifest, FORKCTL_MANIFEST, generated patch exports/ledger, or the user mentions forkctl, downstream patches, StGit fork maintenance, rebase recovery, or atomic fork publication.",
            )
        })
        .license("MIT")
        .compatibility(
            "Requires forkctl plus supported git and stg executables; a repository-mounted mise `fork` task may provision exact versions.",
        )
        .allowed_tool("Bash(forkctl:*)")
        .section("Core rules", core_rules())
        .commands_slot()
        .example(
            "Inspect repository, patch stack, and operation state",
            "mise run fork status",
        )
        .example("Run full clean-repository audit", "mise run fork check")
        .example(
            "Validate staged index against active patch",
            "mise run fork check --staged",
        )
        .example(
            "Capture staged edits into active patch and refresh evidence",
            "mise run fork patch refresh",
        )
        .example(
            "Preview replaying the stack onto an upstream ref",
            "mise run fork rebase --onto refs/heads/main --dry-run",
        )
        .topic(topics::patches())
        .topic(topics::lifecycle())
        .topic(topics::operations())
        .topic(topics::protocol())
}

fn core_rules() -> Document {
    doc! {
        p {
            "Treat " code { "forkctl" }
            " as the policy owner for one explicit audited StGit downstream patch stack. Delegate repository and patch mechanics to "
            code { "git" } ", " code { "stg" } ", and " code { "forkctl" }
            "; do not reimplement or bypass their state."
        }
        p {
            "Always use the consumer's mise-provisioned task (" code { "mise run fork ..." }
            "), never " code { "mise run fork --" } " (" code { "--" } " in "
            code { "#USAGE mount" }
            " is mise's completion bootstrap), and never call a PATH-global " code { "forkctl" }
            " or " code { "stg" }
            " binary. If a mid-stack refresh popped later patches that own " code { "mise.toml" }
            " so " code { "mise run fork" } " disappears, run:"
        }
        code("sh") {
            indoc! {"
                mise x packslip:victor-software-house/forkctl -- forkctl operation status
                mise x packslip:victor-software-house/forkctl -- forkctl operation abort --yes
            "}
        }
        ul {
            li {
                "Respect an explicit " code { "--manifest PATH" } " or "
                code { "FORKCTL_MANIFEST" }
                "; do not guess a different manifest when discovery fails."
            }
            li {
                "Run " code { "mise run fork status" } " and " code { "mise run fork check" }
                " before any mutation. If " code { "status" } " reports schema 1, run "
                code { "mise run fork upgrade" } " on a clean worktree with no operation in progress."
            }
            li {
                "Everyday follow-up is a " strong { "new top patch" } "; "
                code { "patch refresh" } " on a non-top patch is refused unless "
                code { "--rewrite-below" } " is passed."
            }
            li {
                "Parallel work uses a separate worktree plus "
                code { "init --downstream-branch wip/foo" }
                "; two worktrees must never share one lease on the same branch."
            }
            li {
                "Never stash operator work, delete recovery tags, edit generated "
                code { "PATCHES.md" } "/exports by hand, or push with " code { "--force" }
                " or non-atomic refspecs."
            }
        }
        p {
            "Stop and ask rather than guessing when patch intent, scope, or drop-when is unclear, a staged path belongs to no declared patch, a mutation would touch unrelated dirty work, an unexpected operation or active patch exists, a rebase target is ambiguous, or remote publication intent is not explicit."
        }
    }
}

/// Registers machine-readable safety hints on `forkctl` commands for
/// `describe`.
#[must_use]
pub(crate) fn configure_meta(app: Chassis<Cli>) -> Chassis<Cli> {
    let read_only = CommandHints::new().read_only().idempotent();
    app.command_meta(CommandMeta::new(["status"]).hints(read_only))
        .command_meta(CommandMeta::new(["check"]).hints(read_only))
        .command_meta(CommandMeta::new(["patch", "list"]).hints(read_only))
        .command_meta(CommandMeta::new(["patch", "show"]).hints(read_only))
        .command_meta(CommandMeta::new(["operation", "status"]).hints(read_only))
        .command_meta(CommandMeta::new(["api", "schema"]).hints(read_only))
        .command_meta(CommandMeta::new(["publish"]).hints(CommandHints::new().open_world()))
}

#[cfg(test)]
mod tests;
