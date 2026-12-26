//! Native GitHub REST (`2026-03-10`) and Smart HTTP push helpers backed by
//! `ctl-core`'s `ctl-git` and `ctl-forge` crates.

use std::env;
use std::path::Path;
use std::result::Result as StdResult;

use ctl_core::cache::{Cache, CachePolicy, Clock, Lifetime};
use ctl_core::forge::github::{
    CreatePullRequest, GitHubClient, GitHubConfig, GitHubError, PullRequestDraft, PullRequestHead,
    PullRequestSummary, UpdatePullRequest, git_http_credentials,
};
use ctl_core::forge::hosts::is_loopback_http_url;
use ctl_core::forge::{
    AllowedHosts, AuthError, BlockingRunner, Token, TokenResolver, run_token_command,
};
use ctl_core::git::gix::ObjectId;
use ctl_core::git::{
    AllowedHosts as GitAllowedHosts, HttpAuth, Lease, PushError, PushRequest, RemoteRepo,
    discover as discover_git_repo, normalize_host, parse_remote, push_ref, redact_userinfo,
};
use ctl_core::text::StrExt;

use crate::error::{AppError, AppResult as Result, DomainError};

/// Environment variable overriding the cache lifetime for tokens resolved
/// through `FORKCTL_GITHUB_TOKEN_CMD` (defaults to 5 minutes; accepts `off`,
/// `process`, or durations such as `30s`, `5m`, `1h`).
pub(crate) const GITHUB_TOKEN_CMD_TTL_ENV: &str = "FORKCTL_GITHUB_TOKEN_CMD_TTL";

/// Process-scoped cache for `FORKCTL_GITHUB_TOKEN_CMD` output keyed by the
/// command string with a bounded 5-minute default TTL (overridable via
/// [`GITHUB_TOKEN_CMD_TTL_ENV`]).
static TOKEN_CMD_CACHE: Cache<String, Token> = Cache::new(CachePolicy::new());

/// Per-command GitHub configuration passed from CLI flags or `FORKCTL_*` env.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GitHubOptions<'a> {
    pub token_cmd: Option<&'a str>,
    pub host: Option<&'a str>,
}

/// Parses `url` as a GitHub remote on `github.com` or `allowed_host`.
///
/// Returns `None` for local paths, non-GitHub URLs, or unlisted hosts (used by
/// bootstrap `init` to fall back to `git push` without resolving any token).
pub(crate) fn parse_allowed_remote(url: &str, allowed_host: Option<&str>) -> Option<RemoteRepo> {
    let parsed = parse_remote(url).ok()?;
    let hosts = base_allowed_hosts(allowed_host);
    hosts.validate_host(&parsed.host).ok()?;
    Some(parsed)
}

/// Parses `url` as a GitHub remote and requires its host to be `github.com` or
/// `allowed_host`, failing with `invalid_request` (and a redacted URL, no port
/// or credentials) before any token lookup.
pub(crate) fn require_allowed_remote(
    remote: &str,
    url: &str,
    allowed_host: Option<&str>,
    context: &str,
) -> Result<RemoteRepo> {
    let redacted = redact_userinfo(url);
    let Ok(parsed) = parse_remote(url) else {
        return Err(DomainError::invalid_request(format!(
            "downstream remote {remote} URL {redacted} names no GitHub repository; {context}"
        ))
        .into());
    };
    let hosts = base_allowed_hosts(allowed_host);
    if hosts.validate_host(&parsed.host).is_err() {
        return Err(DomainError::invalid_request(format!(
            "downstream remote {remote} host {} is outside allowed GitHub hosts (pass --github-host or set FORKCTL_GITHUB_HOST to allow a GitHub Enterprise host); {context}",
            parsed.host
        ))
        .into());
    }
    Ok(parsed)
}

