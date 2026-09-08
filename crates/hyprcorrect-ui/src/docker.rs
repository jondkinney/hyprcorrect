//! One-click LanguageTool-in-Docker installer and status probe.
//!
//! DESIGN.md keeps LanguageTool as a configure-a-URL provider — the
//! daemon never embeds it. This module is a *UX* layer on top of that:
//! it shells out to `docker` so users who don't already self-host can
//! get a working server with one click, and probes the configured URL
//! so users who *do* already self-host (any image, any name, native
//! install) see "running" instead of being nagged to install ours.
//!
//! Detection layers (in order of authority):
//! 1. HTTP probe of the configured URL — if LanguageTool answers, it
//!    is up, regardless of how it is hosted.
//! 2. `docker ps` for our named container ([`CONTAINER`]) — drives
//!    Start / Stop / Remove buttons.
//! 3. `docker ps --filter ancestor=<image>` for any container running
//!    the same image — lets us recognize an existing LT container the
//!    user runs with a different name (informational; we don't take
//!    lifecycle control of containers we didn't create).
//!
//! All checks run on a background thread via [`spawn_status_probe`];
//! the probe takes up to ~2 s on a cold URL and would stutter the UI
//! if done inline.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Container name we own. Predictable so we can check / start / stop
/// it without persisting a docker ID.
pub const CONTAINER: &str = "hyprcorrect-languagetool";
/// Reviewed multi-architecture image index. Pinning the digest prevents an
/// explicit Install from executing whatever a mutable `latest` tag later
/// points at. The image listens on 8010.
pub const IMAGE: &str =
    "erikvl87/languagetool@sha256:ef8fa12cbd485166c9ceeb7139d76d56d07707a624da6bb1fc1fbb5411750527";
/// Internal port the image binds inside the container.
const IMAGE_PORT: u16 = 8010;
/// Probe timeout for the URL check. Short enough that the UI stays
/// responsive even when the configured URL points at a dead host.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const DOCKER_PULL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const DOCKER_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const DOCKER_OUTPUT_LIMIT: usize = 64 * 1024;
const DOCKER_PULL_LINE_LIMIT: usize = 8 * 1024;
const DOCKER_PULL_LAYER_LIMIT: usize = 512;

/// Combined status of "is LanguageTool available to hyprcorrect right
/// now". The URL probe is the authoritative signal — if it passes,
/// the user's daemon will be able to reach LT regardless of what
/// (or whether) docker has anything to do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageToolStatus {
    /// HTTP probe succeeded. `managed_container_running` is true if
    /// our named container ([`CONTAINER`]) is also up — in that case
    /// the UI offers Stop / Remove. False means the URL is served by
    /// something we don't manage (another container, native install,
    /// remote host) and we leave it alone.
    Reachable {
        managed_container_running: bool,
        /// The local system socket requires authentication for lifecycle actions.
        docker_auth_required: bool,
    },
    /// URL doesn't answer. Drives the Install / Start UI.
    Unreachable(DockerState),
}

/// What `docker` knows about our local situation when the URL isn't
/// answering. Only consulted from inside
/// [`LanguageToolStatus::Unreachable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerState {
    /// `docker` binary is not on PATH — user needs to install it.
    NotInstalled,
    /// The local system socket requires an explicit polkit authorization.
    AuthenticationRequired,
    /// docker present but the daemon isn't responding (e.g. socket
    /// permission denied, daemon stopped). Surface the raw error so
    /// the user has a hint.
    DockerUnavailable(String),
    /// docker is up; no container by [`CONTAINER`] exists, and no
    /// container running the canonical image either.
    AbsentContainer,
    /// Our named container exists but is stopped.
    ContainerStopped,
    /// Our named container exists and is running, but the URL probe
    /// still failed. Usually means a port-mapping mismatch between
    /// the configured URL and the container's `-p` flag.
    ContainerRunning,
    /// A container running [`IMAGE`] exists under a different name —
    /// the user installed LT separately, probably stopped, or it is
    /// listening on a different port than the URL. Pure informational;
    /// no lifecycle controls because we did not create it.
    ForeignContainer { name: String, running: bool },
}

