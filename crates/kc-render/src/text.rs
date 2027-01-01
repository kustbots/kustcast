//! Text shaping with system fonts, and the glyph atlas.
use crate::compositor::Prim;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, SwashCache, SwashContent, Weight, Wrap};
use std::collections::HashMap;
use std::sync::Arc;

const ATLAS: u32 = 2048;

pub struct Glyph { g: LayoutGlyph, y: f32, pub line: usize }
impl Glyph {
    /// Byte offset of the glyph's text, for colouring words.
    pub fn at(&self) -> usize { self.g.start }
    pub fn x(&self) -> f32 { self.g.x }
    pub fn w(&self) -> f32 { self.g.w }
}
/// A shaped block of text. Positions are px from its top-left.
pub struct Layout { pub glyphs: Vec<Glyph>, pub w: f32, pub h: f32, pub line_h: f32, /// Left edge of each line when centred in `w`.
    indent: Vec<f32> }
impl Layout { pub fn indent(&self, line: usize, centred: bool) -> f32 { if centred { self.indent[line] } else { 0.0 } } }

#[derive(Clone, Copy)]
struct Slot { x: u32, y: u32, w: u32, h: u32, left: i32, top: i32, colour: bool }

pub struct Text {
    fonts: FontSystem,
    swash: SwashCache,
    family: String,
    layouts: HashMap<(String, u32, u16, u32), Arc<Layout>>,
    slots: HashMap<cosmic_text::CacheKey, Option<Slot>>,
    tex: wgpu::Texture,
    pub view: wgpu::TextureView,
    shelf: (u32, u32, u32), // x, y, height
    /// The atlas filled up mid-frame: clear it and build the frame again.
    pub full: bool,
}

impl Text {
    pub fn new(device: &wgpu::Device) -> Self {
        let fonts = FontSystem::new();
        let has = |n: &str| fonts.db().faces().any(|f| f.families.iter().any(|x| x.0 == n));
        let family = ["Segoe UI Variable", "Segoe UI", "Inter", "Helvetica Neue", "Noto Sans", "DejaVu Sans"].into_iter().find(|n| has(n)).unwrap_or("sans-serif").to_string();
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyphs"), size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        Text { fonts, swash: SwashCache::new(), family, layouts: HashMap::new(), slots: HashMap::new(), tex, view, shelf: (0, 0, 0), full: false }
    }
    pub fn clear_atlas(&mut self) { self.slots.clear(); self.shelf = (0, 0, 0); self.full = false; }

    /// Shapes and wraps. With a width limit the lines are balanced, so no word is left alone on the last one.
    pub fn layout(&mut self, text: &str, size: f32, weight: u16, max_w: Option<f32>) -> Arc<Layout> {
        let key = (text.to_string(), size.to_bits(), weight, max_w.unwrap_or(0.0).to_bits());
        if let Some(l) = self.layouts.get(&key) { return l.clone(); }
        if self.layouts.len() > 256 { self.layouts.clear(); }
        let size = size.max(1.0);
        let mut b = Buffer::new(&mut self.fonts, Metrics::new(size, size * 1.28));
        b.set_wrap(Wrap::WordOrGlyph);
        b.set_size(max_w, None);
        b.set_text(text, &Attrs::new().family(Family::Name(&self.family)).weight(Weight(weight)), Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts, false);
        let n = b.layout_runs().count();
        if let (Some(w), true) = (max_w, n > 1) {
            let (mut lo, mut hi) = (w / n as f32 * 0.8, w);
            for _ in 0..7 {
                let mid = (lo + hi) * 0.5;
                b.set_size(Some(mid), None);
                b.shape_until_scroll(&mut self.fonts, false);
                if b.layout_runs().count() > n { lo = mid } else { hi = mid }
            }
            b.set_size(Some(hi + 0.5), None);
            b.shape_until_scroll(&mut self.fonts, false);
        }
        let line_h = size * 1.28;
        let (mut glyphs, mut widths, mut base) = (vec![], vec![], vec![0usize]);
        for l in text.split('\n') { base.push(base.last().unwrap() + l.len() + 1); }
        for (i, r) in b.layout_runs().enumerate() {
            let x0 = r.glyphs.iter().map(|g| g.x).fold(f32::MAX, f32::min);
            let x1 = r.glyphs.iter().filter(|g| !r.text.get(g.start..g.end).unwrap_or("").trim().is_empty()).map(|g| g.x + g.w).fold(0.0, f32::max);
            let x0 = if r.glyphs.is_empty() { 0.0 } else { x0 };
            widths.push((x1 - x0).max(0.0));
            for g in r.glyphs {
                let mut g = g.clone();
                g.x -= x0;
                g.start += base[r.line_i];
                // Optical vertical centring: cap height in the middle of the line box.
                glyphs.push(Glyph { g, y: i as f32 * line_h + line_h * 0.5 + size * 0.355, line: i });
            }
        }
        let w = widths.iter().cloned().fold(0.0, f32::max);
        let l = Arc::new(Layout { w, h: widths.len() as f32 * line_h, line_h, indent: widths.iter().map(|x| (w - x) * 0.5).collect(), glyphs });
        self.layouts.insert(key, l.clone());
        l
    }

