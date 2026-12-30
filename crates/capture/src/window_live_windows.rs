//! Windows single-window live recording via Windows Graphics Capture (WGC).
//!
//! Creates a `GraphicsCaptureItem` directly for the target `HWND` via
//! `IGraphicsCaptureItemInterop::CreateForWindow`, so the stream follows the
//! window across moves, resizes, and overlapping windows, and cleanly closes
//! when the target window is closed.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HMODULE, HWND, RPC_E_CHANGED_MODE},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread, ID3D11Resource, ID3D11Texture2D,
            },
            Dxgi::{IDXGIAdapter, IDXGIDevice},
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::WindowsAndMessaging::{IsIconic, IsWindowVisible},
    },
    core::{Error as WindowsError, IInspectable, Interface, factory},
};
use xcap::FrameBufferPool;

use crate::{
    LiveFrameWait,
    window_queue::{RawWindowFrame, WindowFrameQueue, bgra_to_rgba_into},
};

struct RoInitGuard(bool);

impl RoInitGuard {
    fn init_mta() -> Result<Self> {
        // SAFETY: Initializing the Windows Runtime on this dedicated worker thread.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self(false)),
            Err(err) => Err(anyhow!("RoInitialize failed: {err}")),
        }
    }
}

impl Drop for RoInitGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matching uninitialize for a successful `RoInitialize` on this thread.
            unsafe { RoUninitialize() };
        }
    }
}

struct CloseFrame(Direct3D11CaptureFrame);

impl Drop for CloseFrame {
    fn drop(&mut self) {
        if let Err(err) = self.0.Close() {
            log::debug!("Direct3D11CaptureFrame::Close failed: {err}");
        }
    }
}

struct StagingCache {
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
}

/// D3D11 + WinRT capture state shared with WGC's free-threaded `FrameArrived`
/// callback.
struct WgcCallbackState {
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    direct3d_device: IDirect3DDevice,
    staging_cache: Mutex<Option<StagingCache>>,
}

// SAFETY: `d3d_device` has `ID3D11Multithread::SetMultithreadProtected(true)`
// enabled at creation, `direct3d_device` wraps the same multithreaded DXGI
// device inside an MTA apartment, and `staging_cache` is guarded by a `Mutex`.
unsafe impl Send for WgcCallbackState {}
unsafe impl Sync for WgcCallbackState {}

struct WgcSessionHandles {
    _item: GraphicsCaptureItem,
    frame_pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    native_cursor: bool,
}

fn create_d3d_device() -> Result<ID3D11Device> {
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        // SAFETY: Standard D3D11 device creation with valid out-pointer.
        let res = unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if res.is_ok()
            && let Some(device) = device
        {
            return Ok(device);
        }
    }
    Err(anyhow!("D3D11CreateDevice failed for hardware and WARP"))
}