/// What kind of docker operation is currently in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Install,
    Start,
    Stop,
    Remove,
    /// Recreate the container with the n-gram data mounted.
    EnableNgrams,
    /// Recreate the container without n-grams and delete the downloaded
    /// data folder.
    RemoveNgrams,
}

impl OpKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => "Pulling image and starting container…",
            Self::Start => "Starting container…",
            Self::Stop => "Stopping container…",
            Self::Remove => "Removing container…",
            Self::EnableNgrams => "Recreating the container with n-grams…",
            Self::RemoveNgrams => "Removing n-grams and deleting the data…",
        }
    }
}

/// Combined result of a status probe: reachability/lifecycle plus whether
/// the *managed* container is running with the n-gram dataset mounted
/// (`Some(true)`/`Some(false)`), or `None` when there's no managed
/// container to inspect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub status: LanguageToolStatus,
    pub ngrams: Option<bool>,
    /// Host path mounted at `/ngrams` in the running container, recovered
    /// via `docker inspect`. The container is the source of truth (it
    /// survives restarts), so this lets the UI re-display — and re-persist
    /// — an n-gram folder the config forgot. `None` unless n-grams are on.
    pub ngram_mount: Option<String>,
}

/// Result reported by the background worker — `Ok(())` on success,
/// `Err(msg)` with the docker stderr or our wrapper error.
pub type OpResult = Result<(), String>;

/// Live phase of an in-flight op, for the prefs progress bar. Only
/// [`install`] drives the two image phases; every other op stays
/// `Working` (rendered as an indeterminate bar with the op's label).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpProgress {
    /// Generic "busy" — no sub-phases.
    Working,
    /// Pulling the image. `total` is the layer count once known (0 until
    /// the first layers are announced), `done` the layers finished.
    Pulling { done: usize, total: usize },
    /// Image is local; the container is starting.
    Starting,
}

/// Handle to a background docker operation. Drop = forget; the worker
/// thread runs to completion regardless. Use [`OpHandle::poll`] each
/// frame to pick up the result, and [`OpHandle::progress`] for the bar.
pub struct OpHandle {
    kind: OpKind,
    result: Arc<Mutex<Option<OpResult>>>,
    progress: Arc<Mutex<OpProgress>>,
}

impl OpHandle {
    pub fn kind(&self) -> OpKind {
        self.kind
    }

    /// Returns `Some(result)` once the worker thread finishes, `None`
    /// while it's still running.
    pub fn poll(&self) -> Option<OpResult> {
        self.result.lock().ok().and_then(|mut g| g.take())
    }

    /// Current phase of the op, for driving the progress bar.
    pub fn progress(&self) -> OpProgress {
        self.progress
            .lock()
            .map(|g| *g)
            .unwrap_or(OpProgress::Working)
    }
}

/// Handle to a background status probe (URL probe + docker
/// inspection). Same poll pattern as [`OpHandle`].
pub struct StatusHandle {
    result: Arc<Mutex<Option<ProbeResult>>>,
}

impl StatusHandle {
    pub fn poll(&self) -> Option<ProbeResult> {
        self.result.lock().ok().and_then(|mut g| g.take())
    }
}

/// Spawn a background probe: HTTP-checks `url`, then if needed asks
/// docker. Returns immediately; poll the handle each frame.
pub fn spawn_status_probe(url: String) -> StatusHandle {
    let result = Arc::new(Mutex::new(None));
    let result_for_thread = Arc::clone(&result);
    thread::Builder::new()
        .name("hyprcorrect-lt-probe".into())
        .spawn(move || {
            let res = probe_status_blocking(&url);
            if let Ok(mut g) = result_for_thread.lock() {
                *g = Some(res);
            }
        })
        .ok();
    StatusHandle { result }
}

