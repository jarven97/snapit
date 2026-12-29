//! Job-scoped RapidOCRLite worker subprocess and length-prefixed pipe protocol.
//!
//! `librapidocrlite.dylib` retains large `thread_local` inference scratch pools
//! inside its internal thread pool even after `rpocr_destroy`. Running each OCR
//! job inside a short-lived worker subprocess lets the OS reclaim 100% of that
//! memory as soon as the job finishes.

use std::io::{BufReader, BufWriter, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::rapidocr::rgba_to_rgb;
use crate::{OcrEngine, RapidOcrEngine, RapidOcrModels, RgbaImage, TextBlock, TextBounds, rapidocr_models_dir};

/// CLI flag passed as `argv[1]` to launch the headless RapidOCRLite worker loop.
pub const RAPIDOCR_WORKER_ARG: &str = "--rapidocr-worker";

const FRAME_MAGIC: [u8; 4] = *b"SROC";
const STATUS_OK: u8 = 0;
const STATUS_ERR: u8 = 1;
const MAX_IMAGE_BYTES: usize = 256 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const REAP_TIMEOUT: Duration = Duration::from_millis(200);
const REAP_POLL_INTERVAL: Duration = Duration::from_millis(3);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Deserialize)]
struct WireBlock {
    text: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    confidence: Option<f32>,
}

impl From<&TextBlock> for WireBlock {
    fn from(block: &TextBlock) -> Self {
        Self {
            text: block.text.clone(),
            x: block.bounds.x,
            y: block.bounds.y,
            width: block.bounds.width,
            height: block.bounds.height,
            confidence: block.confidence,
        }
    }
}

impl From<WireBlock> for TextBlock {
    fn from(wire: WireBlock) -> Self {
        let mut block = Self::new(
            wire.text,
            TextBounds::new(wire.x, wire.y, wire.width, wire.height),
        );
        if let Some(confidence) = wire.confidence {
            block = block.with_confidence(confidence);
        }
        block
    }
}

trait RgbRecognizer {
    fn recognize_rgb(&self, width: u32, height: u32, rgb: &[u8]) -> Result<Vec<TextBlock>>;
}

impl RgbRecognizer for RapidOcrEngine {
    fn recognize_rgb(&self, width: u32, height: u32, rgb: &[u8]) -> Result<Vec<TextBlock>> {
        RapidOcrEngine::recognize_rgb(self, width, height, rgb)
    }
}

fn write_response(out: &mut impl Write, status: u8, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_RESPONSE_BYTES {
        bail!("RapidOCRLite worker response exceeds limit ({} bytes)", payload.len());
    }
    let len = u32::try_from(payload.len()).context("response length exceeds u32")?;
    out.write_all(&FRAME_MAGIC)?;
    out.write_all(&[status])?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()?;
    Ok(())
}

fn read_response(input: &mut impl Read) -> Result<std::result::Result<Vec<u8>, String>> {
    let mut magic = [0u8; 4];
    input
        .read_exact(&mut magic)
        .context("failed to read RapidOCRLite worker response header")?;
    if magic != FRAME_MAGIC {
        bail!("invalid RapidOCRLite response magic: {magic:?}");
    }
    let mut header = [0u8; 5];
    input
        .read_exact(&mut header)
        .context("failed to read RapidOCRLite response length")?;
    let status = header[0];
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_RESPONSE_BYTES {
        bail!("RapidOCRLite response payload too large: {len} bytes");
    }
    let mut payload = vec![0u8; len];
    input
        .read_exact(&mut payload)
        .context("failed to read RapidOCRLite response payload")?;
    match status {
        STATUS_OK => Ok(Ok(payload)),
        STATUS_ERR => Ok(Err(String::from_utf8_lossy(&payload).into_owned())),
        other => bail!("unknown RapidOCRLite worker response status {other}"),
    }
}

fn write_recognize_request(out: &mut impl Write, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    let expected_len = expected_rgb_bytes(width, height)?;
    if rgb.len() != expected_len {
        bail!(
            "RGB buffer length mismatch: got {}, expected {} for {width}x{height}",
            rgb.len(),
            expected_len
        );
    }
    out.write_all(&FRAME_MAGIC)?;
    out.write_all(&width.to_le_bytes())?;
    out.write_all(&height.to_le_bytes())?;
    out.write_all(rgb)?;
    out.flush()?;
    Ok(())
}

