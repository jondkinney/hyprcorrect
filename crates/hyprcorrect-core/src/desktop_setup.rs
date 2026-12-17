//! Explicit desktop accessibility setup. Never called by daemon/plugin loading.
//!
//! Desktop files are data, never executed. Read at most 64 KiB per file, 8192
//! catalogue entries / 32 roots / 4 directory levels, and 16 MiB total. State is
//! private, bounded to 16 MiB and 512 managed files. Every change is journaled
//! before publication through secure_fs; edited destinations are left alone.

use crate::secure_fs::{self, ExpectedFile, Snapshot};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

const FILE_LIMIT: usize = 64 * 1024;
const STATE_LIMIT: usize = 16 * 1024 * 1024;
const FILE_COUNT: usize = 512;
const ENVIRONMENT: &str = "# Managed by hyprcorrect desktop setup. Applies to new sessions.\nQT_LINUX_ACCESSIBILITY_ALWAYS_ON=1\nGTK_A11Y=atspi\nACCESSIBILITY_ENABLED=1\nNO_AT_BRIDGE=0\n";
const UWSM: &str = "# Managed by hyprcorrect desktop setup. Applies to new sessions.\nexport QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1\nexport GTK_A11Y=atspi\nexport ACCESSIBILITY_ENABLED=1\nexport NO_AT_BRIDGE=0\n";
const FLAG: &str = "--force-renderer-accessibility";

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub data_dirs: Vec<PathBuf>,
    pub config_dirs: Vec<PathBuf>,
}

impl Paths {
    pub fn current() -> io::Result<Self> {
        let base =
            directories::BaseDirs::new().ok_or_else(|| invalid("cannot find home directory"))?;
        let dirs = |key: &str, default: &str| -> io::Result<Vec<PathBuf>> {
            let value = std::env::var(key).unwrap_or_else(|_| default.to_owned());
            if value.len() > 32768 {
                return Err(invalid("XDG directory list is too long"));
            }
            let paths: Vec<_> = value
                .split(':')
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .collect();
            if paths.len() > 32 || paths.iter().any(|p| !safe_path(p)) {
                return Err(invalid("XDG directories must be absolute, bounded paths"));
            }
            Ok(paths)
        };
        let paths = Self {
            config: base.config_dir().into(),
            data: base.data_dir().into(),
            state: base
                .state_dir()
                .ok_or_else(|| invalid("cannot find state directory"))?
                .join("hyprcorrect/desktop-setup"),
            data_dirs: dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share")?,
            config_dirs: dirs("XDG_CONFIG_DIRS", "/etc/xdg")?,
        };
        if [&paths.config, &paths.data, &paths.state]
            .iter()
            .any(|p| !safe_path(p))
        {
            return Err(invalid(
                "XDG paths must be absolute and contain no control characters",
            ));
        }
        Ok(paths)
    }

    fn target(&self, target: &Target) -> io::Result<PathBuf> {
        Ok(match target {
            Target::Environment => self
                .config
                .join("environment.d/90-hyprcorrect-accessibility.conf"),
            Target::Uwsm => self.config.join("uwsm/env.d/90-hyprcorrect-accessibility"),
            Target::Application(id) | Target::Autostart(id) => {
                validate_id(id)?;
                match target {
                    Target::Application(_) => self.data.join("applications").join(id),
                    _ => self.config.join("autostart").join(id),
                }
            }
        })
    }
}

