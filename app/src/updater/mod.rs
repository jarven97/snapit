//! Update checks and self-updates from this app's GitHub releases.
//!
//! Every release carries a `latest.json` manifest naming one package per
//! platform with its size and SHA-256 (see `.github/workflows/release.yml`).
//! An update downloads that package and verifies it, then waits for the user:
//! Windows installs the `-setup.exe` over the running app and restarts, macOS
//! saves the disk image and leaves the installation to them. Pre-releases are
//! checked too, so a beta build can see the next beta.

use std::fmt;
use std::fs;
use std::path::PathBuf;
#[cfg(not(target_os = "macos"))]
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::Result;
use gpui_kit::{App, Global};
#[cfg(target_os = "macos")]
use gpui_kit::PathPromptOptions;
use rust_i18n::t;

use crate::controller::{Controller, Panel};
use crate::settings::AppSettings;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const STARTUP_DELAY: Duration = Duration::from_secs(5);
/// How often download progress is redrawn.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_MANIFEST_BYTES: u64 = 1 << 20;

mod install;
#[cfg(target_os = "windows")]
pub use install::run_update_installer_helper;
use install::*;
mod manifest;
pub(crate) use manifest::{Release, needs_confirm};
use manifest::*;
mod download;
use download::*;
mod source;
pub use source::{is_configured, repo_url};
pub(crate) use source::repo;
use source::*;

// -- errors --------------------------------------------------------------------

/// An error whose message is a locale key, optionally followed by OS detail.
#[derive(Debug)]
struct UpdateError {
    key: &'static str,
    detail: Option<String>,
}

impl UpdateError {
    fn new(key: &'static str) -> Self {
        Self { key, detail: None }
    }

