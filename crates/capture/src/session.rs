//! Live capture of one window or one monitor through
//! Windows.Graphics.Capture, with a free-threaded frame pool on a Direct3D 11
//! device.
//!
//! Frames arrive on a system thread. Each one is copied out of the graphics
//! card once and published, so [`CaptureSession::latest`] never waits and
//! [`CaptureSession::next`] blocks only for a frame that has not come yet.
//! The system sends a frame when the picture changes; an idle window costs
//! nothing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Rect, Result};
use windows::core::{AgileReference, IInspectable, Interface};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

use crate::frame::{Area, Frame, MAX_PIXELS};
use crate::win;

/// Frame buffers the system keeps for the session.
const POOL_BUFFERS: i32 = 2;
/// Frames whose dirty lists are remembered for [`CaptureSession::dirty_since`].
const HISTORY: usize = 256;
/// Frames in a row that may fail before the session gives up.
const MAX_FAILURES: u32 = 5;
/// How often a waiting [`CaptureSession::next`] looks whether its target is
/// still there. The system's closed event is not sent for every way a
/// window goes away.
const ALIVE_CHECK: Duration = Duration::from_millis(250);
/// A pool made for a window that grew is this much larger than the window,
/// rounded up, so a window that keeps growing is not reopened at each step.
const GROW_STEP: i32 = 256;
/// The largest side a Direct3D 11 texture can have.
const MAX_SIDE: i32 = 16384;

/// The pool size for a window that outgrew its pool.
fn roomy(content: SizeInt32) -> SizeInt32 {
    let up =
        |v: i32| (v.max(1).saturating_add(GROW_STEP - 1) / GROW_STEP * GROW_STEP).min(MAX_SIDE);
    SizeInt32 {
        Width: up(content.Width),
        Height: up(content.Height),
    }
}

// What the last session on this PC was allowed to do, for `capabilities()`.
// 0: no session yet. 1: yes. 2: no.
static SEEN_BORDER_OFF: AtomicU8 = AtomicU8::new(0);
static SEEN_CURSOR_OFF: AtomicU8 = AtomicU8::new(0);
static SEEN_DIRTY: AtomicU8 = AtomicU8::new(0);

fn remember(slot: &AtomicU8, value: bool) {
    slot.store(if value { 1 } else { 2 }, Ordering::Relaxed);
}

fn recall(slot: &AtomicU8) -> Option<bool> {
    match slot.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Whether the last session in this process could turn the yellow capture
/// border off. `None` before the first session.
pub(crate) fn seen_border_off() -> Option<bool> {
    recall(&SEEN_BORDER_OFF)
}

pub(crate) fn seen_cursor_off() -> Option<bool> {
    recall(&SEEN_CURSOR_OFF)
}

pub(crate) fn seen_dirty_regions() -> Option<bool> {
    recall(&SEEN_DIRTY)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn os(what: &str, e: windows::core::Error) -> Error {
    Error::os(format!("{what}: {:#010x} {}", e.code().0, e.message()))
}

/// How a session is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureOptions {
    /// Shortest time between two frames. `None` leaves the system's own
    /// pace, which follows the display. Ignored where the system cannot
    /// limit it.
    pub min_interval: Option<Duration>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            min_interval: Some(Duration::from_millis(16)),
        }
    }
}

/// What the system allowed for one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    /// The pointer is left out of the frames.
    pub cursor_off: bool,
    /// The yellow border around the captured window is off.
    pub border_off: bool,
    /// The system reports dirty regions with each frame.
    pub dirty_regions: bool,
    /// The system honours [`CaptureOptions::min_interval`].
    pub min_interval: bool,
}

#[derive(Clone, Copy, Debug)]
enum Target {
    Window(u64),
    Monitor(u64),
}

impl Target {
    fn origin(&self, width: u32, height: u32) -> (i32, i32) {
        match *self {
            Target::Window(id) => win::window_origin(id, width, height),
            Target::Monitor(id) => win::monitor_rect(id).map(|r| (r.x, r.y)).unwrap_or((0, 0)),
        }
    }

