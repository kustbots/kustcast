//! The GPU compositor. One frame = background, card shadow, card (recording + window frame), overlays.
use crate::stage::{sane_crop, Stage, M3};
use crate::text::Text;
use crate::video::{Pix, VideoFrame};
use crate::{cursors, Layer};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use kc_core::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct Prim { pub quad: [f32; 4], pub xf: [f32; 4], pub a: [f32; 4], pub b: [f32; 4], pub c0: [f32; 4], pub c1: [f32; 4], pub uv: [f32; 4] }

const RECT: f32 = 0.0;
const SHADOW: f32 = 1.0;
const RING: f32 = 2.0;
const GLOW: f32 = 3.0;
const CAPSULE: f32 = 4.0;
const SPRITE: f32 = 6.0;
const SPRITE_SHADOW: f32 = 7.0;
const WEBCAM: f32 = 8.0;
const DIM: f32 = 9.0;
const DIM_CARD: f32 = 10.0;
const STAR: f32 = 11.0;
const COMET: f32 = 12.0;
const ARROW: f32 = 13.0;

impl Prim {
    fn new(kind: f32, c: (f32, f32), half: (f32, f32), color: Color) -> Self { Prim { quad: [c.0, c.1, half.0, half.1], xf: [1.0, 0.0, 0.0, kind], c0: color, c1: color, ..Default::default() } }
    fn a(mut self, a: [f32; 4]) -> Self { self.a = a; self }
    fn b(mut self, b: [f32; 4]) -> Self { self.b = b; self }
    fn c1(mut self, c: Color) -> Self { self.c1 = c; self }
    fn uv(mut self, c: [f32; 4]) -> Self { self.uv = c; self }
    fn turn(mut self, r: f32) -> Self { let (s, c) = r.sin_cos(); self.xf[0] = c; self.xf[1] = s; self }
    /// In layout space: moves with the camera.
    fn on_card(mut self, yes: bool) -> Self { self.xf[2] = yes as u32 as f32; self }
}
fn rect(c: (f32, f32), half: (f32, f32), r: f32, top: Color, bottom: Color) -> Prim { Prim::new(RECT, c, (half.0 + 1.5, half.1 + 1.5), top).a([half.0, half.1, r, 0.0]).c1(bottom) }
fn bordered(mut p: Prim, w: f32, c: Color) -> Prim { p.a[3] = w; p.uv = c; p }
fn shadow(c: (f32, f32), half: (f32, f32), r: f32, sigma: f32, col: Color) -> Prim { Prim::new(SHADOW, c, (half.0 + 3.0 * sigma, half.1 + 3.0 * sigma), col).a([half.0, half.1, r, sigma]) }
fn ring(c: (f32, f32), r: f32, half_w: f32, soft: f32, col: Color) -> Prim { let e = r + half_w + soft + 2.0; Prim::new(RING, c, (e, e), col).a([r, half_w, soft, 0.0]) }
fn glow(c: (f32, f32), r: f32, power: f32, add: f32, col: Color) -> Prim { Prim::new(GLOW, c, (r, r), col).a([r, power, add, 0.0]) }
fn capsule(a: (f32, f32), b: (f32, f32), r0: f32, r1: f32, soft: f32, col: Color) -> Prim {
    let c = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let e = r0.max(r1) + soft + 1.5;
    Prim::new(CAPSULE, c, ((a.0 - b.0).abs() * 0.5 + e, (a.1 - b.1).abs() * 0.5 + e), col).a([a.0 - c.0, a.1 - c.1, b.0 - c.0, b.1 - c.1]).b([r0, r1, soft, 0.0])
}
fn alpha(c: Color, a: f32) -> Color { [c[0], c[1], c[2], c[3] * a] }
/// Small numbers are multiples of a normal 6 px line; anything larger is px at 1080p.
fn weight(t: f32) -> f32 { if t <= 5.0 { t.max(0.15) * 6.0 } else { t } }
fn luma(c: Color) -> f32 { 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2] }
fn out_cubic(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }
fn out_expo(t: f32) -> f32 { if t >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-9.0 * t.max(0.0)) } }
fn out_back(t: f32) -> f32 { let t = t.clamp(0.0, 1.0) - 1.0; 1.0 + 2.5 * t * t * t + 1.5 * t * t }
fn ramp(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
/// Repeatable pseudo-random 0..1.
fn rnd(seed: u32, i: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B1) ^ i.wrapping_mul(0x85EB_CA77);
    x = (x ^ (x >> 15)).wrapping_mul(0x2C1B_3C6D);
    x = (x ^ (x >> 12)).wrapping_mul(0x297A_2D39);
    (x ^ (x >> 15)) as f32 / u32::MAX as f32
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    size: [f32; 4], fwd: [[f32; 4]; 3], inv: [[f32; 4]; 3], inv_prev: [[f32; 4]; 3],
    card: [f32; 4], content: [f32; 4], crop: [f32; 4], src: [f32; 4], style: [f32; 4], border: [f32; 4],
    bg: [f32; 4], bg2: [f32; 4], stops: [[f32; 4]; 16], pos: [f32; 16], waves: [[f32; 4]; 4], trail: [[f32; 4]; 32], holes: [[f32; 4]; 8], counts: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Util { n: [f32; 4], rect: [[f32; 4]; 16], kind: [[f32; 4]; 16] }

fn rows(m: &M3) -> [[f32; 4]; 3] { m.map(|r| [r[0] as f32, r[1] as f32, r[2] as f32, 0.0]) }

/// sRGB to OKLab, so gradients blend without muddy middles.
fn oklab(c: Color) -> [f32; 4] {
    let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (f(c[0]), f(c[1]), f(c[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s, c[3]]
}

/// A texture with its mip chain and the bind groups that build it.
struct Tex { tex: wgpu::Texture, view: wgpu::TextureView, size: (u32, u32), levels: Vec<wgpu::TextureView>, mips: Vec<wgpu::BindGroup> }

/// A decoded picture on its way to the GPU.
pub(crate) struct Input<'a> { pub w: u32, pub h: u32, pub data: &'a Arc<Vec<u8>>, pub pix: Pix, pub matrix: &'static str, pub full: bool }
impl<'a> Input<'a> { fn rgba(f: &'a VideoFrame) -> Self { Input { w: f.width, h: f.height, data: &f.data, pix: Pix::Rgba, matrix: "bt709", full: true } } }

struct Gpu {
    bgl: wgpu::BindGroupLayout, ubgl: wgpu::BindGroupLayout, samp: wgpu::Sampler,
    bg: wgpu::RenderPipeline, card: wgpu::RenderPipeline, prim: wgpu::RenderPipeline,
    mip: wgpu::RenderPipeline, nv12: wgpu::RenderPipeline, redact: wgpu::RenderPipeline,
    util: wgpu::Buffer, redact_u: wgpu::Buffer, blank: wgpu::TextureView,
}
impl Gpu {
    fn tex(&self, d: &wgpu::Device, label: &str, size: (u32, u32), mips: bool) -> Tex {
        let levels = if mips { 32 - size.0.max(size.1).leading_zeros() } else { 1 };
        let tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some(label), size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 }, mip_level_count: levels, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: FMT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
        });
        let views: Vec<_> = (0..levels).map(|i| tex.create_view(&wgpu::TextureViewDescriptor { base_mip_level: i, mip_level_count: Some(1), ..Default::default() })).collect();
        let groups = (1..levels as usize).map(|i| self.util_group(d, &views[i - 1], &self.blank, &self.util)).collect();
        Tex { view: tex.create_view(&Default::default()), tex, size, levels: views, mips: groups }
    }
    fn util_group(&self, d: &wgpu::Device, a: &wgpu::TextureView, b: &wgpu::TextureView, u: &wgpu::Buffer) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.ubgl, entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(a) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(b) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.samp) }, wgpu::BindGroupEntry { binding: 3, resource: u.as_entire_binding() }] })
    }
    fn full_pass(&self, e: &mut wgpu::CommandEncoder, to: &wgpu::TextureView, p: &wgpu::RenderPipeline, g: &wgpu::BindGroup) {
        let mut r = pass(e, to, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        r.set_pipeline(p);
        r.set_bind_group(0, g, &[]);
        r.draw(0..3, 0..1);
    }
    fn build_mips(&self, e: &mut wgpu::CommandEncoder, t: &Tex) { for (i, g) in t.mips.iter().enumerate() { self.full_pass(e, &t.levels[i + 1], &self.mip, g); } }
}
fn pass<'e>(e: &'e mut wgpu::CommandEncoder, to: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'e> {
    e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: to, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None })
}
fn upload(q: &wgpu::Queue, t: &wgpu::Texture, size: (u32, u32), bpp: u32, data: &[u8]) {
    q.write_texture(t.as_image_copy(), data, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.0 * bpp), rows_per_image: None }, wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 });
}

