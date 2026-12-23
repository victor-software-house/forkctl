//! Skill stub, live guide, topics, and `describe` contract outside a git repo.

use std::env;
use std::process::Command;

fn forkctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_forkctl"));
    for (name, _) in env::vars_os() {
        if name.to_str().is_some_and(|key| key.starts_with("FORKCTL_")) {
            command.env_remove(name);
        }
    }
    command.env("FORKCTL_NO_UPDATE_CHECK", "1");
    command
}

#[test]
fn skill_stub_topics_and_describe_work_outside_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let stub = forkctl()
        .args(["skill", "--stub"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        stub.status.success(),
        "{}",
        String::from_utf8_lossy(&stub.stderr)
    );
    assert_eq!(stub.stderr, b"");
    let stub_text = String::from_utf8(stub.stdout).unwrap();
    let frontmatter: Vec<&str> = stub_text
        .lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .collect();
    assert_eq!(stub_text.lines().next(), Some("---"), "{stub_text}");
    assert_eq!(
        frontmatter.first().copied(),
        Some("name: forkctl"),
        "{stub_text}"
    );
    assert!(
        frontmatter
            .iter()
            .all(|line| !line.starts_with("version:") && !line.starts_with("stub-version:")),
        "stub frontmatter must omit version keys: {stub_text}"
    );

    let tier2 = forkctl()
        .arg("skill")
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        tier2.status.success(),
        "{}",
        String::from_utf8_lossy(&tier2.stderr)
    );
    let tier2_text = String::from_utf8(tier2.stdout).unwrap();
    assert_eq!(tier2_text.lines().next(), Some("# forkctl"), "{tier2_text}");

    let topic = forkctl()
        .args(["skill", "patches"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        topic.status.success(),
        "{}",
        String::from_utf8_lossy(&topic.stderr)
    );
    let topic_text = String::from_utf8(topic.stdout).unwrap();
    assert_eq!(
        topic_text.lines().next(),
        Some("# forkctl skill: patches"),
        "{topic_text}"
    );

    let describe = forkctl()
        .args(["describe", "--json"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        describe.status.success(),
        "{}",
        String::from_utf8_lossy(&describe.stderr)
    );
    let schema: serde_json::Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(schema["name"], "forkctl");
}