    fn alive(&self) -> bool {
        match *self {
            Target::Window(id) => win::is_window(id),
            Target::Monitor(id) => win::monitor_rect(id).is_some(),
        }
    }

    fn gone(&self) -> Error {
        match self {
            Target::Window(_) => Error::not_found("the captured window closed"),
            Target::Monitor(_) => Error::not_found("the captured monitor is gone"),
        }
    }
}

/// The Direct3D side: a device, and one staging texture frames are copied
/// through on their way to memory.
struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The device as the capture API takes it. Held through an agile
    /// reference so the frame thread may use it.
    winrt: AgileReference<IDirect3DDevice>,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

impl Gpu {
    fn new() -> windows::core::Result<Gpu> {
        let (device, context) = match create_device(D3D_DRIVER_TYPE_HARDWARE) {
            Ok(pair) => pair,
            // No usable graphics card: the software device still captures.
            Err(_) => create_device(D3D_DRIVER_TYPE_WARP)?,
        };
        // The system draws with this device from its own threads while
        // frames are read on another.
        if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
            // SAFETY: a plain setter on a live device.
            let _ = unsafe { multithread.SetMultithreadProtected(true) };
        }
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is a live DXGI device; the call returns a counted reference.
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?;
        let winrt: IDirect3DDevice = inspectable.cast()?;
        Ok(Gpu {
            device,
            context,
            winrt: AgileReference::new(&winrt)?,
            staging: None,
        })
    }

    /// Whether `e` means the device is gone, as opposed to one call failing.
    fn lost(&self, e: &windows::core::Error) -> bool {
        // SAFETY: a plain query on a live device.
        e.code() == DXGI_ERROR_DEVICE_REMOVED
            || e.code() == DXGI_ERROR_DEVICE_RESET
            || unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// Copy the top-left `width` by `height` pixels of a frame's texture
    /// into memory as tightly packed BGRA rows. The texture may be larger:
    /// only that part is copied.
    fn read(
        &mut self,
        texture: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        width: u32,
        height: u32,
    ) -> windows::core::Result<Vec<u8>> {
        if width == 0 || height == 0 || width > desc.Width || height > desc.Height {
            return Err(windows::core::Error::empty());
        }
        let fits = matches!(&self.staging, Some((_, w, h)) if *w == width && *h == height);
        if !fits {
            self.staging = None;
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut made: Option<ID3D11Texture2D> = None;
            // SAFETY: the description and the out value live through the call.
            unsafe {
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut made))
            }?;
            let made = made.ok_or_else(windows::core::Error::empty)?;
            self.staging = Some((made, width, height));
        }
        let Some((staging, _, _)) = &self.staging else {
            return Err(windows::core::Error::empty());
        };
        let part = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: width,
            bottom: height,
            back: 1,
        };
        // SAFETY: both textures belong to this device and have the same format;
        // the box lies inside the source and is the size of the destination.
        unsafe {
            self.context
                .CopySubresourceRegion(staging, 0, 0, 0, 0, texture, 0, Some(&part))
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `staging` is a CPU-readable texture of this device; `mapped` lives through the call.
        unsafe {
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }?;
        let row = width as usize * 4;
        let pitch = mapped.RowPitch as usize;
        let mut out = Vec::new();
        if !mapped.pData.is_null() && pitch >= row {
            out.reserve_exact(row * height as usize);
            // SAFETY: while mapped, `pData` points at `height` rows of
            // `RowPitch` bytes, and `row <= pitch`.
            let rows = unsafe {
                std::slice::from_raw_parts(
                    mapped.pData as *const u8,
                    pitch * (height as usize - 1) + row,
                )
            };
            for line in rows.chunks(pitch) {
                out.extend_from_slice(&line[..row]);
            }
        }
        // SAFETY: unmaps what was mapped above.
        unsafe { self.context.Unmap(staging, 0) };
        if out.len() != row * height as usize {
            return Err(windows::core::Error::empty());
        }
        Ok(out)
    }
}

