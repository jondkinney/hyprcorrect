use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};
use std::time::Instant;

fn frame(
    panel: &mut Panel,
    ctx: &egui::Context,
    events: Vec<Event>,
) -> (Option<Action>, egui::FullOutput) {
    let mut chosen = None;
    let output = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(540.0, 1400.0))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                chosen = panel.controls(ui).or(chosen);
            });
        },
    );
    (chosen, output)
}

fn text_position(shape: &Shape, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.job.text == label => {
            Some(text.pos + text.galley.size() / 2.0)
        }
        Shape::Vec(shapes) => shapes.iter().find_map(|s| text_position(s, label)),
        _ => None,
    }
}

fn click(panel: &mut Panel, ctx: &egui::Context, label: &str) -> Option<Action> {
    let (chosen, output) = frame(panel, ctx, Vec::new());
    assert_eq!(chosen, None, "rendering must not choose a mutation");
    let pos = output
        .shapes
        .iter()
        .find_map(|s| text_position(&s.shape, label))
        .unwrap_or_else(|| panic!("missing visible control {label}"));
    let event = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (press, _) = frame(panel, ctx, vec![Event::PointerMoved(pos), event(true)]);
    let (release, _) = frame(panel, ctx, vec![event(false)]);
    press.or(release)
}

#[test]
fn buttons_choose_existing_commands_and_selected_shell() {
    let ctx = egui::Context::default();
    let mut panel = Panel::default();
    for (label, args) in [
        ("Refresh status", vec!["desktop", "status", "--json"]),
        ("Enable / repair desktop", vec!["desktop", "setup"]),
        ("Run full setup", vec!["setup", "--shell", "bash"]),
        ("Remove desktop setup", vec!["desktop", "uninstall"]),
    ] {
        assert_eq!(click(&mut panel, &ctx, label).unwrap().args(), args);
    }
    assert_eq!(click(&mut panel, &ctx, "Zsh"), None);
    assert_eq!(
        click(&mut panel, &ctx, "Run full setup").unwrap().args(),
        &["setup", "--shell", "zsh"]
    );
    assert_eq!(click(&mut panel, &ctx, "Bash"), None);
    assert_eq!(
        click(&mut panel, &ctx, "Run full setup").unwrap().args(),
        &["setup", "--shell", "bash"]
    );
}

#[test]
fn busy_controls_cannot_start_another_operation_or_change_shell() {
    let ctx = egui::Context::default();
    let (_tx, result) = mpsc::channel();
    let mut panel = Panel {
        task: Some(Task {
            action: Action::Setup,
            result,
        }),
        ..Panel::default()
    };
    for label in [
        "Refresh status",
        "Enable / repair desktop",
        "Run full setup",
        "Remove desktop setup",
        "Zsh",
    ] {
        assert_eq!(click(&mut panel, &ctx, label), None);
    }
    assert_eq!(panel.shell, Shell::Bash);
}