    fn detail(mut self, detail: impl fmt::Display) -> Self {
        let detail = detail.to_string();
        self.detail = (!detail.trim().is_empty()).then_some(detail);
        self
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(t!(self.key).as_ref())?;
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl std::error::Error for UpdateError {}

trait Localize<T> {
    fn localize(self, key: &'static str) -> Result<T>;
}

impl<T, E: fmt::Display> Localize<T> for Result<T, E> {
    fn localize(self, key: &'static str) -> Result<T> {
        self.map_err(|err| UpdateError::new(key).detail(err).into())
    }
}

fn error_text(err: &anyhow::Error) -> String {
    match err.downcast_ref::<UpdateError>() {
        Some(err) => err.to_string(),
        None => format!("{err:#}"),
    }
}


// -- network -------------------------------------------------------------------

const USER_AGENT: &str = concat!("SnapIt/", env!("CARGO_PKG_VERSION"));

#[cfg(target_os = "windows")]
pub(crate) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// HTTP(S) GET through the curl that ships with macOS and Windows 10+, which
/// keeps a TLS stack out of the binary.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) mod http;


// -- state ---------------------------------------------------------------------

#[derive(Default)]
pub struct UpdateState {
    checking: bool,
    /// A newer release found by the last check.
    release: Option<Release>,
    error: Option<String>,
    /// Whether a check has finished since launch.
    checked: bool,
    job: Option<Job>,
    /// macOS: the native folder prompt is open before a download job exists.
    #[cfg(target_os = "macos")]
    choosing_directory: bool,
    source: Option<Source>,
}

impl Global for UpdateState {}

pub(crate) struct Job {
    id: u64,
    downloaded: Arc<AtomicU64>,
    pub(crate) total: u64,
    cancel: http::CancelToken,
    pub(crate) phase: Phase,
    /// Verified package on disk: the disk image on macOS, the downloaded
    /// installer or archive on Windows. `None` until the download finishes.
    archive: Option<PathBuf>,
    /// Scratch directory a Windows install needs while it runs.
    work: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    expected_sha256: String,
    #[cfg(target_os = "windows")]
    expected_size: u64,
}

pub(crate) enum Phase {
    Downloading,
    /// Downloaded and verified, waiting for the user's click.
    Ready,
    /// Windows only: the installer helper is running.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Installing,
    Failed(String),
}

impl Job {
    /// Where the verified package landed, for the window's "ready" line.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn path(&self) -> Option<String> {
        self.archive.as_ref().map(|path| path.display().to_string())
    }
}

impl UpdateState {
    pub fn checking(&self) -> bool {
        self.checking
    }

    pub fn checked(&self) -> bool {
        self.checked
    }

    pub fn release(&self) -> Option<&Release> {
        self.release.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn job(&self) -> Option<&Job> {
        self.job.as_ref()
    }

    /// Version of the job's package, for label text and install paths.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn job_version(&self) -> String {
        self.release
            .as_ref()
            .map_or_else(String::new, |release| release.version.clone())
    }

    pub(crate) fn page_url(&self) -> Option<&str> {
        self.source.as_ref().map(|source| source.page_url.as_str())
    }

    pub(crate) fn downloaded(&self) -> u64 {
        self.job
            .as_ref()
            .map_or(0, |job| job.downloaded.load(Ordering::Relaxed))
    }

    pub(crate) fn busy(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.choosing_directory {
            return true;
        }
        matches!(&self.job, Some(job) if !matches!(job.phase, Phase::Failed(_)))
    }

    /// A worker may publish Ready only for the still-current, uncancelled job.
    fn can_publish_ready(&self, id: u64, cancel: &http::CancelToken) -> bool {
        !cancel.is_cancelled()
            && self
                .job
                .as_ref()
                .is_some_and(|job| job.id == id && matches!(job.phase, Phase::Downloading))
    }
}

static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

fn next_job_id() -> u64 {
    NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn state(cx: &App) -> &UpdateState {
    cx.global::<UpdateState>()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn open_panel(cx: &mut App) {
    Controller::global(cx).update(cx, |controller, cx| {
        controller.open_panel(Panel::Update, cx)
    });
}

/// Clean up after a previous update and schedule the automatic check.
pub fn init(cx: &mut App) {
    // Finish startup cleanup before any UI action can create a new job. Doing
    // this after the startup delay could otherwise delete our own live job.
    remove_leftovers();
    remove_stale_update_dirs();
    cx.set_global(UpdateState::default());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_DELAY).await;
        cx.update(|cx| {
            let config = AppSettings::get(cx);
            if config.update.check && due(config.update.last_check, now()) {
                check(false, cx);
            }
        });
    })
    .detach();
}

/// Look for a newer release. A manual check opens the update window; an
/// automatic one opens it only when a newer release exists.
pub fn check(manual: bool, cx: &mut App) {
    if !is_configured() {
        if manual {
            let state = cx.global_mut::<UpdateState>();
            state.checked = true;
            state.error = Some(t!("update.not_configured").to_string());
            cx.refresh_windows();
            open_panel(cx);
        }
        return;
    }
    let state = cx.global_mut::<UpdateState>();
    if state.checking || state.busy() {
        if manual {
            open_panel(cx);
        }
        return;
    }
    // A new check supersedes the outcome of the previous update attempt.
    if matches!(&state.job, Some(job) if matches!(job.phase, Phase::Failed(_))) {
        state.job = None;
    }
    state.checking = true;
    state.checked = false;
    state.release = None;
    state.error = None;
    state.source = None;
    AppSettings::update(cx, |config| config.update.last_check = Some(now()));
    cx.refresh_windows();
    if manual {
        open_panel(cx);
    }

    cx.spawn(async move |cx| {
        // Finding the newest release costs a couple of requests (the API, then
        // github.com's pages), so it runs off the UI thread with the download.
        let result = cx
            .background_executor()
            .spawn(async move {
                let source = resolve_source()?;
                let manifest = fetch_manifest(&source.manifest_url)?;
                anyhow::Ok((source, manifest))
            })
            .await;
        cx.update(|cx| {
            let found = match result {
                Ok((source, manifest)) => {
                    cx.global_mut::<UpdateState>().source = Some(source);
                    evaluate(manifest, CURRENT_VERSION, &platform_key())
                }
                Err(err) => {
                    log::warn!("update check failed: {err:#}");
                    cx.global_mut::<UpdateState>().checking = false;
                    cx.global_mut::<UpdateState>().checked = true;
                    cx.global_mut::<UpdateState>().error = Some(error_text(&err));
                    cx.refresh_windows();
                    if manual {
                        open_panel(cx);
                    }
                    return;
                }
            };
            let state = cx.global_mut::<UpdateState>();
            state.checking = false;
            state.checked = true;
            state.release = found;
            state.error = None;
            let available = state.release.is_some();
            cx.refresh_windows();
            // Never steal focus from a capture overlay or a running recording;
            // the release stays available from the menu and tray afterwards.
            if available && !manual && !Controller::global(cx).read(cx).is_busy() {
                open_panel(cx);
            }
        });
    })
    .detach();
}

/// Stop a running download, or forget a finished/failed update and its package.
pub fn dismiss_job(cx: &mut App) {
    let state = cx.global_mut::<UpdateState>();
    if let Some(job) = state.job.as_ref()
        && matches!(job.phase, Phase::Downloading)
    {
        // Kill curl first, then remove the job immediately so `busy()` is
        // released even if a platform is slow to reap the child process.
        job.cancel.cancel();
    }
    if state
        .job
        .as_ref()
        .is_some_and(|job| matches!(job.phase, Phase::Installing))
    {
        cx.refresh_windows();
        return;
    }
    if let Some(job) = state.job.take() {
        if let Some(archive) = job.archive {
            let _ = fs::remove_file(archive);
        }
        if let Some(work) = job.work {
            let _ = fs::remove_dir_all(work);
        }
    }
    cx.refresh_windows();
}

fn set_phase(id: u64, phase: Phase, cx: &mut App) -> bool {
    let changed = if let Some(job) = &mut cx.global_mut::<UpdateState>().job {
        if job.id != id {
            false
        } else {
            job.phase = phase;
            true
        }
    } else {
        false
    };
    if changed {
        cx.refresh_windows();
    }
    changed
}

fn fail(id: u64, err: anyhow::Error, cx: &mut App) {
    if err.is::<Cancelled>() {
        if cx
            .global::<UpdateState>()
            .job
            .as_ref()
            .is_some_and(|job| job.id == id)
        {
            cx.global_mut::<UpdateState>().job = None;
            cx.refresh_windows();
        }
        return;
    }
    set_phase(id, Phase::Failed(error_text(&err)), cx);
}

pub fn start_update(cx: &mut App) {
    let Some(release) = cx.global::<UpdateState>().release.clone() else {
        return;
    };
    // The update window disables "Update Now" and explains a missing package.
    if release.asset.is_none() || cx.global::<UpdateState>().busy() {
        return;
    }

    #[cfg(target_os = "macos")]
    {
        cx.global_mut::<UpdateState>().choosing_directory = true;
        cx.refresh_windows();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("update.folder_prompt").to_string().into()),
        });
        cx.spawn(async move |cx| {
            let directory = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Ok(Err(_)) | Err(_) => None,
            };
            cx.update(|cx| {
                cx.global_mut::<UpdateState>().choosing_directory = false;
                if let Some(directory) = directory {
                    start_download(&release, Some(directory), cx);
                } else {
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }

    #[cfg(not(target_os = "macos"))]
    start_download(&release, None, cx);
}

fn start_download(release: &Release, _directory: Option<PathBuf>, cx: &mut App) {
    let Some(asset) = release.asset.clone() else {
        return;
    };
    if cx.global::<UpdateState>().busy() {
        return;
    }
    let state = cx.global_mut::<UpdateState>();
    let downloaded = Arc::new(AtomicU64::new(0));
    let cancel = http::CancelToken::default();
    let id = next_job_id();
    state.job = Some(Job {
        id,
        downloaded: downloaded.clone(),
        total: asset.size,
        cancel: cancel.clone(),
        phase: Phase::Downloading,
        archive: None,
        work: None,
        #[cfg(target_os = "windows")]
        expected_sha256: asset.sha256.clone(),
        #[cfg(target_os = "windows")]
        expected_size: asset.size,
    });
    cx.refresh_windows();

    let finished = Arc::new(AtomicBool::new(false));
    let poll_finished = finished.clone();
    cx.spawn(async move |cx| {
        while !poll_finished.load(Ordering::Relaxed) {
            cx.background_executor().timer(PROGRESS_INTERVAL).await;
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();

    // Only the Windows install needs the version: it names the scratch
    // directory the installer helper reads from.
    #[cfg(not(target_os = "macos"))]
    let version = release.version.clone();
    cx.spawn(async move |cx| {
        let worker_cancel = cancel.clone();
        let fetched = cx
            .background_executor()
            .spawn(async move {
                let name = url_file_name(&asset.url);
                // macOS installs from the folder the user chose; Windows keeps
                // the package in a scratch directory the installer can reach.
                #[cfg(target_os = "macos")]
                let (dest, work) = (
                    _directory
                        .as_ref()
                        .expect("macOS update directory was selected")
                        .join(&name),
                    None,
                );
                #[cfg(not(target_os = "macos"))]
                let (dest, work) = {
                    let work = work_dir(&version)?;
                    (work.join(&name), Some(work))
                };
                // Stage beside the target so a cancelled run never truncates
                // a package the user already had there. The staging name is
                // unique across processes and jobs.
                let staging = unique_staging(&dest);
                log::info!("update download target {}", dest.display());
                let result = (|| -> Result<Downloaded> {
                    download(&asset, &staging, &downloaded, &worker_cancel)?;
                    check_cancel(&worker_cancel)?;
                    #[cfg(target_os = "macos")]
                    {
                        // The fixed public name is claimed on the UI thread,
                        // after the job identity and cancellation are checked.
                        Ok(Downloaded {
                            archive: staging.clone(),
                            target: dest,
                            work: work.clone(),
                        })
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        // Windows needs the package's real extension, and this
                        // rename stays inside this job's unique work directory.
                        fs::rename(&staging, &dest).localize("update.error.install")?;
                        check_cancel(&worker_cancel)?;
                        Ok(Downloaded {
                            archive: dest.clone(),
                            target: dest,
                            work: work.clone(),
                        })
                    }
                })();
                if result.is_err() {
                    let _ = fs::remove_file(&staging);
                    if let Some(work) = &work {
                        let _ = fs::remove_dir_all(work);
                    }
                }
                result
            })
            .await;
        finished.store(true, Ordering::Relaxed);
        cx.update(|cx| match fetched {
            Ok(downloaded) => publish_download(id, &cancel, downloaded, cx),
            Err(err) => fail(id, err, cx),
        });
    })
    .detach();
}

fn publish_download(id: u64, cancel: &http::CancelToken, downloaded: Downloaded, cx: &mut App) {
    if !cx.global::<UpdateState>().can_publish_ready(id, cancel) {
        let _ = fs::remove_file(&downloaded.archive);
        if let Some(work) = downloaded.work {
            let _ = fs::remove_dir_all(work);
        }
        return;
    }
    if downloaded.archive != downloaded.target
        && let Err(err) = claim_download_target(&downloaded.archive, &downloaded.target)
            .localize("update.error.install")
    {
        let _ = fs::remove_file(&downloaded.archive);
        if let Some(work) = downloaded.work {
            let _ = fs::remove_dir_all(work);
        }
        fail(id, err, cx);
        return;
    }
    // Re-check immediately before Ready. This update runs on the UI thread,
    // so dismissal cannot interleave between the check and publication.
    if !cx.global::<UpdateState>().can_publish_ready(id, cancel) {
        let _ = fs::remove_file(&downloaded.target);
        if let Some(work) = downloaded.work {
            let _ = fs::remove_dir_all(work);
        }
        return;
    }
    let state = cx.global_mut::<UpdateState>();
    if let Some(job) = &mut state.job {
        job.archive = Some(downloaded.target);
        job.work = downloaded.work;
    }
    set_phase(id, Phase::Ready, cx);
}

/// Windows: install the verified package and restart, on the user's click.
#[cfg(not(target_os = "macos"))]
pub fn install_ready(cx: &mut App) {
    let Some((id, archive, work, version, expected_sha256, expected_size)) = (|| {
        let state = cx.global::<UpdateState>();
        let job = state.job()?;
        if !matches!(job.phase, Phase::Ready) {
            return None;
        }
        let (Some(archive), Some(work)) = (job.archive.clone(), job.work.clone()) else {
            return None;
        };
        Some((
            job.id,
            archive,
            work,
            state.job_version(),
            job.expected_sha256.clone(),
            job.expected_size,
        ))
    })() else {
        return;
    };
    if !archive.exists() {
        forget_stale_package(cx);
        return;
    }
    set_phase(id, Phase::Installing, cx);
    cx.spawn(async move |cx| {
        let installed = cx
            .background_executor()
            .spawn(async move {
                let relaunch = install(&archive, &work, &version, &expected_sha256, expected_size);
                // The Windows helper needs the work directory until it runs.
                if relaunch.is_err() {
                    let _ = fs::remove_dir_all(&work);
                }
                relaunch
            })
            .await;
        cx.update(|cx| match installed {
            Ok(relaunch) => restart(id, relaunch, cx),
            Err(err) => fail(id, err, cx),
        });
    })
    .detach();
}

/// macOS: show the saved disk image in Finder; installing it is the user's job.
#[cfg(target_os = "macos")]
pub fn reveal_ready(cx: &mut App) {
    let Some(job) = cx.global::<UpdateState>().job() else {
        return;
    };
    if !matches!(job.phase, Phase::Ready) {
        return;
    }
    let Some(archive) = job.archive.clone() else {
        return;
    };
    if !archive.exists() {
        forget_stale_package(cx);
        return;
    }
    reveal(&archive);
}

/// The package was moved or deleted after the download: drop the job so the
/// window offers a fresh download instead of a dead button.
pub(crate) fn forget_stale_package(cx: &mut App) {
    cx.global_mut::<UpdateState>().job = None;
    cx.refresh_windows();
}

/// Start the installed version and quit this one through the app's own quit
/// path.
#[cfg(not(target_os = "macos"))]
fn restart(id: u64, mut relaunch: Command, cx: &mut App) {
    if let Err(err) = relaunch.spawn() {
        set_phase(
            id,
            Phase::Failed(
                UpdateError::new("update.error.relaunch")
                    .detail(err)
                    .to_string(),
            ),
            cx,
        );
        return;
    }
    cx.dispatch_action(&crate::Quit);
}


#[cfg(test)]
mod tests;