fn read_magic_or_eof(input: &mut impl Read) -> Result<Option<[u8; 4]>> {
    let mut first = [0u8; 1];
    loop {
        match input.read(&mut first) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err).context("failed to read RapidOCRLite request header"),
        }
    }
    let mut magic = [first[0], 0, 0, 0];
    input
        .read_exact(&mut magic[1..])
        .context("truncated RapidOCRLite request header")?;
    Ok(Some(magic))
}

fn read_recognize_request(input: &mut impl Read) -> Result<Option<(u32, u32, Vec<u8>)>> {
    let Some(magic) = read_magic_or_eof(input)? else {
        return Ok(None);
    };
    if magic != FRAME_MAGIC {
        bail!("invalid RapidOCRLite request magic: {magic:?}");
    }
    let mut dims = [0u8; 8];
    input
        .read_exact(&mut dims)
        .context("failed to read RapidOCRLite request dimensions")?;
    let width = u32::from_le_bytes([dims[0], dims[1], dims[2], dims[3]]);
    let height = u32::from_le_bytes([dims[4], dims[5], dims[6], dims[7]]);
    let byte_len = expected_rgb_bytes(width, height)?;
    let mut rgb = vec![0u8; byte_len];
    input
        .read_exact(&mut rgb)
        .context("failed to read RapidOCRLite request pixels")?;
    Ok(Some((width, height, rgb)))
}

fn expected_rgb_bytes(width: u32, height: u32) -> Result<usize> {
    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .context("RapidOCRLite image dimensions overflow buffer size")?;
    if bytes > MAX_IMAGE_BYTES {
        bail!("RapidOCRLite image exceeds maximum size ({bytes} > {MAX_IMAGE_BYTES} bytes)");
    }
    Ok(bytes)
}

fn serve_worker_io<R, W, E, F>(mut input: R, mut output: W, init_engine: F) -> Result<()>
where
    R: Read,
    W: Write,
    E: RgbRecognizer,
    F: FnOnce() -> Result<E>,
{
    let engine = match init_engine() {
        Ok(engine) => engine,
        Err(err) => {
            write_response(&mut output, STATUS_ERR, format!("{err:#}").as_bytes())?;
            return Ok(());
        }
    };
    write_response(&mut output, STATUS_OK, &[])?;

    while let Some((width, height, rgb)) = read_recognize_request(&mut input)? {
        match engine.recognize_rgb(width, height, &rgb) {
            Ok(blocks) => {
                let wire: Vec<WireBlock> = blocks.iter().map(WireBlock::from).collect();
                let encoded = serde_json::to_vec(&wire)?;
                write_response(&mut output, STATUS_OK, &encoded)?;
            }
            Err(err) => {
                write_response(&mut output, STATUS_ERR, format!("{err:#}").as_bytes())?;
            }
        }
    }
    Ok(())
}

/// Entrypoint for the headless `--rapidocr-worker` subprocess.
///
/// Loads PP-OCRv6 once, acknowledges readiness over stdout, serves zero or more
/// RGB frames over stdin/stdout, and exits cleanly when stdin closes.
pub fn run_rapidocr_worker() -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve_worker_io(reader, writer, RapidOcrEngine::from_default_dir)
}

struct WorkerProcess {
    pid: u32,
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.stdin.take();
        self.stdout.take();
        let deadline = Instant::now() + REAP_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(REAP_POLL_INTERVAL),
                Ok(None) | Err(_) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
            }
        }
        log::info!("ocr: RapidOCRLite worker exited (pid={})", self.pid);
    }
}

fn with_exit_context(err: anyhow::Error, child: &mut Child, phase: &str) -> anyhow::Error {
    match child.try_wait() {
        Ok(Some(status)) => err.context(format!(
            "RapidOCRLite worker {phase} (exit status {status})"
        )),
        _ => err.context(format!("RapidOCRLite worker {phase}")),
    }
}

/// Job-scoped [`OcrEngine`] running RapidOCRLite in an isolated child process.
///
/// Dropping this engine closes the worker's stdin pipe and waits for exit so
/// the OS immediately reclaims `librapidocrlite` thread-local memory pools.
pub struct RapidOcrSubprocessEngine {
    worker: Mutex<WorkerProcess>,
}