/// Builds a redirect-free GitHub REST client for `repo`, validating the host
/// and effective API base URL before resolving credentials.
pub(crate) fn build_client(repo: &RemoteRepo, options: GitHubOptions<'_>) -> Result<GitHubClient> {
    let mut allowed_hosts = base_allowed_hosts(options.host);
    // Validate target host before reading or applying any API override or
    // token.
    let validated_host = allowed_hosts
        .validate_host(&repo.host)
        .map_err(|err| DomainError::invalid_request(err.to_string()))?;

    let raw_env_api = env::var("GITHUB_API_URL").ok();
    let effective_env_api = resolve_env_api_url(&validated_host, raw_env_api.as_deref());
    if let Some(api_url) = effective_env_api.as_deref() {
        if is_loopback_http_url(api_url) {
            allowed_hosts = allowed_hosts.with_url(api_url);
        }
        allowed_hosts
            .validate_url(api_url)
            .map_err(|err| DomainError::invalid_request(err.to_string()))?;
    }

    let token = resolve_token_with_cache(
        &validated_host,
        env::var("GITHUB_TOKEN").ok().as_deref(),
        env::var("GH_TOKEN").ok().as_deref(),
        options.token_cmd,
        env::var(GITHUB_TOKEN_CMD_TTL_ENV).ok().as_deref(),
        &TOKEN_CMD_CACHE,
        run_token_command,
    )?;

    let config = GitHubConfig::builder()
        .host(repo.host.clone())
        .allowed_hosts(allowed_hosts)
        .token_resolver(TokenResolver::fixed(token.expose()))
        .user_agent(format!("forkctl/{}", env!("CARGO_PKG_VERSION")))
        .build();

    GitHubClient::new_with_env_api_url(&config, effective_env_api.as_deref())
        .map_err(map_github_error)
}

fn resolve_env_api_url(validated_host: &str, env_api_url: Option<&str>) -> Option<String> {
    let url = env_api_url.and_then(StrExt::non_blank)?;
    if is_loopback_http_url(url) {
        return Some(url.to_owned());
    }
    let host = extract_url_host(url)?;
    let matches_target =
        host == validated_host || (validated_host == "github.com" && host == "api.github.com");
    matches_target.then(|| url.to_owned())
}

fn resolve_token_with_cache<C: Clock, F>(
    host: &str,
    github_token: Option<&str>,
    gh_token: Option<&str>,
    token_cmd: Option<&str>,
    ttl_override: Option<&str>,
    cache: &Cache<String, Token, C>,
    exec_command: F,
) -> Result<Token>
where
    F: FnOnce(&str) -> StdResult<Token, AuthError>,
{
    let resolver = TokenResolver::builder()
        .env_vars(vec!["GITHUB_TOKEN".to_owned(), "GH_TOKEN".to_owned()])
        .maybe_command(token_cmd.and_then(StrExt::non_blank).map(str::to_owned))
        .token_url_host(host.to_owned())
        .token_url_scopes(vec!["repo".to_owned(), "workflow".to_owned()])
        .token_url_description("forkctl".to_owned())
        .build();

    match (
        resolver.resolve_env_with(|key| match key {
            "GITHUB_TOKEN" => github_token.map(str::to_owned),
            "GH_TOKEN" => gh_token.map(str::to_owned),
            _ => None,
        }),
        resolver.command(),
    ) {
        (Some(token), _) => Ok(token),
        (None, Some(command)) => {
            let policy = token_cmd_policy(ttl_override)?;
            cache.get_or_try_insert_with_policy(command.to_owned(), policy, || {
                exec_command(command).map_err(|err| {
                    AppError::from(DomainError::github_auth_missing(err.to_string()))
                })
            })
        }
        (None, None) => {
            Err(DomainError::github_auth_missing(resolver.missing_token_error().to_string()).into())
        }
    }
}

fn token_cmd_policy(raw_ttl: Option<&str>) -> Result<CachePolicy> {
    match raw_ttl.and_then(StrExt::non_blank) {
        Some(raw) => {
            let lifetime = Lifetime::parse(raw).map_err(|err| {
                DomainError::invalid_request(format!(
                    "invalid {GITHUB_TOKEN_CMD_TTL_ENV} `{raw}`: {err}"
                ))
            })?;
            Ok(CachePolicy::new().with_lifetime(lifetime))
        }
        None => Ok(CachePolicy::new()),
    }
}

/// Parameters for pushing one Git object to a remote ref over Smart HTTP.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SmartHttpPush<'a> {
    pub(crate) repo_dir: &'a Path,
    pub(crate) remote_name: &'a str,
    pub(crate) target: &'a RemoteRepo,
    pub(crate) ref_name: &'a str,
    pub(crate) new_oid_hex: &'a str,
    pub(crate) lease: Lease,
    pub(crate) options: GitHubOptions<'a>,
}

/// Parameters for opening or updating a proposal pull request.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProposalPrSpec<'a> {
    pub(crate) target: &'a RemoteRepo,
    pub(crate) existing: Option<&'a PullRequestSummary>,
    pub(crate) head_branch: &'a str,
    pub(crate) base_branch: &'a str,
    pub(crate) title: &'a str,
    pub(crate) body: &'a str,
}