#[test]
fn worker_is_nonblocking_serialized_and_preserves_partial_failure_details() {
    let ctx = egui::Context::default();
    let mut panel = Panel::default();
    let (release, wait) = mpsc::channel();
    panel.start_with(Action::Setup, move |action| {
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        Outcome::error(action, "One launcher was changed; another needs repair.")
    });
    panel.poll(&ctx);
    assert!(panel.task.is_some());
    assert!(panel.outcome.is_none());
    panel.start_with(Action::Uninstall, |_| {
        panic!("must not run overlapping mutation")
    });
    assert_eq!(panel.task.as_ref().unwrap().action, Action::Setup);
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while panel.task.is_some() {
        panel.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let outcome = panel.outcome.as_ref().unwrap();
    assert!(!outcome.success);
    assert!(outcome.details.contains("another needs repair"));
    panel.poll(&ctx);
    assert!(
        panel.outcome.is_some(),
        "a later frame must keep the result"
    );
}

#[test]
fn disconnected_worker_becomes_a_visible_error_and_allows_retry() {
    let ctx = egui::Context::default();
    let (tx, result) = mpsc::channel();
    drop(tx);
    let mut panel = Panel {
        task: Some(Task {
            action: Action::Status,
            result,
        }),
        ..Panel::default()
    };
    panel.poll(&ctx);
    assert!(panel.task.is_none());
    assert!(!panel.outcome.as_ref().unwrap().success);
    assert_eq!(
        click(&mut panel, &ctx, "Refresh status"),
        Some(Action::Status)
    );
}

fn fixture(script: &str, timeout: Duration) -> Outcome {
    run_command(
        Command::new("/usr/bin/python3")
            .args(["-I", "-c", script])
            .stdin(Stdio::null()),
        Action::Setup,
        timeout,
    )
}

#[test]
fn command_reports_stdout_stderr_exit_failure_and_spawn_failure() {
    let outcome = fixture(
        "import sys; print('Partial change'); print('Repair needed',file=sys.stderr); sys.exit(7)",
        Duration::from_secs(3),
    );
    assert!(!outcome.success);
    assert!(outcome.details.contains("Partial change"));
    assert!(outcome.details.contains("Repair needed"));
    assert!(outcome.details.contains('7'));
    let missing = run_command(
        &mut Command::new("/no-such-hyprcorrect-test-executable"),
        Action::Setup,
        Duration::from_secs(3),
    );
    assert!(!missing.success);
    assert!(missing.details.contains("hyprcorrect desktop setup"));
}

#[test]
fn command_accepts_exact_limits_and_rejects_overflow_on_both_streams() {
    let exact = fixture(
        &format!("import os; os.write(1,b'x'*{OUTPUT_LIMIT}); os.write(2,b'y'*{OUTPUT_LIMIT})"),
        Duration::from_secs(3),
    );
    assert!(exact.success);
    assert_eq!(exact.details.len(), 2 * OUTPUT_LIMIT + 2);
    for descriptor in [1, 2] {
        // Check both the immediate-exit race and a producer that refuses to exit.
        for stall in [false, true] {
            let script = format!(
                "import os,time; os.write({descriptor},b'x'*{}); {}",
                OUTPUT_LIMIT + 1,
                if stall { "time.sleep(30)" } else { "pass" }
            );
            let started = Instant::now();
            let outcome = fixture(&script, Duration::from_secs(10));
            assert!(
                !outcome.success,
                "overflow must not be reported as successful"
            );
            assert!(outcome.details.contains("byte limit"));
            assert!(started.elapsed() < Duration::from_secs(3));
        }
    }
}

#[test]
fn command_timeout_is_reported_and_child_is_stopped() {
    let started = Instant::now();
    let outcome = fixture("import time; time.sleep(30)", Duration::from_millis(80));
    assert!(!outcome.success);
    assert!(outcome.details.contains("deadline"));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn external_display_text_is_literal_bounded_and_strips_controls_and_bidi() {
    let hostile = "<b>unsafe</b>\n\tcafé\u{1b}\u{85}\u{202e}\u{2066}";
    assert_eq!(display_output(hostile.as_bytes()), "<b>unsafe</b>\n\tcafé");
    assert_eq!(
        display_output(&vec![b'x'; OUTPUT_LIMIT + 1]).len(),
        OUTPUT_LIMIT
    );
    assert!(display_output(&vec![0xff; OUTPUT_LIMIT]).len() <= OUTPUT_LIMIT);
    let ctx = egui::Context::default();
    let mut panel = Panel {
        outcome: Some(Outcome::error(Action::Status, hostile)),
        ..Panel::default()
    };
    let (_, output) = frame(&mut panel, &ctx, Vec::new());
    fn contains_literal(shape: &Shape) -> bool {
        match shape {
            Shape::Text(text) => text.galley.job.text.contains("<b>unsafe</b>"),
            Shape::Vec(shapes) => shapes.iter().any(contains_literal),
            _ => false,
        }
    }
    assert!(output.shapes.iter().any(|s| contains_literal(&s.shape)));
}

#[test]
fn desktop_success_does_not_mark_shells_ready_and_shell_selection_shows_its_own_check() {
    let ctx = egui::Context::default();
    let checks = Snapshot {
        version: 1,
        desktop: Check::new(State::Ready, "desktop ready"),
        bash: Check::new(State::Missing, "no Bash block"),
        zsh: Check::new(State::Ready, "Zsh block matches"),
        tui_launchers: Check::new(State::Attention, "missing launcher"),
    };
    let json = String::from_utf8(checks.encode().unwrap()).unwrap();
    let mut outcome = run_command(
        Command::new("/usr/bin/python3").args([
            "-I",
            "-c",
            "import sys; sys.stdout.write(sys.argv[1])",
            &json,
        ]),
        Action::Status,
        Duration::from_secs(3),
    );
    assert!(
        outcome.success,
        "a valid report may contain missing components"
    );
    let mut panel = Panel {
        checks: outcome.checks.take(),
        outcome: Some(outcome),
        ..Panel::default()
    };
    let (_, output) = frame(&mut panel, &ctx, Vec::new());
    for label in [
        "Desktop accessibility: Configured",
        "Bash startup file: Not configured",
        "TUI launchers: Needs attention",
    ] {
        assert!(
            output
                .shapes
                .iter()
                .any(|s| text_position(&s.shape, label).is_some()),
            "missing {label}"
        );
    }
    assert_eq!(click(&mut panel, &ctx, "Zsh"), None);
    let (_, output) = frame(&mut panel, &ctx, Vec::new());
    assert!(
        output
            .shapes
            .iter()
            .any(|s| text_position(&s.shape, "Zsh startup file: Configured").is_some())
    );
}

#[test]
fn malformed_status_is_not_treated_as_ready_and_refresh_clears_old_badges() {
    let result = run_command(
        Command::new("/usr/bin/python3").args(["-I", "-c", "print('null')"]),
        Action::Status,
        Duration::from_secs(3),
    );
    assert!(!result.success);
    assert!(result.checks.is_none());
    let mut panel = Panel {
        checks: Some(Snapshot {
            version: 1,
            desktop: Check::new(State::Ready, "old desktop result"),
            bash: Check::new(State::Ready, "old Bash result"),
            zsh: Check::new(State::Ready, "old Zsh result"),
            tui_launchers: Check::new(State::Ready, "old launcher result"),
        }),
        ..Panel::default()
    };
    panel.start_with(Action::Status, |_| result);
    assert!(
        panel.checks.is_none(),
        "old successful checks must not survive a failed refresh"
    );
}