impl RapidOcrSubprocessEngine {
    /// Validate local PP-OCRv6 models and spawn the current binary as a worker.
    pub fn spawn_current_exe() -> Result<Self> {
        RapidOcrModels::discover(rapidocr_models_dir())?;
        let exe = std::env::current_exe()
            .context("failed to resolve current executable for RapidOCRLite worker")?;
        Self::spawn(&exe)
    }

    /// Spawn `exe --rapidocr-worker` and wait for its startup handshake.
    pub fn spawn(exe: &Path) -> Result<Self> {
        let started = Instant::now();
        let mut command = Command::new(exe);
        command
            .arg(RAPIDOCR_WORKER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = command.spawn().with_context(|| {
            format!("failed to start RapidOCRLite worker from {}", exe.display())
        })?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .context("RapidOCRLite worker missing stdin pipe")?;
        let stdout = child
            .stdout
            .take()
            .context("RapidOCRLite worker missing stdout pipe")?;
        let mut proc = WorkerProcess {
            pid,
            child,
            stdin: Some(BufWriter::new(stdin)),
            stdout: Some(BufReader::new(stdout)),
        };

        let handshake = {
            let WorkerProcess { child, stdout, .. } = &mut proc;
            let stdout = stdout
                .as_mut()
                .context("RapidOCRLite worker stdout unavailable")?;
            read_response(stdout)
                .map_err(|err| with_exit_context(err, child, "failed during startup"))?
        };
        match handshake {
            Ok(_) => {
                log::info!(
                    "ocr: RapidOCRLite worker ready (pid={pid}, {:.1} ms)",
                    started.elapsed().as_secs_f64() * 1e3
                );
                Ok(Self {
                    worker: Mutex::new(proc),
                })
            }
            Err(msg) => bail!("{msg}"),
        }
    }
}

impl OcrEngine for RapidOcrSubprocessEngine {
    fn name(&self) -> &'static str {
        "RapidOCRLite"
    }