/// Ensures `refs/heads/<branch>` exists on GitHub at `base_sha` using REST
/// `POST /git/refs` when the base commit already exists remotely, or Smart
/// HTTP `git-receive-pack` with `Lease::ExpectAbsent` otherwise.
pub(crate) fn create_branch_on_github(
    runner: &BlockingRunner,
    client: &GitHubClient,
    push: SmartHttpPush<'_>,
) -> Result<()> {
    let exists = runner
        .block_on(client.commit_exists(&push.target.owner, &push.target.name, push.new_oid_hex))
        .map_err(map_github_error)?;
    if exists {
        runner
            .block_on(client.create_ref(
                &push.target.owner,
                &push.target.name,
                push.ref_name,
                push.new_oid_hex,
            ))
            .map_err(map_github_error)?;
        return Ok(());
    }
    push_ref_smart_http(push, client.token())
}

/// Sets the GitHub repository's `default_branch` to `target_branch` whenever
/// it currently differs.
pub(crate) fn ensure_default_branch(
    runner: &BlockingRunner,
    client: &GitHubClient,
    target: &RemoteRepo,
    target_branch: &str,
) -> Result<()> {
    let current = runner
        .block_on(client.get_default_branch(&target.owner, &target.name))
        .map_err(map_github_error)?;
    if current.as_deref() == Some(target_branch) {
        return Ok(());
    }
    runner
        .block_on(client.set_default_branch(&target.owner, &target.name, target_branch))
        .map_err(|error| {
            if error.is_forbidden() {
                let body = error.response_body().unwrap_or_default();
                DomainError::github_api_failed(format!(
                    "GitHub rejected setting default_branch to `{target_branch}` with HTTP 403 (requires `Administration: write` or classic `repo` scope; pass --no-set-default-branch or set FORKCTL_NO_SET_DEFAULT_BRANCH=1 to skip): {body}"
                ))
                .into()
            } else {
                map_github_error(error)
            }
        })
}

/// Finds an open same-repository pull request from `head_branch` targeting
/// `base_branch`.
pub(crate) fn find_open_pr(
    runner: &BlockingRunner,
    client: &GitHubClient,
    target: &RemoteRepo,
    head_branch: &str,
    base_branch: &str,
) -> Result<Option<PullRequestSummary>> {
    runner
        .block_on(client.find_open_pr(&target.owner, &target.name, head_branch, Some(base_branch)))
        .map_err(map_github_error)
}

/// Opens a new draft pull request or updates an existing open proposal pull
/// request in place, returning its web URL.
pub(crate) fn upsert_proposal_pr(
    runner: &BlockingRunner,
    client: &GitHubClient,
    spec: ProposalPrSpec<'_>,
) -> Result<String> {
    if let Some(open) = spec.existing {
        let updated = runner
            .block_on(
                client.update_pr(
                    &UpdatePullRequest::builder()
                        .owner(&spec.target.owner)
                        .repo(&spec.target.name)
                        .number(open.number)
                        .title(spec.title)
                        .body(spec.body)
                        .build(),
                ),
            )
            .map_err(map_github_error)?;
        return Ok(if updated.html_url.is_empty() {
            open.html_url.clone()
        } else {
            updated.html_url
        });
    }
    let created = runner
        .block_on(
            client.create_pr(
                &CreatePullRequest::builder()
                    .owner(&spec.target.owner)
                    .repo(&spec.target.name)
                    .title(spec.title)
                    .head(spec.head_branch)
                    .base(spec.base_branch)
                    .body(spec.body)
                    .draft(PullRequestDraft::Draft)
                    .build(),
            ),
        )
        .map_err(map_github_error)?;
    Ok(created.html_url)
}

/// Reads the head branch and commit SHA of pull request `number`.
pub(crate) fn get_pr_head(
    runner: &BlockingRunner,
    client: &GitHubClient,
    target: &RemoteRepo,
    number: u64,
) -> Result<PullRequestHead> {
    runner
        .block_on(client.get_pr_head(&target.owner, &target.name, number))
        .map_err(map_github_error)
}

