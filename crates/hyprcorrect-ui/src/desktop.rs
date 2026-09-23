//! Linux desktop setup controls. The existing native installer owns every
//! change; the UI launches fixed commands from its own executable inode.
//! Only the first status check is automatic. Mutations require a button click.

use egui::{self, RichText};
use hyprcorrect_core::bounded_process;
use hyprcorrect_core::setup_status::{Check, Snapshot, State};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 32 * 1024;
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shell {
    #[default]
    Bash,
    Zsh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Status,
    Setup,
    FullSetup(Shell),
    Uninstall,
}

impl Action {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Status => &["desktop", "status", "--json"],
            Self::Setup => &["desktop", "setup"],
            Self::FullSetup(Shell::Bash) => &["setup", "--shell", "bash"],
            Self::FullSetup(Shell::Zsh) => &["setup", "--shell", "zsh"],
            Self::Uninstall => &["desktop", "uninstall"],
        }
    }

    fn command(self) -> String {
        format!("hyprcorrect {}", self.args().join(" "))
    }

    fn progress(self) -> &'static str {
        match self {
            Self::Status => "Checking desktop and terminal setup…",
            Self::Setup => "Setting up desktop accessibility…",
            Self::FullSetup(_) => "Setting up desktop and terminal integration…",
            Self::Uninstall => "Restoring desktop settings and launchers…",
        }
    }

    fn completed(self) -> &'static str {
        match self {
            Self::Status => "Status refreshed — see each section below",
            Self::Setup => "Desktop setup complete",
            Self::FullSetup(_) => "Desktop and terminal setup complete",
            Self::Uninstall => "Desktop changes removed",
        }
    }
}

struct Outcome {
    action: Action,
    success: bool,
    details: String,
    checks: Option<Snapshot>,
}

impl Outcome {
    fn error(action: Action, error: &str) -> Self {
        Self {
            action,
            success: false,
            checks: None,
            details: format!(
                "{}\n\nRun `{}` in a terminal to retry and see further details.",
                display_output(error.as_bytes()),
                action.command(),
            ),
        }
    }
}

/// Called only on a worker. `/proc/self/exe` follows the running image even if
/// its original path is replaced during an upgrade; neither PATH nor a shell
/// participates. Both pipes are independently bounded before UTF-8 decoding.
fn run(action: Action) -> Outcome {
    let started = Instant::now();
    let mut outcome = run_command(
        Command::new("/proc/self/exe")
            .args(action.args())
            .stdin(Stdio::null()),
        action,
        TIMEOUT,
    );
    if action != Action::Status {
        // Always re-inspect after a mutation, including partial failures. Keep
        // the action's output while replacing all previous status badges.
        let checked = run_command(
            Command::new("/proc/self/exe")
                .args(Action::Status.args())
                .stdin(Stdio::null()),
            Action::Status,
            TIMEOUT.saturating_sub(started.elapsed()),
        );
        if !checked.success {
            outcome.success = false;
            outcome.details.push_str("\n\nStatus refresh failed:\n");
            outcome.details.push_str(&checked.details);
        }
        outcome.checks = checked.checks;
    }
    outcome
}

fn run_command(command: &mut Command, action: Action, timeout: Duration) -> Outcome {
    match bounded_process::output(command, timeout, OUTPUT_LIMIT, OUTPUT_LIMIT) {
        Ok(output) => {
            if action == Action::Status && output.status.success() {
                return match Snapshot::decode(&output.stdout) {
                    Ok(checks) => Outcome {
                        action,
                        success: true,
                        details: display_output(checks.details().as_bytes()),
                        checks: Some(checks),
                    },
                    Err(error) => {
                        Outcome::error(action, &format!("Could not read setup status: {error}"))
                    }
                };
            }
            let mut details = display_output(&output.stdout);
            let errors = display_output(&output.stderr);
            if !errors.is_empty() {
                if !details.is_empty() {
                    details.push_str("\n\n");
                }
                details.push_str(&errors);
            }
            if !output.status.success() {
                details.push_str(&format!("\n\nCommand ended with {}.", output.status));
            }
            Outcome {
                action,
                success: output.status.success(),
                details,
                checks: None,
            }
        }
        Err(error) => Outcome::error(action, &error.to_string()),
    }
}