fn probe_status_blocking(url: &str) -> ProbeResult {
    let status = if probe_url(url) {
        let docker = check_docker_state();
        let managed_container_running = matches!(docker, DockerState::ContainerRunning);
        LanguageToolStatus::Reachable {
            managed_container_running,
            docker_auth_required: matches!(docker, DockerState::AuthenticationRequired)
                && local_server_url(url),
        }
    } else {
        LanguageToolStatus::Unreachable(check_docker_state())
    };
    let ngrams = managed_ngrams();
    ProbeResult {
        status,
        ngrams,
        // Only inspect mounts when n-grams are actually on — that's the
        // only time the path is worth recovering.
        ngram_mount: (ngrams == Some(true)).then(managed_ngram_mount).flatten(),
    }
}

/// Whether *our* container is configured with the n-gram dataset, by
/// inspecting its env for `langtool_languageModel`. `None` when the
/// managed container doesn't exist (nothing to inspect).
fn managed_ngrams() -> Option<bool> {
    let output = run_bounded_command(
        "docker",
        &["inspect", "--format", "{{json .Config.Env}}", CONTAINER],
    )
    .ok()?;
    if !output.status.success() {
        return None; // no such container
    }
    let env = String::from_utf8_lossy(&output.stdout);
    Some(env.contains("langtool_languageModel"))
}

/// Host path bind-mounted at `/ngrams` in our container, via `docker
/// inspect`. Used to recover an n-gram folder the config forgot — the
/// container records it and survives restarts. `None` when the container
/// or the mount is absent.
fn managed_ngram_mount() -> Option<String> {
    let output = run_bounded_command(
        "docker",
        &[
            "inspect",
            "--format",
            r#"{{range .Mounts}}{{if eq .Destination "/ngrams"}}{{.Source}}{{end}}{{end}}"#,
            CONTAINER,
        ],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let src = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!src.is_empty()).then_some(src)
}

/// Hit `<url>/v2/languages` — LanguageTool's no-parameter GET endpoint
/// — and return true if the response looks like LT. Used as the
/// authoritative "is something there" signal regardless of how the
/// server is hosted.
fn probe_url(url: &str) -> bool {
    let base = url.trim().trim_end_matches('/');
    if base.is_empty() {
        return false;
    }
    let endpoint = format!("{base}/v2/languages");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(PROBE_TIMEOUT)
        .timeout_read(PROBE_TIMEOUT)
        .timeout_write(PROBE_TIMEOUT)
        .build();
    match agent.get(&endpoint).call() {
        Ok(resp) => resp.status() == 200,
        Err(_) => false,
    }
}

/// Inspect docker for our container (and, as a fallback, any
/// container running the canonical LT image). Cheap; safe to call on
/// every probe.
fn check_docker_state() -> DockerState {
    // `docker version` is the canonical "is the daemon reachable"
    // probe — it both verifies the binary is on PATH and that we can
    // talk to the socket.
    let probe = run_bounded_command("docker", &["version", "--format", "{{.Server.Version}}"]);
    let probe = match probe {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return DockerState::NotInstalled;
        }
        Err(e) => return DockerState::DockerUnavailable(e.to_string()),
    };
    if !probe.status.success() {
        if local_socket_denied(&probe.stderr) {
            return DockerState::AuthenticationRequired;
        }
        let stderr = String::from_utf8_lossy(&probe.stderr);
        let msg = stderr.lines().next().unwrap_or("").trim().to_string();
        let msg = if msg.is_empty() {
            "docker daemon not reachable".into()
        } else {
            msg
        };
        return DockerState::DockerUnavailable(msg);
    }

    // First: is *our* container around? `name=^CONTAINER$` anchors
    // so a partial match like `hyprcorrect-languagetool-old` doesn't
    // hijack the slot.
    if let Some(state) = inspect_container_state(&format!("name=^{CONTAINER}$")) {
        return match state.as_str() {
            "running" => DockerState::ContainerRunning,
            _ => DockerState::ContainerStopped,
        };
    }

    // Otherwise: is *any* container running the canonical image?
    // Catches the case the user opened — they installed LT under a
    // different container name and we'd otherwise miss it.
    if let Some(found) = find_container_by_image(IMAGE) {
        return DockerState::ForeignContainer {
            name: found.name,
            running: found.running,
        };
    }

    DockerState::AbsentContainer
}