#[allow(clippy::too_many_arguments)]
fn copy_texture_to_rgba(
    d3d_device: &ID3D11Device,
    d3d_context: &ID3D11DeviceContext,
    source_texture: &ID3D11Texture2D,
    staging_cache: &Mutex<Option<StagingCache>>,
    width: u32,
    height: u32,
    pool: Option<&FrameBufferPool>,
) -> Result<Vec<u8>> {
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `source_texture` is a live `ID3D11Texture2D`.
    unsafe { source_texture.GetDesc(&mut src_desc) };
    if width == 0 || height == 0 || width > src_desc.Width || height > src_desc.Height {
        anyhow::bail!(
            "WGC frame content {}x{} exceeds texture {}x{}",
            width,
            height,
            src_desc.Width,
            src_desc.Height
        );
    }

    let mut cache = staging_cache.lock().unwrap_or_else(|e| e.into_inner());
    let staging_texture = match cache.as_ref() {
        Some(cached) if cached.width == width && cached.height == height => cached.texture.clone(),
        _ => {
            let mut staging_desc = src_desc;
            staging_desc.Width = width;
            staging_desc.Height = height;
            staging_desc.MipLevels = 1;
            staging_desc.ArraySize = 1;
            staging_desc.BindFlags = 0;
            staging_desc.MiscFlags = 0;
            staging_desc.Usage = D3D11_USAGE_STAGING;
            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;

            let mut created = None;
            // SAFETY: Valid `D3D11_TEXTURE2D_DESC` and out-pointer.
            unsafe {
                d3d_device
                    .CreateTexture2D(&staging_desc, None, Some(&mut created))
                    .context("CreateTexture2D failed for WGC staging texture")?;
            }
            let texture = created.ok_or_else(|| anyhow!("CreateTexture2D returned null"))?;
            *cache = Some(StagingCache {
                width,
                height,
                texture: texture.clone(),
            });
            texture
        }
    };

    let staging_res: ID3D11Resource = staging_texture.cast()?;
    let source_res: ID3D11Resource = source_texture.cast()?;
    let region = D3D11_BOX {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
        front: 0,
        back: 1,
    };

    // SAFETY: `cache` mutex stays held across Copy -> Map -> read -> Unmap so
    // concurrent free-threaded WGC callbacks cannot race on the same staging
    // texture, and D3D11 multithread protection is enabled on the device.
    let result = unsafe {
        d3d_context.CopySubresourceRegion(
            Some(&staging_res),
            0,
            0,
            0,
            0,
            Some(&source_res),
            0,
            Some(&region),
        );
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        d3d_context
            .Map(Some(&staging_res), 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .context("ID3D11DeviceContext::Map failed")?;
        let stride = mapped.RowPitch as usize;
        let row_bytes = (width as usize).checked_mul(4);
        let total_src = row_bytes
            .and_then(|rb| {
                (height as usize - 1)
                    .checked_mul(stride)
                    .and_then(|off| off.checked_add(rb))
            });
        let copied = match (mapped.pData.is_null(), row_bytes, total_src) {
            (false, Some(rb), Some(total)) if stride >= rb => {
                let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total);
                Ok(bgra_to_rgba_into(
                    slice,
                    width as usize,
                    height as usize,
                    stride,
                    pool,
                ))
            }
            _ => Err(anyhow!("WGC staging texture mapped with invalid pitch")),
        };
        d3d_context.Unmap(Some(&staging_res), 0);
        copied
    };
    drop(cache);
    result
}

