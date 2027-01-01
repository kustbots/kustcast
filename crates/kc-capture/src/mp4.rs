//! Turns the fragmented MP4 written while recording into an ordinary seekable one, in place.
//!
//! Recording in fragments means a crash loses only the last fraction of a second. Afterwards the samples
//! need not be copied: a normal index is appended to the file, then the old header is overwritten with the
//! 16-byte start of one large `mdat` box that swallows every fragment. That single small write is the
//! switch; until it happens the file is still a valid fragmented MP4, so this is safe to interrupt and
//! takes the same time for a minute or an hour.
use anyhow::{bail, ensure, Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info { pub frames: u64, pub duration: f64 }

struct Head { at: u64, size: u64, body: u64, kind: [u8; 4] }

fn u32_at(b: &[u8], o: usize) -> Result<u32> { Ok(u32::from_be_bytes(b.get(o..o + 4).context("short box")?.try_into().unwrap())) }
fn u64_at(b: &[u8], o: usize) -> Result<u64> { Ok(((u32_at(b, o)? as u64) << 32) | u32_at(b, o + 4)? as u64) }

/// Complete top-level boxes; stops at the first one the file ends inside.
fn top(f: &mut File) -> Result<Vec<Head>> {
    let len = f.seek(SeekFrom::End(0))?;
    let (mut at, mut out) = (0, vec![]);
    while at + 8 <= len {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(at))?;
        let n = (len - at).min(16) as usize;
        f.read_exact(&mut h[..n])?;
        let (mut size, mut body) = (u32_at(&h, 0)? as u64, at + 8);
        if size == 1 { if n < 16 { break; } size = u64_at(&h, 8)?; body = at + 16; }
        if size < body - at || at.checked_add(size).is_none_or(|e| e > len) { break; }
        out.push(Head { at, size, body, kind: h[4..8].try_into().unwrap() });
        at += size;
    }
    Ok(out)
}
fn load(f: &mut File, h: &Head) -> Result<Vec<u8>> {
    ensure!(h.size < 64 << 20, "unreasonable header size");
    let mut b = vec![0; (h.at + h.size - h.body) as usize];
    f.seek(SeekFrom::Start(h.body))?;
    f.read_exact(&mut b)?;
    Ok(b)
}
/// Child boxes of a container's body as (kind, whole box, body).
fn kids(b: &[u8]) -> Result<Vec<([u8; 4], &[u8], &[u8])>> {
    let (mut o, mut v) = (0, vec![]);
    while o + 8 <= b.len() {
        let n = u32_at(b, o)? as usize;
        ensure!(n >= 8 && o + n <= b.len(), "damaged box");
        v.push((b[o + 4..o + 8].try_into().unwrap(), &b[o..o + n], &b[o + 8..o + n]));
        o += n;
    }
    Ok(v)
}
fn child<'a>(b: &'a [u8], k: &[u8; 4]) -> Result<&'a [u8]> { kids(b)?.into_iter().find(|x| &x.0 == k).map(|x| x.2).with_context(|| format!("no {} box", String::from_utf8_lossy(k))) }
fn boxed(k: &[u8; 4], body: &[u8]) -> Vec<u8> { let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec(); v.extend(k); v.extend(body); v }
fn table(k: &[u8; 4], entries: usize, vals: impl IntoIterator<Item = u32>) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend((entries as u32).to_be_bytes());
    for v in vals { b.extend(v.to_be_bytes()); }
    boxed(k, &b)
}

#[derive(Clone, Copy)]
struct Sample { dur: u32, size: u32, sync: bool, cts: i32 }
#[derive(Default)]
struct Samples { v: Vec<Sample>, /// (file offset, sample count)
    chunks: Vec<(u64, u32)> }

