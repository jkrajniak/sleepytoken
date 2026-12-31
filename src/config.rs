use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::util;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub wake: Option<String>,
    pub out: Option<String>,
    pub days: Option<u32>,
    pub max_tasks: Option<usize>,
    pub first_pick: Option<usize>,
    pub picker: Option<String>,
    pub run_minutes: Option<u64>,
    pub retry_minutes: Option<u64>,
    pub save_at_percent: Option<f64>,
    pub notify_url: Option<String>,
    /// Also write the morning report as `REPORT.pdf`. Off unless asked for.
    pub pdf_report: bool,
    pub sources: Sources,
    pub stops: BTreeMap<String, StopCondition>,
    pub agents: BTreeMap<String, AgentOverride>,
    pub handoff: Handoff,
    pub templates: BTreeMap<String, Template>,
}

/// A saved first task for a night, run with `run --template <name>`.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Template {
    /// The task's text. Exactly one of `prompt` and `file` is set.
    pub prompt: Option<String>,
    /// A file holding the text. A relative path starts at the config file's folder.
    pub file: Option<String>,
    /// `build` or `research`. Without it the text decides, as for a prompt.
    pub kind: Option<String>,
    /// The task's title. Without it, the template's name.
    pub title: Option<String>,
}

/// A template with its text read and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub text: String,
    pub title: String,
    pub kind: Option<String>,
}

/// The config file that is read: the one given, or `config.toml` in the state folder.
pub fn file_path(explicit: Option<&Path>) -> PathBuf {
    match explicit {
        Some(p) => p.to_path_buf(),
        None => util::state_dir().join("config.toml"),
    }
}

