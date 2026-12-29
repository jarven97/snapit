//! Platform-specific update installation, staging, work-directory ownership, and stale cleanup.

use std::fs;
#[cfg(any(not(target_os = "macos"), test))]
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "windows")]
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;

use super::Localize as _;
#[cfg(not(target_os = "macos"))]
use super::UpdateError;
#[cfg(target_os = "windows")]
use super::{hidden_command, verify_and_lock};

#[cfg(target_os = "windows")]
const PACKAGE_BINARY: &str = "snapit.exe";


#[cfg(target_os = "windows")]
fn run(command: &mut Command, key: &'static str) -> Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|err| UpdateError::new(key).detail(format!("{program}: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = format!("{program}: {} {}", output.status, stderr.trim());
        return Err(UpdateError::new(key).detail(detail).into());
    }
    Ok(())
}

/// Whether files can be created in `dir`.
#[cfg(any(windows, test))]
pub(super) fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".snapit-write-test-{}", std::process::id()));
    let writable = fs::File::create(&probe).is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

/// The first entry in `dir`, or one level below it, matching `pred`.
#[cfg(any(windows, test))]
pub(super) fn find_entry(dir: &Path, pred: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    if let Some(found) = entries.iter().find(|p| pred(p)) {
        return Some(found.clone());
    }
    entries.iter().filter(|p| p.is_dir()).find_map(|sub| {
        fs::read_dir(sub)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| pred(p))
    })
}

/// `path` with `suffix` appended to its file name.
pub(super) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

pub(super) fn unique_staging(path: &Path) -> PathBuf {
    let nonce = NEXT_NONCE.fetch_add(1, Ordering::Relaxed);
    with_suffix(path, &format!(".{}-{nonce}.part", std::process::id()))
}

/// Claim a public download name without replacing a package another instance
/// may already have published. Both paths are siblings, so a hard link publishes
/// the fully written staging file atomically and fails if the target exists.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(super) fn claim_download_target(staging: &Path, target: &Path) -> std::io::Result<()> {
    fs::hard_link(staging, target)?;
    if let Err(err) = fs::remove_file(staging)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!(
            "cannot remove published download staging {}: {err}",
            staging.display()
        );
    }
    Ok(())
}

pub(super) struct Downloaded {
    /// Verified file. On macOS this is still the unique staging path; the UI
    /// thread gives it the public Downloads name only after accepting the job.
    pub(super) archive: PathBuf,
    pub(super) target: PathBuf,
    pub(super) work: Option<PathBuf>,
}

/// Put `new` in place of the binary `exe`, which may be running. On Windows
/// the running exe cannot be overwritten but can be renamed out of the way.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(super) fn replace_binary(new: &Path, exe: &Path) -> Result<()> {
    let staged = with_suffix(exe, ".new");
    let _ = fs::remove_file(&staged);
    fs::copy(new, &staged).localize("update.error.install")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
            .localize("update.error.install")?;
    }
    #[cfg(windows)]
    {
        let old = with_suffix(exe, ".old");
        let _ = fs::remove_file(&old);
        if let Err(err) = fs::rename(exe, &old) {
            let _ = fs::remove_file(&staged);
            return Err(err).localize("update.error.install");
        }
        if let Err(err) = fs::rename(&staged, exe) {
            let _ = fs::rename(&old, exe);
            let _ = fs::remove_file(&staged);
            return Err(err).localize("update.error.install");
        }
    }
    #[cfg(not(windows))]
    if let Err(err) = fs::rename(&staged, exe) {
        let _ = fs::remove_file(&staged);
        return Err(err).localize("update.error.install");
    }
    Ok(())
}

/// Remove what a previous update left next to the binary.
pub(super) fn remove_leftovers() {
    if let Ok(exe) = std::env::current_exe() {
        for suffix in [".old", ".new"] {
            let _ = fs::remove_file(with_suffix(&exe, suffix));
        }
    }
}

/// macOS installs by hand: the verified disk image is revealed in Finder and
/// the user drags the app into Applications.
#[cfg(target_os = "macos")]
pub(super) fn reveal(path: &Path) {
    if let Err(err) = Command::new("/usr/bin/open").arg("-R").arg(path).spawn() {
        log::warn!("cannot reveal {}: {err}", path.display());
    }
}

