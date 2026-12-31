mod common;

#[cfg(any(unix, debug_assertions))]
#[test]
fn version_starts_with_the_package_version() {
    let home = tempfile::tempdir().unwrap();
    let out = common::sleepytoken(home.path())
        .arg("--version")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let plain = format!("sleepytoken {}", env!("CARGO_PKG_VERSION"));
    // A git checkout adds ` (branch commit)`; a downloaded package adds nothing.
    let rest = text.trim_end().strip_prefix(&plain).expect(&text);
    assert!(
        rest.is_empty() || (rest.starts_with(" (") && rest.ends_with(')')),
        "{text}"
    );
}