fn create_device(
    kind: D3D_DRIVER_TYPE,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    // SAFETY: the out values live through the call; no adapter and no
    // software module are passed.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }?;
    match (device, context) {
        (Some(device), Some(context)) => Ok((device, context)),
        _ => Err(windows::core::Error::empty()),
    }
}

struct Published {
    latest: Option<Arc<Frame>>,
    /// The dirty areas of recent frames: sequence number, and the areas
    /// when the system gave them.
    history: VecDeque<(u64, Option<Vec<Area>>)>,
    /// Why no more frames will come.
    end: Option<Error>,
}

struct Reader {
    gpu: Gpu,
    /// The size of the pool's textures. The picture may be smaller.
    pool_size: SizeInt32,
    /// The size of the last frame read.
    content: (u32, u32),
    seq: u64,
    failures: u32,
    /// The next frame has no frame before it to be compared with.
    fresh: bool,
    /// The pool and the session are being made again; frames of the old
    /// pool are left alone.
    reopening: bool,
    /// True after a rebuild until a frame proves the new device works.
    rebuilt_unproven: bool,
}

/// What the pool gave for one frame event.
enum Taken {
    Frame(Frame),
    Nothing,
    /// The picture no longer fits the pool's textures: the frame shows a
    /// part of it only.
    Outgrown(SizeInt32),
}

/// Why the pool and the session are made again.
#[derive(Clone, Copy)]
enum Reopen {
    /// The graphics device was lost: a new device.
    Device,
    /// The window outgrew the pool: larger textures on the same device.
    Size(SizeInt32),
}

/// The system's side of a running capture: the frame pool and the session.
/// Both are made again after a device loss, and when the window outgrows
/// the pool: a pool that is only resized sends no frame until the window
/// next draws.
struct Live {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
}