/// Upload buffers that are mapped once and reused: wgpu's own `write_texture` allocates a new one per picture,
/// which costs more than the copy itself at 4K.
#[derive(Default)]
struct Staging(Vec<Slot>);
struct Slot { buf: wgpu::Buffer, ready: Arc<std::sync::atomic::AtomicBool>, used: bool }
impl Staging {
    /// Copies planes of (texture, bytes per row, rows, data) in one go. False when every buffer is still in flight.
    fn put(&mut self, d: &wgpu::Device, e: &mut wgpu::CommandEncoder, planes: &[(&wgpu::Texture, u32, u32, &[u8])]) -> bool {
        use std::sync::atomic::Ordering::*;
        let pitch = |b: u32| b.next_multiple_of(256);
        let need: u64 = planes.iter().map(|p| pitch(p.1) as u64 * p.2 as u64).sum();
        self.0.retain(|s| s.buf.size() == need);
        let i = match self.0.iter().position(|s| s.ready.load(Acquire)) {
            Some(i) => i,
            None if self.0.len() < 4 => {
                let buf = d.create_buffer(&wgpu::BufferDescriptor { label: Some("upload"), size: need, usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: true });
                self.0.push(Slot { buf, ready: Arc::new(true.into()), used: false });
                self.0.len() - 1
            }
            None => return false,
        };
        let s = &mut self.0[i];
        {
            let Ok(mut m) = s.buf.get_mapped_range_mut(..) else { return false };
            let mut at = 0;
            for (_, row, rows, data) in planes {
                let (row, step) = (*row as usize, pitch(*row) as usize);
                if row == step { m.slice(at..at + row * *rows as usize).copy_from_slice(data); }
                else { for (y, r) in data.chunks_exact(row).enumerate() { m.slice(at + y * step..at + y * step + row).copy_from_slice(r); } }
                at += step * *rows as usize;
            }
        }
        s.buf.unmap();
        s.ready.store(false, Release);
        s.used = true;
        let mut at = 0;
        for (t, row, rows, _) in planes {
            e.copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &s.buf, layout: wgpu::TexelCopyBufferLayout { offset: at, bytes_per_row: Some(pitch(*row)), rows_per_image: None } }, t.as_image_copy(), t.size());
            at += pitch(*row) as u64 * *rows as u64;
        }
        true
    }
    /// After the submit that used them: map again as soon as the GPU has finished reading.
    fn recycle(&mut self) {
        for s in self.0.iter_mut().filter(|s| s.used) {
            s.used = false;
            let r = s.ready.clone();
            s.buf.map_async(wgpu::MapMode::Write, .., move |ok| if ok.is_ok() { r.store(true, std::sync::atomic::Ordering::Release) });
        }
    }
}