/// Launcher paths and tool errors are external display text. Keep line breaks
/// and tabs, remove control/bidi formatting, and cap decoded bytes too (invalid
/// UTF-8 can expand). egui Labels display this literally, never as rich markup.
fn display_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(OUTPUT_LIMIT)]);
    let mut clean = String::new();
    for c in text.chars() {
        let c = if (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            ' '
        } else {
            c
        };
        if clean.len() + c.len_utf8() > OUTPUT_LIMIT {
            break;
        }
        clean.push(c);
    }
    clean.trim().to_owned()
}

struct Task {
    action: Action,
    result: Receiver<Outcome>,
}

#[derive(Default)]
pub(super) struct Panel {
    shell: Shell,
    task: Option<Task>,
    outcome: Option<Outcome>,
    checks: Option<Snapshot>,
}

impl Panel {
    fn start(&mut self, action: Action) {
        self.start_with(action, run);
    }

    fn start_with(&mut self, action: Action, run: impl FnOnce(Action) -> Outcome + Send + 'static) {
        // Also guard here, so automatic status checks and repeated clicks can
        // never race a setup/uninstall. The installer has a cross-process lock.
        if self.task.is_some() {
            return;
        }
        self.checks = None;
        let (tx, result) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("hyprcorrect-desktop-setup".into())
            .spawn(move || {
                let _ = tx.send(run(action));
            }) {
            Ok(_) => self.task = Some(Task { action, result }),
            Err(error) => self.outcome = Some(Outcome::error(action, &error.to_string())),
        }
    }

