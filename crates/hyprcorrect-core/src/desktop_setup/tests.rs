use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

struct Fixture {
    root: PathBuf,
    paths: Paths,
}
impl Fixture {
    fn new() -> Self {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("hc-desktop-{:x}", u64::from_ne_bytes(random)));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let paths = Paths {
            config: root.join("config"),
            data: root.join("data"),
            state: root.join("state"),
            data_dirs: vec![root.join("system")],
            config_dirs: vec![root.join("etc")],
        };
        Self { root, paths }
    }
    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        path
    }
    fn open(&self) -> Installer {
        Installer::open(self.paths.clone()).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[derive(Default)]
struct Setting {
    value: bool,
    fail: bool,
}
impl Settings for Setting {
    fn get(&mut self) -> io::Result<bool> {
        Ok(self.value)
    }
    fn set(&mut self, value: bool) -> io::Result<()> {
        if self.fail {
            return Err(invalid("fixture setting failure"));
        }
        self.value = value;
        Ok(())
    }
}
fn desktop(exec: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName=Test\nExec={exec}\n")
}

#[test]
fn patches_only_arguments_and_dbus_activation_preserving_actions_and_metadata() {
    let original = "[Desktop Entry]\r\nType=Application\r\nName[fr]=Éditeur\r\nExec=/usr/bin/slack --gtk-version=3 -s %U\r\nDBusActivatable=true\r\nIcon=slack\r\n\r\n[Desktop Action private]\r\nName=Private\r\nExec=brave --incognito %U\r\n\r\n[Desktop Action help]\r\nExec=xdg-open https://example.com\r\n";
    let patched = patch_desktop(original).unwrap().unwrap();
    assert_eq!(
        patched,
        original
            .replace(
                "Exec=/usr/bin/slack ",
                "Exec=/usr/bin/slack --force-renderer-accessibility "
            )
            .replace("DBusActivatable=true", "DBusActivatable=false")
            .replace("Exec=brave ", "Exec=brave --force-renderer-accessibility ")
    );
    assert_eq!(patch_desktop(&patched).unwrap().unwrap(), patched);
}

#[test]
fn exec_quoting_wrappers_urls_and_field_codes_keep_their_original_bytes() {
    for (source, expected) in [
        (
            r#""/opt/Slack App/slack" --name="O'Brien" %U"#,
            r#""/opt/Slack App/slack" --force-renderer-accessibility --name="O'Brien" %U"#,
        ),
        (
            r#""/opt/a\\$b/slack" %U"#,
            r#""/opt/a\\$b/slack" --force-renderer-accessibility %U"#,
        ),
        (
            "env GTK_IM_MODULE=fcitx /usr/bin/slack %U",
            "env GTK_IM_MODULE=fcitx /usr/bin/slack --force-renderer-accessibility %U",
        ),
        (
            "uwsm-app -- env FOO=bar signal-desktop -- %u",
            "uwsm-app -- env FOO=bar signal-desktop --force-renderer-accessibility -- %u",
        ),
        (
            "omarchy-launch-webapp \"https://example.com/x?a=b&c=d\" --profile-directory=Default",
            "omarchy-launch-webapp \"https://example.com/x?a=b&c=d\" --force-renderer-accessibility --profile-directory=Default",
        ),
        (
            "omarchy launch webapp https://example.com",
            "omarchy launch webapp https://example.com --force-renderer-accessibility",
        ),
        (
            "electron43 /usr/lib/example/app.asar %U",
            "electron43 --force-renderer-accessibility /usr/lib/example/app.asar %U",
        ),
    ] {
        assert_eq!(patch_exec(source).unwrap().unwrap(), expected, "{source}");
    }
    assert_eq!(
        patch_exec("slack --force-renderer-accessibility=complete %U")
            .unwrap()
            .unwrap(),
        "slack --force-renderer-accessibility=complete %U"
    );
    // A flag after `--` is a positional argument, not the renderer option.
    assert_eq!(
        patch_exec("slack -- --force-renderer-accessibility")
            .unwrap()
            .unwrap(),
        "slack --force-renderer-accessibility -- --force-renderer-accessibility"
    );
}

#[test]
fn unknown_shell_flatpak_hidden_or_disabling_launchers_are_not_rewritten() {
    for source in [
        "sh -c 'slack %U'",
        "python3 /tmp/slack.py",
        "flatpak run com.slack.Slack",
        "spotify %U",
        "env -i slack",
        "slack-helper %U",
        "\"slack %U",
    ] {
        assert!(patch_exec(source).unwrap().is_none(), "{source}");
    }
    for source in [
        "slack --disable-renderer-accessibility",
        "env NO_AT_BRIDGE=1 slack",
        "slack --force-renderer-accessibility=basic",
    ] {
        assert!(patch_exec(source).is_err(), "{source}");
    }
    assert!(
        patch_desktop(&(desktop("slack") + "Hidden=true\n"))
            .unwrap()
            .is_none()
    );
    assert!(patch_desktop(&(desktop("slack") + "Exec=brave\n")).is_err());
    assert!(patch_desktop(&(desktop("slack") + "Name=\u{202e}evil\n")).is_err());
}

#[test]
fn setup_rerun_package_refresh_new_app_and_uninstall_restore_exact_user_files() {
    let f = Fixture::new();
    let system = f.write(
        "system/applications/slack.desktop",
        &desktop("/usr/bin/slack -s %U"),
    );
    let user_original = desktop("typora --enable-wayland-ime %U");
    let user = f.write("data/applications/typora.desktop", &user_original);
    fs::set_permissions(&user, fs::Permissions::from_mode(0o640)).unwrap();
    f.write(
        "etc/autostart/signal.desktop",
        &desktop("signal-desktop --start-in-tray"),
    );
    let other = f.write("config/environment.d/mine.conf", "CUSTOM_SETTING=hello\n");
    let mut setting = Setting::default();
    let mut installer = f.open();
    let first = installer.setup(&mut setting).unwrap();
    assert!(first.problems.is_empty(), "{:?}", first.problems);
    assert_eq!(first.recognized, 3);
    assert!(setting.value);
    assert_eq!(
        fs::read_to_string(&system).unwrap(),
        desktop("/usr/bin/slack -s %U")
    );
    assert_eq!(
        fs::metadata(&user).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(installer.setup(&mut setting).unwrap().changed, 0);
    fs::write(&system, desktop("/usr/bin/slack --new-package-option %U")).unwrap();
    f.write("system/applications/brave.desktop", &desktop("brave %U"));
    assert!(installer.setup(&mut setting).unwrap().problems.is_empty());
    assert!(
        fs::read_to_string(f.root.join("data/applications/slack.desktop"))
            .unwrap()
            .contains("--new-package-option")
    );
    let undo = installer.uninstall(&mut setting).unwrap();
    assert!(undo.problems.is_empty(), "{:?}", undo.problems);
    assert!(!setting.value);
    assert_eq!(fs::read_to_string(&user).unwrap(), user_original);
    assert_eq!(
        fs::metadata(user).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(!f.root.join("data/applications/slack.desktop").exists());
    assert!(!f.root.join("config/autostart/signal.desktop").exists());
    assert_eq!(fs::read_to_string(other).unwrap(), "CUSTOM_SETTING=hello\n");
    assert_eq!(installer.uninstall(&mut setting).unwrap().changed, 0);
}

#[test]
fn existing_accessibility_flags_and_true_preferences_are_not_claimed_or_removed() {
    let f = Fixture::new();
    let original = desktop("slack --force-renderer-accessibility -s %U");
    let path = f.write("data/applications/slack.desktop", &original);
    let mut setting = Setting {
        value: true,
        fail: false,
    };
    let mut installer = f.open();
    installer.setup(&mut setting).unwrap();
    assert!(
        !installer
            .state
            .files
            .iter()
            .any(|m| matches!(m.target, Target::Application(_)))
    );
    installer.uninstall(&mut setting).unwrap();
    assert!(setting.value);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[test]
fn hidden_user_override_and_unknown_app_stay_unchanged() {
    let f = Fixture::new();
    f.write("system/applications/slack.desktop", &desktop("slack"));
    let hidden = desktop("slack") + "Hidden=true\n";
    let path = f.write("data/applications/slack.desktop", &hidden);
    let other = f.write(
        "system/applications/custom.desktop",
        &desktop("custom-editor %U"),
    );
    let report = f.open().setup(&mut Setting::default()).unwrap();
    assert!(report.problems.is_empty());
    assert_eq!(report.recognized, 0);
    assert_eq!(fs::read_to_string(path).unwrap(), hidden);
    assert_eq!(
        fs::read_to_string(other).unwrap(),
        desktop("custom-editor %U")
    );
}

#[test]
fn changed_user_files_are_never_overwritten_during_repair_or_uninstall() {
    let f = Fixture::new();
    f.write("system/applications/slack.desktop", &desktop("slack"));
    let mut setting = Setting::default();
    let mut installer = f.open();
    installer.setup(&mut setting).unwrap();
    let path = f.root.join("data/applications/slack.desktop");
    let edited = desktop("slack --my-new-option");
    fs::write(&path, &edited).unwrap();
    assert_eq!(installer.setup(&mut setting).unwrap().problems.len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);
    assert!(
        !installer
            .uninstall(&mut setting)
            .unwrap()
            .problems
            .is_empty()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), edited);
    assert_eq!(installer.state.files.len(), 1);
}

#[test]
fn symlinks_fifos_oversized_files_and_concurrent_setups_are_refused() {
    let f = Fixture::new();
    f.write("system/applications/slack.desktop", &desktop("slack"));
    let outside = f.write("outside", "untouched");
    fs::create_dir_all(f.root.join("data/applications")).unwrap();
    symlink(&outside, f.root.join("data/applications/slack.desktop")).unwrap();
    let mut setting = Setting::default();
    let mut installer = f.open();
    assert!(Installer::open(f.paths.clone()).is_err());
    let report = installer.setup(&mut setting).unwrap();
    assert_eq!(report.skipped_links, 1);
    assert_eq!(fs::read_to_string(outside).unwrap(), "untouched");
    f.write(
        "data/applications/large.desktop",
        &"x".repeat(FILE_LIMIT + 1),
    );
    let fifo = std::ffi::CString::new(
        f.root
            .join("data/applications/fifo.desktop")
            .to_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let before = std::time::Instant::now();
    let report = installer.setup(&mut setting).unwrap();
    assert_eq!(report.skipped_links, 1);
    assert!(report.problems.len() >= 2);
    assert!(before.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn recovers_an_interrupted_write_and_failed_setting_without_losing_backups() {
    let f = Fixture::new();
    let original = desktop("slack -s %U");
    let path = f.write("data/applications/slack.desktop", &original);
    let mut setting = Setting::default();
    {
        let mut installer = f.open();
        installer.state.files.push(Managed {
            target: Target::Application("slack.desktop".into()),
            original: Some(Content {
                text: original.clone(),
                mode: 0o644,
            }),
            installed: Some(Content {
                text: patch_desktop(&original).unwrap().unwrap(),
                mode: 0o644,
            }),
            pending: true,
            previous: Some(Content {
                text: original.clone(),
                mode: 0o644,
            }),
        });
        installer.save().unwrap();
    }
    let mut installer = f.open();
    assert!(installer.setup(&mut setting).unwrap().problems.is_empty());
    assert!(fs::read_to_string(&path).unwrap().contains(FLAG));
    installer.uninstall(&mut setting).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    setting.fail = true;
    assert!(installer.setup(&mut setting).is_err());
    setting.fail = false;
    assert!(
        installer
            .uninstall(&mut setting)
            .unwrap()
            .problems
            .is_empty()
    );
    assert!(!setting.value);
}

#[test]
fn removed_system_launcher_drops_only_our_generated_override() {
    let f = Fixture::new();
    let system = f.write("system/applications/slack.desktop", &desktop("slack"));
    let mut setting = Setting::default();
    let mut installer = f.open();
    installer.setup(&mut setting).unwrap();
    fs::remove_file(system).unwrap();
    assert!(installer.setup(&mut setting).unwrap().problems.is_empty());
    assert!(!f.root.join("data/applications/slack.desktop").exists());
}

#[test]
fn package_changes_are_reported_and_obsolete_overrides_are_removed() {
    let f = Fixture::new();
    let source = f.write("system/applications/slack.desktop", &desktop("slack"));
    let mut setting = Setting::default();
    let mut installer = f.open();
    installer.setup(&mut setting).unwrap();
    fs::write(&source, desktop("slack --package-update")).unwrap();
    assert!(!status(&f.paths, &mut setting).unwrap().problems.is_empty());
    assert!(installer.setup(&mut setting).unwrap().problems.is_empty());
    assert!(status(&f.paths, &mut setting).unwrap().problems.is_empty());
    fs::write(&source, desktop("firefox")).unwrap();
    assert!(!status(&f.paths, &mut setting).unwrap().problems.is_empty());
    assert!(installer.setup(&mut setting).unwrap().problems.is_empty());
    assert!(!f.root.join("data/applications/slack.desktop").exists());
}

#[test]
fn nested_desktop_ids_respect_user_precedence() {
    let f = Fixture::new();
    f.write(
        "system/applications/vendor/slack.desktop",
        &desktop("slack --system-option"),
    );
    let user = f.write(
        "data/applications/vendor-slack.desktop",
        &(desktop("slack --user-option") + "Hidden=true\n"),
    );
    let mut setting = Setting::default();
    let mut installer = f.open();
    assert_eq!(installer.setup(&mut setting).unwrap().recognized, 0);
    assert!(
        !f.root
            .join("data/applications/vendor/slack.desktop")
            .exists()
    );
    fs::remove_file(user).unwrap();
    assert_eq!(installer.setup(&mut setting).unwrap().recognized, 1);
    assert!(
        f.root
            .join("data/applications/vendor/slack.desktop")
            .exists()
    );
    assert_eq!(installer.setup(&mut setting).unwrap().changed, 0);
    assert!(
        installer
            .uninstall(&mut setting)
            .unwrap()
            .problems
            .is_empty()
    );
    assert!(
        !f.root
            .join("data/applications/vendor/slack.desktop")
            .exists()
    );
}

#[test]
fn generated_state_is_bounded_before_serialization_can_grow_past_the_limit() {
    use std::io::Write;
    let mut out = StateOutput(vec![b'x'; STATE_LIMIT - 1]);
    out.write_all(b"x").unwrap();
    assert!(out.write_all(b"x").is_err());
    assert_eq!(out.0.len(), STATE_LIMIT);
    let f = Fixture::new();
    let path = f.write("source", "first");
    let before = secure_fs::read_limited(&path, 64).unwrap().unwrap();
    f.write("replacement", "second");
    fs::rename(f.root.join("replacement"), &path).unwrap();
    assert!(secure_fs::remove_file_checked(&path, before.identity).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "second");
}

#[test]
fn status_is_read_only_and_reports_new_apps() {
    let f = Fixture::new();
    f.write("system/applications/slack.desktop", &desktop("slack"));
    assert!(
        !status(&f.paths, &mut Setting::default())
            .unwrap()
            .problems
            .is_empty()
    );
    assert!(!f.paths.state.exists());
    assert!(!f.paths.config.exists());
    let mut setting = Setting::default();
    f.open().setup(&mut setting).unwrap();
    assert!(status(&f.paths, &mut setting).unwrap().problems.is_empty());
    f.write("system/applications/brave.desktop", &desktop("brave"));
    assert!(
        status(&f.paths, &mut setting)
            .unwrap()
            .problems
            .iter()
            .any(|p| p.contains("brave.desktop"))
    );
}

#[test]
fn state_cannot_redirect_restoration_or_accept_unsafe_permissions() {
    let f = Fixture::new();
    let mut installer = f.open();
    for id in [
        "../outside.desktop",
        "/tmp/outside.desktop",
        "a/../../outside.desktop",
        "evil\nExec=slack.desktop",
    ] {
        assert!(f.paths.target(&Target::Application(id.into())).is_err());
    }
    installer.save().unwrap();
    drop(installer);
    fs::set_permissions(
        f.paths.state.join("state.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(Installer::open(f.paths.clone()).is_err());
}

#[test]
fn launchers_edited_by_other_tools_keep_their_edits_and_undo_removes_only_our_flag() {
    let webapp = desktop("omarchy-launch-webapp https://example.com/notes");
    let class = "StartupWMClass=chrome-example.com__notes-Default\n";
    let mime = "MimeType=x-scheme-handler/unknown;\n";
    for repair_first in [true, false] {
        let f = Fixture::new();
        let source = f.write(
            "system/applications/chromium.desktop",
            &desktop("chromium %U"),
        );
        let notes = f.write("data/applications/Notes.desktop", &webapp);
        let slack = f.write("data/applications/slack.desktop", &desktop("slack %U"));
        let mut setting = Setting::default();
        let mut installer = f.open();
        installer.setup(&mut setting).unwrap();

        // An Omarchy migration names the web app's window, xdg-settings
        // rewrites our generated override, and the user extends a command.
        let flagged = fs::read_to_string(&notes).unwrap() + class;
        fs::write(&notes, &flagged).unwrap();
        let chromium = f.root.join("data/applications/chromium.desktop");
        let rewritten = fs::read_to_string(&chromium).unwrap() + mime;
        fs::write(&chromium, &rewritten).unwrap();
        fs::set_permissions(&chromium, fs::Permissions::from_mode(0o600)).unwrap();
        let extended = desktop("slack --force-renderer-accessibility --extra %U");
        fs::write(&slack, &extended).unwrap();

        if repair_first {
            assert!(!status(&f.paths, &mut setting).unwrap().problems.is_empty());
            let report = installer.setup(&mut setting).unwrap();
            assert!(report.problems.is_empty(), "{:?}", report.problems);
            assert_eq!((report.changed, report.recognized), (0, 3));
            assert!(report.notes.iter().any(|n| n.starts_with("Kept 3 ")));
            assert!(status(&f.paths, &mut setting).unwrap().problems.is_empty());
            // An edited override is the user's: a package update leaves it be.
            fs::write(&source, desktop("chromium --package-update %U")).unwrap();
            let report = installer.setup(&mut setting).unwrap();
            assert!(report.problems.is_empty() && report.notes.is_empty());
            assert_eq!(report.changed, 0);
            for (path, text) in [(&notes, &flagged), (&chromium, &rewritten)] {
                assert_eq!(&fs::read_to_string(path).unwrap(), text);
            }
        }
        let undo = installer.uninstall(&mut setting).unwrap();
        assert!(undo.problems.is_empty(), "{:?}", undo.problems);
        assert!(installer.state.files.is_empty());
        assert_eq!(
            fs::read_to_string(&notes).unwrap(),
            format!("{webapp}{class}")
        );
        assert_eq!(
            fs::read_to_string(&chromium).unwrap(),
            desktop("chromium %U") + mime
        );
        assert_eq!(
            fs::metadata(&chromium).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // The flag in a command someone else rewrote was never provably ours.
        assert_eq!(fs::read_to_string(&slack).unwrap(), extended);
    }
}

#[test]
fn deleted_destinations_are_repaired_or_forgotten_instead_of_refused() {
    let f = Fixture::new();
    f.write("system/applications/slack.desktop", &desktop("slack"));
    let notes = f.write(
        "data/applications/Notes.desktop",
        &desktop("omarchy-launch-webapp https://example.com/notes"),
    );
    let mut setting = Setting::default();
    let mut installer = f.open();
    installer.setup(&mut setting).unwrap();
    let slack = f.root.join("data/applications/slack.desktop");
    let environment = f
        .root
        .join("config/environment.d/90-hyprcorrect-accessibility.conf");
    for path in [&notes, &slack, &environment] {
        fs::remove_file(path).unwrap();
    }
    let report = installer.setup(&mut setting).unwrap();
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(fs::read_to_string(&environment).unwrap(), ENVIRONMENT);
    assert!(fs::read_to_string(&slack).unwrap().contains(FLAG));
    // A launcher the user removed stays removed, through undo as well.
    fs::remove_file(&slack).unwrap();
    let undo = installer.uninstall(&mut setting).unwrap();
    assert!(undo.problems.is_empty(), "{:?}", undo.problems);
    assert!(installer.state.files.is_empty());
    assert!(!notes.exists() && !slack.exists() && !environment.exists());
}