/// Adds one `moof`'s samples. `data` is the body range of the `mdat` after it.
fn fragment(moof: &[u8], moof_at: u64, trex: &[u8], data: (u64, u64), s: &mut Samples) -> Result<()> {
    let (mut next, mut first) = (data.0, true);
    for (k, _, traf) in kids(moof)? {
        if &k != b"traf" { continue; }
        let tfhd = child(traf, b"tfhd")?;
        let flags = u32_at(tfhd, 0)? & 0xFF_FFFF;
        let mut o = 8;
        let base = if flags & 1 != 0 { o += 8; u64_at(tfhd, o - 8)? } else { moof_at };
        if flags & 2 != 0 { o += 4; }
        let mut default = |bit: u32, at: usize| -> Result<u32> { if flags & bit != 0 { o += 4; u32_at(tfhd, o - 4) } else { u32_at(trex, at) } };
        let (ddur, dsize, dflags) = (default(8, 12)?, default(16, 16)?, default(32, 20)?);
        for (k, _, t) in kids(traf)? {
            if &k != b"trun" { continue; }
            let (fl, n) = (u32_at(t, 0)? & 0xFF_FFFF, u32_at(t, 4)?);
            let mut o = 8;
            if fl & 1 != 0 { next = base.wrapping_add_signed(u32_at(t, o)? as i32 as i64); o += 4; } else if first { next = data.0; }
            first = false;
            let lead = if fl & 4 != 0 { o += 4; Some(u32_at(t, o - 4)?) } else { None };
            let start = next;
            for i in 0..n {
                let mut get = |bit: u32, d: u32| -> Result<u32> { if fl & bit != 0 { o += 4; u32_at(t, o - 4) } else { Ok(d) } };
                let (dur, size) = (get(0x100, ddur)?, get(0x200, dsize)?);
                let sf = get(0x400, if i == 0 { lead.unwrap_or(dflags) } else { dflags })?;
                let cts = get(0x800, 0)? as i32;
                s.v.push(Sample { dur, size, sync: sf & 0x1_0000 == 0, cts });
                next += size as u64;
            }
            ensure!(start >= data.0 && next <= data.1, "a fragment points outside its data");
            if n > 0 { s.chunks.push((start, n)); }
        }
    }
    Ok(())
}

fn runs<T: PartialEq + Copy>(v: impl Iterator<Item = T>) -> Vec<(u32, T)> {
    let mut out: Vec<(u32, T)> = vec![];
    for x in v { match out.last_mut() { Some(l) if l.1 == x => l.0 += 1, _ => out.push((1, x)) } }
    out
}
fn sample_table(stsd: &[u8], s: &Samples) -> Vec<u8> {
    let mut b = boxed(b"stsd", stsd);
    let stts = runs(s.v.iter().map(|x| x.dur));
    b.extend(table(b"stts", stts.len(), stts.iter().flat_map(|r| [r.0, r.1])));
    if s.v.iter().any(|x| x.cts != 0) { let c = runs(s.v.iter().map(|x| x.cts)); b.extend(table(b"ctts", c.len(), c.iter().flat_map(|r| [r.0, r.1 as u32]))); }
    let keys: Vec<u32> = s.v.iter().enumerate().filter(|x| x.1.sync).map(|x| x.0 as u32 + 1).collect();
    b.extend(table(b"stss", keys.len(), keys));
    let (mut stsc, mut chunk) = (vec![], 1);
    for (n, per) in runs(s.chunks.iter().map(|c| c.1)) { stsc.push([chunk, per, 1]); chunk += n; }
    b.extend(table(b"stsc", stsc.len(), stsc.iter().flatten().copied()));
    b.extend(table(b"stsz", 0, [s.v.len() as u32].into_iter().chain(s.v.iter().map(|x| x.size))));
    b.extend(table(b"co64", s.chunks.len(), s.chunks.iter().flat_map(|c| [(c.0 >> 32) as u32, c.0 as u32])));
    b
}
/// Write a duration into mvhd/mdhd (after the timescale) or tkhd (after the track id).
fn with_duration(body: &[u8], tkhd: bool, d: u64) -> Result<Vec<u8>> {
    let mut b = body.to_vec();
    let v1 = *b.first().context("short box")? == 1;
    let at = match (v1, tkhd) { (false, false) => 16, (true, false) => 24, (false, true) => 20, (true, true) => 28 };
    let bytes = if v1 { d.to_be_bytes().to_vec() } else { (d.min(u32::MAX as u64) as u32).to_be_bytes().to_vec() };
    b.get_mut(at..at + bytes.len()).context("short box")?.copy_from_slice(&bytes);
    Ok(b)
}
fn timescale(body: &[u8]) -> Result<u32> { Ok(u32_at(body, if body.first() == Some(&1) { 20 } else { 12 })?.max(1)) }