/// `docker ps -a --filter <filter> --format {{.State}}` — returns the
/// State string for the first matching container, or `None` when
/// nothing matches.
fn inspect_container_state(filter: &str) -> Option<String> {
    let output = run_bounded_command(
        "docker",
        &["ps", "-a", "--filter", filter, "--format", "{{.State}}"],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next()?.trim().to_string();
    if first.is_empty() { None } else { Some(first) }
}

struct ForeignContainer {
    name: String,
    running: bool,
}

/// Find the first container whose ancestor image matches `image`.
/// `ancestor=` is docker's own image-filter — covers any name the
/// user happens to have given the container.
fn find_container_by_image(image: &str) -> Option<ForeignContainer> {
    let output = run_bounded_command(
        "docker",
        &[
            "ps",
            "-a",
            "--filter",
            &format!("ancestor={image}"),
            "--format",
            "{{.Names}}\t{{.State}}",
        ],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (name, state) = text.lines().next()?.split_once('\t')?;
    Some(ForeignContainer {
        name: name.trim().to_string(),
        running: state.trim() == "running",
    })
}

/// Spawn `docker run -d` on a background thread, returning a handle
/// the caller can poll. Pulls the image implicitly the first time.
///
/// When `ngram_dir` is set, the container mounts that host folder and
/// points LanguageTool at it (`langtool_languageModel`), enabling the
/// n-gram confusion rules (wear/where). The folder must be the unzipped
/// n-gram data — the directory holding `en/`.
pub fn install(host_port: u16, ngram_dir: Option<&str>) -> OpHandle {
    let ngram = ngram_dir.map(str::to_string);
    spawn_op(OpKind::Install, move |progress| {
        // When the socket needs authorization, passive probes cannot tell
        // absent from stopped. Inspect on this explicit action before pulling
        // or creating anything; an existing container is started, never replaced.
        let existing = run_docker_action(&[
            "container",
            "inspect",
            "--format",
            "{{.State.Status}}",
            CONTAINER,
        ])
        .map_err(|e| format!("could not inspect LanguageTool: {e}"))?;
        if existing.status.success() {
            return run_command("docker", &["start", CONTAINER]);
        }
        if !container_missing(&existing.stderr) {
            return command_result(&existing);
        }
        // Phase 1: pull the image with live download progress. `docker run`
        // would pull implicitly, but then there's no progress to surface, so
        // we pull explicitly first and parse its per-layer output.
        pull_image(&progress)?;
        // Phase 2: the image is local — bring the container up.
        if let Ok(mut g) = progress.lock() {
            *g = OpProgress::Starting;
        }
        run_install(host_port, ngram.as_deref())
    })
}

/// `docker pull IMAGE`, parsing its (non-TTY) per-layer status lines into a
/// coarse layer-count progress. macOS/Linux docker prints one line per layer
/// per status transition; we track which layers exist (`Pulling fs layer` /
/// `Already exists`) and which have finished (`Pull complete` / `Already
/// exists`) and publish done/total to `progress`. stderr is drained on a
/// side thread so a full pipe can't deadlock the pull.
fn pull_image(progress: &Arc<Mutex<OpProgress>>) -> OpResult {
    use std::collections::HashSet;
    use std::io::{BufRead, BufReader, Read};

    enum PullOutput {
        Line(String),
        Invalid(String),
    }

    *progress.lock().unwrap() = OpProgress::Pulling { done: 0, total: 0 };
    let needs_auth = run_bounded_command("docker", &["version", "--format", "{{.Server.Version}}"])
        .is_ok_and(|out| !out.status.success() && local_socket_denied(&out.stderr));
    let mut command = docker_action_command(&["pull", IMAGE], needs_auth, DOCKER_PULL_TIMEOUT)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch `docker pull`: {e}"))?;

    let (lines_tx, lines_rx) = std::sync::mpsc::sync_channel(32);
    let stderr_tx = lines_tx.clone();
    let stderr_thread = child.stderr.take().map(|mut e| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = (&mut e).take(64 * 1024 + 1).read_to_end(&mut bytes);
            let overflowed = bytes.len() > 64 * 1024;
            if overflowed {
                let _ = stderr_tx.send(PullOutput::Invalid(
                    "docker pull stderr exceeded its 64 KiB limit".into(),
                ));
                bytes.truncate(64 * 1024);
            }
            (String::from_utf8_lossy(&bytes).into_owned(), overflowed)
        })
    });

    let stdout_thread = child.stdout.take().map(|out| {
        thread::spawn(move || {
            let mut reader = BufReader::new(out);
            loop {
                let mut bytes = Vec::new();
                let read = reader
                    .by_ref()
                    .take(DOCKER_PULL_LINE_LIMIT as u64 + 2)
                    .read_until(b'\n', &mut bytes);
                let read = match read {
                    Ok(read) => read,
                    Err(error) => {
                        let _ = lines_tx.send(PullOutput::Invalid(format!(
                            "could not read docker pull output: {error}"
                        )));
                        break;
                    }
                };
                if read == 0 {
                    break;
                }
                if bytes.last() != Some(&b'\n') || bytes.len() > DOCKER_PULL_LINE_LIMIT + 1 {
                    let _ = lines_tx.send(PullOutput::Invalid(format!(
                        "docker pull emitted a line over {DOCKER_PULL_LINE_LIMIT} bytes"
                    )));
                    break;
                }
                bytes.pop();
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
                let line = String::from_utf8_lossy(&bytes).into_owned();
                if lines_tx.send(PullOutput::Line(line)).is_err() {
                    break;
                }
            }
        })
    });

    let mut seen: HashSet<String> = HashSet::new();
    let mut done: HashSet<String> = HashSet::new();
    let mut layer_ids: HashSet<String> = HashSet::new();
    let deadline = std::time::Instant::now() + DOCKER_PULL_TIMEOUT;
    let mut invalid_output = None;
    let status = loop {
        match lines_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(PullOutput::Line(line)) => {
                let id = line.split(": ").next().unwrap_or_default().to_string();
                if !id.is_empty() {
                    let pulling = line.ends_with("Pulling fs layer");
                    let already = line.ends_with("Already exists");
                    let complete = line.ends_with("Pull complete");
                    if (pulling || already || complete) && !layer_ids.contains(&id) {
                        if layer_ids.len() >= DOCKER_PULL_LAYER_LIMIT {
                            invalid_output = Some(format!(
                                "docker pull reported over {DOCKER_PULL_LAYER_LIMIT} layers"
                            ));
                            let _ = child.kill();
                            break child.wait().map_err(|e| format!("docker pull: {e}"))?;
                        }
                        layer_ids.insert(id.clone());
                    }
                    if pulling {
                        seen.insert(id);
                    } else if already {
                        seen.insert(id.clone());
                        done.insert(id);
                    } else if complete {
                        done.insert(id);
                    }
                }
                if let Ok(mut g) = progress.lock() {
                    *g = OpProgress::Pulling {
                        done: done.len(),
                        total: seen.len().max(done.len()),
                    };
                }
            }
            Ok(PullOutput::Invalid(error)) => {
                invalid_output = Some(error);
                let _ = child.kill();
                break child.wait().map_err(|e| format!("docker pull: {e}"))?;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if let Some(status) = child.try_wait().map_err(|e| format!("docker pull: {e}"))? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            invalid_output = Some(format!(
                "docker pull exceeded {} minutes",
                DOCKER_PULL_TIMEOUT.as_secs() / 60
            ));
            let _ = child.kill();
            break child.wait().map_err(|e| format!("docker pull: {e}"))?;
        }
    };
    if let Some(handle) = stdout_thread {
        let _ = handle.join();
    }
    let (stderr, stderr_overflowed) = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if stderr_overflowed && invalid_output.is_none() {
        invalid_output = Some("docker pull stderr exceeded its 64 KiB limit".into());
    }
    if let Some(error) = invalid_output {
        return Err(error);
    }

    if status.success() {
        return Ok(());
    }
    Err(stderr
        .lines()
        .last()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("docker pull failed")
        .to_string())
}