    /// Poll even while another Preferences section is visible. Only the worker
    /// waits on I/O, so switching sections and editing preferences stays live.
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some(task) = &self.task else { return };
        let mut outcome = match task.result.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Outcome::error(
                task.action,
                "The setup worker stopped before reporting a result.",
            ),
        };
        self.checks = outcome.checks.take();
        self.outcome = Some(outcome);
        self.task = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        if self.task.is_none() && self.outcome.is_none() {
            self.start(Action::Status);
        }
        if let Some(action) = self.controls(ui) {
            self.start(action);
        }
        if self.task.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    // Separate rendering from execution so UI interaction tests cannot change
    // desktop settings. The return value is the exact command the click chose.
    fn controls(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut chosen = None;
        ui.heading("Accessibility");
        ui.add_space(10.0);
        ui.label("Help apps expose their text and cursor to Hyprcorrect.");
        ui.add_space(8.0);

        if let Some(task) = &self.task {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(task.action.progress());
            });
        } else if let Some(outcome) = &self.outcome {
            let (label, color) = if outcome.success && outcome.action == Action::Status {
                (outcome.action.completed(), ui.visuals().text_color())
            } else if outcome.success {
                (outcome.action.completed(), kanso::palette::OK)
            } else {
                ("Needs attention — see details below", kanso::palette::ERROR)
            };
            ui.colored_label(color, label);
            if outcome.success && outcome.action != Action::Status {
                ui.label("Log out and back in for session settings. Fully quit and reopen affected apps.");
                if let Action::FullSetup(_) = outcome.action {
                    ui.label("Open a new terminal and relaunch existing agents to use the shell integration.");
                }
            }
        }

        ui.add_space(8.0);
        let busy = self.task.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new("Refresh status"))
            .on_hover_text(Action::Status.command())
            .clicked()
        {
            chosen = Some(Action::Status);
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Checks saved desktop settings, Bash/Zsh startup files and TUI launchers. Running apps, open terminals and individual text fields are not tested.").small().weak());

        if let Some(outcome) = &self.outcome {
            ui.add_space(8.0);
            egui::CollapsingHeader::new(if busy { "Previous result" } else { "Details" })
                .id_salt(("desktop_setup_details", outcome.action.args()))
                .default_open(!outcome.success)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(outcome.action.command()).monospace().small());
                        if ui.button("Copy result").clicked() {
                            ui.ctx().copy_text(format!(
                                "{}\n\n{}",
                                outcome.action.command(),
                                outcome.details
                            ));
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("desktop_setup_output")
                        .max_height(200.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&outcome.details).monospace().small(),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                });
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(12.0);
        ui.strong("Desktop apps and webapps");
        check_row(
            ui,
            "Desktop accessibility",
            self.checks.as_ref().map(|s| &s.desktop),
            busy,
        );
        ui.label("Enable accessibility for GTK/Qt apps and update supported Chromium, Electron and Omarchy webapp launchers. Run repair after adding or updating apps.");
        ui.add_space(6.0);
        ui.add_enabled_ui(!busy, |ui| {
            if kanso::widgets::primary_button(ui, "Enable / repair desktop")
                .on_hover_text(Action::Setup.command())
                .clicked()
            {
                chosen = Some(Action::Setup);
            }
        });
        ui.add_space(14.0);
        ui.strong("Terminal integration");
        ui.label("Full setup also adds shell and supported TUI correction to the selected shell's startup file, with a backup.");
        ui.add_space(6.0);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.shell, Shell::Bash, "Bash");
                ui.selectable_value(&mut self.shell, Shell::Zsh, "Zsh");
            });
        });
        let (label, check) = match self.shell {
            Shell::Bash => ("Bash startup file", self.checks.as_ref().map(|s| &s.bash)),
            Shell::Zsh => ("Zsh startup file", self.checks.as_ref().map(|s| &s.zsh)),
        };
        check_row(ui, label, check, busy);
        check_row(
            ui,
            "TUI launchers",
            self.checks.as_ref().map(|s| &s.tui_launchers),
            busy,
        );
        ui.add_space(6.0);
        let action = Action::FullSetup(self.shell);
        if ui
            .add_enabled(!busy, egui::Button::new("Run full setup"))
            .on_hover_text(action.command())
            .clicked()
        {
            chosen = Some(action);
        }
        ui.add_space(14.0);
        ui.strong("Undo desktop setup");
        ui.label("Restore backed-up launchers and session settings. Files edited since setup are preserved. Shell integration stays installed.");
        ui.add_space(6.0);
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(
                    RichText::new("Remove desktop setup").color(kanso::palette::ERROR),
                ),
            )
            .on_hover_text(Action::Uninstall.command())
            .clicked()
        {
            chosen = Some(Action::Uninstall);
        }
        ui.add_space(14.0);
        ui.label(RichText::new("Setup and removal apply immediately, independently of Save / Cancel. No packages are installed here; missing dependencies appear in the results.").small().weak());
        chosen
    }
}

fn check_row(ui: &mut egui::Ui, label: &str, check: Option<&Check>, busy: bool) {
    let (status, color) = match check.map(|c| c.state) {
        Some(State::Ready) => ("Configured", kanso::palette::OK),
        Some(State::Missing) => ("Not configured", kanso::palette::WARN),
        Some(State::Attention) => ("Needs attention", kanso::palette::WARN),
        Some(State::Unavailable) => ("Could not check", kanso::palette::ERROR),
        None if busy => ("Checking…", ui.visuals().weak_text_color()),
        None => ("Not checked", ui.visuals().weak_text_color()),
    };
    ui.colored_label(color, format!("{label}: {status}"));
    if let Some(check) = check {
        ui.label(
            RichText::new(display_output(check.message.as_bytes()))
                .small()
                .weak(),
        );
    }
}

#[cfg(test)]
mod tests;
