//! The agent runtimes that crewboard knows, and the facts about each of them in one row.
//!
//! `agent add`, `join`, `wake` and `wake install` all use this one type. A fifth runtime is a new
//! variant and a new row in [`Runtime::row`]; the compiler then names every `match` that must
//! learn it. A code site decides on a fact of the row (has the runtime a list of tools? its own
//! scheduler?), not on the name of a runtime.

/// A runtime that runs an agent. The command-line word is the name of the variant in lower case
/// (`claude`, `codex`, `copilot`, `hermes`), and it is also the executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Runtime {
    Claude,
    Codex,
    Copilot,
    Hermes,
}

/// How an interactive session of the runtime takes its first prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstPrompt {
    /// As the first argument.
    Argument,
    /// After this flag (a bare word would be a subcommand).
    AfterFlag(&'static str),
    /// Not at all: the runtime runs from its own scheduler.
    None,
}

/// The facts about one runtime.
struct Row {
    /// The command-line word and the executable.
    name: &'static str,
    /// The first word of the runtime label (`<word>/<model>`).
    label_word: &'static str,
    /// Other first words that a label may have for this runtime.
    label_aliases: &'static [&'static str],
    /// The runtime has a list of tools that `--allow` extends.
    tool_list: bool,
    /// A wake of the runtime gets the events hook (a hook of the runtime after each tool call).
    events_hook: bool,
    /// The runtime has its own scheduler, which runs its wakes.
    own_scheduler: bool,
    /// The login of the runtime is in the macOS keychain, which a cron job cannot read.
    keychain_login: bool,
    /// The first prompt of an interactive session says to run `watch` under the Monitor tool
    /// (a tool of Claude Code; Codex gets the same text, as before).
    watch_under_monitor: bool,
    /// The skills directory of the runtime, relative to the home directory.
    skills_dir: &'static str,
    first_prompt: FirstPrompt,
}

impl Runtime {
    /// Every runtime, in the order of the messages.
    pub const ALL: [Runtime; 4] = [
        Runtime::Claude,
        Runtime::Codex,
        Runtime::Copilot,
        Runtime::Hermes,
    ];

    /// The one table.
    fn row(self) -> &'static Row {
        match self {
            Runtime::Claude => &Row {
                name: "claude",
                label_word: "claude-code",
                label_aliases: &["claude"],
                tool_list: true,
                events_hook: true,
                own_scheduler: false,
                keychain_login: true,
                watch_under_monitor: true,
                skills_dir: ".claude/skills",
                first_prompt: FirstPrompt::Argument,
            },
            Runtime::Codex => &Row {
                name: "codex",
                label_word: "codex",
                label_aliases: &[],
                tool_list: false,
                events_hook: false,
                own_scheduler: false,
                keychain_login: false,
                watch_under_monitor: true,
                skills_dir: ".codex/skills",
                first_prompt: FirstPrompt::Argument,
            },
            Runtime::Copilot => &Row {
                name: "copilot",
                label_word: "copilot",
                label_aliases: &[],
                tool_list: true,
                events_hook: false,
                own_scheduler: false,
                keychain_login: false,
                watch_under_monitor: false,
                skills_dir: ".copilot/skills",
                first_prompt: FirstPrompt::AfterFlag("-i"),
            },
            Runtime::Hermes => &Row {
                name: "hermes",
                label_word: "hermes",
                label_aliases: &["hermes-agent"],
                tool_list: false,
                events_hook: false,
                own_scheduler: true,
                keychain_login: false,
                watch_under_monitor: false,
                skills_dir: ".hermes/skills/shared",
                first_prompt: FirstPrompt::None,
            },
        }
    }

    /// The runtime with this command-line word (exact).
    pub fn parse(s: &str) -> Option<Runtime> {
        Runtime::ALL.into_iter().find(|r| r.name() == s)
    }

    /// The command-line word, and the executable.
    pub fn name(self) -> &'static str {
        self.row().name
    }

    /// Has the runtime a list of tools that `--allow` can extend?
    pub fn has_tool_list(self) -> bool {
        self.row().tool_list
    }

    /// Does a wake of the runtime get the events hook?
    pub fn has_events_hook(self) -> bool {
        self.row().events_hook
    }

    /// Has the runtime its own scheduler, which runs its wakes?
    pub fn has_own_scheduler(self) -> bool {
        self.row().own_scheduler
    }

    /// Is the login of the runtime in the macOS keychain (which cron cannot read)?
    pub fn login_in_keychain(self) -> bool {
        self.row().keychain_login
    }

    /// Does the first prompt of an interactive session say to run `watch` under Monitor?
    pub fn watch_under_monitor(self) -> bool {
        self.row().watch_under_monitor
    }

    /// The skills directory of the runtime, relative to the home directory.
    pub fn skills_dir(self) -> &'static str {
        self.row().skills_dir
    }

    /// How an interactive session takes its first prompt.
    pub fn first_prompt(self) -> FirstPrompt {
        self.row().first_prompt
    }

    /// The runtime label that `join` writes into the agent item, the agent config and the signed
    /// join request: `<word>/<model>`, or `<word>` alone without a model. The word is
    /// `claude-code` for claude, else the runtime name. The one place that builds it.
    pub fn label(self, model: Option<&str>) -> String {
        let word = self.row().label_word;
        match model {
            Some(m) => format!("{word}/{m}"),
            None => word.to_string(),
        }
    }

    /// The runtime and the model of a runtime label (the reverse of [`Runtime::label`]). `None`
    /// for a label whose first word is no runtime.
    pub fn from_label(label: &str) -> Option<(Runtime, Option<&str>)> {
        let (word, model) = match label.split_once('/') {
            Some((w, m)) => (w, Some(m).filter(|m| !m.is_empty())),
            None => (label, None),
        };
        let word = word.trim();
        let rt = Runtime::ALL.into_iter().find(|r| {
            let row = r.row();
            row.label_word == word || row.label_aliases.contains(&word)
        })?;
        Some((rt, model))
    }
}

