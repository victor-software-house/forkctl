//! Single integration test binary for `forkctl`.

mod api;
mod architecture;
mod cli;
mod common;
mod github_bootstrap;
mod invariants;
mod lifecycle_append;
mod lifecycle_checks;
mod lifecycle_hooks;
mod lifecycle_patches;
mod lifecycle_propose;
mod lifecycle_publish;
mod lifecycle_recovery;
#[cfg(unix)]
mod mise;
mod skill;
mod surface;
