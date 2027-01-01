//! Direct3D 11 device and a Windows Graphics Capture session.
use crate::{nudge::Nudger, win, SourceId};
use anyhow::{anyhow, bail, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::{h, Interface};
use windows::Foundation::{Metadata::ApiInformation, TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowDisplayAffinity, IsIconic, IsWindow};

pub struct Gpu { pub device: ID3D11Device, pub ctx: ID3D11DeviceContext, rt: IDirect3DDevice }
impl Gpu {
    pub fn new() -> Result<Self> {
        let make = |kind, flags| -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
            let (mut d, mut c) = (None, None);
            unsafe { D3D11CreateDevice(None, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))?; }
            Ok((d.unwrap(), c.unwrap()))
        };
        let bgra = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let (device, ctx) = make(D3D_DRIVER_TYPE_HARDWARE, bgra | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
            .or_else(|_| make(D3D_DRIVER_TYPE_HARDWARE, bgra)).or_else(|_| make(D3D_DRIVER_TYPE_WARP, bgra)).context("No usable graphics device")?;
        // The encoder and the capture API use the device from their own threads.
        unsafe { let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true); }
        let rt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
        Ok(Self { device, ctx, rt })
    }
    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, usage: D3D11_USAGE, bind: u32, cpu: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: usage, BindFlags: bind, CPUAccessFlags: cpu, MiscFlags: 0 };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t))?; }
        t.ok_or_else(|| anyhow!("CreateTexture2D returned nothing"))
    }
    /// Reason the GPU device was lost, if it was.
    pub fn lost(&self) -> Option<String> { unsafe { self.device.GetDeviceRemovedReason() }.err().map(|e| format!("Graphics device lost: {}", e.message())) }
}

pub struct Frame { _f: Direct3D11CaptureFrame, pub tex: ID3D11Texture2D, pub size: (u32, u32), /// Raw QPC time it was composed.
    pub q: i64 }

pub struct Capture { item: GraphicsCaptureItem, closed_token: i64, pool: Direct3D11CaptureFramePool, session: GraphicsCaptureSession, rt: IDirect3DDevice, size: SizeInt32, closed: Arc<AtomicBool>, id: SourceId, checked: std::time::Instant, _nudge: Option<Nudger> }
const BUFFERS: i32 = 4;

impl Capture {
    pub fn open(gpu: &Gpu, id: &SourceId, min_interval_hns: i64) -> Result<Self> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) { bail!("Screen capture needs Windows 10 version 2004 or newer"); }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            match *id {
                SourceId::Monitor(m) => interop.CreateForMonitor(win::hmon(m)).context("That display is no longer connected")?,
                SourceId::Window(w) => {
                    let hw = win::hwnd(w);
                    if !IsWindow(Some(hw)).as_bool() { bail!("That window is closed"); }
                    let mut aff = 0;
                    if GetWindowDisplayAffinity(hw, &mut aff).is_ok() && aff != 0 { bail!("That app blocks screen capture of its window"); }
                    interop.CreateForWindow(hw).context("Windows refused to capture that window")?
                }
            }
        };
        let size = item.Size()?;
        let size = SizeInt32 { Width: size.Width.max(1), Height: size.Height.max(1) };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(false)?;
        let class = h!("Windows.Graphics.Capture.GraphicsCaptureSession");
        let has = |p| ApiInformation::IsPropertyPresent(class, p).unwrap_or(false);
        if has(h!("IsBorderRequired")) {
            // Desktop apps are granted this without a prompt; elsewhere the yellow border simply stays.
            let _ = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|o| o.join());
            if let Err(e) = session.SetIsBorderRequired(false) { log::info!("capture border stays: {e}"); }
        }
        if has(h!("MinUpdateInterval")) { let _ = session.SetMinUpdateInterval(TimeSpan { Duration: min_interval_hns.max(10_000) }); }
        // IncludeSecondaryWindows (Windows 11 24H2) is left off on purpose: it turns windows parked off-screen black.
        let closed = Arc::new(AtomicBool::new(false));
        let c = closed.clone();
        let closed_token = item.Closed(&TypedEventHandler::new(move |_, _| { c.store(true, Ordering::SeqCst); Ok(()) }))?;
        session.StartCapture()?;
        Ok(Self { item, closed_token, pool, session, rt: gpu.rt.clone(), size, closed, id: id.clone(), checked: std::time::Instant::now(), _nudge: if let SourceId::Window(w) = *id { Some(Nudger::start(w)) } else { None } })
    }
    /// The source is gone. Checked directly too, because the Closed event is not always delivered.
    pub fn closed(&mut self) -> bool {
        if self.checked.elapsed().as_millis() > 200 {
            self.checked = std::time::Instant::now();
            let there = match self.id { SourceId::Window(w) => unsafe { IsWindow(Some(win::hwnd(w))) }.as_bool(), SourceId::Monitor(m) => win::monitor_info(win::hmon(m)).is_some() };
            if !there { self.closed.store(true, Ordering::SeqCst); }
        }
        self.closed.load(Ordering::SeqCst)
    }
    /// Next queued frame, oldest first. Never blocks.
    pub fn next(&mut self) -> Option<Frame> {
        let f = self.pool.TryGetNextFrame().ok()?;
        let cs = f.ContentSize().ok()?;
        let tex: ID3D11Texture2D = unsafe { f.Surface().ok()?.cast::<IDirect3DDxgiInterfaceAccess>().ok()?.GetInterface() }.ok()?;
        let q = f.SystemRelativeTime().ok()?.Duration;
        if cs != self.size && cs.Width > 0 && cs.Height > 0 {
            self.size = cs;
            if let Err(e) = self.pool.Recreate(&self.rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, cs) { log::warn!("frame pool resize: {e}"); }
        }
        // Right after a window grows, the texture is still the old size.
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut d) };
        Some(Frame { _f: f, tex, size: ((cs.Width.max(1) as u32).min(d.Width), (cs.Height.max(1) as u32).min(d.Height)), q })
    }
    /// Wait for the first picture; a minimised window never gives one.
    pub fn first(&mut self, id: &SourceId, timeout_ms: u32) -> Result<Frame> {
        for _ in 0..timeout_ms / 4 + 1 {
            if let Some(f) = self.next() { return Ok(f); }
            if self.closed() { bail!("The window closed"); }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        if let SourceId::Window(w) = *id { if unsafe { IsIconic(win::hwnd(w)) }.as_bool() { bail!("That window is minimised. Restore it and try again."); } }
        bail!("No picture arrived from that source")
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Copies frames to the CPU as RGBA.
#[derive(Default)]
pub struct Readback { staging: Option<(ID3D11Texture2D, u32, u32)> }
impl Readback {
    pub fn read(&mut self, gpu: &Gpu, f: &Frame) -> Result<crate::Image> {
        let (w, h) = f.size;
        if !matches!(&self.staging, Some((_, a, b)) if (*a, *b) == (w, h)) {
            self.staging = Some((gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?, w, h));
        }
        let t = &self.staging.as_ref().unwrap().0;
        let mut rgba = vec![0u8; w as usize * h as usize * 4];
        unsafe {
            let b = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            gpu.ctx.CopySubresourceRegion(t, 0, 0, 0, 0, &f.tex, 0, Some(&b));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for (y, row) in rgba.chunks_exact_mut(w as usize * 4).enumerate() {
                let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize * 4);
                for (d, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) { d.copy_from_slice(&[s[2], s[1], s[0], 255]); }
            }
            gpu.ctx.Unmap(t, 0);
        }
        Ok(crate::Image { width: w, height: h, rgba })
    }
}