/// A full index built from the recording header: same track description, sample tables filled in.
fn index(moov: &[u8], s: &Samples) -> Result<(Vec<u8>, f64)> {
    let movie_scale = timescale(child(moov, b"mvhd")?)? as u64;
    let scale = timescale(child(child(child(moov, b"trak")?, b"mdia")?, b"mdhd")?)? as u64;
    let media: u64 = s.v.iter().map(|x| x.dur as u64).sum();
    let movie = media * movie_scale / scale;
    fn walk(b: &[u8], s: &Samples, media: u64, movie: u64) -> Result<Vec<u8>> {
        let mut out = vec![];
        for (k, whole, body) in kids(b)? {
            match &k {
                b"mvhd" => out.extend(boxed(&k, &with_duration(body, false, movie)?)),
                b"tkhd" => out.extend(boxed(&k, &with_duration(body, true, movie)?)),
                b"mdhd" => out.extend(boxed(&k, &with_duration(body, false, media)?)),
                b"trak" | b"mdia" | b"minf" => out.extend(boxed(&k, &walk(body, s, media, movie)?)),
                b"stbl" => out.extend(boxed(&k, &sample_table(child(body, b"stsd")?, s))),
                b"mvex" | b"edts" => {}
                _ => out.extend(whole),
            }
        }
        Ok(out)
    }
    Ok((boxed(b"moov", &walk(moov, s, media, movie)?), media as f64 / scale as f64))
}

