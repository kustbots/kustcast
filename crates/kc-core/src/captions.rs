//! Caption import/export and grouping.
use crate::project::*;
use std::fmt::Write;

const MAX_CHARS: usize = 42;
const MAX_SECONDS: f64 = 6.0;
const PAUSE: f64 = 0.6;

fn is_cjk(c: char) -> bool { matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x3000..=0x303F) }

/// Joins words the way they are written: no space before punctuation, or between CJK characters.
fn join<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let mut s = String::new();
    for w in words.map(str::trim).filter(|w| !w.is_empty()) {
        let glue = w.chars().all(|c| ",.!?;:%)]}…。，、！？".contains(c)) || (s.chars().last().is_some_and(is_cjk) && w.chars().next().is_some_and(is_cjk));
        if !s.is_empty() && !glue { s.push(' '); }
        s.push_str(w);
    }
    s
}

/// A line that only overflowed would leave a word or two alone in the next caption: share the words out instead.
fn balance(groups: &mut [Vec<CaptionWord>]) {
    let width = |g: &[CaptionWord]| join(g.iter().map(|w| w.text.as_str())).chars().count();
    for i in 1..groups.len() {
        let (head, tail) = groups.split_at_mut(i);
        let (prev, next) = (&mut head[i - 1], &mut tail[0]);
        let ends = prev.last().is_some_and(|w| w.text.ends_with(['.', '!', '?', '…', '。', '！', '？']));
        let pause = next[0].start - prev[prev.len() - 1].end > PAUSE;
        if ends || pause || width(next) >= MAX_CHARS / 3 { continue; }
        while prev.len() > 1 && width(next) < width(prev) {
            let mut moved = vec![prev[prev.len() - 1].clone()];
            moved.extend(next.iter().cloned());
            if width(&moved) > MAX_CHARS || moved[moved.len() - 1].end - moved[0].start > MAX_SECONDS { break; }
            *next = moved;
            prev.pop();
        }
    }
}

/// Group words into readable captions (max ~42 chars, break on pauses and punctuation).
pub fn group_words(words: &[CaptionWord], project: &mut Project) -> Vec<Caption> {
    let mut ws: Vec<CaptionWord> = words.iter().filter(|w| !w.text.trim().is_empty() && w.start.is_finite() && w.end.is_finite())
        .map(|w| CaptionWord { start: w.start, end: w.end.max(w.start), text: w.text.trim().to_string() }).collect();
    ws.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut groups: Vec<Vec<CaptionWord>> = Vec::new();
    for w in ws {
        if let Some(g) = groups.last_mut() {
            let line = join(g.iter().map(|w| w.text.as_str()));
            let punct = w.text.chars().all(|c| !c.is_alphanumeric());
            let last = line.trim_end_matches(['"', '\'', ')', '”', '’']);
            let sentence = last.ends_with(['.', '!', '?', '…', '。', '！', '？']);
            let clause = last.ends_with([',', ';', ':', '，', '、']) && line.chars().count() >= MAX_CHARS * 2 / 3;
            let long = join([line.as_str(), &w.text].into_iter()).chars().count() > MAX_CHARS;
            let pause = w.start - g[g.len() - 1].end > PAUSE || w.end - g[0].start > MAX_SECONDS;
            if (punct && !pause) || !(sentence || clause || long || pause) { g.push(w); continue; }
        }
        groups.push(vec![w]);
    }
    balance(&mut groups);
    let starts: Vec<f64> = groups.iter().map(|g| g[0].start).collect();
    groups.into_iter().enumerate().map(|(i, g)| {
        // Linger a little, so that short lines can be read and captions do not blink between words.
        let spoken = g.iter().map(|w| w.end).fold(g[0].start, f64::max);
        let end = (spoken + 0.4).max(g[0].start + 0.7).min(starts.get(i + 1).copied().unwrap_or(f64::INFINITY)).max(g[0].start + 0.05);
        Caption { id: project.new_id(), start: g[0].start, end, text: join(g.iter().map(|w| w.text.as_str())), words: g }
    }).collect()
}

struct Cue { caption: usize, start: f64, end: f64, words: Vec<usize> }