#[cfg(target_os = "windows")]
pub(super) fn install(
    archive: &Path,
    work: &Path,
    _version: &str,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<Command> {
    let exe = std::env::current_exe().localize("update.error.install")?;
    if archive
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return install_from_setup(archive, work, &exe, expected_sha256, expected_size);
    }
    let dir = exe
        .parent()
        .ok_or_else(|| UpdateError::new("update.error.install"))?;
    if !is_writable(dir) {
        return Err(UpdateError::new("update.error.not_writable")
            .detail(dir.display())
            .into());
    }
    let _locked = verify_and_lock(archive, expected_size, expected_sha256)?;
    let staging = work.join("extract");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).localize("update.error.extract")?;
    extract(archive, &staging)?;
    let is_binary = |p: &Path| p.is_file() && p.file_name().is_some_and(|n| n == PACKAGE_BINARY);
    let new =
        find_entry(&staging, &is_binary).ok_or_else(|| UpdateError::new("update.error.package"))?;
    replace_binary(&new, &exe)?;
    let _ = fs::remove_dir_all(work);
    Ok(start_command(&exe))
}

/// Argument that marks the detached helper started by `install_from_setup`:
/// `--install-update <setup> <exe> <pid> <sha256> <size>`.
#[cfg(any(windows, test))]
pub(super) const UPDATE_INSTALL_ARG: &str = "--install-update";

/// The command line of the update helper, besides the program itself.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum InstallerArgs {
    /// An ordinary launch.
    Normal,
    /// The helper was started with a malformed command line.
    Invalid,
    /// Install `setup` once process `pid` has exited, then start `exe`.
    Install {
        setup: PathBuf,
        exe: PathBuf,
        pid: u32,
        sha256: String,
        size: u64,
    },
}

/// Only exactly the flag and its five values count, so an ordinary launch
/// never installs an update.
#[cfg(any(windows, test))]
pub(super) fn installer_args<I, S>(args: I) -> InstallerArgs
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
    if args
        .get(1)
        .is_none_or(|arg| arg.as_os_str() != std::ffi::OsStr::new(UPDATE_INSTALL_ARG))
    {
        return InstallerArgs::Normal;
    }
    match args.as_slice() {
        [_, _, setup, exe, pid, sha256, size] => {
            let Some(pid) = pid.to_str().and_then(|pid| pid.parse().ok()) else {
                return InstallerArgs::Invalid;
            };
            let Some(sha256) = sha256.to_str() else {
                return InstallerArgs::Invalid;
            };
            if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return InstallerArgs::Invalid;
            }
            let Some(size) = size.to_str().and_then(|size| size.parse().ok()) else {
                return InstallerArgs::Invalid;
            };
            InstallerArgs::Install {
                setup: PathBuf::from(setup),
                exe: PathBuf::from(exe),
                pid,
                sha256: sha256.to_string(),
                size,
            }
        }
        _ => InstallerArgs::Invalid,
    }
}

/// A copy of this executable that installs `setup` after the app exits. The
/// installed exe cannot be overwritten while it runs, so the helper must not be
/// the installed image; it waits for `pid` to exit first.
#[cfg(target_os = "windows")]
fn install_from_setup(
    setup: &Path,
    work: &Path,
    exe: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<Command> {
    let helper = work.join("snapit-update-helper.exe");
    let _ = fs::remove_file(&helper);
    fs::copy(exe, &helper).localize("update.error.install")?;
    let mut command = start_command(&helper);
    command
        .arg(UPDATE_INSTALL_ARG)
        .arg(setup)
        .arg(exe)
        .arg(std::process::id().to_string())
        .arg(expected_sha256)
        .arg(expected_size.to_string());
    Ok(command)
}

/// When this process is the update helper started by `install_from_setup`, wait
/// for the app to exit, run the installer elevated, and start the app again. An
/// ordinary launch returns immediately.
#[cfg(target_os = "windows")]
pub fn run_update_installer_helper() {
    match installer_args(std::env::args_os()) {
        InstallerArgs::Normal => {}
        InstallerArgs::Invalid => {
            eprintln!("update helper: expected {UPDATE_INSTALL_ARG} <setup> <exe> <pid>");
            std::process::exit(1);
        }
        InstallerArgs::Install {
            setup,
            exe,
            pid,
            sha256,
            size,
        } => {
            let helper = match std::env::current_exe().and_then(fs::canonicalize) {
                Ok(helper) => helper,
                Err(err) => {
                    eprintln!("update helper: {err}");
                    std::process::exit(1);
                }
            };
            let setup = match fs::canonicalize(&setup) {
                Ok(setup) => setup,
                Err(err) => {
                    eprintln!("update helper: cannot resolve installer: {err}");
                    std::process::exit(1);
                }
            };
            let exe = match fs::canonicalize(&exe) {
                Ok(exe) => exe,
                Err(err) => {
                    eprintln!("update helper: cannot resolve app executable: {err}");
                    std::process::exit(1);
                }
            };
            if helper
                .file_name()
                .is_none_or(|name| name != "snapit-update-helper.exe")
                || helper.parent() != setup.parent()
                || setup
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("exe"))
                || !exe.is_file()
                || exe
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("exe"))
            {
                eprintln!("update helper: package or executable path is invalid");
                std::process::exit(1);
            }
            wait_for_exit(pid);
            let package = match verify_and_lock(&setup, size, &sha256) {
                Ok(package) => package,
                Err(err) => {
                    eprintln!("update helper: package verification failed: {err:#}");
                    std::process::exit(1);
                }
            };
            let installed =
                run_elevated_process(&setup, std::ffi::OsStr::new("/S"), "update.error.install");
            drop(package);
            if let Err(err) = &installed {
                eprintln!("update helper: {err:#}");
            }
            // The installer is a single file; its work directory holds only the
            // running helper now, so it is removed on a later startup.
            let _ = fs::remove_file(&setup);
            if let Err(err) = start_command(&exe).spawn() {
                eprintln!("update helper: restart failed: {err}");
            }
            std::process::exit(if installed.is_ok() { 0 } else { 1 });
        }
    }
}

