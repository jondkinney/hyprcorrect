//! Explicit shell setup. Reads at most 256 KiB from an owned regular profile,
//! backs it up before changes, then publishes against that exact revision.
//! Only our marked block is replaced or removed; profiles are never executed.

use crate::secure_fs::{self, ExpectedFile};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const MAX_PROFILE_BYTES: usize = 256 * 1024;
const BEGIN: &str = "# >>> hyprcorrect shell integration >>>";
const END: &str = "# <<< hyprcorrect shell integration <<<";

#[derive(Clone, Copy)]
pub enum Shell {
    Bash,
    Zsh,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }

    fn profile(self) -> io::Result<PathBuf> {
        let base =
            directories::BaseDirs::new().ok_or_else(|| invalid("cannot find home directory"))?;
        Ok(match self {
            Self::Bash => base.home_dir().join(".bashrc"),
            Self::Zsh => std::env::var_os("ZDOTDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.home_dir().to_owned())
                .join(".zshrc"),
        })
    }
}

pub struct Outcome {
    pub profile: PathBuf,
    pub changed: bool,
    pub backup: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Missing,
    Configured,
    NeedsRepair,
}

/// Inspect the saved managed block without executing or writing the profile.
/// This cannot establish whether an existing shell has sourced the block, or
/// whether earlier user code returns before it. Manual integrations aren't claimed.
pub fn status(shell: Shell) -> io::Result<Status> {
    let executable = std::env::current_exe()?;
    std::fs::metadata(&executable).map_err(|_| {
        invalid("reopen Preferences before checking shell integration after an update")
    })?;
    status_at(&shell.profile()?, shell, &executable)
}

fn status_at(profile: &Path, shell: Shell, executable: &Path) -> io::Result<Status> {
    let Some(snapshot) = secure_fs::read_limited(profile, MAX_PROFILE_BYTES)? else {
        return Ok(Status::Missing);
    };
    let Some(range) = marked_range(&snapshot.bytes)? else {
        return Ok(Status::Missing);
    };
    Ok(if snapshot.bytes[range] == block(shell, executable)? {
        Status::Configured
    } else {
        Status::NeedsRepair
    })
}

pub fn configure(shell: Shell, install: bool) -> io::Result<Outcome> {
    let executable = install.then(std::env::current_exe).transpose()?;
    if let Some(path) = &executable {
        // A daemon whose executable was replaced cannot install a durable
        // source line pointing at its deleted inode. A restart resolves this.
        std::fs::metadata(path)
            .map_err(|_| invalid("restart Hyprcorrect before setting up shell integration"))?;
    }
    configure_at(&shell.profile()?, shell, executable.as_deref())
}

/// Quote a literal executable path for Bash/Zsh source code.
pub fn quote_executable(path: &Path) -> io::Result<String> {
    let value = path
        .to_str()
        .ok_or_else(|| invalid("binary path is not UTF-8"))?;
    if !path.is_absolute()
        || value.len() > 4096
        || value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(invalid(
            "binary path must be absolute and contain no control or bidi characters",
        ));
    }
    Ok(format!("'{}'", value.replace('\'', "'\\''")))
}

fn block(shell: Shell, executable: &Path) -> io::Result<Vec<u8>> {
    let path = quote_executable(executable)?;
    Ok(format!(
        "\n{BEGIN}\nif [[ $- == *i* && -x {path} ]]; then\n  source <({path} input init {})\nfi\n{END}\n",
        shell.name()
    ).into_bytes())
}

fn marked_range(bytes: &[u8]) -> io::Result<Option<Range<usize>>> {
    let positions = |marker: &str| -> Vec<usize> {
        bytes
            .windows(marker.len())
            .enumerate()
            .filter_map(|(i, window)| (window == marker.as_bytes()).then_some(i))
            .take(2)
            .collect()
    };
    let starts = positions(BEGIN);
    let ends = positions(END);
    match (starts.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        ([start], [end])
            if *start > 0
                && start < end
                && bytes[*start - 1] == b'\n'
                && bytes.get(start + BEGIN.len()) == Some(&b'\n')
                && bytes[*end - 1] == b'\n'
                && bytes.get(end + END.len()) == Some(&b'\n') =>
        {
            Ok(Some(start - 1..end + END.len() + 1))
        }
        _ => Err(invalid(
            "shell integration markers were edited or duplicated; repair them before setup",
        )),
    }
}