pub(crate) struct WinWindowRecorder {
    queue: Arc<WindowFrameQueue>,
    running: Arc<AtomicBool>,
    native_cursor: bool,
    stop_tx: Option<SyncSender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl WinWindowRecorder {
    pub(crate) fn start(
        window_id: u64,
        fps: u32,
        captures_cursor: bool,
        channel_capacity: Option<usize>,
        buffer_pool: Option<FrameBufferPool>,
    ) -> Result<Self> {
        if window_id == 0 {
            anyhow::bail!("invalid Windows window handle 0");
        }
        let queue = WindowFrameQueue::new(channel_capacity.unwrap_or(2), fps, buffer_pool.clone());
        let running = Arc::new(AtomicBool::new(true));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<bool>>(1);
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(1);

        let worker_queue = queue.clone();
        let worker_running = running.clone();
        let worker = thread::Builder::new()
            .name("snapit-wgc-window".into())
            .spawn(move || {
                run_wgc_worker(
                    window_id,
                    fps,
                    captures_cursor,
                    buffer_pool,
                    worker_queue,
                    worker_running,
                    ready_tx,
                    stop_rx,
                );
            })
            .context("failed to spawn WGC window worker thread")?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(native_cursor)) => Ok(Self {
                queue,
                running,
                native_cursor,
                stop_tx: Some(stop_tx),
                worker: Some(worker),
            }),
            Ok(Err(err)) => {
                running.store(false, Ordering::Release);
                queue.clear_and_close();
                let _ = stop_tx.try_send(());
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                running.store(false, Ordering::Release);
                queue.clear_and_close();
                let _ = stop_tx.try_send(());
                let _ = worker.join();
                Err(anyhow!("Windows Graphics Capture window startup timed out"))
            }
        }
    }

    pub(crate) fn captures_cursor_natively(&self) -> bool {
        self.native_cursor
    }

    pub(crate) fn recv_timeout(&self, timeout: Duration) -> LiveFrameWait {
        self.queue.recv_timeout(timeout)
    }

    pub(crate) fn stop(mut self) -> Result<()> {
        self.stop_inner();
        Ok(())
    }

    fn stop_inner(&mut self) {
        self.running.store(false, Ordering::Release);
        self.queue.clear_and_close();
        if let Some(stop_tx) = self.stop_tx.take() {
            let _ = stop_tx.try_send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for WinWindowRecorder {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_wgc_worker(
    window_id: u64,
    fps: u32,
    captures_cursor: bool,
    buffer_pool: Option<FrameBufferPool>,
    queue: Arc<WindowFrameQueue>,
    running: Arc<AtomicBool>,
    ready_tx: SyncSender<Result<bool>>,
    stop_rx: mpsc::Receiver<()>,
) {
    let setup = || -> Result<WgcSessionHandles> {
        let hwnd = HWND(window_id as usize as *mut std::ffi::c_void);
        // SAFETY: `IsWindowVisible` / `IsIconic` safely return false for invalid HWNDs.
        let usable = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
        if !usable {
            anyhow::bail!("target window is minimized or no longer visible");
        }

        let d3d_device = create_d3d_device()?;
        // SAFETY: Enabling multithread protection on our freshly created D3D11 device.
        let _ = unsafe {
            d3d_device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true)
        };
        // SAFETY: `d3d_device` is valid.
        let d3d_context = unsafe { d3d_device.GetImmediateContext()? };
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        // SAFETY: `dxgi_device` is a valid DXGI device from `d3d_device`.
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)? };
        let direct3d_device: IDirect3DDevice = inspectable.cast()?;

        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .context("Windows Graphics Capture is not available on this OS")?;
        // SAFETY: `hwnd` was verified visible above; WGC validates the handle internally.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }
            .context("failed to create Windows Graphics Capture item for window")?;
        let item_size = item
            .Size()
            .context("failed to query target window size")?;
        if item_size.Width <= 0 || item_size.Height <= 0 {
            anyhow::bail!("target window has empty dimensions");
        }

        let closed_running = running.clone();
        let closed_queue = queue.clone();
        item.Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(
            move |_, _| {
                log::info!("WGC target window closed; ending recording stream");
                closed_running.store(false, Ordering::Release);
                closed_queue.close();
                Ok(())
            },
        ))?;

        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &direct3d_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            item_size,
        )?;

        let created = Instant::now();
        let pool_size = Arc::new(Mutex::new(item_size));
        let callback_state = Arc::new(WgcCallbackState {
            d3d_device,
            d3d_context,
            direct3d_device,
            staging_cache: Mutex::new(None),
        });
        let cb_running = running.clone();
        let cb_queue = queue.clone();
        let cb_state = callback_state.clone();
        let cb_pool = buffer_pool.clone();

        frame_pool.FrameArrived(
            &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |pool_ref, _| {
                    if !cb_running.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let Some(pool) = pool_ref.as_ref() else {
                        return Ok(());
                    };
                    let next = match pool.TryGetNextFrame() {
                        Ok(frame) => CloseFrame(frame),
                        Err(err) if err.code() == WindowsError::empty().code() => return Ok(()),
                        Err(err) => {
                            log::debug!("WGC TryGetNextFrame error: {err}");
                            return Ok(());
                        }
                    };
                    let Ok(content_size) = next.0.ContentSize() else {
                        return Ok(());
                    };
                    if content_size.Width <= 0 || content_size.Height <= 0 {
                        return Ok(());
                    }
                    let size_changed = {
                        let tracked = pool_size.lock().unwrap_or_else(|e| e.into_inner());
                        tracked.Width != content_size.Width || tracked.Height != content_size.Height
                    };
                    if let Ok(surface) = next.0.Surface()
                        && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                        // SAFETY: `access` came from a live WGC `IDirect3DSurface`.
                        && let Ok(source_texture) = unsafe { access.GetInterface::<ID3D11Texture2D>() }
                    {
                        let width = content_size.Width as u32;
                        let height = content_size.Height as u32;
                        match copy_texture_to_rgba(
                            &cb_state.d3d_device,
                            &cb_state.d3d_context,
                            &source_texture,
                            &cb_state.staging_cache,
                            width,
                            height,
                            cb_pool.as_ref(),
                        ) {
                            Ok(raw) => {
                                cb_queue.push(RawWindowFrame {
                                    width,
                                    height,
                                    raw,
                                    timestamp: created.elapsed(),
                                });
                            }
                            Err(err) => {
                                log::debug!("WGC window frame copy skipped: {err:#}");
                            }
                        }
                    }

                    if size_changed {
                        drop(next);
                        match pool.Recreate(
                            &cb_state.direct3d_device,
                            DirectXPixelFormat::B8G8R8A8UIntNormalized,
                            2,
                            content_size,
                        ) {
                            Ok(()) => {
                                let mut tracked =
                                    pool_size.lock().unwrap_or_else(|e| e.into_inner());
                                *tracked = content_size;
                            }
                            Err(err) => {
                                log::warn!("WGC frame pool Recreate failed: {err}");
                            }
                        }
                    }
                    Ok(())
                },
            ),
        )?;

        let session = frame_pool.CreateCaptureSession(&item)?;
        if let Err(err) = session.SetIsBorderRequired(false) {
            log::debug!("SetIsBorderRequired(false) failed (non-fatal): {err:?}");
        }
        let native_cursor = match session.SetIsCursorCaptureEnabled(captures_cursor) {
            Ok(()) => captures_cursor,
            Err(err) => {
                log::debug!(
                    "SetIsCursorCaptureEnabled({captures_cursor}) failed (non-fatal): {err:?}"
                );
                // Pre-2004 WGC defaults to cursor capture enabled; avoid drawing a
                // duplicate software cursor on top when cursor capture is requested.
                captures_cursor
            }
        };
        let min_update_100ns = if fps == 0 {
            Some(10_000i64)
        } else if fps >= 60 {
            Some(((5_000_000.0 / f64::from(fps)).round() as i64).max(1))
        } else {
            None
        };
        if let Some(ticks) = min_update_100ns
            && let Err(err) = session.SetMinUpdateInterval(TimeSpan { Duration: ticks })
        {
            log::debug!("SetMinUpdateInterval failed (non-fatal): {err:?}");
        }
        session
            .StartCapture()
            .context("WGC GraphicsCaptureSession::StartCapture failed")?;

        log::info!(
            "Windows WGC window capture started: hwnd=0x{window_id:x} size={}x{} native_cursor={native_cursor}",
            item_size.Width,
            item_size.Height
        );
        Ok(WgcSessionHandles {
            _item: item,
            frame_pool,
            session,
            native_cursor,
        })
    };

    let _ro = match RoInitGuard::init_mta() {
        Ok(guard) => guard,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            queue.close();
            return;
        }
    };

    let handles = match setup() {
        Ok(handles) => handles,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            queue.close();
            return;
        }
    };

    let _ = ready_tx.send(Ok(handles.native_cursor));
    // Keep the WinRT capture objects alive until `stop` signals shutdown.
    let _ = stop_rx.recv();

    running.store(false, Ordering::Release);
    queue.clear_and_close();
    if let Err(err) = handles.session.Close() {
        log::debug!("WGC GraphicsCaptureSession::Close failed: {err}");
    }
    if let Err(err) = handles.frame_pool.Close() {
        log::debug!("WGC Direct3D11CaptureFramePool::Close failed: {err}");
    }
    drop(handles);
}
