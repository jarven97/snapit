//! HTTP(S) GET through the curl that ships with macOS and Windows 10+, which
//! keeps a TLS stack out of the binary.

use std::io::{self, Read};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct CancelState {
    cancelled: std::sync::atomic::AtomicBool,
    child: Mutex<Option<Child>>,
}

/// Cancellation owns the curl process handle, so it interrupts a blocked
/// read instead of merely asking the download loop to stop later.
#[derive(Clone, Default)]
pub struct CancelToken {
    state: Arc<CancelState>,
}

impl CancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.state
            .cancelled
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Ok(())
        }
    }

    pub fn cancel(&self) {
        self.state
            .cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        let mut guard = self
            .state
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(child) = guard.as_mut() {
            log::info!("updater: cancelling active download process");
            let _ = child.kill();
        }
    }

    pub(super) fn attach_child(&self, child: Child) {
        let mut guard = self
            .state
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(mut previous) = guard.replace(child) {
            let _ = previous.kill();
            let _ = previous.wait();
        }
        if self.is_cancelled()
            && let Some(active) = guard.as_mut()
        {
            let _ = active.kill();
        }
    }
}

/// A response body streamed from curl's stdout.
pub struct Body {
    stdout: ChildStdout,
    stderr: ChildStderr,
    received: u64,
    max_len: u64,
    cancel: CancelToken,
}

#[cfg(target_os = "macos")]
fn curl() -> Command {
    Command::new("/usr/bin/curl")
}

#[cfg(target_os = "windows")]
fn curl() -> Command {
    let system = std::env::var_os("SystemRoot")
        .map(|root| {
            std::path::PathBuf::from(root)
                .join("System32")
                .join("curl.exe")
        })
        .filter(|curl| curl.is_file());
    super::hidden_command(system.as_deref().unwrap_or("curl.exe".as_ref()))
}

/// Start a GET of `url` that fails on an HTTP error status, after
/// `timeout` or when the body is longer than `max_len`.
pub fn get(
    url: &str,
    timeout: Duration,
    max_len: u64,
    cancel: &CancelToken,
) -> io::Result<Body> {
    cancel.check()?;
    let mut child = curl()
        // Must come first: ignores the user's .curlrc.
        .arg("--disable")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--max-redirs",
            "10",
        ])
        .args(if cfg!(debug_assertions) {
            ["--proto", "=http,https", "--proto-redir", "=http,https"]
        } else {
            ["--proto", "=https", "--proto-redir", "=https"]
        })
        .arg("--connect-timeout")
        .arg(super::CONNECT_TIMEOUT.as_secs().to_string())
        .arg("--max-time")
        .arg(timeout.as_secs().to_string())
        .arg("--max-filesize")
        .arg(max_len.to_string())
        .arg("--user-agent")
        .arg(super::USER_AGENT)
        .arg("--url")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("curl: {err}")))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    cancel.attach_child(child);
    Ok(Body {
        stdout,
        stderr,
        received: 0,
        max_len,
        cancel: cancel.clone(),
    })
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.cancel.check()?;
        let n = self.stdout.read(buf)?;
        self.cancel.check()?;
        self.received += n as u64;
        if self.received > self.max_len {
            return Err(io::Error::other(format!(
                "response longer than {} bytes",
                self.max_len
            )));
        }
        Ok(n)
    }
}

impl Body {
    /// Once the body was read to the end: curl's error if the transfer failed.
    pub fn finish(mut self) -> io::Result<()> {
        self.cancel.check()?;
        // Keep the child in the shared slot while reading stderr: cancellation
        // must still be able to kill curl if it blocks at this boundary.
        let mut stderr = String::new();
        let _ = self.stderr.read_to_string(&mut stderr);
        self.cancel.check()?;
        let mut child = self
            .cancel
            .state
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| io::Error::other("curl process handle missing"))?;
        let status = child.wait()?;
        self.cancel.check()?;
        if status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "curl: {status} {}",
            stderr.trim()
        )))
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        let mut guard = self
            .cancel
            .state
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output_command() -> Command {
        #[cfg(target_os = "macos")]
        {
            let mut command = Command::new("/usr/bin/printf");
            command.arg("abc");
            command
        }
        #[cfg(target_os = "windows")]
        {
            let mut command = super::super::hidden_command("cmd.exe");
            command.args(["/D", "/C", "echo", "abc"]);
            command
        }
    }

    #[test]
    fn finish_rechecks_cancellation_after_eof() {
        let mut child = output_command()
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let cancel = CancelToken::default();
        cancel.attach_child(child);
        let mut body = Body {
            stdout,
            stderr,
            received: 0,
            max_len: 1024,
            cancel: cancel.clone(),
        };
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).unwrap();
        assert!(bytes.windows(3).any(|window| window == b"abc"));
        cancel.cancel();
        assert_eq!(
            body.finish().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}