/// `docker run` the container, optionally with the n-gram data mounted.
/// Shared by [`install`] and [`enable_ngrams`].
fn run_install(host_port: u16, ngram_dir: Option<&str>) -> OpResult {
    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        CONTAINER.into(),
        "--restart=unless-stopped".into(),
        "-p".into(),
        format!("{host_port}:{IMAGE_PORT}"),
    ];
    // Options must precede the image name in `docker run`.
    if let Some(dir) = ngram_dir.filter(|d| !d.trim().is_empty()) {
        args.push("-v".into());
        args.push(format!("{dir}:/ngrams"));
        args.push("-e".into());
        args.push("langtool_languageModel=/ngrams".into());
    }
    args.push(IMAGE.into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_command("docker", &refs)
}

/// Recreate the managed container with the n-gram dataset mounted. A
/// mount/env can't be added to a running container, so this removes ours
/// (if present) and runs a fresh one — independent of the basic install,
/// and re-runnable to pick up a changed `ngram_dir`.
pub fn enable_ngrams(host_port: u16, ngram_dir: &str) -> OpHandle {
    let dir = ngram_dir.to_string();
    spawn_op(OpKind::EnableNgrams, move |_progress| {
        remove_for_recreate()?;
        run_install(host_port, Some(&dir))
    })
}

