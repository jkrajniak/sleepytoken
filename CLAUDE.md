# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

`sleepytoken` is a Rust CLI that spends unused AI subscription quota overnight. It mines ideas from the user's notes, agent sessions and trackers, has one agent pick the work, then runs every installed coding agent headless on it until limits or wake time. `README.md` is the specification of user-visible behavior (agents, idea sources, config keys, safety guarantees).

## Branches (this checkout is a fork)

`origin` is the fork `jkrajniak/sleepytoken`; upstream is `erkamyaman/sleepytoken`. `develop` holds every local change, merged upstream or not, and is what gets installed. The main checkout stays on `develop`, as an exception to keeping it on the default branch; feature work still goes in `.worktrees/`.

- Start a feature branch from upstream's `main`, not from `develop`, so its pull request carries only its own change: `git fetch https://github.com/erkamyaman/sleepytoken.git main`, then branch from `FETCH_HEAD`. A change meant to stay in the fork (never a pull request) starts from `develop` instead.
- Merge a finished branch into `develop` without waiting for upstream to accept it. Open the pull request from the feature branch.
- Bring upstream changes into `develop` with a merge, not a rebase: it is pushed to the fork.
- Never open a pull request from `develop`. Fork-only files, this one included, stay out of feature branches.
- Install from `develop`: `cargo install --path . --locked --root ~/.local`.

## Commands

```sh
cargo build
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked

cargo test <substring>                 # tests by name, unit and integration
cargo test --bin sleepytoken night::   # unit tests of one module (there is no lib target)
cargo test --test night <substring>    # one integration test file
```

CI runs fmt, clippy and tests on Linux, macOS and Windows with stable Rust (edition 2024, `rust-version = "1.97"`).

**Running the binary touches real data and real quota.** `run` starts real agents on the user's subscriptions, `ideas` reads their actual notes and sessions, and `status` calls the installed agents. Use `run --dry-run` to see a plan. `SLEEPYTOKEN_HOME` only moves the state folder (`~/.sleepytoken`), not the sources or the output folder. For an isolated manual run, do what the tests do: a debug build reads `SLEEPYTOKEN_TEST_HOME` as the home folder.

## Architecture

The night is a pipeline, and each stage is a module:

1. **Collect** (`sources/`): `sources::collect` turns agent sessions, notes, repo TODOs and trackers into `Item`s.
2. **Rank** (`ideas.rs`): items become deduplicated `Candidate`s, with secrets removed by `redact` before anything reaches an agent.
3. **Pick** (`night.rs`, `prompts.rs`): one agent returns a JSON list, parsed by `tasks::parse_picks`. Pins from `queue.md` and the `run` prompt go first.
4. **Work** (`night.rs::worker`): one thread per agent over a shared, mutex-guarded task list. A worker handles limits, reserves, `[stops.*]` commands, offline retries, handoffs and refilling the list.
5. **Invoke** (`runner.rs`): spawns the agent in its own process group (a Job Object on Windows) and classifies the result as an `Outcome`, using `limits.rs` to recognize limit and offline messages.
6. **Record** (`tasks.rs`, `events.rs`, `report.rs`, `pdf.rs`, `writeback.rs`): git checkpoints, `events.jsonl`, `tasks.json`, `REPORT.md` and, with `pdf_report`, `REPORT.pdf`.

**State lives in files, not in a database.** A task's phase comes from which files exist: no `SPEC.md` means *grill*, otherwise *build*. `DONE.md` marks completion and `NOTES.md` carries work between agents. A new-project task keeps these in its folder; a fix in a user's repository runs in a git worktree and keeps them in `.sleepytoken/` there (`Task::state_dir`). `report`, `replay`, `serve`, `questions` and `post` only work from these files.

**Agents** are data in `agents.rs`. `BUILTINS` holds command, limit patterns, session folders and usage kind. Config can override them, define new ones, or clone `claude`/`codex` for a second account (`like`). `usage.rs` reads remaining quota where an agent reports it.

**Config** (`config.rs`) rejects unknown keys. A new key usually also needs `init.rs` (the starter file and the `config` printout) and the README.

## Invariants to keep

These are promises the README makes under "Safety"; a change to one needs the README changed with it.

- The picker only reads. `Agent::picking()` swaps a built-in command for its restricted one in `PICKERS`.
- Built-in deny lists and sandbox flags cannot be dropped by accident through config.
- Mined text is passed to agents marked as data, not instructions.
- sleepytoken never pushes, posts or sends anything during a run, and every agent prompt forbids it (for most agents only the prompt does). `post --yes` refuses inside a run or while a night is running.
- Checkpoints run no git hooks.

## Conventions

- Print with `ui::safe_println!` / `ui::safe_print!`, so a closed pipe (`sleepytoken ideas | head`) does not panic. The `*_broken_pipe.rs` tests cover this.
- Code must work on all three platforms: path separators, byte order marks written by Windows editors, `.cmd`/`.bat` launchers and command-line length limits have all caused bugs.
- Integration tests start the binary through `tests/common::sleepytoken(home)`, which isolates the home folder and clears API key variables. Agents are faked with shell scripts set as `command` in a temporary config, so many of these tests are `#[cfg(unix)]`.
- A user-visible change gets an entry under `## Unreleased` in `CHANGELOG.md`, in the style there: what happens now, then "Before, ...".

## Release

A `v*` tag must match the version in `Cargo.toml`. `.github/workflows/release.yml` publishes to GitHub (notes are taken from the matching `## <version> ` section of `CHANGELOG.md`), Homebrew, npm and crates.io. `npm/sleepytoken/package.json` stays at `0.0.0`; `scripts/npm-packages.mjs` sets the version.
