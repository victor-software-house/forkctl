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
    use rstest::rstest;

    #[rstest]
    #[case::https("https://ghe.example.com:8443/example/downstream.git")]
    #[case::http("http://ghe.example.com:8080/example/downstream")]
    #[case::ssh("ssh://git@ghe.example.com:2222/example/downstream.git")]
    fn strips_ports_for_every_scheme(#[case] url: &str) {
        let repo = parse_remote(url).expect(url);
        assert_eq!(
            format!("{}/{}/{}", repo.host, repo.owner, repo.name),
            "ghe.example.com/example/downstream",
            "{url}"
        );
    }

    #[rstest]
    #[case::user_and_token(
        "https://user:token@gitlab.example.com/group/sub/repo.git",
        "https://gitlab.example.com/group/sub/repo.git"
    )]
    #[case::token_only("https://token@example.com", "https://example.com")]
    #[case::slash_in_password(
        "https://user:ab/cd@host.example.com/group/sub/repo.git",
        "https://host.example.com/group/sub/repo.git"
    )]
    #[case::https_plain(
        "https://github.com/example/downstream.git",
        "https://github.com/example/downstream.git"
    )]
    #[case::scp_ssh(
        "git@github.com:example/downstream.git",
        "git@github.com:example/downstream.git"
    )]
    #[case::local_path("/srv/git/fork.git", "/srv/git/fork.git")]
    fn redacts_user_information_only(#[case] input: &str, #[case] expected: &str) {
        assert_eq!(redact_userinfo(input), expected);
    }

    #[rstest]
    #[case::https_git("https://github.com/example/downstream.git")]
    #[case::https_token("https://token@github.com/example/downstream")]
    #[case::ssh_git("ssh://git@github.com/example/downstream.git")]
    #[case::ssh_port("ssh://git@github.com:22/example/downstream")]
    #[case::scp_git("git@github.com:example/downstream.git")]
    #[case::scp_trailing_slash("github.com:example/downstream/")]
    fn parses_github_remote_forms(#[case] url: &str) {
        let repo = parse_remote(url).expect(url);
        assert_eq!(
            format!("{}/{}/{}", repo.host, repo.owner, repo.name),
            "github.com/example/downstream",
            "{url}"
        );
    }

    #[rstest]
    #[case::absolute_path("/srv/git/fork.git")]
    #[case::relative_path("./fork.git")]
    #[case::file_url("file:///srv/git/fork.git")]
    #[case::missing_repo("https://github.com/example")]
    #[case::extra_segment("https://github.com/example/downstream/extra")]
    #[case::scp_missing_owner("git@github.com:downstream.git")]
    fn rejects_urls_that_name_no_repository(#[case] url: &str) {
        let error = parse_remote(url).unwrap_err();
        assert!(!error.to_string().is_empty(), "{url}");
    }
}