/// What an unattended run may leave for the user to finish, off unless asked for:
/// a drafted issue comment, and a question it would not decide alone.
#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Handoff {
    /// The agent may write `ISSUE_COMMENT.md`: the comment it would post on the task's issue.
    /// It is only ever a draft; `sleepytoken post` is what posts it, and it does not run at night.
    pub drafts: bool,
    /// The agent may write `QUESTIONS.md`: a decision it will not make alone. A question marked
    /// blocking stops its task until the user answers it.
    pub questions: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StopCondition {
    pub command: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    pub only: Option<Vec<String>>,
    pub skip: Vec<String>,
    pub markdown: Vec<String>,
    pub org: Vec<String>,
    pub exclude: Vec<String>,
    /// GitHub issues never to pick, as `owner/repo#12` or the issue's URL.
    pub skip_issues: Vec<String>,
    pub repos: Vec<String>,
    /// Ticks the `- [ ]` a finished idea came from in its Markdown note. Off, no note is written.
    pub tick_done: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentOverride {
    pub enabled: Option<bool>,
    /// `false` keeps the agent out of the night, neither picking nor working. Its sessions are
    /// still read for ideas.
    pub work: Option<bool>,
    pub command: Option<Vec<String>>,
    pub limit_patterns: Option<Vec<String>>,
    pub sessions: Option<Vec<String>>,
    pub reserve_percent: Option<f64>,
    pub weekly_reserve_percent: Option<f64>,
    pub daily_requests: Option<u64>,
    /// A named `[stops.<name>]` command that can stop this agent.
    pub stop: Option<String>,
    /// Another account of a built-in agent: the entry runs that agent's own command, limit
    /// patterns and usage reading. Needs `config_dir`.
    pub like: Option<String>,
    /// The folder of that account, like `~/.claude-work`: it is set as `CLAUDE_CONFIG_DIR`
    /// (or `CODEX_HOME` for codex), and sessions and limits are read from it.
    pub config_dir: Option<String>,
    /// `false` runs the built-in Codex command without network access for its shell commands.
    /// Only for codex and `like = "codex"`, without a `command`.
    pub network: Option<bool>,
    /// `true` runs the built-in Claude command in Claude Code's sandbox, with reads and writes
    /// outside the task folder blocked. Only for claude and `like = "claude"`, without a `command`.
    pub sandbox: Option<bool>,
}

impl Config {
    /// Every `[agents.<name>] reserve_percent` and `weekly_reserve_percent` must be a percent,
    /// like `--reserve`. Above 100 the agent is always held back for the morning, so it never
    /// runs at night.
    pub fn check_reserves(&self) -> Result<()> {
        // save_at_percent is a percent too: above 100 every agent that reports its budget
        // is stopped at once.
        if let Some(p) = self.save_at_percent
            && !(0.0..=100.0).contains(&p)
        {
            anyhow::bail!("save_at_percent must be between 0 and 100 (got {p})");
        }
        for (name, over) in &self.agents {
            for (key, value) in [
                ("reserve_percent", over.reserve_percent),
                ("weekly_reserve_percent", over.weekly_reserve_percent),
            ] {
                if let Some(r) = value
                    && !(0.0..=100.0).contains(&r)
                {
                    anyhow::bail!("[agents.{name}] {key} must be between 0 and 100 (got {r})");
                }
            }
        }
        Ok(())
    }

    /// Every `stop` must name a `[stops.<name>]` table with a command, so a typo is a config
    /// error rather than an agent that silently runs without its stop condition.
    pub fn check_stops(&self) -> Result<()> {
        for (name, stop) in &self.stops {
            if stop
                .command
                .first()
                .is_none_or(|program| program.trim().is_empty())
            {
                anyhow::bail!(
                    "[stops.{name}] command must name a program, like [\"python3\", \"~/.sleepytoken/stop.py\"]"
                );
            }
        }
        for (name, over) in &self.agents {
            let Some(stop) = &over.stop else {
                continue;
            };
            if !self.stops.contains_key(stop) {
                let known: Vec<&str> = self.stops.keys().map(String::as_str).collect();
                let known = if known.is_empty() {
                    "no [stops.<name>] tables are defined".to_string()
                } else {
                    format!("defined: {}", known.join(", "))
                };
                anyhow::bail!(
                    "[agents.{name}] stop = \"{stop}\" names no [stops.{stop}] ({known})"
                );
            }
        }
        Ok(())
    }

    /// Every `like` and `config_dir` must name an account sleepytoken can run: a built-in agent
    /// with a home variable, a folder of its own, and no `command` that would drop the built-in
    /// safety list. `network` must be on an agent that runs the built-in Codex command, and
    /// `sandbox` on one that runs the built-in Claude command.
    pub fn check_agents(&self) -> Result<()> {
        if let Some((name, msg)) = crate::agents::account_problems(self, |k| std::env::var(k).ok())
            .into_iter()
            .next()
        {
            anyhow::bail!("[agents.{name}] {msg}");
        }
        Ok(())
    }

    pub fn load(explicit: Option<&Path>) -> Result<Config> {
        let path = file_path(explicit);
        if !path.exists() {
            if explicit.is_some() {
                anyhow::bail!("no config at {}", path.display());
            }
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        // PowerShell 5.1's `Set-Content -Encoding UTF8` puts a byte order mark first.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        toml::from_str(text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn out_dir(&self) -> PathBuf {
        util::expand(self.out.as_deref().unwrap_or("~/sleepytoken"))
    }

    pub fn days(&self) -> u32 {
        self.days.unwrap_or(21)
    }

    /// `days = 0` reads nothing: no session, note or TODO comment is that new, so the night
    /// would find no ideas without saying why.
    pub fn check_days(&self) -> Result<()> {
        if self.days == Some(0) {
            anyhow::bail!("days in config must be at least 1");
        }
        Ok(())
    }

    /// `first_pick = 0` picks no task before the night starts, so with nothing pinned the night
    /// would end at once with "nothing to work on", though it just found ideas.
    pub fn check_first_pick(&self) -> Result<()> {
        if self.first_pick == Some(0) {
            anyhow::bail!("first_pick in config must be at least 1");
        }
        Ok(())
    }

    /// `out = ""` names no folder: the nights would be written in whatever folder sleepytoken
    /// was started from, and every session would count as one of sleepytoken's own and be
    /// skipped, since every path starts with the empty one.
    pub fn check_out(&self) -> Result<()> {
        if self.out.as_deref().is_some_and(|o| o.trim().is_empty()) {
            anyhow::bail!("out in config must name a folder, like \"~/sleepytoken\"");
        }
        Ok(())
    }

    /// `retry_minutes = 0` would ask a limited agent again at once, all night. A value the clock
    /// cannot add to now (even a year on) would panic in the night when it waits that long.
    pub fn check_retry_minutes(&self) -> Result<()> {
        let Some(m) = self.retry_minutes else {
            return Ok(());
        };
        if m == 0 {
            anyhow::bail!("retry_minutes in config must be at least 1");
        }
        let fits = i64::try_from(m)
            .ok()
            .and_then(chrono::Duration::try_minutes)
            .and_then(|d| {
                chrono::Local::now()
                    .checked_add_signed(chrono::Duration::days(366))?
                    .checked_add_signed(d)
            });
        if fits.is_none() {
            anyhow::bail!("retry_minutes in config is too large");
        }
        Ok(())
    }

    /// The template `name`, checked and with its text read. Only the template asked for is
    /// checked, so a broken one does not stop a night that does not use it.
    pub fn template(&self, name: &str, explicit: Option<&Path>) -> Result<Resolved> {
        let Some(template) = self.templates.get(name) else {
            let defined: Vec<&str> = self.templates.keys().map(String::as_str).collect();
            anyhow::bail!(
                "no template named {name:?} (defined: {})",
                if defined.is_empty() {
                    "none".to_string()
                } else {
                    defined.join(", ")
                }
            );
        };
        let kind = template.kind.as_deref();
        if let Some(kind) = kind
            && !matches!(kind, "build" | "research")
        {
            anyhow::bail!(
                "[templates.{name}] kind must be \"build\" or \"research\" (got {kind:?})"
            );
        }
        let text = match (&template.prompt, &template.file) {
            (Some(prompt), None) => prompt.clone(),
            (None, Some(file)) => {
                let folder = file_path(explicit);
                // `join` keeps an absolute path as it is.
                let path = folder
                    .parent()
                    .unwrap_or(Path::new(""))
                    .join(util::expand(file));
                std::fs::read_to_string(&path)
                    .with_context(|| format!("[templates.{name}] reading {}", path.display()))?
            }
            _ => anyhow::bail!("[templates.{name}] needs exactly one of `prompt` and `file`"),
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).trim();
        if text.is_empty() {
            anyhow::bail!("[templates.{name}] is empty");
        }
        let title = template
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(name);
        Ok(Resolved {
            text: text.to_string(),
            title: title.to_string(),
            kind: template.kind.clone(),
        })
    }

    pub fn source_on(&self, name: &str) -> bool {
        if self.sources.skip.iter().any(|s| s == name) {
            return false;
        }
        match &self.sources.only {
            Some(only) => only.iter().any(|s| s == name),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn agent_reserves_must_be_percents() {
        for (value, ok) in [
            ("0", true),
            ("20", true),
            ("100", true),
            ("101", false),
            ("-1", false),
            ("nan", false),
        ] {
            let cfg: Config =
                toml::from_str(&format!("[agents.codex]\nreserve_percent = {value}\n")).unwrap();
            assert_eq!(cfg.check_reserves().is_ok(), ok, "{value}");
        }
        for (value, ok) in [("0.5", true), ("100", true), ("150", false), ("-1", false)] {
            let cfg: Config = toml::from_str(&format!("save_at_percent = {value}\n")).unwrap();
            assert_eq!(
                cfg.check_reserves().is_ok(),
                ok,
                "save_at_percent = {value}"
            );
        }
        let cfg: Config = toml::from_str("[agents.codex]\nreserve_percent = 101\n").unwrap();
        assert_eq!(
            cfg.check_reserves().unwrap_err().to_string(),
            "[agents.codex] reserve_percent must be between 0 and 100 (got 101)"
        );
        for (value, ok) in [("0", true), ("100", true), ("101", false), ("-1", false)] {
            let cfg: Config = toml::from_str(&format!(
                "[agents.codex]\nweekly_reserve_percent = {value}\n"
            ))
            .unwrap();
            assert_eq!(cfg.check_reserves().is_ok(), ok, "weekly {value}");
        }
        let cfg: Config = toml::from_str("[agents.codex]\nweekly_reserve_percent = 101\n").unwrap();
        assert_eq!(
            cfg.check_reserves().unwrap_err().to_string(),
            "[agents.codex] weekly_reserve_percent must be between 0 and 100 (got 101)"
        );
    }
    use super::*;

    #[test]
    fn parses_full_config() {
        let cfg: Config = toml::from_str(
            r#"
wake = "07:30"
max_tasks = 4
notify_url = "https://ntfy.sh/my-sleepytoken"
[sources]
only = ["markdown"]
markdown = ["~/notes"]
tick_done = true
[agents.claude]
enabled = false
[agents.mine]
command = ["my-agent", "--prompt", "{prompt}"]
limit_patterns = ["out of juice"]
reserve_percent = 20
"#,
        )
        .unwrap();
        assert_eq!(cfg.wake.as_deref(), Some("07:30"));
        assert_eq!(
            cfg.notify_url.as_deref(),
            Some("https://ntfy.sh/my-sleepytoken")
        );
        assert!(cfg.source_on("markdown"));
        assert!(!cfg.source_on("claude"));
        assert!(cfg.sources.tick_done);
        assert!(!Config::default().sources.tick_done);
        assert_eq!(cfg.agents["claude"].enabled, Some(false));
        assert_eq!(cfg.agents["mine"].command.as_ref().unwrap()[0], "my-agent");
        assert_eq!(cfg.agents["mine"].reserve_percent, Some(20.0));
    }

    #[test]
    fn stop_conditions_must_name_a_defined_command() {
        let cfg: Config = toml::from_str(
            r#"
[stops.opencode-go]
command = ["python3", "~/.sleepytoken/opencode-go-stop.py"]
[agents.pi]
command = ["pi", "{prompt}"]
stop = "opencode-go"
[agents.other]
command = ["other", "{prompt}"]
stop = "opencode-go"
"#,
        )
        .unwrap();
        assert!(cfg.check_stops().is_ok());
        assert_eq!(cfg.stops["opencode-go"].command.len(), 2);

        let unknown: Config = toml::from_str(
            r#"
[stops.known]
command = ["true"]
[agents.pi]
command = ["pi", "{prompt}"]
stop = "typo"
"#,
        )
        .unwrap();
        assert_eq!(
            unknown.check_stops().unwrap_err().to_string(),
            "[agents.pi] stop = \"typo\" names no [stops.typo] (defined: known)"
        );

        let empty: Config = toml::from_str("[stops.go]\n").unwrap();
        assert_eq!(
            empty.check_stops().unwrap_err().to_string(),
            "[stops.go] command must name a program, like [\"python3\", \"~/.sleepytoken/stop.py\"]"
        );
        let empty_bin: Config = toml::from_str("[stops.go]\ncommand = [\"  \"]\n").unwrap();
        assert!(empty_bin.check_stops().is_err());
    }

    #[test]
    fn templates_parse_and_reject_unknown_keys() {
        let cfg: Config = toml::from_str(
            "[templates.science]\nfile = \"science.md\"\nkind = \"research\"\ntitle = \"New directions\"\n",
        )
        .unwrap();
        let science = &cfg.templates["science"];
        assert_eq!(science.file.as_deref(), Some("science.md"));
        assert_eq!(science.kind.as_deref(), Some("research"));
        assert_eq!(science.title.as_deref(), Some("New directions"));
        let err = toml::from_str::<Config>("[templates.a]\nprompts = \"x\"\n").unwrap_err();
        assert!(err.to_string().contains("prompts"), "{err}");
    }

    #[test]
    fn a_template_is_resolved_from_text_or_a_file_next_to_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let file = dir.path().join("science.md");
        std::fs::write(&file, "\u{feff}Read my papers.\n").unwrap();
        let absolute = toml::Value::String(file.display().to_string());
        let cfg: Config = toml::from_str(&format!(
            "[templates.rel]\nfile = \"science.md\"\n[templates.abs]\nfile = {absolute}\nkind = \"research\"\ntitle = \"T\"\n[templates.inline]\nprompt = \"  Do it  \"\n"
        ))
        .unwrap();
        let rel = cfg.template("rel", Some(&config)).unwrap();
        assert_eq!(
            (rel.text.as_str(), rel.title.as_str(), rel.kind),
            ("Read my papers.", "rel", None)
        );
        let abs = cfg.template("abs", None).unwrap();
        assert_eq!(abs.text, "Read my papers.");
        assert_eq!(abs.title, "T");
        assert_eq!(abs.kind.as_deref(), Some("research"));
        assert_eq!(cfg.template("inline", None).unwrap().text, "Do it");
    }

    #[test]
    fn a_wrong_template_says_what_is_wrong() {
        let cfg: Config = toml::from_str(
            "[templates.both]\nprompt = \"a\"\nfile = \"b\"\n[templates.neither]\ntitle = \"t\"\n[templates.kind]\nprompt = \"a\"\nkind = \"fix\"\n[templates.empty]\nprompt = \"  \"\n[templates.gone]\nfile = \"/no/such/file.md\"\n",
        )
        .unwrap();
        for (name, part) in [
            ("both", "exactly one of"),
            ("neither", "exactly one of"),
            ("kind", "kind must be"),
            ("empty", "is empty"),
            ("gone", "reading"),
            ("nope", "defined: both, empty, gone, kind, neither"),
        ] {
            let err = cfg.template(name, None).unwrap_err().to_string();
            assert!(err.contains(part), "{name}: {err}");
        }
        let err = Config::default()
            .template("x", None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("defined: none"), "{err}");
    }

    #[test]
    fn a_config_that_starts_with_a_byte_order_mark_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "\u{feff}wake = \"07:30\"\n").unwrap();
        let cfg = Config::load(Some(&path)).unwrap();
        assert_eq!(cfg.wake.as_deref(), Some("07:30"));
    }
}
