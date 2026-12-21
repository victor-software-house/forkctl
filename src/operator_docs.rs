//! Committed operator documents rendered from Clap and consumer-owned prose.

use std::path::Path;
use std::{env, fs};

use askama::Template;
use ctl_core::catalog::CommandCatalog;

use crate::cli::Cli;

const SKILL: &str = "skills/forkctl/SKILL.md";
const INSTRUCTIONS: &str = "src/instructions.md";

#[derive(Template)]
#[template(path = "SKILL.md.jinja", escape = "none")]
struct SkillTemplate {
    catalog: CommandCatalog,
    version: &'static str,
}

#[derive(Template)]
#[template(path = "instructions.md.jinja", escape = "none")]
struct InstructionsTemplate {
    catalog: CommandCatalog,
}

fn crate_file(relative: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

fn assert_committed(relative: &str, template: &impl Template) {
    let mut rendered = template
        .render()
        .unwrap_or_else(|error| panic!("render {relative}: {error}"));
    // Askama drops the final newline of a template.
    rendered.push('\n');
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    if env::var_os("UPDATE_OPERATOR_DOCS").is_some() {
        fs::write(&path, &rendered)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }
    assert_eq!(rendered, crate_file(relative));
}

fn catalog() -> CommandCatalog {
    CommandCatalog::for_cli::<Cli>("fork")
}

#[test]
fn skill_is_the_committed_surface_render() {
    assert_committed(
        SKILL,
        &SkillTemplate {
            catalog: catalog(),
            version: env!("CARGO_PKG_VERSION"),
        },
    );
}

#[test]
fn instructions_are_the_committed_surface_render() {
    assert_committed(INSTRUCTIONS, &InstructionsTemplate { catalog: catalog() });
}
