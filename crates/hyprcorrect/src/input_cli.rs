//! Explicit, on-demand shell input. The shell widget retains ownership of the
//! line and applies a response only after validating it and its original state.

use clap::{Subcommand, ValueEnum};
use hyprcorrect_core::input::{self, Action, Boundary, Target};
use hyprcorrect_core::{Buffer, Config, OfflineProvider};
use std::io::{Read, Write};
use std::time::Duration;

#[derive(Subcommand)]
pub enum InputCommand {
    /// Run a TUI using its external-editor profile (legacy command).
    #[cfg(target_os = "linux")]
    Agent {
        app: String,
        /// Attach whenever stdin/stdout are terminals; pass pipes through.
        #[arg(long)]
        auto: bool,
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Correct a TUI's actual draft through its external-editor handoff.
    #[cfg(target_os = "linux")]
    Run {
        /// Use a named profile, including for an executable at an absolute path.
        #[arg(long, conflicts_with = "editor_key")]
        profile: Option<String>,
        /// One-off editor shortcut; repeat for sequential keys (Ctrl+X, then E).
        #[arg(long)]
        editor_key: Vec<String>,
        /// Installed launchers pass removed/disabled profiles through unchanged.
        #[arg(long, hide = true, conflicts_with_all = ["profile", "editor_key"])]
        auto: bool,
        #[arg(required = true, trailing_var_arg = true)]
        command: Vec<String>,
    },
    /// List available TUI profiles and the user override file.
    #[cfg(target_os = "linux")]
    Profiles {
        #[arg(long)]
        json: bool,
    },
    /// Refresh existing terminal bridge launchers for this installation.
    #[cfg(target_os = "linux")]
    Refresh,
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    AgentEditor { file: std::path::PathBuf },
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    AgentCorrect {
        file: std::path::PathBuf,
        #[arg(long, alias = "boundary", value_enum)]
        action: Scope,
        #[arg(long)]
        cleanup_only: bool,
    },
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Accessibility { pid: u32 },
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Fcitx { pid: u32 },
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Clipboard,
    /// Print an integration script; source it from your interactive shell.
    Init { shell: Shell },
    /// Add a managed integration block to .bashrc or .zshrc, with a backup.
    Install { shell: Shell },
    /// Remove only the managed integration block, preserving other settings.
    Uninstall { shell: Shell },
    /// Read cursor-NUL-text-NUL on stdin; return the corrected frame on stdout.
    Correct {
        #[arg(long, alias = "boundary", value_enum, default_value = "word")]
        action: Scope,
        /// Cursor uses Unicode characters (Zsh), rather than UTF-8 bytes (Bash).
        #[arg(long)]
        character_cursor: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Scope {
    Word,
    Sentence,
    Review,
    ReviewLlm,
}

impl From<Scope> for Action {
    fn from(value: Scope) -> Self {
        match value {
            Scope::Word => Self::Word,
            Scope::Sentence => Self::Sentence,
            Scope::Review => Self::Review,
            Scope::ReviewLlm => Self::ReviewLlm,
        }
    }
}

pub fn run(command: InputCommand) {
    let result = match command {
        #[cfg(target_os = "linux")]
        InputCommand::Agent { app, auto, args } => legacy_agent(&app, auto, &args),
        #[cfg(target_os = "linux")]
        InputCommand::Run {
            profile,
            editor_key,
            auto,
            command,
        } => run_tui(profile.as_deref(), editor_key, auto, &command),
        #[cfg(target_os = "linux")]
        InputCommand::Profiles { json } => list_profiles(json),
        #[cfg(target_os = "linux")]
        InputCommand::Refresh => agent_bridge("refresh", &[]),
        #[cfg(target_os = "linux")]
        InputCommand::AgentEditor { file } => {
            agent_bridge("editor", &[file.to_string_lossy().into_owned()])
        }
        #[cfg(target_os = "linux")]
        InputCommand::AgentCorrect {
            file,
            action,
            cleanup_only,
        } => super::agent_file::correct(&file, action.into(), cleanup_only),
        #[cfg(target_os = "linux")]
        InputCommand::Accessibility { pid } => super::accessibility::helper(pid),
        #[cfg(target_os = "linux")]
        InputCommand::Fcitx { pid } => super::fcitx::helper(pid),
        #[cfg(target_os = "linux")]
        InputCommand::Clipboard => super::paste::helper(),
        InputCommand::Init { shell } => {
            let script = match shell {
                Shell::Bash => include_str!("../shell/hyprcorrect.bash"),
                Shell::Zsh => include_str!("../shell/hyprcorrect.zsh"),
            };
            std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|path| {
                    let quoted = hyprcorrect_core::shell_setup::quote_executable(&path)
                        .map_err(|e| e.to_string())?;
                    let output = format!("_hyprcorrect_binary={quoted}\n{script}");
                    #[cfg(target_os = "linux")]
                    let output = {
                        let directory = hyprcorrect_core::agent_launchers::directory()
                            .map_err(|e| e.to_string())?;
                        let directory = hyprcorrect_core::shell_setup::quote_executable(&directory)
                            .map_err(|e| e.to_string())?;
                        let catalog = hyprcorrect_core::tui_profiles::Catalog::load()?;
                        format!(
                            "{output}\n_hyprcorrect_launcher_dir={directory}\n{}\n{}",
                            include_str!("../shell/hyprcorrect-agents.sh"),
                            hyprcorrect_core::agent_launchers::shell_functions(&catalog)
                        )
                    };
                    std::io::stdout()
                        .write_all(output.as_bytes())
                        .map_err(|e| e.to_string())
                })
        }
        InputCommand::Install { shell } => setup(shell, true),
        InputCommand::Uninstall { shell } => setup(shell, false),
        InputCommand::Correct {
            action,
            character_cursor,
        } => correct(action.into(), character_cursor),
    };
    if let Err(error) = result {
        eprintln!("hyprcorrect input: {error}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn list_profiles(json: bool) -> Result<(), String> {
    use hyprcorrect_core::tui_profiles;
    let catalog = tui_profiles::Catalog::load()?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&catalog).map_err(|e| e.to_string())?
        );
    } else {
        println!("User overrides: {}", tui_profiles::path()?.display());
        println!(
            "{:<14} {:<24} {:<22} LAUNCH",
            "PROFILE", "COMMANDS", "EDITOR KEYS"
        );
        for p in catalog.profiles {
            println!(
                "{:<14} {:<24} {:<22} {}",
                p.name,
                p.commands.join(", "),
                p.editor_keys.join(" then "),
                if p.automatic { "automatic" } else { "explicit" }
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn legacy_agent(app: &str, auto: bool, args: &[String]) -> Result<(), String> {
    let catalog = hyprcorrect_core::tui_profiles::Catalog::load()?;
    let profile = catalog.named(app);
    if auto && profile.is_none_or(|p| !p.automatic) {
        // Older installed launchers and already-loaded forwarding functions
        // must also respect a disabled/removed profile after an upgrade.
        let program = profile.map_or(app, |p| p.commands[0].as_str());
        hyprcorrect_core::tui_profiles::validate_program(program)?;
        return agent_bridge("exec", &[vec![program.into()], args.to_vec()].concat());
    }
    let profile = profile.ok_or("unknown TUI profile; run `hyprcorrect input profiles`")?;
    // Retain the older CLI's explicit kimi-cli selection and non-auto TTY check.
    let wire = profile.wire(&profile.commands[0])?;
    agent_bridge(
        if auto { "auto-launch" } else { "launch" },
        &[vec![wire], args.to_vec()].concat(),
    )
}

#[cfg(target_os = "linux")]
fn run_tui(
    name: Option<&str>,
    keys: Vec<String>,
    auto: bool,
    command: &[String],
) -> Result<(), String> {
    use hyprcorrect_core::tui_profiles::{self, Catalog, Profile};
    let program = command.first().ok_or("a TUI executable is required")?;
    tui_profiles::validate_program(program)?;
    if std::env::var_os("HYPRCORRECT_DISABLE").is_some_and(|v| v == "1") {
        return agent_bridge("exec", command);
    }
    let catalog = Catalog::load()?;
    let custom = if keys.is_empty() {
        None
    } else {
        Some(Profile::custom(keys)?)
    };
    let profile = if let Some(name) = name {
        Some(
            catalog
                .named(name)
                .ok_or("unknown TUI profile; run `hyprcorrect input profiles`")?,
        )
    } else {
        custom.as_ref().or_else(|| catalog.for_command(program))
    };
    let Some(profile) = profile else {
        if auto {
            return agent_bridge("exec", command);
        }
        return Err("no automatic profile for this TUI; specify --profile or --editor-key (see `hyprcorrect input profiles`)".into());
    };
    agent_bridge(
        "auto-launch",
        &[vec![profile.wire(program)?], command[1..].to_vec()].concat(),
    )
}

#[cfg(target_os = "linux")]
fn agent_bridge(mode: &str, args: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let binary = std::env::current_exe().map_err(|e| e.to_string())?;
    // System Python is an explicit Linux dependency, not resolved through PATH.
    let error = std::process::Command::new("/usr/bin/python3")
        .args(["-I", "-c", include_str!("../shell/agent.py"), mode])
        .arg(binary)
        .args(args)
        .exec();
    Err(format!(
        "start agent integration (requires /usr/bin/python3): {error}"
    ))
}

#[cfg(target_os = "linux")]
pub fn refresh_agent_editors() -> Result<(), String> {
    let binary = std::env::current_exe().map_err(|e| e.to_string())?;
    let output = hyprcorrect_core::bounded_process::output(
        std::process::Command::new(binary).args(["input", "refresh"]),
        Duration::from_secs(3),
        2048,
        2048,
    )
    .map_err(|e| format!("refresh terminal bridge launchers: {e}"))?;
    if !output.status.success() {
        return Err("could not refresh existing terminal bridge launchers".into());
    }
    Ok(())
}

pub(crate) fn setup(shell: Shell, install: bool) -> Result<(), String> {
    use hyprcorrect_core::shell_setup;
    let shell = match shell {
        Shell::Bash => shell_setup::Shell::Bash,
        Shell::Zsh => shell_setup::Shell::Zsh,
    };
    #[cfg(target_os = "linux")]
    if install {
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        let directory =
            hyprcorrect_core::agent_launchers::install(&executable).map_err(|e| e.to_string())?;
        println!(
            "Installed configured TUI command launchers in {}",
            directory.display()
        );
    }
    let outcome = shell_setup::configure(shell, install).map_err(|e| e.to_string())?;
    if outcome.changed {
        println!("Updated {}", outcome.profile.display());
        if let Some(backup) = outcome.backup {
            println!("Backup: {}", backup.display());
        }
    } else {
        println!(
            "{} is already configured as requested",
            outcome.profile.display()
        );
    }
    if install {
        #[cfg(target_os = "linux")]
        refresh_agent_editors()?;
        println!(
            "Open a new {} terminal to use your desktop correction chords, or Ctrl+Alt+F (word) and Ctrl+Alt+G (sentence).",
            shell.name()
        );
        #[cfg(target_os = "linux")]
        println!(
            "Configured TUI commands now include correction. Run `hyprcorrect input profiles` to list them."
        );
    } else {
        println!(
            "The managed integration block is removed. Open a new terminal to drop the bindings."
        );
    }
    Ok(())
}

fn correct(action: Action, character_cursor: bool) -> Result<(), String> {
    let bytes = read_stdin(input::MAX_FRAME_BYTES)?;
    let snapshot = input::decode_frame(&bytes, character_cursor)?;
    let output = correct_snapshot(snapshot, action)?;
    std::io::stdout()
        .write_all(&input::encode_frame(&output, character_cursor))
        .map_err(|e| e.to_string())
}

pub(crate) fn correct_snapshot(
    snapshot: input::Snapshot,
    action: Action,
) -> Result<input::Snapshot, String> {
    let boundary = action.boundary();
    let Some(target) = snapshot.target(boundary) else {
        return Ok(snapshot);
    };
    let config = Config::load().map_err(|e| e.to_string())?;
    if action.is_review() {
        return match super::input_review::review(&target, action, config)? {
            Some(corrected) => target.replace(&snapshot, &corrected),
            None => Ok(snapshot),
        };
    }
    let spell = OfflineProvider::en_us().map_err(|e| e.to_string())?;
    let llm = super::build_llm(&config);
    let lt = super::build_languagetool(&config);
    let corrected = correct_target(
        &target,
        boundary,
        &config,
        &spell,
        llm.as_ref(),
        lt.as_ref(),
    );
    target.replace(&snapshot, &corrected)
}

pub(crate) fn read_stdin(maximum: usize) -> Result<Vec<u8>, String> {
    // A partial or never-ending stdin producer cannot keep a widget waiting.
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = std::io::stdin()
            .take((maximum + 1) as u64)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
            .map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
    let bytes = rx
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| "input read timed out")??;
    if bytes.len() > maximum {
        Err("input exceeds its size limit".into())
    } else {
        Ok(bytes)
    }
}

pub(crate) fn correct_target(
    target: &Target,
    boundary: Boundary,
    config: &Config,
    spell: &OfflineProvider,
    llm: Option<&hyprcorrect_core::LlmProvider>,
    lt: Option<&hyprcorrect_core::LanguageToolProvider>,
) -> String {
    if boundary == Boundary::Sentence {
        let (corrected, _) = super::correct_sentence(
            target.original(),
            config.providers.smart,
            llm,
            lt,
            spell,
            config.behavior.fallback_to_languagetool,
        );
        return if super::is_plausible_correction(target.original(), &corrected) {
            corrected
        } else {
            target.original().into()
        };
    }
    let prefix = &target.snapshot.text[..target.snapshot.cursor];
    let buffer = Buffer::from_text(prefix.into(), prefix.len()).expect("validated snapshot");
    let Some(at) = buffer.word_at_caret() else {
        return target.original().into();
    };
    let plan = super::pick_word_fix(
        &buffer,
        &at,
        &at.word,
        config.providers.default,
        llm,
        lt,
        spell,
        config.behavior.fallback_to_languagetool,
    );
    match plan {
        Some(plan)
            if plan.original == target.original()
                && plan.byte_start == target.range.start
                && plan.byte_end == target.range.end
                && super::is_plausible_word_fix(target.original(), &plan.fix) =>
        {
            plan.fix
        }
        _ => target.original().into(),
    }
}
