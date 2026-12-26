use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ctl_core::cache::{Cache, CachePolicy, Clock};
use ctl_core::forge::{AuthError, Token};
use ctl_core::git::{PushError, RemoteRepo};
use insta::assert_snapshot;
use rstest::rstest;

use super::{resolve_env_api_url, resolve_push_target, resolve_token_with_cache};

#[derive(Clone)]
struct ManualClock(Arc<Mutex<Instant>>);

impl ManualClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn advance(&self, delta: Duration) {
        let mut guard = self.0.lock().expect("clock lock");
        *guard += delta;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.0.lock().expect("clock lock")
    }
}

#[rstest]
#[case::ghe_ignores_mismatched_github_com(
    "ghe.example.test",
    Some("ghe.example.test"),
    Some("https://github.com"),
    "https://ghe.example.test/o/r.git"
)]
#[case::ghe_honors_matching_host_with_port(
    "ghe.example.test",
    Some("ghe.example.test"),
    Some("https://ghe.example.test:8443/"),
    "https://ghe.example.test:8443/o/r.git"
)]
#[case::github_ignores_untrusted_https_override(
    "github.com",
    None,
    Some("https://evil.example.test"),
    "https://github.com/o/r.git"
)]
#[case::github_allows_loopback_http_override(
    "github.com",
    None,
    Some("http://127.0.0.1:43210/"),
    "http://127.0.0.1:43210/o/r.git"
)]
fn github_server_url_honors_only_loopback_or_matching_https_host(
    #[case] host: &str,
    #[case] extra_host: Option<&str>,
    #[case] server_url: Option<&str>,
    #[case] expected_url: &str,
) {
    let target = RemoteRepo {
        host: host.into(),
        owner: "o".into(),
        name: "r".into(),
    };
    let (url, allowed) = resolve_push_target(&target, extra_host, server_url);
    assert_eq!(url, expected_url);
    allowed
        .validate_url(&url)
        .expect("target URL must be allowed");
    if server_url == Some("https://evil.example.test") {
        assert!(matches!(
            allowed.validate_url("https://evil.example.test/o/r.git"),
            Err(PushError::HostNotAllowed { host }) if host == "evil.example.test"
        ));
    }
}

#[rstest]
#[case::default_ttl_reuses_then_expires(None, 299, 2, 2)]
#[case::short_ttl_override_expires_early(Some("10s"), 5, 6, 2)]
#[case::bypass_off_invokes_every_time(Some("off"), 0, 0, 3)]
#[case::process_lifetime_never_expires(Some("process"), 3600, 3600, 1)]
fn token_command_cache_respects_ttl_policy(
    #[case] ttl_override: Option<&str>,
    #[case] first_step_secs: u64,
    #[case] second_step_secs: u64,
    #[case] expected_calls: usize,
) {
    let clock = ManualClock::new();
    let cache = Cache::with_clock(CachePolicy::new(), clock.clone());
    let mut calls = 0usize;
    let mut next_token = |_: &str| -> Result<Token, AuthError> {
        calls += 1;
        Ok(Token::new(format!("ghp_call_{calls}")))
    };

    let first = resolve_token_with_cache(
        "github.com",
        None,
        None,
        Some("printf ghp_tok"),
        ttl_override,
        &cache,
        &mut next_token,
    )
    .expect("first token");
    assert_eq!(first.expose(), "ghp_call_1");

    clock.advance(Duration::from_secs(first_step_secs));
    let _ = resolve_token_with_cache(
        "github.com",
        None,
        None,
        Some("printf ghp_tok"),
        ttl_override,
        &cache,
        &mut next_token,
    )
    .expect("second token");

    clock.advance(Duration::from_secs(second_step_secs));
    let _ = resolve_token_with_cache(
        "github.com",
        None,
        None,
        Some("printf ghp_tok"),
        ttl_override,
        &cache,
        &mut next_token,
    )
    .expect("third token");

    assert_eq!(calls, expected_calls);
}

#[test]
fn env_token_bypasses_command_and_cache() {
    let cache = Cache::with_clock(CachePolicy::new(), ManualClock::new());
    let mut called = false;
    let token = resolve_token_with_cache(
        "github.com",
        Some("ghp_from_env"),
        None,
        Some("should-not-run"),
        None,
        &cache,
        |_| {
            called = true;
            Ok(Token::new("ghp_cmd"))
        },
    )
    .expect("env token");
    assert_eq!(token.expose(), "ghp_from_env");
    assert!(!called);
    assert!(cache.is_empty());
}

#[test]
fn malformed_ttl_override_fails_with_clear_error() {
    let cache = Cache::with_clock(CachePolicy::new(), ManualClock::new());
    let err = resolve_token_with_cache(
        "github.com",
        None,
        None,
        Some("printf ghp_tok"),
        Some("bogus"),
        &cache,
        |_| Ok(Token::new("ghp_cmd")),
    )
    .expect_err("malformed TTL must fail");
    assert_snapshot!(
        err.to_string(),
        @"invalid FORKCTL_GITHUB_TOKEN_CMD_TTL `bogus`: invalid cache lifetime `bogus`: expected `off`, `process`, or a duration such as `300`, `5m`, `30s`, `500ms`, or `1h`"
    );
}

#[rstest]
#[case::github_accepts_api_github_com(
    "github.com",
    Some("https://api.github.com"),
    Some("https://api.github.com")
)]
#[case::github_drops_ghe_api_override("github.com", Some("https://ghe.example.test/api/v3"), None)]
#[case::ghe_accepts_matching_host(
    "ghe.example.test",
    Some("https://ghe.example.test/api/v3"),
    Some("https://ghe.example.test/api/v3")
)]
#[case::ghe_drops_github_com_api("ghe.example.test", Some("https://api.github.com"), None)]
#[case::loopback_is_always_accepted(
    "github.com",
    Some("http://127.0.0.1:43210"),
    Some("http://127.0.0.1:43210")
)]
fn github_api_url_matches_target_host_or_loopback(
    #[case] validated_host: &str,
    #[case] env_api_url: Option<&str>,
    #[case] expected: Option<&str>,
) {
    assert_eq!(
        resolve_env_api_url(validated_host, env_api_url).as_deref(),
        expected
    );
}
