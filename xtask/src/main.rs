//! Keeps the tool pins in tracked files equal to mise.toml,
//! rust-toolchain.toml, mise.dev.toml, and mise.test.toml.
// Production code reports failures as errors; tests may still panic.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
};

const MIN_MISE_MARKER: &str = r#"min_version = ""#;
const RUST_TOOL_MARKER: &str = r#"rust = { version = ""#;
const CHANNEL_MARKER: &str = r#"channel = ""#;
const NIGHTLY_ENTRY_MARKER: &str = r#"{ version = "nightly-"#;
const STGIT_TOOL_MARKER: &str = r#""cargo:stgit" = { version = ""#;
const NEXTEST_TOOL_MARKER: &str = r#""github:nextest-rs/nextest" = ""#;
const LEFTHOOK_TOOL_MARKER: &str = r#"lefthook = ""#;
const USAGE_TOOL_MARKER: &str = r#"usage = ""#;
const GH_TOOL_MARKER: &str = r#"gh = ""#;
const AST_GREP_TOOL_MARKER: &str = r#"ast-grep = ""#;
const RUST_VERSION_MARKER: &str = r#"rust-version = ""#;

struct ToolVersions {
    minimum_mise: String,
    rust: String,
    nightly: String,
    stgit: String,
    nextest: String,
    lefthook: String,
    usage: String,
    gh: String,
    ast_grep: String,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum SyncMode {
    Check,
    Write,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("version-sync: {error}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mode = match env::args().nth(1).as_deref() {
        Some("--check") => SyncMode::Check,
        None => SyncMode::Write,
        Some(argument) => return Err(format!("unknown argument: {argument}")),
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| "xtask manifest has no parent".to_owned())?
        .to_owned();
    let tool_versions = read_tool_versions(&root)?;

    sync_file(&root.join("Cargo.toml"), mode, |contents| {
        replace_pins(contents, RUST_VERSION_MARKER, &tool_versions.rust, 1)
    })?;
    sync_file(&root.join("tasks/fork/fork"), mode, |contents| {
        let contents = replace_pins(contents, RUST_TOOL_MARKER, &tool_versions.rust, 1)?;
        replace_pins(&contents, STGIT_TOOL_MARKER, &tool_versions.stgit, 1)
    })?;
    for path in [
        root.join("tasks/fork/hooks/install"),
        root.join("tasks/fork/hooks/validate"),
    ] {
        sync_file(&path, mode, |contents| {
            replace_pins(contents, LEFTHOOK_TOOL_MARKER, &tool_versions.lefthook, 1)
        })?;
    }
    // format:fix must format on the same nightly as the catalog's format check.
    let tasks = read(&root.join("mise-tasks/forkctl.toml"))?;
    if !tasks.contains(&format!("cargo +nightly-{} fmt", tool_versions.nightly)) {
        return Err(format!(
            "mise-tasks/forkctl.toml format:fix does not use mise.toml's nightly-{}",
            tool_versions.nightly
        ));
    }
    sync_file(&root.join("examples/mise.toml"), mode, |contents| {
        replace_pins(contents, MIN_MISE_MARKER, &tool_versions.minimum_mise, 1)
    })?;
    sync_file(&root.join("README.md"), mode, |contents| {
        replace_pins(contents, MIN_MISE_MARKER, &tool_versions.minimum_mise, 1)
    })?;
    check_lock(
        &root.join("mise.lock"),
        &[
            ("ast-grep", tool_versions.ast_grep.as_str()),
            ("github:nextest-rs/nextest", tool_versions.nextest.as_str()),
            ("gh", tool_versions.gh.as_str()),
            ("usage", tool_versions.usage.as_str()),
            ("lefthook", tool_versions.lefthook.as_str()),
        ],
    )?;
    check_lock(
        &root.join("mise.dev.lock"),
        &[("lefthook", tool_versions.lefthook.as_str())],
    )?;
    check_lock(
        &root.join("mise.test.lock"),
        &[("cargo:stgit", tool_versions.stgit.as_str())],
    )?;
    Ok(())
}

fn read_tool_versions(root: &Path) -> Result<ToolVersions, String> {
    let contents = read(&root.join("mise.toml"))?;
    // The stable pin; mise.toml also pins the formatting nightly, and
    // check:toolchain keeps mise.toml and rust-toolchain.toml equal.
    let toolchain = read(&root.join("rust-toolchain.toml"))?;
    let dev = read(&root.join("mise.dev.toml"))?;
    let test = read(&root.join("mise.test.toml"))?;
    // mise.toml pins lefthook for the hook test and mise.dev.toml for the
    // hooks; they must agree.
    let dev_lefthook = read_pin(&dev, LEFTHOOK_TOOL_MARKER)?;
    let lefthook = read_pin(&contents, LEFTHOOK_TOOL_MARKER)?;
    if dev_lefthook != lefthook {
        return Err(format!(
            "mise.toml pins lefthook {lefthook} but mise.dev.toml pins {dev_lefthook}"
        ));
    }
    Ok(ToolVersions {
        minimum_mise: read_pin(&contents, MIN_MISE_MARKER)?,
        rust: read_pin(&toolchain, CHANNEL_MARKER)?,
        nightly: read_pin(&contents, NIGHTLY_ENTRY_MARKER)?,
        stgit: read_pin(&test, STGIT_TOOL_MARKER)?,
        nextest: read_pin(&contents, NEXTEST_TOOL_MARKER)?,
        lefthook,
        usage: read_pin(&contents, USAGE_TOOL_MARKER)?,
        gh: read_pin(&contents, GH_TOOL_MARKER)?,
        ast_grep: read_pin(&contents, AST_GREP_TOOL_MARKER)?,
    })
}

fn read_pin(contents: &str, marker: &str) -> Result<String, String> {
    let matches = contents
        .lines()
        .filter_map(|line| {
            let (_, after) = line.split_once(marker)?;
            let (value, _) = after.split_once('"')?;
            Some(value.to_owned())
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [value] if !value.is_empty() => Ok(value.clone()),
        _ => Err(format!(
            "marker {marker:?} yielded {} values, expected exactly one",
            matches.len()
        )),
    }
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))
}