fn configure_at(profile: &Path, shell: Shell, executable: Option<&Path>) -> io::Result<Outcome> {
    let snapshot = secure_fs::read_limited(profile, MAX_PROFILE_BYTES)?;
    let original = snapshot.as_ref().map_or(&[][..], |s| s.bytes.as_slice());
    let range = marked_range(original)?;
    let mut updated = original.to_vec();
    let replacement = executable
        .map(|exe| block(shell, exe))
        .transpose()?
        .unwrap_or_default();
    if let Some(range) = range {
        updated.splice(range, replacement);
    } else if executable.is_some() {
        updated.extend_from_slice(&replacement);
    }
    if updated.len() > MAX_PROFILE_BYTES {
        return Err(invalid("shell profile plus integration exceeds 256 KiB"));
    }
    let mut outcome = Outcome {
        profile: profile.into(),
        changed: updated != original,
        backup: None,
    };
    if !outcome.changed {
        return Ok(outcome);
    }
    if snapshot.is_some() {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|e| invalid(&e.to_string()))?;
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut name = profile
            .file_name()
            .ok_or_else(|| invalid("profile has no filename"))?
            .to_owned();
        name.push(format!(".hyprcorrect-backup-{suffix}"));
        let backup = profile.with_file_name(name);
        secure_fs::atomic_write_checked(&backup, original, 0o600, ExpectedFile::Missing)?;
        outcome.backup = Some(backup);
    }
    let expected = snapshot.as_ref().map_or(ExpectedFile::Missing, |s| {
        ExpectedFile::Matching(s.identity)
    });
    let mode = snapshot
        .as_ref()
        .map_or(0o600, |s| s.identity.permissions());
    secure_fs::atomic_write_checked(profile, &updated, mode, expected)?;
    Ok(outcome)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).unwrap();
            let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("hyprcorrect-shell-setup-{suffix}"));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
        fn profile(&self) -> PathBuf {
            self.0.join(".bashrc")
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn status_distinguishes_missing_current_and_changed_blocks_without_writes() {
        let dir = Directory::new();
        let profile = dir.profile();
        let exe = Path::new("/test/hyprcorrect");
        assert_eq!(
            status_at(&profile, Shell::Bash, exe).unwrap(),
            Status::Missing
        );
        assert!(!profile.exists());
        // Profiles are only read as data: even commands before the block aren't run.
        fs::write(&profile, b"exit 1\n").unwrap();
        assert_eq!(
            status_at(&profile, Shell::Bash, exe).unwrap(),
            Status::Missing
        );
        configure_at(&profile, Shell::Bash, Some(exe)).unwrap();
        let before = fs::read(&profile).unwrap();
        let modified = fs::metadata(&profile).unwrap().modified().unwrap();
        assert_eq!(
            status_at(&profile, Shell::Bash, exe).unwrap(),
            Status::Configured
        );
        assert_eq!(
            status_at(&profile, Shell::Zsh, exe).unwrap(),
            Status::NeedsRepair
        );
        assert_eq!(
            status_at(&profile, Shell::Bash, Path::new("/new/app")).unwrap(),
            Status::NeedsRepair
        );
        assert_eq!(fs::read(&profile).unwrap(), before);
        assert_eq!(
            fs::metadata(&profile).unwrap().modified().unwrap(),
            modified
        );
        fs::write(&profile, format!("\n{BEGIN}\n")).unwrap();
        assert!(status_at(&profile, Shell::Bash, exe).is_err());
        fs::remove_file(&profile).unwrap();
        symlink(dir.0.join("elsewhere"), &profile).unwrap();
        assert!(status_at(&profile, Shell::Bash, exe).is_err());
    }

    #[test]
    fn setup_is_idempotent_keeps_content_and_mode_and_removes_only_its_block() {
        for original in [
            b"# my settings\nalias hi='echo hello'".as_slice(),
            b"# trailing newline\n",
            b"# non-UTF8 \xff\n",
        ] {
            let dir = Directory::new();
            let profile = dir.profile();
            fs::write(&profile, original).unwrap();
            fs::set_permissions(&profile, fs::Permissions::from_mode(0o640)).unwrap();
            let first = configure_at(
                &profile,
                Shell::Bash,
                Some(Path::new("/usr/bin/hyprcorrect")),
            )
            .unwrap();
            assert!(first.changed);
            assert_eq!(fs::read(first.backup.unwrap()).unwrap(), original);
            assert_eq!(
                fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
                0o640
            );
            assert!(
                !configure_at(
                    &profile,
                    Shell::Bash,
                    Some(Path::new("/usr/bin/hyprcorrect"))
                )
                .unwrap()
                .changed
            );
            let mut edited = fs::read(&profile).unwrap();
            edited.extend_from_slice(b"# added later\n");
            fs::write(&profile, edited).unwrap();
            configure_at(&profile, Shell::Bash, None).unwrap();
            assert_eq!(
                fs::read(&profile).unwrap(),
                [original, b"# added later\n"].concat()
            );
            assert!(!configure_at(&profile, Shell::Bash, None).unwrap().changed);
        }
    }

    #[test]
    fn new_install_and_executable_relocation_keep_a_single_block() {
        let dir = Directory::new();
        let profile = dir.profile();
        assert!(!configure_at(&profile, Shell::Bash, None).unwrap().changed);
        assert!(!profile.exists());
        assert!(
            configure_at(&profile, Shell::Bash, Some(Path::new("/old/hyprcorrect")))
                .unwrap()
                .backup
                .is_none()
        );
        configure_at(&profile, Shell::Bash, Some(Path::new("/new/hyprcorrect"))).unwrap();
        assert_eq!(
            fs::read(&profile).unwrap(),
            block(Shell::Bash, Path::new("/new/hyprcorrect")).unwrap()
        );
    }

    #[test]
    fn malformed_markers_and_oversized_profiles_are_unchanged() {
        let dir = Directory::new();
        let profile = dir.profile();
        for original in [
            format!("\n{BEGIN}\n").into_bytes(),
            block(Shell::Bash, Path::new("/bin/hyprcorrect"))
                .unwrap()
                .repeat(2),
            vec![b'x'; MAX_PROFILE_BYTES],
            vec![b'x'; MAX_PROFILE_BYTES + 1],
        ] {
            fs::write(&profile, &original).unwrap();
            assert!(
                configure_at(&profile, Shell::Bash, Some(Path::new("/bin/hyprcorrect"))).is_err()
            );
            assert_eq!(fs::read(&profile).unwrap(), original);
        }
    }

    #[test]
    fn links_fifos_and_unsafe_modes_are_refused_without_changing_targets() {
        let dir = Directory::new();
        let profile = dir.profile();
        let target = dir.0.join("target");
        fs::write(&target, b"keep me").unwrap();
        symlink(&target, &profile).unwrap();
        assert!(configure_at(&profile, Shell::Bash, Some(Path::new("/bin/hyprcorrect"))).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        fs::remove_file(&profile).unwrap();
        let name = std::ffi::CString::new(profile.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(configure_at(&profile, Shell::Bash, None).is_err());
        fs::remove_file(&profile).unwrap();
        fs::write(&profile, b"keep me").unwrap();
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(configure_at(&profile, Shell::Bash, Some(Path::new("/bin/hyprcorrect"))).is_err());
        assert_eq!(fs::read(&profile).unwrap(), b"keep me");
    }

    #[test]
    fn executable_paths_are_literal_and_controls_are_rejected() {
        let quoted =
            quote_executable(Path::new("/some path/'$(touch never)`/hyprcorrect")).unwrap();
        assert_eq!(quoted, "'/some path/'\\''$(touch never)`/hyprcorrect'");
        for path in ["relative", "/bin/new\nline", "/bin/\u{202e}hidden"] {
            assert!(quote_executable(Path::new(path)).is_err());
        }
    }

    #[test]
    fn managed_block_loads_in_real_bash_and_skips_a_removed_binary() {
        use std::process::Command;
        use std::time::Duration;

        // The Bash integration needs Bash 4: its widgets read READLINE_LINE,
        // and Bash 3.2 (macOS's /bin/bash) reads nothing from the block's
        // `source <(...)`. There is nothing to load there, so nothing to test.
        let major = Command::new("/bin/bash")
            .args([
                "--noprofile",
                "--norc",
                "-c",
                "printf %s \"${BASH_VERSINFO[0]}\"",
            ])
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|text| text.trim().parse::<u32>().ok());
        if major.is_none_or(|major| major < 4) {
            eprintln!("skipped: /bin/bash is older than Bash 4 ({major:?})");
            return;
        }

        let dir = Directory::new();
        let binary = dir.0.join("app ' $(false) `false`");
        fs::write(&binary, b"#!/bin/sh\n[ \"$1 $2 $3\" = 'input init bash' ] || exit 1\nprintf '%s\\n' 'HYPRCORRECT_SETUP_TEST_LOADED=1'\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let profile = dir.profile();
        configure_at(&profile, Shell::Bash, Some(&binary)).unwrap();
        let run = |assertion: &str| {
            let mut command = Command::new("/bin/bash");
            command
                .args(["--noprofile", "--rcfile"])
                .arg(&profile)
                .args(["-ic", assertion]);
            crate::bounded_process::output(&mut command, Duration::from_secs(3), 4096, 4096)
                .unwrap()
        };
        assert!(
            run("test \"$HYPRCORRECT_SETUP_TEST_LOADED\" = 1")
                .status
                .success()
        );
        fs::remove_file(&binary).unwrap();
        assert!(
            run("test -z \"${HYPRCORRECT_SETUP_TEST_LOADED-}\"")
                .status
                .success()
        );
    }

    #[test]
    fn a_profile_exactly_at_the_final_limit_is_supported() {
        let dir = Directory::new();
        let profile = dir.profile();
        let binary = Path::new("/bin/hyprcorrect");
        let original = vec![b'#'; MAX_PROFILE_BYTES - block(Shell::Bash, binary).unwrap().len()];
        fs::write(&profile, &original).unwrap();
        configure_at(&profile, Shell::Bash, Some(binary)).unwrap();
        assert_eq!(
            fs::metadata(&profile).unwrap().len(),
            MAX_PROFILE_BYTES as u64
        );
        configure_at(&profile, Shell::Bash, None).unwrap();
        assert_eq!(fs::read(profile).unwrap(), original);
    }
}