/// Run `program` with `params` elevated through the shell's UAC prompt and
/// wait for it, returning its exit code.
#[cfg(target_os = "windows")]
fn run_elevated_process(
    program: &Path,
    params: &std::ffi::OsStr,
    exit_key: &'static str,
) -> Result<u32> {
    use std::ffi::OsStr;
    use std::mem;
    use std::os::windows::ffi::OsStrExt as _;
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
        },
        UI::{
            Shell::{
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    };

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    let verb = wide(OsStr::new("runas"));
    let file = wide(program.as_os_str());
    let params = wide(params);

    // ShellExecuteExW needs an STA thread. A fresh one keeps the UI thread's
    // COM state untouched.
    std::thread::scope(|scope| {
        scope
            .spawn(move || unsafe {
                let hr = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32);
                let com = hr >= 0;
                let mut info: SHELLEXECUTEINFOW = mem::zeroed();
                info.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
                info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
                info.lpVerb = verb.as_ptr();
                info.lpFile = file.as_ptr();
                info.lpParameters = params.as_ptr();
                info.nShow = SW_HIDE;

                if ShellExecuteExW(&mut info) == 0 {
                    let err = GetLastError();
                    if com {
                        CoUninitialize();
                    }
                    return Err(if err == ERROR_CANCELLED {
                        UpdateError::new("update.error.auth_cancelled").into()
                    } else {
                        UpdateError::new("update.error.launch")
                            .detail(format!("ShellExecuteExW: error {err}"))
                            .into()
                    });
                }
                let process = info.hProcess;
                if process.is_null() {
                    if com {
                        CoUninitialize();
                    }
                    return Err(UpdateError::new("update.error.launch")
                        .detail("no process handle")
                        .into());
                }
                let wait = WaitForSingleObject(process, INFINITE);
                let mut code = 0u32;
                let exit_known =
                    wait == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code) != 0;
                CloseHandle(process);
                if com {
                    CoUninitialize();
                }
                if !exit_known {
                    return Err(UpdateError::new("update.error.launch")
                        .detail(format!("WaitForSingleObject: {wait}"))
                        .into());
                }
                if code == 0 {
                    Ok(0)
                } else {
                    Err(UpdateError::new(exit_key)
                        .detail(format!("elevated helper exit code {code}"))
                        .into())
                }
            })
            .join()
            .map_err(|_| UpdateError::new("update.error.launch"))?
    })
}

/// Wait until `pid` exits. A process that is already gone, or that cannot be
/// opened, is treated as exited.
#[cfg(target_os = "windows")]
fn wait_for_exit(pid: u32) {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, INFINITE);
            CloseHandle(process);
        }
    }
}

/// Unzip with the bsdtar that ships with Windows 10+, else PowerShell.
#[cfg(target_os = "windows")]
fn extract(archive: &Path, dest: &Path) -> Result<()> {
    let tar = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("tar.exe"))
        .filter(|tar| tar.is_file());
    if let Some(tar) = tar
        && run(
            hidden_command(tar)
                .arg("-xf")
                .arg(archive)
                .arg("-C")
                .arg(dest),
            "update.error.extract",
        )
        .is_ok()
    {
        return Ok(());
    }
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "''"));
    let script = format!(
        "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
        quote(archive),
        quote(dest)
    );
    let powershell = std::env::var_os("SystemRoot")
        .map(|root| {
            PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|p| p.is_file())
        .ok_or_else(|| {
            UpdateError::new("update.error.extract").detail("powershell.exe not found in System32")
        })?;
    run(
        hidden_command(powershell).args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script.as_str(),
        ]),
        "update.error.extract",
    )
}