    fn recognize(&self, image: &RgbaImage) -> Result<Vec<TextBlock>> {
        if image.width() == 0 || image.height() == 0 {
            return Ok(Vec::new());
        }
        let expected_rgb_bytes = (image.width() as usize)
            .checked_mul(image.height() as usize)
            .and_then(|px| px.checked_mul(3))
            .unwrap_or(usize::MAX);
        if expected_rgb_bytes > MAX_IMAGE_BYTES {
            bail!(
                "RapidOCRLite image exceeds maximum size ({expected_rgb_bytes} > {MAX_IMAGE_BYTES} bytes)"
            );
        }
        let rgb = rgba_to_rgb(image);
        let mut guard = self
            .worker
            .lock()
            .map_err(|_| anyhow::anyhow!("RapidOCRLite worker mutex poisoned"))?;
        let WorkerProcess {
            child,
            stdin,
            stdout,
            ..
        } = &mut *guard;
        let stdin = stdin
            .as_mut()
            .context("RapidOCRLite worker stdin pipe closed")?;
        write_recognize_request(stdin, image.width(), image.height(), &rgb)
            .map_err(|err| with_exit_context(err, child, "failed while sending image"))?;

        let stdout = stdout
            .as_mut()
            .context("RapidOCRLite worker stdout pipe closed")?;
        let response = read_response(stdout)
            .map_err(|err| with_exit_context(err, child, "failed while reading OCR result"))?;
        match response {
            Ok(bytes) => {
                let wire: Vec<WireBlock> = serde_json::from_slice(&bytes)
                    .context("invalid JSON payload from RapidOCRLite worker")?;
                Ok(wire.into_iter().map(TextBlock::from).collect())
            }
            Err(msg) => bail!("{msg}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct ScriptedRecognizer<F>(F);

    impl<F> RgbRecognizer for ScriptedRecognizer<F>
    where
        F: Fn(u32, u32, &[u8]) -> Result<Vec<TextBlock>>,
    {
        fn recognize_rgb(&self, width: u32, height: u32, rgb: &[u8]) -> Result<Vec<TextBlock>> {
            (self.0)(width, height, rgb)
        }
    }

    #[test]
    fn worker_protocol_round_trips_multiple_strips_and_exits_on_eof() {
        let mut reqs = Vec::new();
        let strip1 = vec![10u8; 2 * 2 * 3];
        let strip2 = vec![20u8; 9];
        write_recognize_request(&mut reqs, 2, 2, &strip1).unwrap();
        write_recognize_request(&mut reqs, 3, 1, &strip2).unwrap();

        let mut out = Vec::new();
        serve_worker_io(Cursor::new(reqs), &mut out, || {
            Ok(ScriptedRecognizer(|w: u32, h: u32, rgb: &[u8]| {
                assert_eq!(rgb.len(), (w * h * 3) as usize);
                Ok(vec![
                    TextBlock::new(format!("{w}x{h}:{}", rgb[0]), TextBounds::new(1.0, 2.0, 3.0, 4.0))
                        .with_confidence(0.95),
                ])
            }))
        })
        .unwrap();

        let mut reader = Cursor::new(out);
        let handshake = read_response(&mut reader).unwrap().unwrap();
        assert!(handshake.is_empty());

        let r1: Vec<WireBlock> =
            serde_json::from_slice(&read_response(&mut reader).unwrap().unwrap()).unwrap();
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].text, "2x2:10");
        assert_eq!(r1[0].confidence, Some(0.95));

        let r2: Vec<WireBlock> =
            serde_json::from_slice(&read_response(&mut reader).unwrap().unwrap()).unwrap();
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].text, "3x1:20");
    }

    #[test]
    fn worker_protocol_reports_init_and_recognize_errors() {
        type ScriptedFn = fn(u32, u32, &[u8]) -> Result<Vec<TextBlock>>;
        let mut init_err_out = Vec::new();
        serve_worker_io(
            Cursor::new(Vec::<u8>::new()),
            &mut init_err_out,
            || -> Result<ScriptedRecognizer<ScriptedFn>> { bail!("missing models") },
        )
        .unwrap();
        let mut reader = Cursor::new(init_err_out);
        assert_eq!(
            read_response(&mut reader).unwrap().unwrap_err(),
            "missing models"
        );

        let mut reqs = Vec::new();
        write_recognize_request(&mut reqs, 1, 1, &[1, 2, 3]).unwrap();
        write_recognize_request(&mut reqs, 2, 1, &[4, 5, 6, 7, 8, 9]).unwrap();
        let mut out = Vec::new();
        serve_worker_io(Cursor::new(reqs), &mut out, || {
            Ok(ScriptedRecognizer(|w: u32, _: u32, _: &[u8]| {
                if w == 1 {
                    bail!("strip failed")
                }
                Ok(vec![TextBlock::new("ok", TextBounds::new(0.0, 0.0, 10.0, 10.0))])
            }))
        })
        .unwrap();

        let mut reader = Cursor::new(out);
        assert!(read_response(&mut reader).unwrap().is_ok());
        assert_eq!(read_response(&mut reader).unwrap().unwrap_err(), "strip failed");
        let second: Vec<WireBlock> =
            serde_json::from_slice(&read_response(&mut reader).unwrap().unwrap()).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].text, "ok");
    }

    #[test]
    fn worker_protocol_rejects_bad_magic_and_oversized_dimensions() {
        let mut bad_magic = Cursor::new(b"NOPE\x00\x00\x00\x00".to_vec());
        assert!(read_recognize_request(&mut bad_magic).is_err());

        let mut oversized = Vec::new();
        oversized.extend_from_slice(&FRAME_MAGIC);
        oversized.extend_from_slice(&20_000u32.to_le_bytes());
        oversized.extend_from_slice(&20_000u32.to_le_bytes());
        assert!(read_recognize_request(&mut Cursor::new(oversized)).is_err());
    }

    #[test]
    fn worker_serve_io_runs_vendored_rapidocr_engine() {
        let Some(_) = crate::rapidocr::vendor_target_dir() else {
            return;
        };
        let models_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/rapidocrlite/models");
        let mut reqs = Vec::new();
        let rgb = vec![255u8; 128 * 48 * 3];
        write_recognize_request(&mut reqs, 128, 48, &rgb).unwrap();

        let mut out = Vec::new();
        serve_worker_io(Cursor::new(reqs), &mut out, || {
            RapidOcrEngine::from_dir(&models_dir)
        })
        .unwrap();

        let mut reader = Cursor::new(out);
        assert!(read_response(&mut reader).unwrap().unwrap().is_empty());
        let blocks: Vec<WireBlock> =
            serde_json::from_slice(&read_response(&mut reader).unwrap().unwrap()).unwrap();
        assert!(blocks.is_empty());
    }
}