#[cfg(test)]
mod tests {
    use super::Runtime;

    #[test]
    fn the_command_line_word_is_the_name_of_the_row_for_each_runtime() {
        for rt in Runtime::ALL {
            let word = clap::ValueEnum::to_possible_value(&rt).unwrap();
            assert_eq!(word.get_name(), rt.name());
            assert_eq!(Runtime::parse(rt.name()), Some(rt));
        }
        assert_eq!(Runtime::parse("Claude"), None);
    }

    #[test]
    fn a_label_names_its_runtime_and_model_and_the_aliases_still_read() {
        for (rt, word) in [
            (Runtime::Claude, "claude-code"),
            (Runtime::Codex, "codex"),
            (Runtime::Copilot, "copilot"),
            (Runtime::Hermes, "hermes"),
        ] {
            assert_eq!(rt.label(None), word);
            assert_eq!(
                Runtime::from_label(&rt.label(Some("m-1"))),
                Some((rt, Some("m-1")))
            );
            assert_eq!(Runtime::from_label(&rt.label(None)), Some((rt, None)));
        }
        assert_eq!(
            Runtime::from_label("claude/x"),
            Some((Runtime::Claude, Some("x")))
        );
        assert_eq!(
            Runtime::from_label("hermes-agent"),
            Some((Runtime::Hermes, None))
        );
        // a model may have a slash of its own: only the first one ends the runtime word
        assert_eq!(
            Runtime::Hermes.label(Some("vendor/model")),
            "hermes/vendor/model"
        );
        assert_eq!(
            Runtime::from_label("hermes/vendor/model"),
            Some((Runtime::Hermes, Some("vendor/model")))
        );
        assert_eq!(Runtime::from_label("other/x"), None);
    }

    #[test]
    fn the_rows_hold_the_facts_that_the_code_decides_on() {
        use super::FirstPrompt;
        let with = |f: fn(Runtime) -> bool| {
            Runtime::ALL
                .into_iter()
                .filter(|r| f(*r))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            with(Runtime::has_tool_list),
            [Runtime::Claude, Runtime::Copilot]
        );
        assert_eq!(with(Runtime::has_events_hook), [Runtime::Claude]);
        assert_eq!(with(Runtime::has_own_scheduler), [Runtime::Hermes]);
        assert_eq!(with(Runtime::login_in_keychain), [Runtime::Claude]);
        assert_eq!(
            with(Runtime::watch_under_monitor),
            [Runtime::Claude, Runtime::Codex]
        );
        assert_eq!(
            Runtime::Copilot.first_prompt(),
            FirstPrompt::AfterFlag("-i")
        );
        assert_eq!(Runtime::Hermes.first_prompt(), FirstPrompt::None);
        assert_eq!(Runtime::Codex.first_prompt(), FirstPrompt::Argument);
    }
}
