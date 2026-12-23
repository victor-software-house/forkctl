use anyhow::{Context, Result};
use askama::Template;

use crate::ledger::patch_layer;
use crate::manifest::Manifest;

const SHORT_COMMIT: usize = 12;

/// Title and body of the proposal pull request for one candidate.
pub(crate) struct ProposalText {
    pub title: String,
    pub body: String,
}

#[derive(Template)]
#[template(path = "proposal-pr.md", escape = "none")]
struct ProposalTemplate {
    branch: String,
    candidate: String,
    downstream_tip: String,
    base_selector: String,
    base_commit: String,
    patches: Vec<PatchRow>,
}

struct PatchRow {
    name: String,
    layer: &'static str,
    purpose: String,
}

pub(crate) fn render(
    manifest: &Manifest,
    candidate: &str,
    downstream_tip: &str,
) -> Result<ProposalText> {
    let branch = &manifest.downstream.branch;
    let short = candidate.get(..SHORT_COMMIT).unwrap_or(candidate);
    let mut body = ProposalTemplate {
        branch: escape_inline(branch),
        candidate: escape_inline(candidate),
        downstream_tip: escape_inline(downstream_tip),
        base_selector: escape_inline(&manifest.base.target.selector),
        base_commit: escape_inline(&manifest.base.target.commit),
        patches: manifest
            .patches
            .iter()
            .map(|patch| PatchRow {
                name: escape_inline(&patch.name),
                layer: patch_layer(patch.layer),
                purpose: patch.purpose.replace('\n', " "),
            })
            .collect(),
    }
    .render()
    .context("render proposal pull request body")?;
    if !body.ends_with('\n') {
        body.push('\n');
    }
    Ok(ProposalText {
        title: format!("forkctl: propose {branch} at {short}"),
        body,
    })
}

fn escape_inline(value: &str) -> String {
    value.replace('\\', "\\\\").replace('`', "\\`")
}

#[cfg(test)]
// ast-grep-ignore: inline-test-module -- TODO(FRK-045)
mod tests {
    use ctl_core::git::{parse_remote, redact_userinfo};

    #[test]
    fn strips_ports_for_every_scheme() {
        for url in [
            "https://ghe.example.com:8443/example/downstream.git",
            "http://ghe.example.com:8080/example/downstream",
            "ssh://git@ghe.example.com:2222/example/downstream.git",
        ] {
            let repo = parse_remote(url).expect(url);
            assert_eq!(
                format!("{}/{}/{}", repo.host, repo.owner, repo.name),
                "ghe.example.com/example/downstream",
                "{url}"
            );
        }
    }

    #[test]
    fn redacts_user_information_only() {
        assert_eq!(
            redact_userinfo("https://user:token@gitlab.example.com/group/sub/repo.git"),
            "https://gitlab.example.com/group/sub/repo.git"
        );
        assert_eq!(
            redact_userinfo("https://token@example.com"),
            "https://example.com"
        );
        assert_eq!(
            redact_userinfo("https://user:ab/cd@host.example.com/group/sub/repo.git"),
            "https://host.example.com/group/sub/repo.git"
        );
        for url in [
            "https://github.com/example/downstream.git",
            "git@github.com:example/downstream.git",
            "/srv/git/fork.git",
        ] {
            assert_eq!(redact_userinfo(url), url);
        }
    }

    #[test]
    fn parses_github_remote_forms() {
        for url in [
            "https://github.com/example/downstream.git",
            "https://token@github.com/example/downstream",
            "ssh://git@github.com/example/downstream.git",
            "ssh://git@github.com:22/example/downstream",
            "git@github.com:example/downstream.git",
            "github.com:example/downstream/",
        ] {
            let repo = parse_remote(url).expect(url);
            assert_eq!(
                format!("{}/{}/{}", repo.host, repo.owner, repo.name),
                "github.com/example/downstream",
                "{url}"
            );
        }
    }

    #[test]
    fn rejects_urls_that_name_no_repository() {
        for url in [
            "/srv/git/fork.git",
            "./fork.git",
            "file:///srv/git/fork.git",
            "https://github.com/example",
            "https://github.com/example/downstream/extra",
            "git@github.com:downstream.git",
        ] {
            assert!(parse_remote(url).is_err(), "{url}");
        }
    }
}