impl Live {
    /// A frame pool on `device` and a session for the target, set up and
    /// not yet started.
    fn open(
        inner: &Arc<Inner>,
        device: &IDirect3DDevice,
        size: SizeInt32,
    ) -> windows::core::Result<(Live, SessionInfo)> {
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_BUFFERS,
            size,
        )?;
        let session = pool.CreateCaptureSession(&inner.item)?;
        let info = SessionInfo {
            cursor_off: session.SetIsCursorCaptureEnabled(false).is_ok(),
            border_off: session.SetIsBorderRequired(false).is_ok()
                && matches!(session.IsBorderRequired(), Ok(false)),
            dirty_regions: session
                .SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly)
                .is_ok(),
            min_interval: inner.min_ticks.is_some_and(|t| {
                session
                    .SetMinUpdateInterval(TimeSpan { duration: t })
                    .is_ok()
            }),
        };
        // The handler holds the session's state weakly: the pool is owned
        // by that state, and a strong reference would keep both for ever.
        let weak: Weak<Inner> = Arc::downgrade(inner);
        let frame_token = pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new(move |pool, _| {
            if let (Some(inner), Some(pool)) = (weak.upgrade(), pool.as_ref()) {
                inner.on_frame(pool);
            }
            Ok(())
        }))?;
        Ok((
            Live {
                pool,
                session,
                frame_token,
            },
            info,
        ))
    }

    fn close(self) {
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct Inner {
    target: Target,
    item: GraphicsCaptureItem,
    /// The shortest time between frames that was asked for, in 100 ns ticks.
    min_ticks: Option<i64>,
    live: Mutex<Option<Live>>,
    reader: Mutex<Reader>,
    published: Mutex<Published>,
    arrived: Condvar,
    force_rebuild: AtomicBool,
    rebuilds: AtomicU8,
}

impl Inner {
    fn end(&self, error: Error) {
        let mut published = lock(&self.published);
        if published.end.is_none() {
            crate::debug(|| format!("capture ended: {error}"));
            published.end = Some(error);
        }
        drop(published);
        self.arrived.notify_all();
    }

    fn ended(&self) -> bool {
        lock(&self.published).end.is_some()
    }

    /// Called by the system for every frame.
    fn on_frame(self: &Arc<Self>, pool: &Direct3D11CaptureFramePool) {
        if self.ended() {
            return;
        }
        let mut reader = lock(&self.reader);
        if reader.reopening {
            // A late frame of the pool that is being replaced.
            return;
        }
        let why = match self.take(pool, &mut reader) {
            Ok(Taken::Frame(frame)) => {
                reader.failures = 0;
                reader.rebuilt_unproven = false;
                drop(reader);
                self.publish(frame);
                return;
            }
            Ok(Taken::Nothing) => return,
            Ok(Taken::Outgrown(size)) => Reopen::Size(size),
            Err(e) if e.code() == DXGI_ERROR_DEVICE_REMOVED || reader.gpu.lost(&e) => {
                if reader.rebuilt_unproven {
                    drop(reader);
                    self.end(os(
                        "the graphics device was lost again after one rebuild",
                        e,
                    ));
                    return;
                }
                Reopen::Device
            }
            Err(e) => {
                reader.failures += 1;
                crate::debug(|| {
                    format!(
                        "a frame could not be read ({} in a row): {:#010x}",
                        reader.failures,
                        e.code().0
                    )
                });
                if reader.failures >= MAX_FAILURES {
                    drop(reader);
                    self.end(os("frames could not be read", e));
                }
                return;
            }
        };
        reader.reopening = true;
        drop(reader);
        // On a thread of its own: a pool is not closed from inside its own event.
        let inner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("deskhawk-capture-reopen".to_string())
            .spawn(move || inner.reopen(why));
        if let Err(spawn) = spawned {
            self.end(Error::os(format!(
                "the capture could not be reopened: {spawn}"
            )));
        }
    }

    /// Make the frame pool and the session again for the same target: on a
    /// new device after a device loss (the one rebuild), or with larger
    /// textures on the same device for a window that grew.
    fn reopen(self: &Arc<Self>, why: Reopen) {
        let mut live = lock(&self.live);
        if let Some(old) = live.take() {
            old.close();
        }
        if self.ended() {
            return;
        }
        let made = match why {
            Reopen::Device => Gpu::new().and_then(|gpu| {
                let size = self.item.Size()?;
                let (new, _) = Live::open(self, &gpu.winrt.resolve()?, size)?;
                Ok((Some(gpu), new, size))
            }),
            Reopen::Size(content) => {
                let size = roomy(content);
                let device = lock(&self.reader).gpu.winrt.resolve();
                device
                    .and_then(|device| Live::open(self, &device, size))
                    .map(|(new, _)| (None, new, size))
            }
        };
        let started = made.and_then(|(gpu, new, size)| {
            {
                let mut reader = lock(&self.reader);
                if let Some(gpu) = gpu {
                    reader.gpu = gpu;
                    reader.failures = 0;
                    reader.rebuilt_unproven = true;
                }
                reader.pool_size = size;
                reader.fresh = true;
                reader.reopening = false;
            }
            let session = new.session.clone();
            *live = Some(new);
            session.StartCapture()
        });
        match (started, why) {
            (Ok(()), Reopen::Device) => {
                self.rebuilds.fetch_add(1, Ordering::SeqCst);
                crate::debug(|| "capture device rebuilt".to_string());
            }
            (Ok(()), Reopen::Size(_)) => {
                crate::debug(|| "capture reopened for a larger window".to_string())
            }
            (Err(e), why) => {
                if let Some(failed) = live.take() {
                    failed.close();
                }
                drop(live);
                let what = match why {
                    Reopen::Device => "the graphics device was lost and could not be rebuilt",
                    Reopen::Size(_) => "the capture could not follow the window's new size",
                };
                self.end(os(what, e));
            }
        }
    }

    /// Take the next frame out of the pool and copy it into memory.
    fn take(
        &self,
        pool: &Direct3D11CaptureFramePool,
        reader: &mut Reader,
    ) -> windows::core::Result<Taken> {
        let frame = match pool.TryGetNextFrame() {
            Ok(frame) => frame,
            // A null frame: the pool had nothing.
            Err(e) if e.code().is_ok() => return Ok(Taken::Nothing),
            Err(e) => return Err(e),
        };
        let taken = if self.force_rebuild.swap(false, Ordering::SeqCst) {
            // The test hook: this frame is lost the way a removed device loses it.
            Err(windows::core::Error::from_hresult(
                DXGI_ERROR_DEVICE_REMOVED,
            ))
        } else {
            self.read(&frame, reader)
        };
        let _ = frame.Close();
        taken
    }

    fn read(
        &self,
        frame: &Direct3D11CaptureFrame,
        reader: &mut Reader,
    ) -> windows::core::Result<Taken> {
        let size = frame.ContentSize()?;
        if size.Width <= 0
            || size.Height <= 0
            || size.Width as u64 * size.Height as u64 > MAX_PIXELS
        {
            return Ok(Taken::Nothing);
        }
        if size.Width > reader.pool_size.Width || size.Height > reader.pool_size.Height {
            return Ok(Taken::Outgrown(size));
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface of a capture frame is a Direct3D 11 texture; the
        // call returns a counted reference to it.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` is a valid value for the call to fill.
        unsafe { texture.GetDesc(&mut desc) };
        let (width, height) = (size.Width as u32, size.Height as u32);
        if width > desc.Width || height > desc.Height {
            return Ok(Taken::Outgrown(size));
        }
        let bgra = reader.gpu.read(&texture, &desc, width, height)?;
        let (x, y) = self.target.origin(width, height);
        reader.seq += 1;
        let full = Area::new(0, 0, width, height);
        // A first frame, and a frame of a new size, has nothing before it
        // to be compared with: all of it is new.
        let resized = std::mem::replace(&mut reader.content, (width, height)) != (width, height);
        let system = if std::mem::take(&mut reader.fresh) || resized {
            None
        } else {
            system_dirty(frame, full)
        };
        let areas = system.clone().unwrap_or_else(|| vec![full]);
        let ticks = frame
            .SystemRelativeTime()
            .map(|t| t.duration)
            .unwrap_or(0)
            .max(0) as u64;
        Ok(Taken::Frame(Frame {
            seq: reader.seq,
            time: Duration::from_nanos(ticks.saturating_mul(100)),
            x,
            y,
            width,
            height,
            bgra: bgra.into(),
            dirty: areas
                .iter()
                .map(|a| Rect::new(x + a.x as i32, y + a.y as i32, a.w as i32, a.h as i32))
                .collect(),
            dirty_from_system: system.is_some(),
        }))
    }

    fn publish(&self, frame: Frame) {
        let areas = frame
            .dirty_from_system
            .then(|| frame.dirty.iter().filter_map(|r| frame.area(*r)).collect());
        let mut published = lock(&self.published);
        if published.history.len() == HISTORY {
            published.history.pop_front();
        }
        published.history.push_back((frame.seq, areas));
        published.latest = Some(Arc::new(frame));
        drop(published);
        self.arrived.notify_all();
    }
}

/// The system's dirty list for a frame, cut to the frame. `None` where the
/// system has no such list.
fn system_dirty(frame: &Direct3D11CaptureFrame, full: Area) -> Option<Vec<Area>> {
    let regions = frame.DirtyRegions().ok()?;
    let count = regions.Size().ok()?;
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let r = regions.GetAt(i).ok()?;
        if r.Width <= 0 || r.Height <= 0 {
            continue;
        }
        let x = r.X.max(0) as u32;
        let y = r.Y.max(0) as u32;
        let right = (r.X as i64 + r.Width as i64).clamp(0, u32::MAX as i64) as u32;
        let bottom = (r.Y as i64 + r.Height as i64).clamp(0, u32::MAX as i64) as u32;
        if right <= x || bottom <= y {
            continue;
        }
        let area = Area::new(x, y, right - x, bottom - y).intersection(&full);
        if !area.is_empty() {
            out.push(area);
        }
    }
    Some(out)
}

/// A running capture of one window or one monitor. Dropping it stops the
/// capture.
pub struct CaptureSession {
    inner: Arc<Inner>,
    closed_token: i64,
    info: SessionInfo,
}

/// Ends a session from another thread, which wakes every waiting
/// [`CaptureSession::next`].
#[derive(Clone)]
pub struct Stopper(Arc<Inner>);

impl Stopper {
    pub fn stop(&self) {
        self.0
            .end(Error::refused("the capture session was stopped"));
    }
}

impl CaptureSession {
    /// Capture one window. `hwnd` is the window handle as an integer, as in
    /// `deskhawk_core::WindowInfo::id`.
    pub fn for_window(hwnd: u64) -> Result<CaptureSession> {
        Self::for_window_with(hwnd, &CaptureOptions::default())
    }

    pub fn for_window_with(hwnd: u64, options: &CaptureOptions) -> Result<CaptureSession> {
        if !win::is_window(hwnd) {
            return Err(Error::not_found("no such window to capture"));
        }
        Self::start(Target::Window(hwnd), options)
    }

    /// Capture one monitor. `hmonitor` is the monitor handle as an integer.
    pub fn for_monitor(hmonitor: u64) -> Result<CaptureSession> {
        Self::for_monitor_with(hmonitor, &CaptureOptions::default())
    }

    pub fn for_monitor_with(hmonitor: u64, options: &CaptureOptions) -> Result<CaptureSession> {
        if win::monitor_rect(hmonitor).is_none() {
            return Err(Error::not_found("no such monitor to capture"));
        }
        Self::start(Target::Monitor(hmonitor), options)
    }

    fn start(target: Target, options: &CaptureOptions) -> Result<CaptureSession> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err(Error::unsupported(
                "this system has no Windows.Graphics.Capture",
            ));
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| os("capture is not available", e))?;
        let item: GraphicsCaptureItem = match target {
            // SAFETY: the handle was checked to name a window; the call fails cleanly otherwise.
            Target::Window(id) => unsafe { interop.CreateForWindow(win::hwnd(id)) },
            // SAFETY: the handle was checked to name a monitor; the call fails cleanly otherwise.
            Target::Monitor(id) => unsafe { interop.CreateForMonitor(win::hmonitor(id)) },
        }
        .map_err(|e| {
            Error::new(
                ErrorCode::Refused,
                format!(
                    "the system will not capture this target: {:#010x} {}",
                    e.code().0,
                    e.message()
                ),
            )
        })?;

        let size = item.Size().map_err(|e| os("the target has no size", e))?;
        if size.Width <= 0 || size.Height <= 0 {
            return Err(Error::refused("the target has no picture to capture"));
        }
        let gpu = Gpu::new().map_err(|e| os("no Direct3D 11 device", e))?;
        let device = gpu
            .winrt
            .resolve()
            .map_err(|e| os("no Direct3D 11 device", e))?;
        let inner = Arc::new(Inner {
            target,
            item,
            min_ticks: options
                .min_interval
                .map(|d| (d.as_nanos() / 100).min(i64::MAX as u128) as i64),
            live: Mutex::new(None),
            reader: Mutex::new(Reader {
                gpu,
                pool_size: size,
                content: (0, 0),
                seq: 0,
                failures: 0,
                fresh: true,
                reopening: false,
                rebuilt_unproven: false,
            }),
            published: Mutex::new(Published {
                latest: None,
                history: VecDeque::with_capacity(HISTORY),
                end: None,
            }),
            arrived: Condvar::new(),
            force_rebuild: AtomicBool::new(false),
            rebuilds: AtomicU8::new(0),
        });
        let (live, info) = Live::open(&inner, &device, size)
            .map_err(|e| os("the capture session could not be created", e))?;
        remember(&SEEN_CURSOR_OFF, info.cursor_off);
        remember(&SEEN_BORDER_OFF, info.border_off);
        remember(&SEEN_DIRTY, info.dirty_regions);

        let on_closed = Arc::downgrade(&inner);
        let closed = inner.item.Closed(
            &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                if let Some(inner) = on_closed.upgrade() {
                    inner.end(inner.target.gone());
                }
                Ok(())
            }),
        );
        let closed_token = match closed {
            Ok(token) => token,
            Err(e) => {
                live.close();
                return Err(os("the target cannot be followed", e));
            }
        };

        let session = live.session.clone();
        *lock(&inner.live) = Some(live);
        // From here the drop of `capture` closes what was opened.
        let capture = CaptureSession {
            inner,
            closed_token,
            info,
        };
        session
            .StartCapture()
            .map_err(|e| os("the capture could not start", e))?;
        Ok(capture)
    }

    /// What the system allowed for this session.
    pub fn info(&self) -> SessionInfo {
        self.info
    }

    /// The newest frame, without waiting. `None` until the first one arrives.
    pub fn latest(&self) -> Option<Arc<Frame>> {
        lock(&self.inner.published).latest.clone()
    }

    /// The newest frame with `seq > after_seq`, waiting up to `timeout` for
    /// one. Errors: `timeout` when none came, `not_found` when the window
    /// closed, `refused` when the session was stopped, `os` when the
    /// graphics device was lost for good.
    pub fn next(&self, after_seq: u64, timeout: Duration) -> Result<Arc<Frame>> {
        let deadline = Instant::now() + timeout;
        let mut published = lock(&self.inner.published);
        loop {
            if let Some(frame) = &published.latest {
                if frame.seq > after_seq {
                    return Ok(frame.clone());
                }
            }
            if let Some(end) = &published.end {
                return Err(end.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let waited_out = if left.is_zero() {
                true
            } else {
                let (guard, wait) = self
                    .inner
                    .arrived
                    .wait_timeout(published, left.min(ALIVE_CHECK))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                published = guard;
                wait.timed_out()
            };
            if waited_out {
                drop(published);
                if !self.inner.target.alive() {
                    self.inner.end(self.inner.target.gone());
                } else if left.is_zero() {
                    return Err(Error::timeout("no new frame arrived in time"));
                }
                published = lock(&self.inner.published);
            }
        }
    }

    /// The areas the system reported dirty in every frame after `after_seq`,
    /// counted from the frame's own top-left. `None` when the system gave no
    /// list for one of them or the frames are too old to be remembered: the
    /// caller then treats the whole frame as changed.
    pub fn dirty_since(&self, after_seq: u64) -> Option<Vec<Area>> {
        let published = lock(&self.inner.published);
        let newest = published.latest.as_ref()?.seq;
        if newest <= after_seq {
            return Some(Vec::new());
        }
        let oldest = published.history.front()?.0;
        if oldest > after_seq + 1 {
            return None;
        }
        let mut out = Vec::new();
        for (seq, areas) in published.history.iter() {
            if *seq > after_seq {
                out.extend_from_slice(areas.as_deref()?);
            }
        }
        Some(out)
    }

    /// `Ok` while frames can still come, else why they stopped.
    pub fn status(&self) -> Result<()> {
        match &lock(&self.inner.published).end {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// A handle that ends the session from another thread.
    pub fn stopper(&self) -> Stopper {
        Stopper(self.inner.clone())
    }

    /// Times the graphics device was rebuilt after a loss.
    pub fn rebuilds(&self) -> u32 {
        self.inner.rebuilds.load(Ordering::SeqCst) as u32
    }

    /// Makes the next frame behave as if the graphics device had been lost,
    /// so tests can walk the rebuild path. Not for other use.
    #[doc(hidden)]
    pub fn debug_lose_device(&self) {
        self.inner.force_rebuild.store(true, Ordering::SeqCst);
    }
}

/// One picture of one window alone, from a capture of that window, then the
/// capture is stopped. The compositor draws the window on its own for it, so
/// windows that lie over it on screen are not in the picture, nor are its
/// menus and other windows of its own.
pub fn grab_window(hwnd: u64, timeout: Duration) -> Result<Frame> {
    let session = CaptureSession::for_window(hwnd)?;
    let frame = session.next(0, timeout)?;
    Ok(Frame::clone(&frame))
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.inner
            .end(Error::refused("the capture session was stopped"));
        let _ = self.inner.item.RemoveClosed(self.closed_token);
        // Waits for a reopening that is under way, then closes what it made.
        let live = lock(&self.inner.live).take();
        if let Some(live) = live {
            live.close();
        }
    }
}