/// Make a fragmented recording seekable, dropping an incomplete last fragment. None if it holds no complete
/// fragment. Doing it again is harmless. `check` judges the finished file; if it objects, the file is put back.
pub fn settle(f: &mut File, check: impl FnOnce(&Info) -> Result<()>) -> Result<Option<Info>> {
    let boxes = top(f)?;
    let Some(mi) = boxes.iter().position(|b| &b.kind == b"moov") else { return Ok(None) };
    let moov = load(f, &boxes[mi])?;
    if child(&moov, b"mvex").is_err() {
        let mdhd = child(child(child(&moov, b"trak")?, b"mdia")?, b"mdhd")?;
        let d = if mdhd.first() == Some(&1) { u64_at(mdhd, 24)? } else { u32_at(mdhd, 16)? as u64 };
        let stsz = child(child(child(child(child(&moov, b"trak")?, b"mdia")?, b"minf")?, b"stbl")?, b"stsz")?;
        return Ok(Some(Info { frames: u32_at(stsz, 8)? as u64, duration: d as f64 / timescale(mdhd)? as f64 }));
    }
    let trex = child(child(&moov, b"mvex")?, b"trex")?.to_vec();
    let (mut s, mut end) = (Samples::default(), 0);
    for p in boxes[mi + 1..].windows(2) {
        if &p[0].kind != b"moof" || &p[1].kind != b"mdat" { continue; }
        let moof = load(f, &p[0])?;
        let (n, c) = (s.v.len(), s.chunks.len());
        end = p[1].at + p[1].size;
        if let Err(e) = fragment(&moof, p[0].at, &trex, (p[1].body, end), &mut s) {
            log::warn!("recording cut at a damaged fragment: {e:#}");
            s.v.truncate(n); s.chunks.truncate(c);
            end = p[0].at;
            break;
        }
    }
    if s.v.is_empty() { return Ok(None); }
    let (idx, duration) = index(&moov, &s)?;
    let info = Info { frames: s.v.len() as u64, duration };
    let (m, mut old) = (&boxes[mi], [0u8; 16]);
    ensure!(m.size >= 16, "no room for the new header");
    f.seek(SeekFrom::Start(m.at))?;
    f.read_exact(&mut old)?;
    f.set_len(end)?;
    f.seek(SeekFrom::Start(end))?;
    f.write_all(&idx)?;
    // The index must be on the disk before the header that relies on it.
    f.sync_data()?;
    let mut new = [0u8; 16];
    new[..4].copy_from_slice(&1u32.to_be_bytes());
    new[4..8].copy_from_slice(b"mdat");
    new[8..].copy_from_slice(&(end - m.at).to_be_bytes());
    f.seek(SeekFrom::Start(m.at))?;
    f.write_all(&new)?;
    f.flush()?;
    if let Err(e) = check(&info) {
        f.seek(SeekFrom::Start(m.at))?;
        f.write_all(&old)?;
        f.set_len(end)?;
        bail!("the finished file did not check out, kept as recorded: {e:#}");
    }
    Ok(Some(info))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf;
    use std::path::Path;
    use windows::Win32::Media::MediaFoundation::*;

    fn open(p: &Path) -> File { std::fs::OpenOptions::new().read(true).write(true).open(p).unwrap() }
    fn durations(p: &Path) -> Vec<u32> {
        let mut f = open(p);
        let b = top(&mut f).unwrap();
        let m = load(&mut f, b.iter().find(|b| &b.kind == b"moov").unwrap()).unwrap();
        let t = [b"trak", b"mdia", b"minf", b"stbl", b"stts"].iter().fold(m, |b, k| child(&b, k).unwrap().to_vec());
        (0..u32_at(&t, 4).unwrap() as usize).flat_map(|i| vec![u32_at(&t, 12 + i * 8).unwrap(); u32_at(&t, 8 + i * 8).unwrap() as usize]).collect()
    }
    /// Uses a real encoder: 90 slots at 30 fps with slots 30..40 dropped, as when the encoder falls behind.
    #[test]
    fn settles_recovers_and_keeps_time() {
        let _com = crate::win::Com::new();
        let dir = std::env::temp_dir().join(format!("kc-mp4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p, raw) = (dir.join("a.mp4"), dir.join("cut.mp4"));
        mf::startup().unwrap();
        let (w, h) = (320u32, 240u32);
        let wr = mf::Writer::create(&p, (w, h), 30, 2_000_000, &mf::nv12(w, h, 30).unwrap(), None).unwrap();
        for k in (0..90i64).filter(|k| !(30..40).contains(k)) {
            unsafe {
                let n = w * h * 3 / 2;
                let b = MFCreateMemoryBuffer(n).unwrap();
                let mut d = std::ptr::null_mut();
                b.Lock(&mut d, None, None).unwrap();
                for i in 0..n as usize { *d.add(i) = if i < (w * h) as usize { ((i as i64 + k * 7) % 200) as u8 + 16 } else { 128 }; }
                b.Unlock().unwrap();
                b.SetCurrentLength(n).unwrap();
                let s = MFCreateSample().unwrap();
                s.AddBuffer(&b).unwrap();
                s.SetSampleTime(k * 10_000_000 / 30).unwrap();
                s.SetSampleDuration(10_000_000 / 30).unwrap();
                wr.write(&s).unwrap();
            }
        }
        wr.finalize_only().unwrap();
        std::fs::copy(&p, &raw).unwrap();
        let i = settle(&mut open(&p), |i| mf::verify(&p, i.duration)).unwrap().unwrap();
        assert_eq!(i.frames, 80);
        assert!((i.duration - 3.0).abs() < 0.01, "{i:?}");
        let d = durations(&p);
        let (one, t40) = (d[0], d[..30].iter().sum::<u32>());
        assert!((t40 as f64 / one as f64 - 40.0).abs() < 0.1, "the gap moved: {t40} / {one}");
        assert_eq!(settle(&mut open(&p), |_| Ok(())).unwrap(), Some(i));
        // Cut at every kind of place; whatever survives must be consistent.
        let bytes = std::fs::read(&raw).unwrap();
        let mut last = 0;
        for cut in (0..bytes.len()).step_by(bytes.len() / 23) {
            std::fs::write(&raw, &bytes[..cut]).unwrap();
            let r = settle(&mut open(&raw), |i| mf::verify(&raw, i.duration)).unwrap().map_or(0, |i| i.frames);
            assert!(r >= last && r <= 80, "{cut}: {r}");
            last = r;
        }
        assert!(last > 40, "{last}");
        // A failed check must leave the fragmented file usable.
        std::fs::write(&raw, &bytes).unwrap();
        assert!(settle(&mut open(&raw), |_| bail!("no")).is_err());
        assert_eq!(settle(&mut open(&raw), |_| Ok(())).unwrap(), Some(i));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