/// Captions as they appear in the finished video: (start, end, text) in output time.
fn cues(p: &Project) -> Vec<(f64, f64, String)> {
    let mut out: Vec<Cue> = Vec::new();
    let mut acc = 0.0;
    for c in &p.clips {
        let speed = c.speed.max(0.01);
        let len = (c.end - c.start).max(0.0) / speed;
        for (i, cap) in p.captions.iter().enumerate() {
            let (a, b) = (cap.start.max(c.start), cap.end.min(c.end));
            if b <= a { continue; }
            let (start, end) = (acc + (a - c.start) / speed, acc + (b - c.start) / speed);
            let words = cap.words.iter().enumerate().filter(|(_, w)| { let m = (w.start + w.end) / 2.0; m >= c.start && m < c.end }).map(|(k, _)| k).collect();
            // A split or a cut in the middle of a caption still reads as one.
            match out.iter_mut().rev().find(|q| q.caption == i) {
                Some(q) if (start - q.end).abs() < 0.05 => { q.end = end; q.words.extend(words); }
                _ => out.push(Cue { caption: i, start, end, words }),
            }
        }
        acc += len;
    }
    let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let mut v: Vec<(f64, f64, String)> = out.into_iter().filter_map(|q| {
        let cap = &p.captions[q.caption];
        let all = join(cap.words.iter().map(|w| w.text.as_str()));
        // Word timings are only trusted while they still spell the (editable) text.
        let text = if !cap.words.is_empty() && squash(&all) == squash(&cap.text) && q.words.len() < cap.words.len() {
            join(q.words.iter().filter_map(|&k| cap.words.get(k)).map(|w| w.text.as_str()))
        } else { cap.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n") };
        (!text.is_empty() && q.end - q.start >= 0.02).then_some((q.start, q.end, text))
    }).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

fn stamp(t: f64, sep: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// SRT in OUTPUT time, skipping what was cut.
pub fn to_srt(p: &Project) -> String {
    let mut s = String::new();
    for (i, (a, b, text)) in cues(p).into_iter().enumerate() { let _ = write!(s, "{}\n{} --> {}\n{text}\n\n", i + 1, stamp(a, ','), stamp(b, ',')); }
    s
}
/// WebVTT in OUTPUT time, skipping what was cut.
pub fn to_vtt(p: &Project) -> String {
    let mut s = String::from("WEBVTT\n\n");
    for (a, b, text) in cues(p) {
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let _ = write!(s, "{} --> {}\n{text}\n\n", stamp(a, '.'), stamp(b, '.'));
    }
    s
}

fn parse_stamp(s: &str) -> Option<f64> {
    let mut t = 0.0;
    let parts: Vec<&str> = s.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) { return None; }
    for p in parts {
        let v: f64 = p.trim().replace(',', ".").parse().ok()?;
        if !v.is_finite() || v < 0.0 { return None; }
        t = t * 60.0 + v;
    }
    Some(t)
}
fn parse_times(line: &str) -> Option<(f64, f64)> {
    let (a, b) = line.split_once("-->")?;
    Some((parse_stamp(a)?, parse_stamp(b.split_whitespace().next()?)?))
}
/// Drops `<i>`-style tags and `{\an8}`-style overrides, and decodes the entities `to_vtt` writes.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let next = tail[1..].chars().next();
        let tag = if tail.starts_with('<') { next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '/') } else { next == Some('\\') };
        match tail.find(if tail.starts_with('<') { '>' } else { '}' }) {
            Some(j) if tag => rest = &tail[j + 1..],
            _ => { out.push_str(&tail[..1]); rest = &tail[1..]; }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").trim().to_string()
}

/// Reads SRT (or WebVTT). Times in the file are OUTPUT time, matching `to_srt`, and come back as source
/// time; cues past the end of the edited video are dropped. Multi-line cues become one line.
pub fn parse_srt(s: &str, project: &mut Project) -> anyhow::Result<Vec<Caption>> {
    let lines: Vec<&str> = s.trim_start_matches('\u{feff}').lines().map(str::trim).collect();
    let total = project.output_duration();
    let (mut found, mut out) = (false, Vec::new());
    let mut i = 0;
    while i < lines.len() {
        let Some((a, b)) = parse_times(lines[i]) else {
            anyhow::ensure!(!lines[i].contains("-->"), "line {}: bad caption time \"{}\"", i + 1, lines[i]);
            i += 1;
            continue;
        };
        found = true;
        i += 1;
        let mut text = Vec::new();
        while i < lines.len() && !lines[i].is_empty() && !lines[i].contains("-->") {
            // Some files leave out the blank line; then this is the next cue's number.
            if lines[i].parse::<u32>().is_ok() && lines.get(i + 1).is_some_and(|l| parse_times(l).is_some()) { break; }
            let l = plain(lines[i]);
            if !l.is_empty() { text.push(l); }
            i += 1;
        }
        if text.is_empty() || b <= a { continue; }
        let (start, end) = if project.clips.is_empty() { (a, b) } else {
            if a >= total { continue; }
            let (start, end) = (project.to_source(a).1, project.to_source(b.min(total) - 1e-6).1 + 1e-6);
            // Clips can be reordered, so a cue may end earlier in the recording than it begins.
            (start, if end > start { end } else { start + (b - a) })
        };
        out.push(Caption { id: project.new_id(), start, end, text: text.join(" "), words: vec![] });
    }
    anyhow::ensure!(found, "no captions found in this file");
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(text: &str) -> Vec<CaptionWord> {
        text.split(' ').enumerate().map(|(i, w)| CaptionWord { start: i as f64 * 0.3, end: i as f64 * 0.3 + 0.25, text: w.into() }).collect()
    }
    #[test]
    fn no_orphan_words() {
        let text = "This is Waybill, where we keep track of every parcel.";
        let c = group_words(&words(text), &mut Project::default());
        assert_eq!(c.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" "), text);
        assert!(c.iter().all(|c| c.words.len() > 2 && c.text.chars().count() <= MAX_CHARS), "{c:?}");
        assert!(c.windows(2).all(|w| w[0].end <= w[1].start));
    }
    #[test]
    fn a_short_sentence_stays_whole() {
        let c = group_words(&words("Click here to save your work. Done."), &mut Project::default());
        assert_eq!(c.last().unwrap().text, "Done.");
    }
}