/// Undo [`enable_ngrams`]: recreate the container *without* the n-gram
/// mount, then delete the downloaded data folder to reclaim the disk.
/// `data_dir` is the app's download folder (`config::ngram_data_dir`).
pub fn remove_ngrams(host_port: u16, data_dir: PathBuf) -> OpHandle {
    spawn_op(OpKind::RemoveNgrams, move |_progress| {
        remove_for_recreate()?;
        let recreate = run_install(host_port, None);
        // Delete the data even if the recreate failed — the user asked to
        // remove it; surface the recreate error if there was one.
        let deleted = hyprcorrect_core::secure_fs::remove_directory_tree(&data_dir);
        recreate?;
        deleted.map_err(|e| format!("deleting {}: {e}", data_dir.display()))
    })
}

fn remove_for_recreate() -> OpResult {
    let output = run_docker_action(&["rm", "-f", CONTAINER])
        .map_err(|e| format!("could not remove LanguageTool for recreation: {e}"))?;
    if container_missing(&output.stderr) {
        Ok(())
    } else {
        // In particular, cancelling authentication must stop the operation
        // before another prompt or deletion of the downloaded data folder.
        command_result(&output)
    }
}

/// Start an existing stopped container.
pub fn start() -> OpHandle {
    spawn_op(OpKind::Start, |_progress| {
        run_command("docker", &["start", CONTAINER])
    })
}

/// Stop a running container.
pub fn stop() -> OpHandle {
    spawn_op(OpKind::Stop, |_progress| {
        run_command("docker", &["stop", CONTAINER])
    })
}

/// Full uninstall: force-remove the container (running or stopped) AND
/// delete the cached image, so a later Install genuinely re-pulls it
/// (~600 MB). Use [`stop`] instead to keep it around for a fast restart.
pub fn remove() -> OpHandle {
    spawn_op(OpKind::Remove, |_progress| {
        run_command("docker", &["rm", "-f", CONTAINER])?;
        // Best-effort: drop the cached image too. Ignore errors — the image
        // may be shared with another tag/container, or already gone; the
        // container removal is the part that must succeed.
        let _ = run_command("docker", &["rmi", IMAGE]);
        Ok(())
    })
}