fn safe_path(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().len() <= 4096
        && path.to_str().is_some_and(|p| !p.chars().any(unsafe_char))
        && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn unsafe_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn validate_id(id: &str) -> io::Result<()> {
    let path = Path::new(id);
    if id.len() > 1024
        || !id.ends_with(".desktop")
        || id.chars().any(unsafe_char)
        || path.components().count() > 5
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(invalid("invalid desktop file identifier"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Target {
    Environment,
    Uwsm,
    Application(String),
    Autostart(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    text: String,
    mode: u32,
}

impl Content {
    fn from_snapshot(s: &Snapshot) -> io::Result<Self> {
        Ok(Self {
            text: String::from_utf8(s.bytes.clone()).map_err(|_| invalid("file is not UTF-8"))?,
            mode: s.identity.permissions(),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Managed {
    target: Target,
    original: Option<Content>,
    installed: Option<Content>,
    // A write-ahead record allows recovery if setup exits between journal and
    // destination publication, including while refreshing a package override.
    pending: bool,
    previous: Option<Content>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    files: Vec<Managed>,
    toolkit_original: Option<bool>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            files: vec![],
            toolkit_original: None,
        }
    }
}

#[derive(Default, Debug)]
pub struct Report {
    pub changed: usize,
    pub managed: usize,
    pub recognized: usize,
    pub skipped_links: usize,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

/// How `Installer::rebase` settled a destination that changed behind the journal.
enum Drift {
    /// The entry stays as the later steps expect it: unchanged, a deleted
    /// session file to write again, or an edit left for `publish` to refuse.
    None,
    /// The journal now describes the edited launcher and how to undo our part.
    Adopted,
    /// The entry is gone: the edited launcher holds nothing provably ours.
    Released,
    /// The entry is gone: the user deleted the launcher.
    Deleted,
}

impl Drift {
    fn dropped(&self) -> bool {
        matches!(self, Self::Released | Self::Deleted)
    }
}

/// The production implementation uses bounded, fixed-argument gsettings calls.
/// Tests use a private setting store, never the user's desktop preferences.
pub trait Settings {
    fn get(&mut self) -> io::Result<bool>;
    fn set(&mut self, value: bool) -> io::Result<()>;
}

pub struct Installer {
    paths: Paths,
    state: State,
    revision: ExpectedFile,
    failed: bool,
    _lock: fs::File,
}

impl Installer {
    pub fn open(paths: Paths) -> io::Result<Self> {
        secure_fs::ensure_private_directory(&paths.state, true)?;
        let lock = secure_fs::lock_file(&paths.state.join("setup.lock"))?;
        let (state, revision) = read_state(&paths)?;
        Ok(Self {
            paths,
            state,
            revision,
            failed: false,
            _lock: lock,
        })
    }

    fn save(&mut self) -> io::Result<()> {
        let result = (|| {
            if self.failed || self.state.files.len() > FILE_COUNT {
                return Err(invalid(
                    "desktop setup state is unavailable or exceeds its limit",
                ));
            }
            let mut output = StateOutput(Vec::new());
            serde_json::to_writer(&mut output, &self.state).map_err(invalid)?;
            let path = self.paths.state.join("state.json");
            secure_fs::atomic_write_checked(&path, &output.0, 0o600, self.revision)?;
            self.revision = ExpectedFile::Matching(
                secure_fs::read_limited(&path, STATE_LIMIT)?
                    .ok_or_else(|| invalid("setup state disappeared"))?
                    .identity,
            );
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn publish(&mut self, index: usize) -> io::Result<bool> {
        if self.failed {
            return Err(invalid("setup journal failed; rerun setup to recover"));
        }
        let entry = &self.state.files[index];
        let path = self.paths.target(&entry.target)?;
        let snapshot = secure_fs::read_limited(&path, FILE_LIMIT)?;
        let actual = snapshot.as_ref().map(Content::from_snapshot).transpose()?;
        if actual == entry.installed {
            if entry.pending {
                self.state.files[index].pending = false;
                self.state.files[index].previous = None;
                self.save()?;
            }
            return Ok(false);
        }
        if !entry.pending || actual != entry.previous {
            return Err(invalid(format!(
                "{} changed since setup; left untouched",
                path.display()
            )));
        }
        if let Some(desired) = &entry.installed {
            secure_fs::atomic_write_checked(
                &path,
                desired.text.as_bytes(),
                desired.mode,
                snapshot.as_ref().map_or(ExpectedFile::Missing, |s| {
                    ExpectedFile::Matching(s.identity)
                }),
            )?;
        } else if let Some(snapshot) = snapshot {
            secure_fs::remove_file_checked(&path, snapshot.identity)?;
        }
        self.state.files[index].pending = false;
        self.state.files[index].previous = None;
        self.save()?;
        Ok(true)
    }

    fn manage(&mut self, target: Target, text: String) -> io::Result<bool> {
        if self.failed {
            return Err(invalid("setup journal failed; rerun setup to recover"));
        }
        let path = self.paths.target(&target)?;
        let snapshot = secure_fs::read_limited(&path, FILE_LIMIT)?;
        let actual = snapshot.as_ref().map(Content::from_snapshot).transpose()?;
        let desired = Some(Content {
            text,
            mode: actual.as_ref().map_or(0o644, |c| c.mode),
        });
        if actual == desired {
            return Ok(false);
        }
        let index = self.state.files.iter().position(|m| m.target == target);
        let index = if let Some(index) = index {
            if self.state.files[index].pending || actual != self.state.files[index].installed {
                return Err(invalid(format!(
                    "{} changed since setup; left untouched",
                    path.display()
                )));
            }
            self.state.files[index].previous = actual;
            self.state.files[index].installed = desired;
            self.state.files[index].pending = true;
            index
        } else {
            if self.state.files.len() >= FILE_COUNT {
                return Err(invalid("too many managed desktop files"));
            }
            self.state.files.push(Managed {
                target,
                original: actual.clone(),
                installed: desired,
                pending: true,
                previous: actual,
            });
            self.state.files.len() - 1
        };
        self.save()?;
        self.publish(index)
    }

    /// Bring the journal back in line with a destination that changed behind
    /// it, without writing to that destination. Other tools rewrite launchers
    /// too (Omarchy migrations, xdg-settings), and a journal that only accepts
    /// its own bytes refuses those files on every later run.
    fn rebase(&mut self, index: usize) -> io::Result<Drift> {
        let entry = &self.state.files[index];
        let launcher = matches!(entry.target, Target::Application(_) | Target::Autostart(_));
        let path = self.paths.target(&entry.target)?;
        let actual = secure_fs::read_limited(&path, FILE_LIMIT)?
            .as_ref()
            .map(Content::from_snapshot)
            .transpose()?;
        if actual == entry.installed || (entry.pending && actual == entry.previous) {
            return Ok(Drift::None);
        }
        let Some(actual) = actual else {
            // Deleted. A launcher is the user's to remove, so forget it. A
            // session file is ours to put back, over the backup it replaced.
            if launcher {
                self.state.files.remove(index);
            } else {
                let entry = &mut self.state.files[index];
                entry.installed = None;
                entry.pending = false;
                entry.previous = None;
            }
            self.save()?;
            return Ok(if launcher {
                Drift::Deleted
            } else {
                Drift::None
            });
        };
        // An edit that dropped the flag is a decision: publish reports it.
        if !launcher
            || patch_desktop(&actual.text).ok().flatten().as_deref() != Some(actual.text.as_str())
        {
            return Ok(Drift::None);
        }
        // The new backup is the edited file without the lines setup wrote, so
        // undo removes our flag and keeps the other edit. A generated override
        // that someone edited is the user's file from here on.
        let written = written(
            entry.original.as_ref().map(|c| c.text.as_str()),
            entry.installed.as_ref().map_or("", |c| c.text.as_str()),
        );
        let original = actual
            .text
            .split('\n')
            .map(|line| {
                written
                    .iter()
                    .find(|(new, _)| *new == line)
                    .map_or(line, |(_, old)| old.as_str())
            })
            .collect::<Vec<_>>()
            .join("\n");
        if original == actual.text
            || patch_desktop(&original).ok().flatten().as_deref() != Some(actual.text.as_str())
        {
            // Nothing in it is provably ours: the file, flag included, is the
            // user's, like any launcher that already had the flag.
            self.state.files.remove(index);
            self.save()?;
            return Ok(Drift::Released);
        }
        let entry = &mut self.state.files[index];
        entry.original = Some(Content {
            text: original,
            mode: actual.mode,
        });
        entry.installed = Some(actual);
        entry.pending = false;
        entry.previous = None;
        self.save()?;
        Ok(Drift::Adopted)
    }

    fn restore(&mut self, index: usize) -> io::Result<bool> {
        // Finish a interrupted publication first, so there is only one
        // recoverable destination revision at every step of uninstall.
        self.publish(index)?;
        let entry = &mut self.state.files[index];
        entry.previous = entry.installed.clone();
        entry.installed = entry.original.clone();
        entry.pending = true;
        self.save()?;
        let changed = self.publish(index)?;
        self.state.files.remove(index);
        self.save()?;
        Ok(changed)
    }

    pub fn setup(&mut self, settings: &mut impl Settings) -> io::Result<Report> {
        let mut report = Report::default();
        // Check the setting service before writing any new configuration.
        let was_enabled = settings.get()?;
        let mut kept = 0;
        let mut i = 0;
        while i < self.state.files.len() {
            match self.rebase(i) {
                Ok(drift) => {
                    kept += usize::from(matches!(drift, Drift::Adopted | Drift::Released));
                    if drift.dropped() {
                        // The next entry moved into this slot.
                        continue;
                    }
                    if let Err(error) = self.publish(i) {
                        report.problems.push(error.to_string());
                    }
                }
                Err(error) => report.problems.push(error.to_string()),
            }
            i += 1;
        }
        if kept != 0 {
            report.notes.push(format!(
                "Kept {kept} launcher(s) edited since setup as they are; they already have the accessibility flag."
            ));
        }
        if !was_enabled {
            if self.state.toolkit_original.is_none() {
                self.state.toolkit_original = Some(false);
                self.save()?;
            }
            settings.set(true)?;
            report.changed += 1;
        }
        for (target, text) in [(Target::Environment, ENVIRONMENT), (Target::Uwsm, UWSM)] {
            match self.manage(target, text.to_owned()) {
                Ok(changed) => report.changed += usize::from(changed),
                Err(error) => report.problems.push(error.to_string()),
            }
        }
        let catalogue = catalogue(&self.paths, &mut report)?;
        for (target, candidates) in &catalogue {
            let managed = self.state.files.iter().find(|m| &m.target == target);
            // A generated override must follow future package changes. A
            // pre-existing user override remains the authoritative source.
            let source = if managed.is_some_and(|m| m.original.is_none()) {
                candidates
                    .iter()
                    .find(|p| self.paths.target(target).as_ref().ok() != Some(p))
            } else {
                candidates.first()
            };
            let Some(source) = source else {
                continue;
            };
            let text = match secure_fs::read_limited_trusted(source, FILE_LIMIT)
                .and_then(|s| s.ok_or_else(|| invalid("desktop source disappeared")))
                .and_then(|s| Content::from_snapshot(&s))
            {
                Ok(content) => content.text,
                Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
                    report.skipped_links += 1;
                    continue;
                }
                Err(error) => {
                    report
                        .problems
                        .push(format!("{}: {error}", source.display()));
                    continue;
                }
            };
            match patch_desktop(&text) {
                Ok(Some(patched)) => {
                    report.recognized += 1;
                    match self.manage(target.clone(), patched) {
                        Ok(changed) => report.changed += usize::from(changed),
                        Err(error) => report.problems.push(error.to_string()),
                    }
                }
                Ok(None) => {
                    if let Some(index) = self
                        .state
                        .files
                        .iter()
                        .position(|m| &m.target == target && m.original.is_none())
                    {
                        match self.restore(index) {
                            Ok(changed) => report.changed += usize::from(changed),
                            Err(error) => report.problems.push(error.to_string()),
                        }
                    }
                }
                Err(error) => report
                    .problems
                    .push(format!("{}: {error}", source.display())),
            }
        }
        // Remove our generated override when the underlying package's launcher
        // disappears. Do not keep a removed application visible in menus.
        for i in (0..self.state.files.len()).rev() {
            let m = &self.state.files[i];
            if matches!(m.target, Target::Application(_) | Target::Autostart(_))
                && m.original.is_none()
            {
                let target_path = self.paths.target(&m.target)?;
                if catalogue
                    .get(&m.target)
                    .is_none_or(|paths| !paths.iter().any(|p| *p != target_path))
                {
                    match self.restore(i) {
                        Ok(changed) => report.changed += usize::from(changed),
                        Err(error) => report.problems.push(error.to_string()),
                    }
                }
            }
        }
        // A launcher refused above is refused again while scanning the catalogue.
        let mut seen = BTreeSet::new();
        report.problems.retain(|p| seen.insert(p.clone()));
        report.managed = self.state.files.len();
        Ok(report)
    }

    pub fn uninstall(&mut self, settings: &mut impl Settings) -> io::Result<Report> {
        let mut report = Report::default();
        for i in (0..self.state.files.len()).rev() {
            let restored = self.rebase(i).and_then(|drift| {
                if drift.dropped() {
                    Ok(false)
                } else {
                    self.restore(i)
                }
            });
            match restored {
                Ok(changed) => report.changed += usize::from(changed),
                Err(error) => report.problems.push(error.to_string()),
            }
        }
        if let Some(original) = self.state.toolkit_original {
            if settings.get()? != original {
                settings.set(original)?;
                report.changed += 1;
            }
            self.state.toolkit_original = None;
            self.save()?;
        }
        report.managed = self.state.files.len();
        Ok(report)
    }
}

struct StateOutput(Vec<u8>);
impl io::Write for StateOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > STATE_LIMIT.saturating_sub(self.0.len()) {
            return Err(invalid("desktop setup state exceeds 16 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn status(paths: &Paths, settings: &mut impl Settings) -> io::Result<Report> {
    let (state, _) = read_state(paths)?;
    let mut report = Report {
        managed: state.files.len(),
        ..Report::default()
    };
    if settings.get()? {
        report.notes.push("Toolkit accessibility: enabled".into());
    } else {
        report
            .problems
            .push("Toolkit accessibility is disabled; run desktop setup".into());
    }
    for target in [Target::Environment, Target::Uwsm] {
        let path = paths.target(&target)?;
        let expected = if target == Target::Environment {
            ENVIRONMENT
        } else {
            UWSM
        };
        if secure_fs::read_limited(&path, FILE_LIMIT)?
            .is_none_or(|s| s.bytes != expected.as_bytes())
        {
            report
                .problems
                .push(format!("{} needs setup", path.display()));
        }
    }
    for entry in &state.files {
        let path = paths.target(&entry.target)?;
        let actual = secure_fs::read_limited(&path, FILE_LIMIT)?
            .as_ref()
            .map(Content::from_snapshot)
            .transpose()?;
        if entry.pending || actual != entry.installed {
            report.problems.push(format!(
                "{} has a pending or changed setup entry",
                path.display()
            ));
        }
    }
    for (target, candidates) in catalogue(paths, &mut report)? {
        let generated = state
            .files
            .iter()
            .find(|m| m.target == target && m.original.is_none());
        let target_path = paths.target(&target)?;
        let source = if generated.is_some() {
            candidates.iter().find(|p| **p != target_path)
        } else {
            candidates.first()
        };
        let Some(path) = source else {
            report.problems.push(format!(
                "{} has a removed package source; rerun desktop setup",
                target_path.display()
            ));
            continue;
        };
        let result = secure_fs::read_limited_trusted(path, FILE_LIMIT)
            .and_then(|s| s.ok_or_else(|| invalid("desktop file disappeared")))
            .and_then(|s| Content::from_snapshot(&s));
        match result.and_then(|c| Ok((patch_desktop(&c.text)?, c.text))) {
            Ok((Some(patched), original)) => {
                report.recognized += 1;
                let expected = generated
                    .and_then(|m| m.installed.as_ref())
                    .map_or(original.as_str(), |c| c.text.as_str());
                if patched != expected {
                    report
                        .problems
                        .push(format!("{} needs accessibility setup", path.display()));
                }
            }
            Ok((None, _)) if generated.is_some() => report.problems.push(format!(
                "{} no longer needs an override; rerun desktop setup",
                target_path.display()
            )),
            Ok((None, _)) => {}
            Err(error) if error.raw_os_error() == Some(libc::ELOOP) => report.skipped_links += 1,
            Err(error) => report.problems.push(format!("{}: {error}", path.display())),
        }
    }
    Ok(report)
}

fn read_state(paths: &Paths) -> io::Result<(State, ExpectedFile)> {
    let Some(snapshot) = secure_fs::read_limited(&paths.state.join("state.json"), STATE_LIMIT)?
    else {
        return Ok((State::default(), ExpectedFile::Missing));
    };
    if snapshot.identity.permissions() & 0o077 != 0 {
        return Err(invalid("setup state must be private"));
    }
    let state: State = serde_json::from_slice(&snapshot.bytes).map_err(invalid)?;
    if state.version != 1 || state.files.len() > FILE_COUNT {
        return Err(invalid("unsupported or oversized setup state"));
    }
    let mut targets = BTreeSet::new();
    for file in &state.files {
        paths.target(&file.target)?;
        if !targets.insert(&file.target) {
            return Err(invalid("duplicate managed target"));
        }
        for c in [&file.original, &file.installed, &file.previous]
            .into_iter()
            .flatten()
        {
            if c.text.len() > FILE_LIMIT || c.mode & !0o777 != 0 || c.mode & 0o022 != 0 {
                return Err(invalid("invalid managed file"));
            }
        }
    }
    Ok((state, ExpectedFile::Matching(snapshot.identity)))
}

fn catalogue(paths: &Paths, report: &mut Report) -> io::Result<BTreeMap<Target, Vec<PathBuf>>> {
    // XDG identifies nested foo/bar.desktop as foo-bar.desktop. Retain the
    // chosen file's relative path for writes while honoring that precedence.
    let mut found: BTreeMap<Target, (Target, Vec<PathBuf>)> = BTreeMap::new();
    let mut total = 0;
    let mut bytes = 0u64;
    for (application, roots) in [
        (
            true,
            std::iter::once(&paths.data)
                .chain(&paths.data_dirs)
                .collect::<Vec<_>>(),
        ),
        (
            false,
            std::iter::once(&paths.config)
                .chain(&paths.config_dirs)
                .collect::<Vec<_>>(),
        ),
    ] {
        if roots.len() > 33 {
            return Err(invalid("too many catalogue roots"));
        }
        for root in roots {
            let base = root.join(if application {
                "applications"
            } else {
                "autostart"
            });
            let mut pending = vec![(base.clone(), 0)];
            while let Some((directory, depth)) = pending.pop() {
                let entries = match fs::read_dir(&directory) {
                    Ok(entries) => entries,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        report
                            .problems
                            .push(format!("{}: {e}", directory.display()));
                        continue;
                    }
                };
                for entry in entries {
                    total += 1;
                    if total > 8192 {
                        return Err(invalid("desktop catalogue exceeds 8192 entries"));
                    }
                    let entry = entry?;
                    let path = entry.path();
                    let kind = entry.file_type()?;
                    if kind.is_dir() && depth < 4 {
                        pending.push((path, depth + 1));
                        continue;
                    }
                    let Some(id) = path.strip_prefix(&base).ok().and_then(Path::to_str) else {
                        continue;
                    };
                    if !id.ends_with(".desktop") {
                        continue;
                    }
                    if validate_id(id).is_err() {
                        report.problems.push(
                            "Skipped desktop filename containing unsupported characters".into(),
                        );
                        continue;
                    }
                    // Record even unsafe/hidden overrides: never fall through a
                    // higher-priority user entry to a system launcher.
                    let target = if application {
                        Target::Application(id.into())
                    } else {
                        Target::Autostart(id.into())
                    };
                    let canonical = if application {
                        Target::Application(id.replace('/', "-"))
                    } else {
                        Target::Autostart(id.replace('/', "-"))
                    };
                    let (_, candidates) = found
                        .entry(canonical)
                        .or_insert_with(|| (target, Vec::new()));
                    if !candidates.contains(&path) {
                        candidates.push(path);
                    }
                    if kind.is_file() {
                        bytes = bytes.saturating_add(entry.metadata()?.len());
                    }
                    if bytes > STATE_LIMIT as u64 {
                        return Err(invalid("desktop catalogue exceeds 16 MiB"));
                    }
                }
            }
        }
    }
    Ok(found.into_values().collect())
}

#[derive(Debug)]
struct Token {
    value: String,
    end: usize,
}

// Decode the Desktop Entry string layer before its Exec quoting layer. Keep
// raw offsets so inserting one constant never rewrites quoting or field codes.
fn tokens(raw: &str) -> io::Result<Vec<Token>> {
    let mut chars = vec![];
    let mut iter = raw.char_indices();
    while let Some((start, c)) = iter.next() {
        let (value, end) = if c == '\\' {
            let (next, escaped) = iter
                .next()
                .ok_or_else(|| invalid("trailing desktop escape"))?;
            (
                match escaped {
                    '\\' => '\\',
                    's' => ' ',
                    't' => '\t',
                    'n' => '\n',
                    'r' => '\r',
                    _ => return Err(invalid("unsupported desktop escape")),
                },
                next + escaped.len_utf8(),
            )
        } else {
            (c, start + c.len_utf8())
        };
        chars.push((value, end));
    }
    let mut result = vec![];
    let mut i = 0;
    while i < chars.len() {
        if chars[i].0.is_whitespace() {
            i += 1;
            continue;
        }
        let mut quoted = false;
        let mut value = String::new();
        let mut end = chars[i].1;
        while i < chars.len() {
            let (c, at) = chars[i];
            if !quoted && c.is_whitespace() {
                break;
            }
            end = at;
            if c == '"' {
                quoted = !quoted;
            } else if c == '\\' {
                i += 1;
                let (c, at) = *chars
                    .get(i)
                    .ok_or_else(|| invalid("trailing Exec escape"))?;
                if !quoted || !matches!(c, '"' | '`' | '$' | '\\') {
                    return Err(invalid("unsupported Exec escape"));
                }
                value.push(c);
                end = at;
            } else {
                value.push(c);
            }
            i += 1;
        }
        if quoted {
            return Err(invalid("unclosed Exec quote"));
        }
        if result.len() >= 256 {
            return Err(invalid("too many Exec arguments"));
        }
        result.push(Token { value, end });
    }
    Ok(result)
}

fn executable(value: &str) -> &str {
    value.rsplit('/').next().unwrap_or(value)
}

fn chromium_program(name: &str) -> bool {
    matches!(
        name,
        "chromium"
            | "chromium-browser"
            | "chrome"
            | "google-chrome"
            | "google-chrome-stable"
            | "google-chrome-beta"
            | "google-chrome-unstable"
            | "brave"
            | "brave-browser"
            | "brave-browser-beta"
            | "brave-browser-nightly"
            | "vivaldi"
            | "vivaldi-stable"
            | "vivaldi-snapshot"
            | "microsoft-edge"
            | "microsoft-edge-stable"
            | "microsoft-edge-beta"
            | "microsoft-edge-dev"
            | "slack"
            | "discord"
            | "discord-canary"
            | "discord-ptb"
            | "Discord"
            | "signal-desktop"
            | "obsidian"
            | "typora"
            | "code"
            | "code-insiders"
            | "codium"
            | "vscodium"
            | "cursor"
            | "element-desktop"
            | "electron"
    ) || name
        .strip_prefix("electron")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit()))
}

fn patch_exec(raw: &str) -> io::Result<Option<String>> {
    let args = match tokens(raw) {
        Ok(args) => args,
        Err(_) => return Ok(None),
    };
    let mut i = 0;
    loop {
        let Some(arg) = args.get(i) else {
            return Ok(None);
        };
        match executable(&arg.value) {
            "env" => {
                i += 1;
                if args.get(i).is_some_and(|t| t.value == "--") {
                    i += 1;
                }
                while args
                    .get(i)
                    .is_some_and(|t| t.value.contains('=') && !t.value.starts_with('-'))
                {
                    i += 1;
                }
            }
            "uwsm-app" => {
                i += 1;
                if args.get(i).is_some_and(|t| t.value == "--") {
                    i += 1;
                }
            }
            _ => break,
        }
    }
    let name = executable(&args[i].value);
    let insertion = if chromium_program(name) {
        i
    } else if name == "omarchy-launch-webapp"
        && args.get(i + 1).is_some_and(|a| !a.value.starts_with('-'))
    {
        i + 1
    } else if name == "omarchy"
        && args.get(i + 1).is_some_and(|a| a.value == "launch")
        && args.get(i + 2).is_some_and(|a| a.value == "webapp")
        && args.get(i + 3).is_some_and(|a| !a.value.starts_with('-'))
    {
        i + 3
    } else {
        return Ok(None);
    };
    if args.iter().any(|t| {
        matches!(
            t.value.as_str(),
            "--disable-renderer-accessibility"
                | "NO_AT_BRIDGE=1"
                | "ACCESSIBILITY_ENABLED=0"
                | "GNOME_ACCESSIBILITY=0"
                | "QT_ACCESSIBILITY=0"
        )
    }) {
        return Err(invalid(
            "launcher explicitly disables accessibility; left untouched",
        ));
    }
    for token in args
        .iter()
        .skip(insertion + 1)
        .take_while(|a| a.value != "--")
    {
        if token.value == FLAG || token.value == format!("{FLAG}=complete") {
            return Ok(Some(raw.into()));
        }
        if token.value.starts_with(&format!("{FLAG}=")) {
            return Err(invalid(
                "launcher requests limited accessibility; left untouched",
            ));
        }
    }
    let at = args[insertion].end;
    Ok(Some(format!("{} {FLAG}{}", &raw[..at], &raw[at..])))
}

/// The command `patch_exec` turned into `raw` by adding the flag, if it did.
fn unpatch_exec(raw: &str) -> Option<String> {
    let flag = format!(" {FLAG}");
    let at = tokens(raw)
        .ok()?
        .iter()
        .map(|t| t.end)
        .find(|&end| raw[end..].starts_with(&flag))?;
    let command = format!("{}{}", &raw[..at], &raw[at + flag.len()..]);
    (patch_exec(&command).ok().flatten().as_deref() == Some(raw)).then_some(command)
}

/// The lines setup wrote into `installed`, each with the line it replaced. A
/// generated override has no backup to compare with, but every flag in it sits
/// where `patch_exec` puts one.
fn written<'a>(original: Option<&str>, installed: &'a str) -> Vec<(&'a str, String)> {
    let lines = installed.split('\n');
    match original {
        Some(original) if original.split('\n').count() == lines.clone().count() => lines
            .zip(original.split('\n'))
            .filter(|(new, old)| new != old)
            .map(|(new, old)| (new, old.to_owned()))
            .collect(),
        Some(_) => vec![],
        None => lines
            .filter_map(|new| {
                let command = unpatch_exec(new.strip_prefix("Exec=")?)?;
                Some((new, format!("Exec={command}")))
            })
            .collect(),
    }
}

/// None means an unrecognized/hidden launcher, not an inaccessible application.
fn patch_desktop(source: &str) -> io::Result<Option<String>> {
    if source.len() > FILE_LIMIT {
        return Err(invalid("desktop file exceeds 64 KiB"));
    }
    if source
        .chars()
        .any(|c| unsafe_char(c) && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid("desktop file contains control or bidi characters"));
    }
    let mut section = "";
    let mut app_type = false;
    let mut recognized = false;
    let mut patches = vec![];
    let mut start = 0;
    let mut keys = BTreeSet::new();
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed;
        } else if section == "[Desktop Entry]" || section.starts_with("[Desktop Action ") {
            if let Some((key, value)) = trimmed.split_once('=') {
                if matches!(key, "Exec" | "Type" | "Hidden" | "DBusActivatable")
                    && !keys.insert((section, key))
                {
                    return Err(invalid("duplicate desktop key"));
                }
                if section == "[Desktop Entry]" {
                    if key == "Hidden" && value == "true" {
                        return Ok(None);
                    }
                    if key == "Type" {
                        app_type = value == "Application";
                    }
                    if key == "DBusActivatable" && value == "true" {
                        patches.push((
                            start + key.len() + 1,
                            start + trimmed.len(),
                            "false".to_owned(),
                        ));
                    }
                }
                if key == "Exec" {
                    if let Some(patched) = patch_exec(value)? {
                        if section == "[Desktop Entry]" {
                            recognized = true;
                        }
                        patches.push((start + key.len() + 1, start + trimmed.len(), patched));
                    }
                }
            }
        }
        start += line.len();
    }
    if !app_type || !recognized {
        return Ok(None);
    }
    let mut result = source.to_owned();
    for (start, end, replacement) in patches.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    if result.len() > FILE_LIMIT {
        return Err(invalid("desktop file plus flags exceeds 64 KiB"));
    }
    Ok(Some(result))
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests;
