//! Sets `SLEEPYTOKEN_VERSION`, what `--version` prints: the package version, and the branch and
//! commit when the source is a git checkout of this project. Nothing here can fail a build.

use std::path::Path;
use std::process::Command;

/// What goes into the binary: a change to one of these can change what it does.
const INPUTS: [&str; 5] = ["src", "assets", "build.rs", "Cargo.toml", "Cargo.lock"];

fn main() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    // Naming any path replaces Cargo's own watch over the package, so the inputs are named too.
    for input in INPUTS {
        watch(input);
    }
    let full = match commit() {
        Some(commit) => format!("{version} ({commit})"),
        None => version,
    };
    println!("cargo:rustc-env=SLEEPYTOKEN_VERSION={full}");
}

/// Builds again when `path` changes. A missing path would build again every time.
fn watch(path: &str) {
    if Path::new(path).exists() {
        println!("cargo:rerun-if-changed={path}");
    }
}

/// `develop ae4551c`, `ae4551c-dirty`, or nothing without git or outside this project's own
/// checkout: a downloaded package can sit inside another repository.
fn commit() -> Option<String> {
    let top = git(&["rev-parse", "--show-toplevel"])?;
    let here = std::env::var_os("CARGO_MANIFEST_DIR")?;
    if std::fs::canonicalize(top).ok()? != std::fs::canonicalize(here).ok()? {
        return None;
    }
    let hash = git(&["rev-parse", "--short", "HEAD"])?;
    // Empty when no branch is checked out.
    let branch = git(&["symbolic-ref", "--short", "-q", "HEAD"]);

    // Asked of git, because a linked worktree keeps these elsewhere.
    let mut refs = vec!["HEAD".to_string(), "index".into(), "packed-refs".into()];
    refs.extend(branch.as_ref().map(|b| format!("refs/heads/{b}")));
    for name in refs {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            watch(&path);
        }
    }

    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(INPUTS);
    let dirty = if git(&status).is_some() { "-dirty" } else { "" };
    Some(match branch {
        Some(branch) => format!("{branch} {hash}{dirty}"),
        None => format!("{hash}{dirty}"),
    })
}

/// The output of a git command in the package folder, unless it failed or said nothing.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        // `status` would otherwise rewrite the index, which is watched.
        .arg("--no-optional-locks")
        .args(args)
        // Set inside a git hook, and they would point at whatever repository ran it.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let text = String::from_utf8(out.stdout).ok()?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}