fn check_lock(path: &Path, tools: &[(&str, &str)]) -> Result<(), String> {
    let contents = read(path)?;
    for &(tool, expected) in tools {
        let section = if tool.contains(':') {
            format!(r#"[[tools."{tool}"]]"#)
        } else {
            format!("[[tools.{tool}]]")
        };
        let (_, remaining) = contents
            .split_once(&section)
            .ok_or_else(|| format!("{} is missing {section}", path.display()))?;
        let body = remaining
            .lines()
            .take_while(|line| !line.starts_with("[[tools."))
            .collect::<Vec<_>>()
            .join("\n");
        let actual = read_pin(&body, r#"version = ""#)?;
        if actual != expected {
            return Err(format!(
                "{} locks {tool} at {actual}, expected {expected}; run `mise lock`",
                path.display()
            ));
        }
    }
    Ok(())
}

fn sync_file(
    path: &Path,
    mode: SyncMode,
    transform: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    let original =
        fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let updated = transform(&original)?;
    if updated == original {
        return Ok(());
    }
    match mode {
        SyncMode::Check => Err(format!(
            "{} does not match mise.toml; run `mise run version:sync`",
            path.display()
        )),
        SyncMode::Write => {
            fs::write(path, updated).map_err(|error| format!("write {}: {error}", path.display()))
        }
    }
}

fn replace_pins(
    contents: &str,
    marker: &str,
    version: &str,
    expected_count: usize,
) -> Result<String, String> {
    let mut count = 0;
    let mut output = String::with_capacity(contents.len());
    for line in contents.split_inclusive('\n') {
        if let Some((prefix, after_marker)) = line.split_once(marker) {
            let (_, suffix) = after_marker
                .split_once('"')
                .ok_or_else(|| format!("unterminated version after marker: {marker}"))?;
            output.push_str(prefix);
            output.push_str(marker);
            output.push_str(version);
            output.push('"');
            output.push_str(suffix);
            count += 1;
        } else {
            output.push_str(line);
        }
    }
    if count != expected_count {
        return Err(format!(
            "marker {marker:?} occurred {count} times, expected {expected_count}"
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