fn spawn_op<F>(kind: OpKind, op: F) -> OpHandle
where
    F: FnOnce(Arc<Mutex<OpProgress>>) -> OpResult + Send + 'static,
{
    let result = Arc::new(Mutex::new(None));
    let result_for_thread = Arc::clone(&result);
    let progress = Arc::new(Mutex::new(OpProgress::Working));
    let progress_for_thread = Arc::clone(&progress);
    thread::Builder::new()
        .name(format!("hyprcorrect-docker-{kind:?}"))
        .spawn(move || {
            let out = op(progress_for_thread);
            if let Ok(mut g) = result_for_thread.lock() {
                *g = Some(out);
            }
        })
        .ok();
    OpHandle {
        kind,
        result,
        progress,
    }
}

fn run_command(program: &str, args: &[&str]) -> OpResult {
    let output = if program == "docker" {
        run_docker_action(args)
    } else {
        run_bounded_command(program, args)
    }
    .map_err(|e| format!("failed to run `{program}` safely: {e}"))?;
    command_result(&output)
}

fn command_result(output: &hyprcorrect_core::bounded_process::Output) -> OpResult {
    if output.status.success() {
        return Ok(());
    }
    if matches!(output.status.code(), Some(126 | 127)) {
        return Err(
            "Docker authentication was cancelled or unavailable. Retry the action to authenticate."
                .into(),
        );
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let msg = stderr
        .lines()
        .last()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("docker command failed")
        .to_string();
    Err(msg)
}

/// Passive probes never call this function. Only an explicit lifecycle action
/// may retry the local system socket with administrator authentication.
fn run_docker_action(args: &[&str]) -> std::io::Result<hyprcorrect_core::bounded_process::Output> {
    let output = run_bounded_command("docker", args)?;
    if output.status.success() || !local_socket_denied(&output.stderr) {
        return Ok(output);
    }
    let mut command =
        docker_action_command(args, true, DOCKER_COMMAND_TIMEOUT).map_err(std::io::Error::other)?;
    hyprcorrect_core::bounded_process::output(
        &mut command,
        DOCKER_COMMAND_TIMEOUT + Duration::from_secs(120),
        DOCKER_OUTPUT_LIMIT,
        DOCKER_OUTPUT_LIMIT,
    )
}

fn docker_action_command(
    args: &[&str],
    authenticate: bool,
    deadline: Duration,
) -> Result<Command, String> {
    let mut command = if authenticate {
        #[cfg(target_os = "linux")]
        {
            // Root runs only distro-owned executables, with a fixed local
            // socket and separate argv. A root-side timeout remains effective
            // even after pkexec changes UID and the GUI cannot signal it.
            let mut command = Command::new("/usr/bin/pkexec");
            command
                .args([
                    "--disable-internal-agent",
                    "/usr/bin/timeout",
                    "--kill-after=5",
                ])
                .arg(deadline.as_secs().to_string())
                .args(["/usr/bin/docker", "--host", "unix:///var/run/docker.sock"]);
            command
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = deadline;
            return Err(
                "Docker socket access requires administrator setup on this platform".into(),
            );
        }
    } else {
        Command::new("docker")
    };
    command.args(args).stdin(Stdio::null());
    Ok(command)
}

fn local_socket_denied(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("permission denied")
        && text
            .split(|c: char| c.is_whitespace() || c == '\"' || c == '\'')
            .any(|word| {
                matches!(
                    word.trim_end_matches([':', ',', '.']),
                    "unix:///var/run/docker.sock" | "unix:///run/docker.sock"
                )
            })
}

fn container_missing(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("no such container") || text.contains("no such object")
}

fn local_server_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return false;
    };
    matches!(scheme, "http" | "https")
        && ["localhost:", "127.0.0.1:", "[::1]:"]
            .iter()
            .any(|host| rest.starts_with(host))
        && host_port_from_url(url).is_some()
}