    fn slot(&mut self, q: &wgpu::Queue, key: cosmic_text::CacheKey) -> Option<Slot> {
        if let Some(s) = self.slots.get(&key) { return *s; }
        let made = match self.swash.get_image_uncached(&mut self.fonts, key) {
            Some(img) if img.placement.width > 0 && img.placement.height > 0 => {
                let (w, h) = (img.placement.width, img.placement.height);
                if w + 2 > ATLAS || h + 2 > ATLAS { return None; }
                if self.shelf.0 + w + 2 > ATLAS { self.shelf = (0, self.shelf.1 + self.shelf.2, 0); }
                if self.shelf.1 + h + 2 > ATLAS { self.full = true; return None; }
                let (x, y) = (self.shelf.0, self.shelf.1);
                self.shelf.0 += w + 2;
                self.shelf.2 = self.shelf.2.max(h + 2);
                // A clear pixel all round, so linear sampling never reaches a neighbour.
                let mut px = vec![0u8; ((w + 2) * (h + 2) * 4) as usize];
                for j in 0..h { for i in 0..w {
                    let d = (((j + 1) * (w + 2) + i + 1) * 4) as usize;
                    let s = (j * w + i) as usize;
                    match img.content {
                        SwashContent::Mask => px[d..d + 4].fill(img.data[s]),
                        _ => { let c = &img.data[s * 4..s * 4 + 4]; for k in 0..3 { px[d + k] = (c[k] as u32 * c[3] as u32 / 255) as u8; } px[d + 3] = c[3]; }
                    }
                } }
                q.write_texture(wgpu::TexelCopyTextureInfo { texture: &self.tex, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All }, &px,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((w + 2) * 4), rows_per_image: None }, wgpu::Extent3d { width: w + 2, height: h + 2, depth_or_array_layers: 1 });
                Some(Slot { x, y, w: w + 2, h: h + 2, left: img.placement.left - 1, top: img.placement.top + 1, colour: img.content != SwashContent::Mask })
            }
            _ => None,
        };
        self.slots.insert(key, made);
        made
    }

    /// Adds the glyphs of `l` with its top-left at `at`. `raster` is how many real pixels one unit will cover,
    /// so zoomed text stays sharp. `style` gives each glyph a colour, an offset and a scale about its own centre.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, q: &wgpu::Queue, out: &mut Vec<Prim>, l: &Layout, at: (f32, f32), centred: bool, raster: f32, layout_space: bool, mut style: impl FnMut(&Glyph) -> ([f32; 4], (f32, f32), f32)) {
        let r = raster.max(0.05);
        for g in &l.glyphs {
            let (c, off, sc) = style(g);
            if c[3] <= 0.002 { continue; }
            let o = ((at.0 + l.indent(g.line, centred)) * r, (at.1 + g.y) * r);
            let p = g.g.physical(o, r);
            let Some(s) = self.slot(q, p.cache_key) else { continue };
            let (x, y) = ((p.x + s.left) as f32, (p.y - s.top) as f32);
            let a = ATLAS as f32;
            let (hw, hh) = (s.w as f32 * 0.5, s.h as f32 * 0.5);
            out.push(Prim {
                quad: [(x + hw) / r + off.0, (y + hh) / r + off.1, hw / r * sc, hh / r * sc],
                xf: [1.0, 0.0, layout_space as u32 as f32, 5.0],
                a: [s.colour as u32 as f32, 0.0, 0.0, 0.0],
                c0: c,
                uv: [s.x as f32 / a, s.y as f32 / a, (s.x + s.w) as f32 / a, (s.y + s.h) as f32 / a],
                ..Prim::default()
            });
        }
    }
}
