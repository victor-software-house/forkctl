use super::*;

#[test]
fn replaces_only_the_declared_value() {
    let source = "tool = \"old\"\n";
    assert_eq!(
        replace_pins(source, r#"tool = ""#, "0.0.2", 1).unwrap(),
        "tool = \"0.0.2\"\n"
    );
}

#[test]
fn rejects_missing_markers() {
    let error = replace_pins("other = \"x\"\n", r#"tool = ""#, "0.0.2", 1).unwrap_err();
    assert_eq!(error, r#"marker "tool = \"" occurred 0 times, expected 1"#);
}

#[test]
fn reads_exactly_one_declared_value() {
    assert_eq!(
        read_pin(
            "rust = { version = \"expected\", profile = \"minimal\" }\n",
            RUST_TOOL_MARKER,
        )
        .unwrap(),
        "expected"
    );
    assert_eq!(
        read_pin("", RUST_TOOL_MARKER).unwrap_err(),
        r#"marker "rust = { version = \"" yielded 0 values, expected exactly one"#
    );
    let first = "rust = { version = \"a\" }\n";
    let second = "rust = { version = \"b\" }\n";
    assert_eq!(
        read_pin(&format!("{first}{second}"), RUST_TOOL_MARKER).unwrap_err(),
        r#"marker "rust = { version = \"" yielded 2 values, expected exactly one"#
    );
}