/// Run a short Docker query/action with independently bounded pipes and a
/// total deadline. The reader threads announce the sentinel byte immediately,
/// allowing the parent to kill a producer that keeps writing without exiting.
fn run_bounded_command(
    program: &str,
    args: &[&str],
) -> std::io::Result<hyprcorrect_core::bounded_process::Output> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    hyprcorrect_core::bounded_process::output(
        &mut command,
        DOCKER_COMMAND_TIMEOUT,
        DOCKER_OUTPUT_LIMIT,
        DOCKER_OUTPUT_LIMIT,
    )
}

/// Extract the host port from a configured LanguageTool URL.
/// Returns `None` if the URL doesn't carry an explicit port — we'd
/// rather make the user fix the URL than guess wrong and bind to 80.
pub fn host_port_from_url(url: &str) -> Option<u16> {
    let trimmed = url.trim();
    // Strip scheme.
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    // Take the authority component (before the first `/`).
    let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
    // IPv6 addresses live in brackets: `[::1]:8081`. Cope with that
    // before splitting on `:`.
    let port_part = if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once("]:").map(|(_, p)| p)?
    } else {
        authority.rsplit_once(':').map(|(_, p)| p)?
    };
    port_part.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authentication_applies_only_to_denied_local_system_socket() {
        assert!(local_socket_denied(b"permission denied while trying to connect to the docker API at unix:///var/run/docker.sock"));
        for error in [
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
            "permission denied at unix:///run/user/1000/docker.sock",
            "permission denied at unix:///var/run/docker.sock.attacker",
            "permission denied while opening ~/.docker/config.json",
            "permission denied at tcp://remote.example:2376",
        ] {
            assert!(!local_socket_denied(error.as_bytes()), "{error}");
        }
        assert!(container_missing(
            b"Error: No such container: hyprcorrect-languagetool"
        ));
        assert!(!container_missing(b"Authentication cancelled"));
        assert!(local_server_url("http://localhost:8081"));
        assert!(!local_server_url("http://localhost.attacker:8081"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn authenticated_actions_pin_root_program_socket_deadline_and_argv() {
        let cmd =
            docker_action_command(&["start", CONTAINER], true, Duration::from_secs(60)).unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/pkexec");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "--disable-internal-agent",
                "/usr/bin/timeout",
                "--kill-after=5",
                "60",
                "/usr/bin/docker",
                "--host",
                "unix:///var/run/docker.sock",
                "start",
                CONTAINER
            ]
        );
        let direct =
            docker_action_command(&["start", CONTAINER], false, Duration::from_secs(60)).unwrap();
        assert_eq!(direct.get_program(), "docker");
        assert_eq!(direct.get_args().count(), 2);
    }

    #[test]
    fn parses_port_from_typical_urls() {
        assert_eq!(host_port_from_url("http://localhost:8081"), Some(8081));
        assert_eq!(
            host_port_from_url("http://localhost:8081/v2/check"),
            Some(8081)
        );
        assert_eq!(
            host_port_from_url("https://lt.example.com:9000"),
            Some(9000)
        );
        assert_eq!(host_port_from_url("http://[::1]:8081"), Some(8081));
    }

    #[test]
    fn returns_none_without_explicit_port() {
        assert!(host_port_from_url("http://localhost").is_none());
        assert!(host_port_from_url("").is_none());
        assert!(host_port_from_url("not a url").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn bounded_command_accepts_exact_limit_and_kills_a_nonterminating_overflow() {
        let exact_script = format!("import os; os.write(1, b'x' * {DOCKER_OUTPUT_LIMIT})");
        let exact = run_bounded_command("/usr/bin/python3", &["-c", &exact_script]).unwrap();
        assert!(exact.status.success());
        assert_eq!(exact.stdout.len(), DOCKER_OUTPUT_LIMIT);

        let overflow_script = format!(
            "import os,time; os.write(1, b'x' * {}); time.sleep(30)",
            DOCKER_OUTPUT_LIMIT + 1
        );
        let started = std::time::Instant::now();
        let error = run_bounded_command("/usr/bin/python3", &["-c", &overflow_script])
            .expect_err("sentinel byte must abort the process");
        assert!(error.to_string().contains("exceeded"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