/// A video source on the GPU; uploads only when the picture changes.
#[derive(Default)]
struct Feed { tex: Option<Tex>, planes: Option<(wgpu::Texture, wgpu::Texture, wgpu::BindGroup, wgpu::Buffer)>, held: Option<Arc<Vec<u8>>>, staging: Staging }
impl Feed {
    fn set(&mut self, g: &Gpu, d: &wgpu::Device, q: &wgpu::Queue, e: &mut wgpu::CommandEncoder, f: &Input) -> bool {
        let size = (f.w, f.h);
        let n = f.w as usize * f.h as usize;
        let max = d.limits().max_texture_dimension_2d;
        if f.w == 0 || f.h == 0 || f.w > max || f.h > max || f.data.len() < if f.pix == Pix::Rgba { n * 4 } else { n * 3 / 2 } { return false; }
        if self.tex.as_ref().is_some_and(|t| t.size == size) && self.held.as_ref().is_some_and(|h| Arc::ptr_eq(h, f.data)) { return false; }
        if self.tex.as_ref().is_none_or(|t| t.size != size) { self.tex = Some(g.tex(d, "video", size, true)); self.planes = None; }
        let t = self.tex.as_ref().unwrap();
        match f.pix {
            Pix::Rgba => if !self.staging.put(d, e, &[(&t.tex, f.w * 4, f.h, &f.data[..n * 4])]) { upload(q, &t.tex, size, 4, &f.data[..n * 4]) },
            Pix::Nv12 => {
                let (y, uv, bind, buf) = self.planes.get_or_insert_with(|| {
                    let mk = |w, h, format| d.create_texture(&wgpu::TextureDescriptor { label: Some("plane"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
                    let (y, uv) = (mk(f.w, f.h, wgpu::TextureFormat::R8Unorm), mk(f.w / 2, f.h / 2, wgpu::TextureFormat::Rg8Unorm));
                    let buf = d.create_buffer(&wgpu::BufferDescriptor { label: None, size: std::mem::size_of::<Util>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                    let b = g.util_group(d, &y.create_view(&Default::default()), &uv.create_view(&Default::default()), &buf);
                    (y, uv, b, buf)
                });
                let (kr, kb) = match f.matrix { "bt601" => (0.299, 0.114), "bt2020" => (0.2627, 0.0593), _ => (0.2126, 0.0722) };
                q.write_buffer(buf, 0, bytemuck::bytes_of(&[f.full as u32 as f32, kr, kb, 0.0]));
                if !self.staging.put(d, e, &[(y, f.w, f.h, &f.data[..n]), (uv, f.w, f.h / 2, &f.data[n..n * 3 / 2])]) {
                    upload(q, y, size, 1, &f.data[..n]);
                    upload(q, uv, (f.w / 2, f.h / 2), 2, &f.data[n..n * 3 / 2]);
                }
                g.full_pass(e, &t.levels[0], &g.nv12, bind);
            }
        }
        g.build_mips(e, t);
        self.held = Some(f.data.clone());
        true
    }
}

pub struct Compositor {
    gpu: Gpu,
    text: Text,
    globals: wgpu::Buffer, globals2: wgpu::Buffer,
    inst: wgpu::Buffer, inst_cap: usize,
    target: Option<Tex>,
    screen: Feed, webcam: Feed,
    redacted: Option<Tex>,
    image: Option<(PathBuf, Option<Tex>)>,
    chrome: Option<(String, Tex)>,
    sprites: wgpu::Texture, sprite_view: wgpu::TextureView, theme: Option<CursorTheme>,
}

impl Compositor {
    pub fn new(d: &wgpu::Device, q: &wgpu::Queue) -> Result<Self> {
        use wgpu::*;
        let scope = d.push_error_scope(ErrorFilter::Validation);
        let both = ShaderStages::VERTEX | ShaderStages::FRAGMENT;
        let uni = |binding| BindGroupLayoutEntry { binding, visibility: both, ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let tx = |binding, dim| BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension: dim, multisampled: false }, count: None };
        let sm = |binding| BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty: BindingType::Sampler(SamplerBindingType::Filtering), count: None };
        let d2 = TextureViewDimension::D2;
        let bgl = d.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("frame"), entries: &[uni(0), sm(1), tx(2, d2), tx(3, d2), tx(4, d2), tx(5, d2), tx(6, d2), tx(7, TextureViewDimension::D2Array)] });
        let ubgl = d.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("util"), entries: &[tx(0, d2), tx(1, d2), sm(2), uni(3)] });
        let main = d.create_shader_module(ShaderModuleDescriptor { label: Some("frame"), source: ShaderSource::Wgsl(include_str!("shader.wgsl").into()) });
        let util = d.create_shader_module(ShaderModuleDescriptor { label: Some("util"), source: ShaderSource::Wgsl(include_str!("util.wgsl").into()) });
        let pipe = |label: &str, m: &ShaderModule, l: &BindGroupLayout, vs: &str, fs: &str, blend: bool| {
            let attrs = vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4];
            let inst = [Some(VertexBufferLayout { array_stride: std::mem::size_of::<Prim>() as u64, step_mode: VertexStepMode::Instance, attributes: &attrs })];
            d.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&d.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(l)], immediate_size: 0 })),
                vertex: VertexState { module: m, entry_point: Some(vs), compilation_options: Default::default(), buffers: if vs == "vs_prim" { &inst } else { &[] } },
                primitive: PrimitiveState { topology: if vs == "vs_prim" { PrimitiveTopology::TriangleStrip } else { PrimitiveTopology::TriangleList }, ..Default::default() },
                depth_stencil: None, multisample: Default::default(),
                fragment: Some(FragmentState { module: m, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(ColorTargetState { format: FMT, blend: blend.then_some(BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: ColorWrites::ALL })] }),
                multiview_mask: None, cache: None,
            })
        };
        let buf = |label, size: usize, usage| d.create_buffer(&BufferDescriptor { label: Some(label), size: size as u64, usage: usage | BufferUsages::COPY_DST, mapped_at_creation: false });
        let blank = d.create_texture(&TextureDescriptor { label: Some("blank"), size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format: FMT, usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST, view_formats: &[] });
        upload(q, &blank, (1, 1), 4, &[18, 18, 22, 255]);
        let samp = d.create_sampler(&SamplerDescriptor { label: None, mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, mipmap_filter: MipmapFilterMode::Linear, ..Default::default() });
        let gpu = Gpu {
            bg: pipe("background", &main, &bgl, "vs_full", "fs_bg", false), card: pipe("card", &main, &bgl, "vs_full", "fs_card", true), prim: pipe("overlay", &main, &bgl, "vs_prim", "fs_prim", true),
            mip: pipe("mip", &util, &ubgl, "vs_full", "fs_mip", false), nv12: pipe("nv12", &util, &ubgl, "vs_full", "fs_nv12", false), redact: pipe("redact", &util, &ubgl, "vs_full", "fs_redact", false),
            util: buf("util", std::mem::size_of::<Util>(), BufferUsages::UNIFORM), redact_u: buf("redact", std::mem::size_of::<Util>(), BufferUsages::UNIFORM),
            blank: blank.create_view(&Default::default()), bgl, ubgl, samp,
        };
        let sprites = d.create_texture(&TextureDescriptor { label: Some("cursors"), size: Extent3d { width: cursors::SPRITE, height: cursors::SPRITE, depth_or_array_layers: cursors::SHAPES.len() as u32 }, mip_level_count: cursors::SPRITE.ilog2() + 1, sample_count: 1, dimension: TextureDimension::D2, format: FMT, usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST, view_formats: &[] });
        let sprite_view = sprites.create_view(&TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() });
        let c = Compositor {
            text: Text::new(d), globals: buf("globals", std::mem::size_of::<Globals>(), BufferUsages::UNIFORM), globals2: buf("globals2", std::mem::size_of::<Globals>(), BufferUsages::UNIFORM),
            inst: buf("overlay", 512 * std::mem::size_of::<Prim>(), BufferUsages::VERTEX), inst_cap: 512,
            target: None, screen: Feed::default(), webcam: Feed::default(), redacted: None, image: None, chrome: None, sprites, sprite_view, theme: None, gpu,
        };
        if let Some(e) = pollster::block_on(scope.pop()) { anyhow::bail!("This graphics card cannot run the renderer: {e}"); }
        Ok(c)
    }

    /// Draws into an internal Rgba8Unorm (sRGB-encoded values, premultiplied alpha) texture of `size` and returns its
    /// view. The view is replaced only when `size` changes.
    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, project: &Project, dir: &Path, frame: &FrameState, screen: Option<&VideoFrame>, webcam: Option<&VideoFrame>, size: (u32, u32)) -> Result<&wgpu::TextureView> {
        self.render_layer(device, queue, project, dir, frame, screen, webcam, size, Layer::All)
    }
    /// Like `render`, for one layer. WebcamOnly draws the bubble alone on transparency.
    #[allow(clippy::too_many_arguments)]
    pub fn render_layer(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, project: &Project, dir: &Path, frame: &FrameState, screen: Option<&VideoFrame>, webcam: Option<&VideoFrame>, size: (u32, u32), layer: Layer) -> Result<&wgpu::TextureView> {
        let s = screen.map(Input::rgba);
        let w = webcam.map(Input::rgba);
        self.draw(device, queue, project, dir, frame, s.as_ref(), w.as_ref(), size, layer, false)?;
        Ok(&self.target.as_ref().unwrap().view)
    }
    /// The texture behind the returned view (COPY_SRC), once something has been rendered.
    pub fn texture(&self) -> Option<&wgpu::Texture> { self.target.as_ref().map(|t| &t.tex) }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&mut self, d: &wgpu::Device, q: &wgpu::Queue, p: &Project, dir: &Path, f: &FrameState, screen: Option<&Input>, webcam: Option<&Input>, size: (u32, u32), layer: Layer, fill_webcam: bool) -> Result<()> {
        let max = d.limits().max_texture_dimension_2d;
        let size = (size.0.clamp(1, max), size.1.clamp(1, max));
        if self.target.as_ref().is_none_or(|t| t.size != size) { self.target = Some(self.gpu.tex(d, "canvas", size, false)); }
        let mut enc = d.create_command_encoder(&Default::default());
        let mut fresh = false;
        if let Some(s) = screen { fresh = self.screen.set(&self.gpu, d, q, &mut enc, s); } else { self.screen = Feed::default(); }
        if let Some(w) = webcam { self.webcam.set(&self.gpu, d, q, &mut enc, w); } else { self.webcam = Feed::default(); }
        if self.theme != Some(p.cursor.theme) { self.load_theme(q, p.cursor.theme); }
        let show = layer != Layer::WebcamOnly;

        let st = Stage::new(p, f, size);
        let mut g = Globals::zeroed();
        g.size = [size.0 as f32, size.1 as f32, st.unit, f.t_out as f32];
        g.fwd = rows(&st.fwd);
        g.inv = rows(&st.inv);
        g.inv_prev = rows(&st.inv_prev);
        g.card = st.card;
        g.content = st.content;
        if show { self.background(d, q, &mut enc, p, dir, size, &mut g); }
        g.style = [p.frame.radius.max(0.0) * st.unit, p.frame.border.max(0.0) * st.unit, p.frame.motion_blur.clamp(0.0, 1.0) * 1.8, st.chrome];
        g.border = p.frame.border_color;

        // Redaction happens on the source pixels, before any resampling can spread them.
        let mut red = Util::zeroed();
        let src = self.screen.tex.as_ref().map(|t| t.size).unwrap_or((1, 1));
        for &(i, o) in &f.annotations {
            let Some(a) = p.annotations.get(i) else { continue };
            let (kind, s) = match a.kind { AnnotationKind::Blur { strength } => (0.0, strength), AnnotationKind::Pixelate { strength } => (1.0, strength), _ => continue };
            let n = red.n[0] as usize;
            if o <= 0.0 || n >= 16 { continue; }
            let (x0, x1) = (a.rect.x.min(a.rect.x + a.rect.w), a.rect.x.max(a.rect.x + a.rect.w));
            let (y0, y1) = (a.rect.y.min(a.rect.y + a.rect.h), a.rect.y.max(a.rect.y + a.rect.h));
            let (w, h) = (src.0 as f32, src.1 as f32);
            // Never semi-transparent, even while fading in: hidden means hidden.
            red.rect[n] = [(x0 * w).floor() - 1.0, (y0 * h).floor() - 1.0, (x1 * w).ceil() + 1.0, (y1 * h).ceil() + 1.0];
            red.kind[n] = [kind, ((if kind == 0.0 { 22.0 + 50.0 * s.clamp(0.0, 1.0) } else { 20.0 + 44.0 * s.clamp(0.0, 1.0) }) * h / 1080.0).max(12.0), 0.0, 0.0];
            red.n[0] += 1.0;
        }
        let hide = red.n[0] > 0.0 && self.screen.tex.is_some();
        if hide {
            let s = self.screen.tex.as_ref().unwrap();
            if self.redacted.as_ref().is_none_or(|t| t.size != s.size) { self.redacted = Some(self.gpu.tex(d, "redacted", s.size, true)); }
            let r = self.redacted.as_ref().unwrap();
            q.write_buffer(&self.gpu.redact_u, 0, bytemuck::bytes_of(&red));
            let b = self.gpu.util_group(d, &s.view, &self.gpu.blank, &self.gpu.redact_u);
            self.gpu.full_pass(&mut enc, &r.levels[0], &self.gpu.redact, &b);
            self.gpu.build_mips(&mut enc, r);
        } else if fresh { self.redacted = None; }

        let c = sane_crop(p.frame.crop);
        let (sw, sh) = (src.0 as f32, src.1 as f32);
        g.crop = [c.x * sw, c.y * sh, c.w * sw, c.h * sh];
        g.src = [sw, sh, self.screen.tex.as_ref().map_or(1, |t| t.levels.len()) as f32, 0.0];
        if show && st.chrome > 0.0 { self.chrome(d, q, p, &st); }

        let (mut under, mut over) = (vec![], vec![]);
        for _ in 0..2 {
            under.clear();
            over.clear();
            g.counts = [0.0; 4];
            if show { self.overlays(q, p, f, &st, size, &mut g, &mut under, &mut over); }
            if layer != Layer::ScreenOnly && (p.webcam.enabled || layer == Layer::WebcamOnly) { self.camera_bubble(p, f, &st, size, fill_webcam, &mut over); }
            if show { self.captions_and_keys(q, p, f, &st, size, &mut over); }
            if !self.text.full { break; }
            self.text.clear_atlas();
        }
        let n_under = under.len() as u32;
        under.append(&mut over);
        if under.len() > self.inst_cap {
            self.inst_cap = under.len().next_power_of_two();
            self.inst = d.create_buffer(&wgpu::BufferDescriptor { label: Some("overlay"), size: (self.inst_cap * std::mem::size_of::<Prim>()) as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        }
        if !under.is_empty() { q.write_buffer(&self.inst, 0, bytemuck::cast_slice(&under)); }
        q.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));
        let content = if hide { self.redacted.as_ref() } else { self.screen.tex.as_ref() }.map_or(&self.gpu.blank, |t| &t.view);
        let chrome = self.chrome.as_ref().map_or(&self.gpu.blank, |t| &t.1.view);
        let bind = self.frame_group(d, &self.globals, content, chrome);
        {
            let mut r = pass(&mut enc, &self.target.as_ref().unwrap().view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
            r.set_bind_group(0, &bind, &[]);
            if show && g.bg[0] > 0.0 { r.set_pipeline(&self.gpu.bg); r.draw(0..3, 0..1); }
            r.set_vertex_buffer(0, self.inst.slice(..));
            if n_under > 0 { r.set_pipeline(&self.gpu.prim); r.draw(0..4, 0..n_under); }
            if show { r.set_pipeline(&self.gpu.card); r.draw(0..3, 0..1); }
            if under.len() as u32 > n_under { r.set_pipeline(&self.gpu.prim); r.draw(0..4, n_under..under.len() as u32); }
        }
        q.submit([enc.finish()]);
        self.screen.staging.recycle();
        self.webcam.staging.recycle();
        Ok(())
    }

    fn frame_group(&self, d: &wgpu::Device, g: &wgpu::Buffer, content: &wgpu::TextureView, chrome: &wgpu::TextureView) -> wgpu::BindGroup {
        let t = |binding, v| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(v) };
        let image = self.image.as_ref().and_then(|i| i.1.as_ref()).map_or(&self.gpu.blank, |t| &t.view);
        let cam = self.webcam.tex.as_ref().map_or(&self.gpu.blank, |t| &t.view);
        d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.gpu.bgl, entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: g.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.gpu.samp) },
            t(2, content), t(3, chrome), t(4, image), t(5, cam), t(6, &self.text.view), t(7, &self.sprite_view)] })
    }

    fn load_theme(&mut self, q: &wgpu::Queue, t: CursorTheme) {
        self.theme = Some(t);
        if t == CursorTheme::Hidden { return; }
        for (z, levels) in cursors::theme(t).iter().enumerate() { for (i, px) in levels.iter().enumerate() {
            let n = cursors::SPRITE >> i;
            q.write_texture(wgpu::TexelCopyTextureInfo { texture: &self.sprites, mip_level: i as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: z as u32 }, aspect: wgpu::TextureAspect::All }, px,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: None }, wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 });
        } }
    }

    #[allow(clippy::too_many_arguments)]
    fn background(&mut self, d: &wgpu::Device, q: &wgpu::Queue, enc: &mut wgpu::CommandEncoder, p: &Project, dir: &Path, size: (u32, u32), g: &mut Globals) {
        match &p.frame.background {
            Background::Transparent => {}
            Background::Solid(c) => { g.bg[0] = 1.0; g.stops[0] = *c; }
            Background::Gradient { stops, angle } => {
                let mut s = stops.clone();
                s.sort_by(|a, b| a.0.total_cmp(&b.0));
                s.truncate(16);
                if s.is_empty() { return; }
                // CSS angles: 0 points up, 90 right.
                let (sn, cs) = angle.to_radians().sin_cos();
                g.bg = [2.0, sn, -cs, s.len() as f32];
                for (i, (t, c)) in s.iter().enumerate() { g.stops[i] = oklab(*c); g.pos[i] = *t; }
            }
            Background::Mesh { colors, speed } => { g.bg = [3.0, *speed, 0.0, 4.0]; for i in 0..4 { g.stops[i] = oklab(colors[i]); } }
            Background::Image { path, blur } => {
                let file = p.media(dir, path);
                if self.image.as_ref().is_none_or(|i| i.0 != file) {
                    let t = match load_image(&file) {
                        Ok((w, h, px)) => { let t = self.gpu.tex(d, "backdrop", (w, h), true); upload(q, &t.tex, (w, h), 4, &px); self.gpu.build_mips(enc, &t); Some(t) }
                        Err(e) => { log::warn!("background image {}: {e}", file.display()); None }
                    };
                    self.image = Some((file, t));
                }
                match &self.image.as_ref().unwrap().1 {
                    Some(t) => {
                        let (iw, ih, w, h) = (t.size.0 as f32, t.size.1 as f32, size.0 as f32, size.1 as f32);
                        let k = (w / iw).max(h / ih); // cover
                        let uv = (w / (iw * k), h / (ih * k));
                        // Blur is 0..1, a radius up to 80 px at 1080p; the cubic filter at level L has a sigma near 0.6 * 2^L.
                        let sigma = blur.clamp(0.0, 1.0) * 40.0 * w.min(h) / 1080.0 / k;
                        let lod = if sigma < 0.6 { -1.0 } else { (sigma / 0.6).log2().clamp(0.0, t.levels.len() as f32 - 2.0) };
                        g.bg = [4.0, 0.0, 0.0, 0.0];
                        g.bg2 = [uv.0, uv.1, lod, 0.0];
                    }
                    None => { g.bg[0] = 1.0; g.stops[0] = [0.09, 0.09, 0.12, 1.0]; }
                }
            }
        }
    }

    /// Title bar, drawn once at high resolution so it can zoom and blur along with the recording.
    fn chrome(&mut self, d: &wgpu::Device, q: &wgpu::Queue, p: &Project, st: &Stage) {
        let key = format!("{:?}|{}|{}|{}", p.frame.window_frame, p.frame.title, st.card[2], st.chrome);
        if self.chrome.as_ref().is_some_and(|c| c.0 == key) { return; }
        let k = (4096.0f32.min(d.limits().max_texture_dimension_2d as f32) / st.card[2]).clamp(1.0, 3.0);
        let size = ((st.card[2] * k).round() as u32, (st.chrome * k).round() as u32);
        let t = self.gpu.tex(d, "title bar", size, true);
        let (w, h, u) = (size.0 as f32, size.1 as f32, st.unit * k);
        let cy = h * 0.5;
        let hex = |v: u32, a: f32| [(v >> 16 & 255) as f32 / 255.0, (v >> 8 & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, a];
        let mut v = vec![];
        let fill = |v: &mut Vec<Prim>, a: u32, b: u32| v.push(rect((w * 0.5, cy), (w * 0.5 + 4.0, h * 0.5), 0.0, hex(a, 1.0), hex(b, 1.0)));
        let hair = |v: &mut Vec<Prim>, c: Color| v.push(rect((w * 0.5, h - 0.5 * u), (w, 0.5 * u), 0.0, c, c));
        let lights = |v: &mut Vec<Prim>| for (i, c) in [0xFF5F57u32, 0xFEBC2E, 0x28C840].into_iter().enumerate() {
            v.push(bordered(rect(((22.0 + 21.0 * i as f32) * u, cy), (6.5 * u, 6.5 * u), 6.5 * u, hex(c, 1.0), hex(c, 1.0)), 0.7 * u, [0.0, 0.0, 0.0, 0.14]));
        };
        for _ in 0..2 {
            v.clear();
            let mut title = |v: &mut Vec<Prim>, size: f32, weight, c: Color, at: Option<f32>, max: f32| {
                let l = self.text.layout(p.frame.title.trim(), size * u, weight, None);
                let x = at.unwrap_or((w - l.w) * 0.5);
                // Fade out a title too long for its space.
                self.text.draw(q, v, &l, (x.max(0.0), cy - l.h * 0.5), false, 1.0, false, |g| (alpha(c, 1.0 - ramp(max - 26.0 * u, max, g.x() + g.w())), (0.0, 0.0), 1.0));
                l.w
            };
            match p.frame.window_frame {
                WindowFrame::None => {}
                WindowFrame::MacDark => { fill(&mut v, 0x3B3B3F, 0x303034); hair(&mut v, [0.0, 0.0, 0.0, 0.45]); lights(&mut v); title(&mut v, 14.5, 600, hex(0xE6E6EA, 0.92), None, w - 180.0 * u); }
                WindowFrame::MacLight => { fill(&mut v, 0xF7F7F9, 0xE9E9EC); hair(&mut v, [0.0, 0.0, 0.0, 0.13]); lights(&mut v); title(&mut v, 14.5, 600, hex(0x3A3A3F, 0.95), None, w - 180.0 * u); }
                WindowFrame::WindowsDark => {
                    fill(&mut v, 0x1F1F23, 0x1F1F23);
                    hair(&mut v, [1.0, 1.0, 1.0, 0.05]);
                    title(&mut v, 13.5, 400, hex(0xF2F2F5, 0.95), Some(16.0 * u), w - 180.0 * u);
                    let ink = hex(0xFFFFFF, 0.9);
                    let (x, r, t) = (|i: f32| w - (24.0 + 47.0 * i) * u, 5.2 * u, 0.55 * u);
                    v.push(capsule((x(0.0) - r, cy - r), (x(0.0) + r, cy + r), t, t, 0.0, ink));
                    v.push(capsule((x(0.0) - r, cy + r), (x(0.0) + r, cy - r), t, t, 0.0, ink));
                    v.push(bordered(rect((x(1.0), cy), (r, r), 1.8 * u, alpha(ink, 0.0), alpha(ink, 0.0)), 1.1 * u, ink));
                    v.push(capsule((x(2.0) - r, cy), (x(2.0) + r, cy), t, t, 0.0, ink));
                }
                WindowFrame::Browser => {
                    fill(&mut v, 0xF4F5F8, 0xECEEF2);
                    hair(&mut v, [0.0, 0.0, 0.0, 0.12]);
                    lights(&mut v);
                    let ink = hex(0x5B6070, 0.9);
                    let t = 0.95 * u;
                    for (i, s, a) in [(0.0, 1.0, 1.0), (1.0, -1.0, 0.45)] {
                        let x = (100.0 + 30.0 * i) * u;
                        for e in [-1.0, 1.0] { v.push(capsule((x - 2.4 * s * u, cy), (x + 2.4 * s * u, cy + 5.0 * e * u), t, t, 0.0, alpha(ink, a))); }
                    }
                    let plus = w - 30.0 * u;
                    v.push(capsule((plus - 6.0 * u, cy), (plus + 6.0 * u, cy), t, t, 0.0, ink));
                    v.push(capsule((plus, cy - 6.0 * u), (plus, cy + 6.0 * u), t, t, 0.0, ink));
                    let pw = (w * 0.44).clamp(120.0 * u, 760.0 * u);
                    v.push(bordered(rect((w * 0.5, cy), (pw * 0.5, 16.0 * u), 16.0 * u, hex(0xFFFFFF, 1.0), hex(0xFFFFFF, 1.0)), 1.0 * u, [0.0, 0.0, 0.0, 0.08]));
                    if !p.frame.title.trim().is_empty() {
                        let tw = self.text.layout(p.frame.title.trim(), 14.0 * u, 500, None).w.min(pw - 64.0 * u);
                        let x = (w - tw) * 0.5 + 9.0 * u;
                        // Padlock.
                        let lx = x - 13.0 * u;
                        let g = hex(0x5B6070, 0.95);
                        v.push(ring((lx, cy - 1.6 * u), 2.7 * u, 0.6 * u, 0.0, g));
                        v.push(rect((lx, cy + 2.2 * u), (4.3 * u, 3.5 * u), 1.1 * u, g, g));
                        let l = self.text.layout(p.frame.title.trim(), 14.0 * u, 500, None);
                        self.text.draw(q, &mut v, &l, (x, cy - l.h * 0.5), false, 1.0, false, |g| (alpha(hex(0x2B2E38, 1.0), 1.0 - ramp(pw - 88.0 * u, pw - 64.0 * u, g.x() + g.w())), (0.0, 0.0), 1.0));
                    }
                }
            }
            if !self.text.full { break; }
            self.text.clear_atlas();
        }
        let mut g = Globals::zeroed();
        g.size = [w, h, u, 0.0];
        q.write_buffer(&self.globals2, 0, bytemuck::bytes_of(&g));
        let inst = d.create_buffer(&wgpu::BufferDescriptor { label: None, size: (v.len().max(1) * std::mem::size_of::<Prim>()) as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        q.write_buffer(&inst, 0, bytemuck::cast_slice(&v));
        let bind = self.frame_group(d, &self.globals2, &self.gpu.blank, &self.gpu.blank);
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut r = pass(&mut enc, &t.levels[0], wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            r.set_bind_group(0, &bind, &[]);
            r.set_pipeline(&self.gpu.prim);
            r.set_vertex_buffer(0, inst.slice(..));
            r.draw(0..4, 0..v.len() as u32);
        }
        self.gpu.build_mips(&mut enc, &t);
        q.submit([enc.finish()]);
        self.chrome = Some((key, t));
    }

    #[allow(clippy::too_many_arguments)]
    fn overlays(&mut self, q: &wgpu::Queue, p: &Project, f: &FrameState, st: &Stage, size: (u32, u32), g: &mut Globals, under: &mut Vec<Prim>, v: &mut Vec<Prim>) {
        let u = st.unit;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mid = |r: [f32; 4]| ((r[0] + r[2] * 0.5, r[1] + r[3] * 0.5), (r[2] * 0.5, r[3] * 0.5));
        let (cc, ch) = mid(st.card);
        let rad = p.frame.radius.max(0.0) * u;
        // Three layers: contact, lift and a wide ambient fall, like a real object under soft light.
        let s = p.frame.shadow.clamp(0.0, 1.0);
        if s > 0.0 {
            for (dy, sg, inset, a) in [(26.0, 46.0, 10.0, 0.50), (9.0, 15.0, 3.0, 0.34), (1.5, 2.6, 0.0, 0.30)] {
                let hs = ((ch.0 - inset * u).max(1.0), (ch.1 - inset * u).max(1.0));
                under.push(shadow((cc.0, cc.1 + dy * u), hs, rad, sg * u, [0.012, 0.010, 0.045, a * s]).on_card(true));
            }
        }

        // Annotations live in layout space, so the camera carries them.
        let mut dim = 0f32;
        for &(i, o) in &f.annotations {
            let Some(a) = p.annotations.get(i) else { continue };
            if !matches!(a.kind, AnnotationKind::Highlight) || o <= 0.0 { continue; }
            let n = g.counts[2] as usize;
            if n >= 8 { break; }
            let (c, hs) = self.span(st, a.rect);
            // Opens from slightly larger, settling onto the target.
            let grow = (1.0 - out_cubic(o)) * 26.0 * u + 3.0 * u;
            g.holes[n] = [c.0, c.1, hs.0.abs() + grow, hs.1.abs() + grow];
            g.counts[2] += 1.0;
            dim = dim.max(o);
        }
        if dim > 0.0 { v.push(Prim::new(DIM_CARD, cc, (ch.0 + 1.0, ch.1 + 1.0), [0.015, 0.015, 0.04, 0.62 * dim]).a([ch.0, ch.1, rad, 9.0 * u]).on_card(true)); }
        for &(i, o) in &f.annotations {
            let Some(a) = p.annotations.get(i) else { continue };
            let o = o.clamp(0.0, 1.0);
            if o <= 0.0 { continue; }
            let (c, hs) = self.span(st, a.rect);
            let ease = out_cubic(o);
            match &a.kind {
                AnnotationKind::Highlight | AnnotationKind::Blur { .. } | AnnotationKind::Pixelate { .. } => {}
                AnnotationKind::Box { thickness, filled } => {
                    let t = weight(*thickness) * u;
                    let k = 1.0 + (1.0 - ease) * 0.05;
                    let hs = (hs.0.abs() * k, hs.1.abs() * k);
                    let r = (8.0 * u + t).min(hs.0.min(hs.1));
                    if *filled { v.push(shadow((c.0, c.1 + 2.0 * u), hs, r, 7.0 * u, [0.0, 0.0, 0.05, 0.30 * o]).on_card(true)); }
                    // A hairline either side keeps the outline readable on any page.
                    let (rim, e) = (if luma(a.color) > 0.6 { [0.03, 0.03, 0.08, 0.35 * o] } else { [1.0, 1.0, 1.0, 0.75 * o] }, 1.5 * u);
                    v.push(bordered(rect(c, (hs.0 + e, hs.1 + e), r + e, [0.0; 4], [0.0; 4]), t + 2.0 * e, rim).on_card(true));
                    let inside = if *filled { alpha(a.color, o) } else { alpha(a.color, 0.0) };
                    v.push(bordered(rect(c, hs, r, inside, inside), t, alpha(a.color, o)).on_card(true));
                }
                AnnotationKind::Arrow { thickness } => {
                    let t = weight(*thickness) * u;
                    let (from, full) = ((-hs.0, -hs.1), (2.0 * hs.0, 2.0 * hs.1));
                    let to = (from.0 + full.0 * ease, from.1 + full.1 * ease); // draws itself on
                    let e = t * 6.0 + 12.0 * u;
                    let arrow = |dy: f32, grow: f32, soft: f32, col: Color| Prim::new(ARROW, (c.0, c.1 + dy), (hs.0.abs() + e, hs.1.abs() + e), col)
                        .a([from.0, from.1, to.0, to.1]).b([t * 0.5, t * 3.5 + 7.0 * u, t * 1.9 + 4.5 * u, grow]).uv([soft, 0.0, 0.0, 0.0]).on_card(true);
                    let fade = (o * 3.0).min(1.0);
                    v.push(arrow(3.0 * u, 0.0, 6.0 * u, [0.0, 0.0, 0.05, 0.38 * fade]));
                    let rim = if luma(a.color) > 0.75 { [0.05, 0.05, 0.09, 0.55] } else { [1.0, 1.0, 1.0, 0.95] };
                    v.push(arrow(0.0, 1.6 * u, 0.0, alpha(rim, fade)));
                    v.push(arrow(0.0, 0.0, 0.0, alpha(a.color, fade)));
                }
                AnnotationKind::Text { text, size } => {
                    if text.trim().is_empty() { continue; }
                    // Small numbers are multiples of a normal label; anything larger is px at 1080p.
                    let px = (if *size <= 6.0 { size.max(0.2) * 34.0 } else { *size }) * u;
                    let wrap = (hs.0.abs() * 2.0 > px * 2.0).then_some(hs.0.abs() * 2.0);
                    let l = self.text.layout(text.trim(), px, 600, wrap);
                    let lift = (1.0 - ease) * 10.0 * u;
                    let at = (c.0, c.1 + lift);
                    let dark = luma(a.color) > 0.45;
                    let plate = if dark { [0.055, 0.055, 0.085, 0.86] } else { [1.0, 1.0, 1.0, 0.95] };
                    let hp = (l.w * 0.5 + px * 0.55, l.h * 0.5 + px * 0.22);
                    let r = (px * 0.5).min(hp.1);
                    v.push(shadow((at.0, at.1 + 5.0 * u), hp, r, 10.0 * u, [0.0, 0.0, 0.05, 0.34 * o]).on_card(true));
                    v.push(bordered(rect(at, hp, r, alpha(plate, o), alpha(plate, o)), 1.0 * u, if dark { [1.0, 1.0, 1.0, 0.13 * o] } else { [0.0, 0.0, 0.0, 0.07 * o] }).on_card(true));
                    // Rasterise at the zoomed size, in steps, so the text neither blurs nor shimmers.
                    let raster = 2f32.powf((st.scale.max(0.25).log2() * 4.0).ceil() / 4.0);
                    let col = alpha(a.color, o);
                    self.text.draw(q, v, &l, (at.0 - l.w * 0.5, at.1 - l.h * 0.5), true, raster, true, |_| (col, (0.0, 0.0), 1.0));
                }
            }
        }

        // ---- pointer
        let cs = &p.cursor;
        let zoom = if cs.constant_size { 1.0 } else { st.scale };
        let cur = &f.cursor;
        let at = st.source_to_canvas(cur.x, cur.y);
        // Off the recording (another monitor, cropped away) the pointer fades instead of floating in space.
        let l = st.place(cur.x, cur.y);
        let out = (st.content[0] - l.0).max(l.0 - st.content[0] - st.content[2]).max(st.content[1] - l.1).max(l.1 - st.content[1] - st.content[3]) / u;
        let vis = cur.opacity.clamp(0.0, 1.0) * (1.0 - ramp(6.0, 46.0, out));
        if cs.spotlight > 0.0 && vis > 0.0 {
            let c = (w * 0.5, h * 0.5);
            let r = 165.0 * u * zoom.powf(0.6);
            v.push(Prim::new(DIM, c, c, [0.01, 0.01, 0.03, 0.82 * cs.spotlight.clamp(0.0, 1.0) * vis]).a([at.0 - c.0, at.1 - c.1, r, r * 0.42]));
        }
        let hidden = cs.theme == CursorTheme::Hidden;
        let k = u * cs.size.clamp(0.1, 12.0) * cur.scale.clamp(0.0, 4.0) * zoom * 1.02;
        if vis > 0.0 && !hidden { self.trail(p, f, st, g, v, vis, k); }
        if cs.effect != ClickEffect::None { for c in &f.clicks { self.click(p, c, st, g, v, zoom, (w, h)); } }
        let Some(layer) = cursors::layer(cur.shape) else { return };
        if vis <= 0.0 || hidden || k <= 0.0 { return; }
        let spin = if cur.shape == CursorShape::Wait { (f.t_out * 5.6 % std::f64::consts::TAU) as f32 } else { 0.0 };
        let half = cursors::UNITS * 0.5 * k;
        let shade = if cs.theme == CursorTheme::Neon { 0.30 } else { 0.46 };
        v.push(self.sprite(p, cur.shape, (at.0 + 1.1 * k, at.1 + 2.0 * k), k, cur.rotation, SPRITE_SHADOW).a([layer as f32, 4.0, 0.0, 0.0]).c0([0.0, 0.0, 0.02, shade * vis]));
        // Smear along the motion for part of a frame, capped so the pointer stays readable.
        let blur = cs.motion_blur.clamp(0.0, 1.0) * 1.3 / 60.0;
        let (mut sx, mut sy) = (cur.vx / st.crop.w * st.content[2] * st.scale * blur, cur.vy / st.crop.h * st.content[3] * st.scale * blur);
        let len = (sx * sx + sy * sy).sqrt();
        let cap = (half * 1.3).max(1.0);
        if len > cap { sx *= cap / len; sy *= cap / len; }
        let r = cur.rotation + spin;
        let (sn, c) = r.sin_cos();
        let (lx, ly) = (sx * c + sy * sn, -sx * sn + sy * c);
        let mut s = self.sprite(p, cur.shape, at, k, r, SPRITE).a([layer as f32, lx, ly, 0.0]).c0([1.0, 1.0, 1.0, vis]);
        s.quad[2] += lx.abs() * 0.5;
        s.quad[3] += ly.abs() * 0.5;
        v.push(s);
    }

    /// A pointer sprite turned about its hotspot, which lands exactly on `at`.
    fn sprite(&self, p: &Project, s: CursorShape, at: (f32, f32), k: f32, r: f32, kind: f32) -> Prim {
        let hot = cursors::hotspot(p.cursor.theme, s);
        let half = cursors::UNITS * 0.5;
        let (ox, oy) = ((half - hot.0) * k, (half - hot.1) * k);
        let (sn, c) = r.sin_cos();
        Prim::new(kind, (at.0 + ox * c - oy * sn, at.1 + ox * sn + oy * c), (half * k, half * k), [1.0; 4]).b([half * k, half * k, 0.0, 0.0]).turn(r)
    }

    fn span(&self, st: &Stage, r: Rect) -> ((f32, f32), (f32, f32)) {
        let (a, b) = (st.place(r.x, r.y), st.place(r.x + r.w, r.y + r.h));
        (((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5), ((b.0 - a.0) * 0.5, (b.1 - a.1) * 0.5))
    }

    #[allow(clippy::too_many_arguments)]
    fn trail(&self, p: &Project, f: &FrameState, st: &Stage, g: &mut Globals, v: &mut Vec<Prim>, vis: f32, k: f32) {
        let pts: Vec<(f32, f32)> = f.trail.iter().take(32).map(|t| st.source_to_canvas(t.0, t.1)).collect();
        if pts.len() < 2 { return; }
        let len: f32 = pts.windows(2).map(|w| (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1)).sum();
        let live = ramp(6.0, 40.0, len / st.unit) * vis;
        if live <= 0.0 { return; }
        let n = pts.len();
        let c = p.cursor.effect_color;
        match p.cursor.trail {
            CursorTrail::None => {}
            CursorTrail::Fade => {
                let Some(layer) = cursors::layer(f.cursor.shape) else { return };
                let mut last = pts[0];
                for i in (1..n).rev() {
                    let u = i as f32 / n as f32;
                    // Skip ghosts that sit on top of each other.
                    if (pts[i].0 - last.0).hypot(pts[i].1 - last.1) < 2.5 * k && i != n - 1 { continue; }
                    last = pts[i];
                    v.push(self.sprite(p, f.cursor.shape, pts[i], k * (1.0 - 0.28 * u), f.cursor.rotation, SPRITE).a([layer as f32, 0.0, 0.0, 0.0]).c0([1.0, 1.0, 1.0, 0.34 * (1.0 - u).powf(1.5) * live]));
                }
            }
            CursorTrail::Comet => {
                // Starts inside the pointer's body rather than at its tip.
                let (dx, dy) = if matches!(p.cursor.theme, CursorTheme::Dot | CursorTheme::Ring) { (0.0, 0.0) } else { (3.5 * k, 7.0 * k) };
                let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
                for (i, q) in pts.iter().enumerate() {
                    let q = (q.0 + dx, q.1 + dy);
                    g.trail[i] = [q.0, q.1, 0.0, 0.0];
                    lo = (lo.0.min(q.0), lo.1.min(q.1));
                    hi = (hi.0.max(q.0), hi.1.max(q.1));
                }
                g.counts[1] = n as f32;
                let r = 6.2 * k;
                v.push(Prim::new(COMET, ((lo.0 + hi.0) * 0.5, (lo.1 + hi.1) * 0.5), ((hi.0 - lo.0) * 0.5 + 3.0 * r, (hi.1 - lo.1) * 0.5 + 3.0 * r), alpha(c, 0.9 * live)).a([r, 0.0, 0.0, 0.0]));
            }
            CursorTrail::Sparkle => {
                let tick = (f.t_out * 60.0).round() as i64;
                for (i, pt) in pts.iter().enumerate() {
                    // Each 1/60 s of travel owns its sparkles, so they stay put and twinkle out.
                    let id = (tick - i as i64) as u32;
                    for j in 0..2u32 {
                        if rnd(id, j * 7) > 0.62 { continue; }
                        let age = i as f32 / n as f32;
                        let (a, d) = (rnd(id, j * 7 + 1) * std::f32::consts::TAU, rnd(id, j * 7 + 2).sqrt() * 13.0 * k * (0.5 + age));
                        let r = (5.5 + 11.0 * rnd(id, j * 7 + 3)) * k * 0.95 * (1.0 - age).powf(0.7) * (0.75 + 0.25 * (age * 22.0 + a).sin());
                        let c = if rnd(id, j * 7 + 4) < 0.5 { c } else { [1.0, 0.86, 0.45, c[3]] };
                        let at = (pt.0 + a.cos() * d + 3.0 * k, pt.1 + a.sin() * d + 5.0 * k + age * 9.0 * k);
                        v.push(glow(at, r * 0.9, 1.2, 0.0, alpha(c, 0.30 * (1.0 - age) * live)));
                        v.push(Prim::new(STAR, at, (r, r), alpha(c, (1.0 - age).powf(0.8) * live)).a([r, 0.0, 0.0, 0.0]).turn(a * 0.1));
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn click(&self, p: &Project, c: &ActiveClick, st: &Stage, g: &mut Globals, v: &mut Vec<Prim>, zoom: f32, size: (f32, f32)) {
        let t = c.progress.clamp(0.0, 1.0);
        if t >= 1.0 { return; }
        let at = st.source_to_canvas(c.x, c.y);
        let col = p.cursor.effect_color;
        let e = st.unit * p.cursor.effect_size.clamp(0.1, 8.0) * zoom.powf(0.75) * (p.cursor.size / 1.6).clamp(0.4, 3.0).sqrt();
        // Pale effects get a soft dark seat so they read on white pages; dark ones a light seat.
        let seat: Color = if luma(col) > 0.55 { [0.04, 0.03, 0.16, 0.55 * col[3]] } else { [1.0, 1.0, 1.0, 0.30 * col[3]] };
        let wave = |v: &mut Vec<Prim>, r: f32, hw: f32, a: f32| { v.push(ring(at, r, hw, 4.5 * e, alpha(seat, a))); v.push(ring(at, r, hw, 0.0, alpha(col, a))); };
        match p.cursor.effect {
            ClickEffect::None => {}
            ClickEffect::Ripple => {
                let r = (7.0 + 45.0 * out_expo(t)) * e;
                v.push(glow(at, r * 1.02, 0.35, 0.0, alpha(col, 0.34 * (1.0 - t).powi(2))));
                wave(v, r, (3.0 * (1.0 - t) + 0.5) * e, (1.0 - t).powf(1.3));
            }
            ClickEffect::DoubleRing => for (delay, reach) in [(0.0, 54.0), (0.20, 34.0)] {
                let u = ((t - delay) / (1.0 - delay)).clamp(0.0, 1.0);
                if t >= delay { wave(v, (5.0 + reach * out_cubic(u)) * e, (2.3 * (1.0 - u) + 0.5) * e, ramp(0.0, 0.08, u) * (1.0 - u).powf(1.1)); }
            },
            ClickEffect::Burst => {
                let turn = rnd(c.seed, 1) * 0.6;
                for i in 0..10 {
                    let long = i % 2 == 0;
                    let a = turn + i as f32 * std::f32::consts::TAU / 10.0;
                    let (head, tail) = (out_expo(t * 1.1), out_cubic((t * 1.25 - 0.18).max(0.0)));
                    let reach = if long { 52.0 } else { 38.0 };
                    let (r0, r1) = ((15.0 + (reach - 14.0) * tail) * e, (17.0 + (reach - 15.0) * head) * e);
                    if r1 - r0 < 0.3 * e { continue; }
                    let (sn, cs) = a.sin_cos();
                    let (p0, p1) = ((at.0 + cs * r0, at.1 + sn * r0), (at.0 + cs * r1, at.1 + sn * r1));
                    let (w, o) = ((if long { 2.9 } else { 2.1 }) * (1.0 - 0.6 * t) * e, 1.0 - t.powi(3));
                    v.push(capsule(p0, p1, w * 0.7, w, 4.0 * e, alpha(seat, o)));
                    v.push(capsule(p0, p1, w * 0.55, w, 0.0, alpha(col, o)));
                }
                wave(v, (6.0 + 8.0 * out_expo(t)) * e, 1.6 * (1.0 - t) * e, (1.0 - t).powi(2));
            }
            ClickEffect::Spotlight => {
                let c = (size.0 * 0.5, size.1 * 0.5);
                let env = ramp(0.0, 0.16, t) * (1.0 - ramp(0.45, 1.0, t));
                let r = (74.0 + 130.0 * (1.0 - out_expo(t * 1.6))) * e;
                v.push(Prim::new(DIM, c, c, [0.01, 0.01, 0.04, 0.58 * env]).a([at.0 - c.0, at.1 - c.1, r, 11.0 * e]));
                v.push(ring(at, r, 1.1 * e, 0.0, alpha(col, 0.75 * env)));
            }
            ClickEffect::Pulse => {
                let r = (22.0 + 62.0 * out_cubic(t)) * e;
                let o = (1.0 - t).powf(1.5);
                v.push(glow(at, r * 1.12, 0.6, 0.0, alpha(seat, 0.75 * o)));
                v.push(glow(at, r, 1.5, 0.35, alpha(col, 0.95 * o)));
                v.push(glow(at, (26.0 - 12.0 * t) * e, 0.7, 0.0, alpha(col, 0.8 * o)));
            }
            ClickEffect::Confetti => {
                const INK: [[f32; 3]; 6] = [[1.0, 0.33, 0.42], [1.0, 0.77, 0.25], [0.24, 0.85, 0.60], [0.30, 0.62, 1.0], [0.68, 0.45, 1.0], [1.0, 0.55, 0.85]];
                for i in 0..30u32 {
                    let r = |k| rnd(c.seed, i * 11 + k);
                    let a = -std::f32::consts::FRAC_PI_2 + (r(0) - 0.5) * 4.9;
                    let reach = (44.0 + 74.0 * r(1)) * out_expo(t * 0.95);
                    let fall = 74.0 * t * t * (0.6 + 0.8 * r(2));
                    let sway = (t * 9.0 + r(3) * 6.3).sin() * 5.0 * t;
                    let pos = (at.0 + (a.cos() * reach + sway) * e, at.1 + (a.sin() * reach * 0.95 + fall) * e);
                    // Flat pieces tumbling: one side foreshortens as they spin.
                    let flip = (t * (9.0 + 9.0 * r(4)) + r(5) * 6.3).cos();
                    let (hw, hh) = ((3.4 + 2.8 * r(6)) * e, (2.1 + 3.8 * r(7)) * flip.abs().max(0.22) * e);
                    let k = INK[(r(8) * 6.0) as usize % 6];
                    let lit = if flip > 0.0 { 1.0 } else { 0.80 };
                    let o = ramp(0.0, 0.05, t) * (1.0 - ramp(0.68, 1.0, t)) * col[3].max(0.6);
                    let round = if r(9) > 0.72 { hh.min(hw) } else { 0.8 * e };
                    let ink = [k[0] * lit, k[1] * lit, k[2] * lit, o];
                    v.push(rect(pos, (hw, hh), round, ink, ink).turn(r(10) * 6.3 + t * (r(4) - 0.5) * 12.0));
                }
            }
            ClickEffect::Shockwave => {
                let n = g.counts[0] as usize;
                let r = (12.0 + 150.0 * out_cubic(t)) * e;
                if n < 4 { g.waves[n] = [at.0, at.1, r, ((16.0 * st.unit + r * 0.24) * 0.17).min(13.0 * e) * (1.0 - t).powf(1.2) * ramp(0.0, 0.10, t)]; g.counts[0] += 1.0; }
                let o = (1.0 - t).powi(2);
                v.push(ring(at, r, 1.2 * e, 7.0 * e, alpha(col, 0.34 * o)));
                v.push(glow(at, 30.0 * e * (1.0 - t), 0.9, 0.3, alpha(col, 0.8 * o)));
            }
        }
    }

    fn camera_bubble(&self, p: &Project, f: &FrameState, st: &Stage, size: (u32, u32), fill: bool, v: &mut Vec<Prim>) {
        let Some(t) = &self.webcam.tex else { return };
        let (tw, th) = (t.size.0 as f32, t.size.1 as f32);
        let r = if fill { [0.0, 0.0, size.0 as f32, size.1 as f32] } else { st.webcam_rect(p, f, size) };
        let (c, hs) = ((r[0] + r[2] * 0.5, r[1] + r[3] * 0.5), (r[2] * 0.5, r[3] * 0.5));
        let rad = if fill { 0.0 } else { hs.0.min(hs.1) * p.webcam.roundness.clamp(0.0, 1.0) };
        let u = st.unit;
        let s = p.webcam.shadow.clamp(0.0, 1.0);
        if !fill && s > 0.0 { for (dy, sg, a) in [(14.0, 24.0, 0.55), (3.0, 5.0, 0.35)] { v.push(shadow((c.0, c.1 + dy * u), (hs.0 * 0.97, hs.1 * 0.97), rad * 0.97, sg * u, [0.01, 0.01, 0.04, a * s])); } }
        // Centre crop to the bubble's shape.
        let k = (r[2] / tw).max(r[3] / th);
        let (hu, hv) = (r[2] / (tw * k) * 0.5, r[3] / (th * k) * 0.5);
        let m = if p.webcam.mirror { -1.0 } else { 1.0 };
        let mut b = Prim::new(WEBCAM, c, if fill { hs } else { (hs.0 + 1.5, hs.1 + 1.5) }, [1.0; 4]).a([hs.0, hs.1, rad, 2.0 * u]).uv([0.5 - hu * m, 0.5 - hv, 0.5 + hu * m, 0.5 + hv]);
        b.c1 = if fill { [0.0; 4] } else { [1.0, 1.0, 1.0, 0.26] };
        if fill { b.a[0] += 1.0; b.a[1] += 1.0; }
        v.push(b);
    }

    fn captions_and_keys(&mut self, q: &wgpu::Queue, p: &Project, f: &FrameState, st: &Stage, size: (u32, u32), v: &mut Vec<Prim>) {
        let u = st.unit;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut caption_top = None;
        if let Some((a, c)) = f.caption.as_ref().and_then(|a| Some((a, p.captions.get(a.index)?))).filter(|(a, _)| p.caption_style.enabled && a.opacity > 0.0) {
            let s = &p.caption_style;
            let px = 44.0 * s.size.clamp(0.2, 5.0) * u;
            let text = c.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let l = self.text.layout(&text, px, 600, Some(w * if w > h { 0.74 } else { 0.86 }));
            // Word of each byte. If the text was edited, line the timed words up by proportion.
            let starts: Vec<usize> = text.split(' ').scan(0, |at, t| { let s = *at; *at += t.len() + 1; Some(s) }).collect();
            let of = |b: usize| starts.partition_point(|s| *s <= b).saturating_sub(1);
            let now = a.word.map(|i| if c.words.len() == starts.len() || c.words.is_empty() { i } else { i * starts.len() / c.words.len() });
            let (o, t) = (a.opacity.clamp(0.0, 1.0), a.progress_in.clamp(0.0, 1.0));
            let (pad, line) = ((0.52 * px, 0.20 * px), l.line_h);
            let box_h = l.h + 2.0 * pad.1;
            let top = (s.y.clamp(0.0, 1.0) * h - box_h * 0.5).clamp(0.02 * h, (0.98 * h - box_h).max(0.02 * h));
            caption_top = Some(top);
            let (fade, lift, scale) = match s.anim {
                CaptionAnim::None => (if t > 0.0 || o >= 1.0 { 1.0 } else { o }, 0.0, 1.0),
                CaptionAnim::Fade | CaptionAnim::Karaoke => (ramp(0.0, 0.8, t), 0.0, 1.0),
                CaptionAnim::Rise => (ramp(0.0, 0.6, t), (1.0 - out_expo(t)) * 0.9 * px, 1.0),
                CaptionAnim::Pop => (ramp(0.0, 0.3, t), 0.0, 0.72 + 0.28 * out_back(t)),
            };
            let o = o * fade;
            let c0 = (w * 0.5, top + box_h * 0.5 + lift);
            let hp = ((l.w * 0.5 + pad.0) * scale, box_h * 0.5 * scale);
            let r = (0.42 * px * scale).min(hp.1);
            let plate = s.background[3] > 0.02;
            if plate {
                v.push(shadow((c0.0, c0.1 + 4.0 * u), hp, r, 12.0 * u, [0.0, 0.0, 0.03, 0.26 * o * s.background[3]]));
                v.push(bordered(rect(c0, hp, r, alpha(s.background, o), alpha(s.background, o)), 1.0 * u, [1.0, 1.0, 1.0, 0.07 * o]));
            }
            let at = (w * 0.5 - l.w * 0.5, top + pad.1);
            let karaoke = s.anim == CaptionAnim::Karaoke;
            if karaoke { if let Some(i) = now {
                // A pill behind the word being spoken.
                let (mut x0, mut x1, mut ln) = (f32::MAX, f32::MIN, 0);
                for g in l.glyphs.iter().filter(|g| of(g.at()) == i && text.as_bytes().get(g.at()) != Some(&b' ')) { x0 = x0.min(g.x()); x1 = x1.max(g.x() + g.w()); ln = g.line; }
                if x1 > x0 {
                    let x = at.0 + l.indent(ln, true);
                    let hw = (x1 - x0) * 0.5 + 0.14 * px;
                    let col = alpha(s.highlight, o);
                    v.push(rect((x + (x0 + x1) * 0.5, at.1 + (ln as f32 + 0.5) * line), (hw, line * 0.46), 0.24 * px, col, col));
                }
            } }
            let on_pill = if luma(s.highlight) > 0.5 { [0.06, 0.05, 0.10, 1.0] } else { [1.0; 4] };
            let style = |b: usize| {
                let (i, mut col) = (of(b), s.color);
                match now { Some(n) if karaoke && i == n => col = on_pill, Some(n) if karaoke && i > n => col[3] *= 0.62, _ => {} }
                col
            };
            let about = |p: &mut Prim| { p.quad[0] = c0.0 + (p.quad[0] - w * 0.5) * scale; p.quad[1] = c0.1 + (p.quad[1] - (top + box_h * 0.5)) * scale; p.quad[2] *= scale; p.quad[3] *= scale; };
            let from = v.len();
            if !plate || s.background[3] < 0.35 { self.text.draw(q, v, &l, (at.0, at.1 + 2.5 * u), true, 1.0, false, |g| (alpha([0.0, 0.0, 0.0, 0.65], o * style(g.at())[3]), (0.0, 0.0), 1.05)); }
            self.text.draw(q, v, &l, at, true, 1.0, false, |g| (alpha(style(g.at()), o), (0.0, 0.0), 1.0));
            v[from..].iter_mut().for_each(about);
        }

        let Some(k) = f.keys.as_ref().filter(|k| p.keys.enabled && k.opacity > 0.0 && !k.keys.is_empty()) else { return };
        let z = u * p.keys.size.clamp(0.3, 4.0);
        let o = k.opacity.clamp(0.0, 1.0);
        let (cap_h, font, gap, pad) = (60.0 * z, 25.0 * z, 9.0 * z, 13.0 * z);
        // Each cap: label, width, and whether it is the Windows key (drawn, not typed).
        let caps: Vec<_> = k.keys.iter().take(8).map(|n| {
            let (icon, name) = key_label(n);
            let ic = icon.map(|s| self.text.layout(s, font * 1.05, 600, None));
            let l = self.text.layout(&name, font, 600, None);
            let win = matches!(n.to_ascii_lowercase().as_str(), "win" | "meta" | "super");
            let iw = if win { font * 0.95 } else { ic.as_ref().map_or(0.0, |i| i.w) };
            let sep = if iw > 0.0 && !name.is_empty() { 9.0 * z } else { 0.0 };
            (ic, l.clone(), win, iw, sep, (l.w + iw + sep + 38.0 * z).max(cap_h))
        }).collect();
        let total: f32 = caps.iter().map(|c| c.5).sum::<f32>() + gap * (caps.len() - 1) as f32;
        let hp = (total * 0.5 + pad, cap_h * 0.5 + pad);
        let cy = if p.keys.at_top { 54.0 * u + hp.1 } else { (h - 62.0 * u - hp.1).min(caption_top.map_or(f32::MAX, |t| t - 20.0 * u - hp.1)) };
        let pop = out_back((k.progress * 9.0).min(1.0));
        let sc = 0.86 + 0.14 * pop;
        let from = v.len();
        let c = (w * 0.5, cy);
        v.push(shadow((c.0, c.1 + 8.0 * z), hp, 22.0 * z, 17.0 * z, [0.0, 0.0, 0.03, 0.46 * o]));
        v.push(bordered(rect(c, hp, 22.0 * z, [0.115, 0.115, 0.145, 0.90 * o], [0.075, 0.075, 0.10, 0.90 * o]), 1.2 * z, [1.0, 1.0, 1.0, 0.13 * o]));
        let mut x = c.0 - total * 0.5;
        for (i, (ic, l, win, iw, sep, cw)) in caps.iter().enumerate() {
            // Caps go down one after another, then settle.
            let t = ((k.progress * 9.0 - 0.28 * i as f32) * 1.25).clamp(0.0, 1.0);
            let press = (t * std::f32::consts::PI).sin() * 3.6 * z;
            let (cx, r) = (x + cw * 0.5, 12.0 * z);
            let depth = 5.0 * z;
            let y = cy - depth * 0.5 + press;
            let hs = (cw * 0.5, cap_h * 0.5 - depth * 0.5);
            // Side wall, then the lit face, then a concave dish.
            v.push(rect((cx, cy), (hs.0, cap_h * 0.5), r, [0.50, 0.51, 0.57, o], [0.56, 0.57, 0.64, o]));
            v.push(bordered(rect((cx, y), hs, r, [1.0, 1.0, 1.0, o], [0.885, 0.89, 0.92, o]), 1.0 * z, [1.0, 1.0, 1.0, 0.85 * o]));
            v.push(rect((cx, y - 0.5 * z), (hs.0 - 5.0 * z, hs.1 - 4.0 * z), r - 4.0 * z, [0.925, 0.93, 0.95, o], [0.985, 0.985, 0.995, o]));
            let ink = [0.11, 0.115, 0.16, o];
            let mut tx = cx - (l.w + iw + sep) * 0.5;
            if *win {
                let (s, g) = (iw * 0.5, iw * 0.06);
                for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] { v.push(rect((tx + (dx + 0.5) * s, y + (dy - 0.5) * s), (s * 0.5 - g, s * 0.5 - g), 1.3 * z, ink, ink)); }
            } else if let Some(ic) = ic { self.text.draw(q, v, ic, (tx, y - ic.h * 0.5), false, 1.0, false, |_| (ink, (0.0, 0.0), 1.0)); }
            tx += iw + sep;
            self.text.draw(q, v, l, (tx, y - l.h * 0.5), false, 1.0, false, |_| (ink, (0.0, 0.0), 1.0));
            x += cw + gap;
        }
        if (sc - 1.0).abs() > 1e-3 {
            for p in &mut v[from..] {
                p.quad[0] = c.0 + (p.quad[0] - c.0) * sc;
                p.quad[1] = c.1 + (p.quad[1] - c.1) * sc;
                p.quad[2] *= sc; p.quad[3] *= sc;
                if p.xf[3] != 5.0 { p.a = p.a.map(|x| x * sc); }
            }
        }
    }
}
impl Prim { fn c0(mut self, c: Color) -> Self { self.c0 = c; self } }

/// Symbol and name to print on a keycap.
fn key_label(n: &str) -> (Option<&'static str>, String) {
    let s = match n.to_ascii_lowercase().as_str() {
        "left" | "arrowleft" => (Some("←"), ""), "right" | "arrowright" => (Some("→"), ""), "up" | "arrowup" => (Some("↑"), ""), "down" | "arrowdown" => (Some("↓"), ""),
        "win" | "meta" | "super" => (None, "Win"), "ctrl" | "control" => (None, "Ctrl"), "escape" | "esc" => (None, "Esc"), "return" | "enter" => (None, "Enter"),
        "pageup" => (None, "Page Up"), "pagedown" => (None, "Page Down"), "printscreen" => (None, "Print Screen"), "delete" => (None, "Del"),
        _ => { let mut c = n.chars(); return (None, c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()); }
    };
    (s.0, s.1.into())
}

fn load_image(file: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let mut r = image::ImageReader::open(file)?.with_guessed_format()?;
    let mut lim = image::Limits::default();
    lim.max_alloc = Some(1 << 30);
    r.limits(lim);
    let mut i = r.decode()?;
    if i.width().max(i.height()) > 4096 { i = i.resize(4096, 4096, image::imageops::FilterType::Triangle); }
    let mut i = i.to_rgba8();
    for p in i.pixels_mut() { for c in 0..3 { p.0[c] = (p.0[c] as u32 * p.0[3] as u32 / 255) as u8; } }
    Ok((i.width(), i.height(), i.into_raw()))
}

impl Compositor {
    /// Copies the last rendered picture back as straight-alpha RGBA8, for stills and thumbnails. Blocks briefly.
    pub fn read_rgba(&self, d: &wgpu::Device, q: &wgpu::Queue) -> Result<(u32, u32, Vec<u8>)> {
        let t = self.target.as_ref().ok_or_else(|| anyhow::anyhow!("nothing has been rendered yet"))?;
        let (w, h) = t.size;
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let b = d.create_buffer(&wgpu::BufferDescriptor { label: None, size: row as u64 * h as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut e = d.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(t.tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, t.tex.size());
        q.submit([e.finish()]);
        b.map_async(wgpu::MapMode::Read, .., |_| {});
        d.poll(wgpu::PollType::wait_indefinitely())?;
        let m = b.get_mapped_range(..)?;
        let mut o = Vec::with_capacity((w * h * 4) as usize);
        for r in m.chunks_exact(row as usize) { o.extend_from_slice(&r[..w as usize * 4]); }
        for p in o.chunks_exact_mut(4) { if p[3] > 0 && p[3] < 255 { for c in 0..3 { p[c] = ((p[c] as u32 * 255 + p[3] as u32 / 2) / p[3] as u32).min(255) as u8; } } }
        Ok((w, h, o))
    }
}
