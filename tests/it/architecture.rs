//! Module boundaries: command and domain modules neither render nor print.

use std::fs;
use std::path::Path;

use rstest::rstest;

use crate::common::repo_file;

#[rstest]
#[case::anstream("anstream =")]
#[case::anstyle("anstyle =")]
#[case::comfy_table("comfy-table =")]
fn forkctl_does_not_depend_directly_on_rendering_crates(#[case] dependency: &str) {
    let manifest = fs::read_to_string(repo_file("Cargo.toml")).unwrap();
    assert!(
        !manifest.lines().any(|line| line.starts_with(dependency)),
        "forkctl directly depends on {dependency}"
    );
}

#[test]
fn command_and_domain_modules_do_not_render_or_print() {
    let root = repo_file("src");
    let mut violations = Vec::new();
    visit(&root, &mut |path| {
        if matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("main.rs" | "cli.rs")
        ) {
            return;
        }
        let source = fs::read_to_string(path).unwrap();
        for forbidden in [
            "println!(",
            "eprintln!(",
            "print!(",
            "eprint!(",
            "anstream::",
            "comfy_table::",
            "std::io::stdout",
            "std::io::stderr",
        ] {
            if source.contains(forbidden) {
                violations.push(format!("{} contains {forbidden}", path.display()));
            }
        }
    });
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

fn visit(directory: &Path, inspect: &mut impl FnMut(&Path)) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            visit(&path, inspect);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
            inspect(&path);
        }
    }
}