#[cfg(target_os = "windows")]
fn start_command(exe: &Path) -> Command {
    use std::os::windows::process::CommandExt as _;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let mut command = Command::new(exe);
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    command
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn install(_: &Path, _: &Path, _: &str) -> Result<Command> {
    Err(UpdateError::new("update.error.install")
        .detail(std::env::consts::OS)
        .into())
}

/// A fresh scratch directory for one update. The pid + nonce name and
/// create-new owner marker make ownership explicit; no directory is reused.
#[cfg(any(not(target_os = "macos"), test))]
pub(super) fn work_dir(version: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    loop {
        let nonce = NEXT_NONCE.fetch_add(1, Ordering::Relaxed);
        match create_work_dir_in(&base, version, std::process::id(), nonce) {
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            result => return result,
        }
    }
}

pub(super) const WORK_OWNER_FILE: &str = ".snapit-owner";
static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);
static OWNED_WORK_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(any(not(target_os = "macos"), test))]
pub(super) fn create_work_dir_in(base: &Path, version: &str, pid: u32, nonce: u64) -> Result<PathBuf> {
    let dir = base.join(format!("snapit-update-{version}-{pid}-{nonce}"));
    fs::create_dir(&dir).localize("update.error.download")?;
    let owner = format!("{pid} {nonce}\n");
    let reserved = (|| -> Result<()> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(WORK_OWNER_FILE))?
            .write_all(owner.as_bytes())?;
        Ok(())
    })();
    if let Err(err) = reserved {
        let _ = fs::remove_dir_all(&dir);
        return Err(err).localize("update.error.download");
    }
    if let Ok(mut owned) = OWNED_WORK_DIRS.lock() {
        owned.push(dir.clone());
    }
    Ok(dir)
}

pub(super) fn work_owner(path: &Path) -> Option<(u32, u64)> {
    let owner = fs::read_to_string(path.join(WORK_OWNER_FILE)).ok()?;
    let mut fields = owner.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    let nonce = fields.next()?.parse().ok()?;
    fields.next().is_none().then_some((pid, nonce))
}

fn work_dir_pid(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    // `rsplitn` yields the suffix first; parse from the right without letting
    // hyphens in a semver pre-release confuse the pid/nonce fields.
    let mut parts = name.rsplitn(3, '-');
    let _nonce = parts.next()?.parse::<u64>().ok()?;
    let pid = parts.next()?.parse::<u32>().ok()?;
    let prefix = parts.next()?;
    (prefix.starts_with("snapit-update-") && prefix.len() > "snapit-update-".len()).then_some(pid)
}

#[cfg(unix)]
fn process_alive(pid: u32) -> Option<bool> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if pid == 0 || pid > i32::MAX as u32 {
        return Some(false);
    }
    // SAFETY: kill(pid, 0) only probes process existence and sends no signal.
    if unsafe { kill(pid as i32, 0) } == 0 {
        return Some(true);
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(3) => Some(false), // ESRCH
        _ => None,              // EPERM and unknown errors are not proof of death.
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> Option<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    // SAFETY: the returned handle is closed on every path.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return (std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_INVALID_PARAMETER as i32))
            .then_some(false);
        }
        let mut code = 0;
        let known = GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        known.then_some(code == STILL_ACTIVE as u32)
    }
}

/// Remove only directories owned by this process or whose owner pid is
/// provably gone. A live peer, an unreadable marker, or an uncertain process
/// query is left untouched.
pub(super) fn remove_stale_update_dirs_in(base: &Path) {
    let Ok(entries) = base.read_dir() else {
        return;
    };
    let owned = OWNED_WORK_DIRS
        .lock()
        .map(|dirs| dirs.clone())
        .unwrap_or_default();
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(pid) = work_dir_pid(&path) else {
            continue;
        };
        let Some((owner_pid, _)) = work_owner(&path) else {
            continue;
        };
        if owner_pid != pid {
            continue;
        }
        let ours = owned.contains(&path);
        let stale = !ours && process_alive(pid) == Some(false);
        if ours || stale {
            if let Err(err) = fs::remove_dir_all(&path) {
                log::warn!(
                    "cannot remove stale update directory {}: {err}",
                    path.display()
                );
            } else if let Ok(mut owned) = OWNED_WORK_DIRS.lock() {
                owned.retain(|dir| dir != &path);
            }
        }
    }
}

pub(super) fn remove_stale_update_dirs() {
    remove_stale_update_dirs_in(&std::env::temp_dir());
}