/// Pushes `push.new_oid_hex` to `push.ref_name` over Smart HTTP v1
/// `git-receive-pack` using `ctl-git` and GitHub `x-access-token`
/// authentication.
pub(crate) fn push_ref_smart_http(push: SmartHttpPush<'_>, token: &Token) -> Result<()> {
    let repo = discover_git_repo(push.repo_dir)
        .map_err(|error| DomainError::github_api_failed(error.to_string()))?;
    let new_oid = ObjectId::from_hex(push.new_oid_hex.as_bytes()).map_err(|error| {
        DomainError::invalid_request(format!("invalid commit OID {}: {error}", push.new_oid_hex))
    })?;

    let (remote_url, allowed_hosts) = resolve_push_target(
        push.target,
        push.options.host,
        env::var("GITHUB_SERVER_URL").ok().as_deref(),
    );

    let (username, secret) = git_http_credentials(token);
    let auth = HttpAuth::basic(username, secret);
    let request = PushRequest::builder()
        .repo(&repo)
        .remote_url(&remote_url)
        .ref_name(push.ref_name)
        .new_oid(new_oid)
        .lease(push.lease)
        .auth(&auth)
        .allowed_hosts(&allowed_hosts)
        .user_agent(format!("forkctl/{}", env!("CARGO_PKG_VERSION")))
        .build();

    push_ref(&request).map(|_| ()).map_err(|error| match error {
        PushError::RemoteAdvanced {
            ref_name,
            expected,
            actual,
        } => DomainError::remote_advanced(
            push.remote_name.to_owned(),
            ref_name,
            expected.map_or_else(|| "absent".to_owned(), |oid| oid.to_string()),
            actual.map_or_else(|| "absent".to_owned(), |oid| oid.to_string()),
        )
        .into(),
        PushError::RemoteRejected { message }
            if message.contains("reference already exists")
                || message.contains("non-fast-forward")
                || message.contains("failed to lock") =>
        {
            let expected = match push.lease {
                Lease::ExpectAbsent => "absent".to_owned(),
                Lease::ExpectOid(oid) => oid.to_string(),
                Lease::Unconditional => "unconditional".to_owned(),
            };
            DomainError::remote_advanced(
                push.remote_name.to_owned(),
                push.ref_name.to_owned(),
                expected,
                message,
            )
            .into()
        }
        PushError::HostNotAllowed { host: _ }
        | PushError::InsecureScheme { url: _ }
        | PushError::InvalidUrl { url: _, reason: _ } => {
            DomainError::invalid_request(error.to_string()).into()
        }
        other @ (PushError::InvalidAuthHeader
        | PushError::HttpClient { source: _ }
        | PushError::Transport {
            phase: _,
            source: _,
        }
        | PushError::HttpStatus {
            phase: _,
            status: _,
            body: _,
        }
        | PushError::Protocol { message: _ }
        | PushError::Pack { message: _ }
        | PushError::RemoteRejected { message: _ }) => {
            DomainError::github_api_failed(other.to_string()).into()
        }
    })
}

/// Builds a single-threaded Tokio blocking runner for GitHub REST operations.
pub(crate) fn blocking_runner() -> Result<BlockingRunner> {
    BlockingRunner::new().map_err(|error| DomainError::github_api_failed(error.to_string()).into())
}

fn base_allowed_hosts(extra_host: Option<&str>) -> AllowedHosts {
    let mut hosts = AllowedHosts::github_default();
    if let Some(host) = extra_host.and_then(StrExt::non_blank) {
        hosts = hosts.with_extra(host);
    }
    hosts
}

fn map_github_error(error: GitHubError) -> AppError {
    match error {
        GitHubError::Host(err) => DomainError::invalid_request(err.to_string()).into(),
        GitHubError::Auth(err) => DomainError::github_auth_missing(err.to_string()).into(),
        other @ (GitHubError::Http(_)
        | GitHubError::Transport {
            operation: _,
            source: _,
        }
        | GitHubError::HttpStatus {
            operation: _,
            status: _,
            rate_limit_remaining: _,
            retry_after: _,
            body: _,
        }
        | GitHubError::GraphQl {
            operation: _,
            rate_limited: _,
            message: _,
        }
        | GitHubError::Decode {
            operation: _,
            message: _,
        }) => DomainError::github_api_failed(other.to_string()).into(),
    }
}

fn resolve_push_target(
    target: &RemoteRepo,
    extra_host: Option<&str>,
    server_url: Option<&str>,
) -> (String, GitAllowedHosts) {
    let mut allowed_hosts = GitAllowedHosts::new(["github.com"]);
    if let Some(host) = extra_host.and_then(StrExt::non_blank) {
        allowed_hosts = allowed_hosts.with_host(host);
    }

    let server = server_url
        .and_then(StrExt::non_blank)
        .map(|value| value.trim_end_matches('/'));
    let RemoteRepo { host, owner, name } = target;

    let remote_url = match server {
        Some(server) if is_loopback_http_url(server) => {
            allowed_hosts = allowed_hosts.with_url(server);
            format!("{server}/{owner}/{name}.git")
        }
        Some(server)
            if server.starts_with("https://")
                && extract_url_host(server).as_deref() == Some(host.as_str()) =>
        {
            format!("{server}/{owner}/{name}.git")
        }
        _ => target.https_url(),
    };

    (remote_url, allowed_hosts)
}

fn extract_url_host(raw: &str) -> Option<String> {
    let (_, rest) = raw.split_once("://")?;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = normalize_host(host_port);
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests;
