//! Finds the element a person means by a piece of visible text.
use kc_core::Rect;

/// Something on screen that a locator may refer to. `rect` is normalised to the recorded picture.
#[derive(Clone, Debug, Default)]
pub struct Candidate {
    pub role: String,
    pub name: String,
    /// Other names it is known by (placeholder, tooltip, value).
    pub alt: Vec<String>,
    pub selector: String,
    pub rect: Rect,
    pub interactive: bool,
    pub editable: bool,
    /// Inside the picture right now (otherwise it has to be scrolled to).
    pub in_view: bool,
    /// What sits on top of it, if anything.
    pub covered_by: Option<String>,
    /// Driver's own handle.
    pub index: usize,
}
impl Candidate {
    pub fn label(&self) -> String {
        let name: String = if self.name.chars().count() > 48 { self.name.chars().take(47).chain(['…']).collect() } else { self.name.clone() };
        match (name.is_empty(), self.selector.is_empty()) {
            (false, false) => format!("\"{name}\" {} ({})", self.role, self.selector),
            (false, true) => format!("\"{name}\" {}", self.role),
            _ => format!("{} {}", self.role, self.selector),
        }
    }
}

/// Lower case, single spaces, no trailing ellipsis, colon or accelerator marks.
pub fn normalise(s: &str) -> String {
    let s = s.replace('&', "").replace('\u{2019}', "'").to_lowercase();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.trim_end_matches(['…', '.', ':', '*']).trim().to_string()
}

fn text_score(query: &str, name: &str) -> f32 {
    if name.is_empty() || query.is_empty() { return 0.0; }
    let spare = (name.chars().count() as f32 - query.chars().count() as f32).max(0.0);
    let base = if name == query { return 100.0 } else if name.starts_with(query) { 78.0 } else {
        match name.find(query) {
            Some(i) if !name[..i].ends_with(|c: char| c.is_alphanumeric()) => 66.0,
            Some(_) => 52.0,
            None => return 0.0,
        }
    };
    base - (spare / 3.0).min(24.0)
}

/// Best match for visible text. `editable` prefers text fields (typing).
pub fn best<'a>(query: &str, all: &'a [Candidate], editable: bool) -> Option<&'a Candidate> {
    let q = normalise(query);
    let score = |c: &Candidate| {
        let named = text_score(&q, &normalise(&c.name));
        let other = c.alt.iter().map(|a| text_score(&q, &normalise(a)) - 3.0).fold(0.0, f32::max);
        let s = named.max(other);
        if s <= 0.0 { return 0.0; }
        s + if c.interactive { 14.0 } else { 0.0 } + if c.in_view { 6.0 } else { 0.0 }
            + if c.covered_by.is_none() { 8.0 } else { 0.0 } + if editable && c.editable { 30.0 } else { 0.0 }
            - (c.rect.w * c.rect.h).clamp(0.0, 1.0) * 4.0
    };
    let mut top: Option<(f32, &Candidate)> = None;
    for c in all {
        let s = score(c);
        if s > 0.0 && top.is_none_or(|(t, _)| s > t) { top = Some((s, c)); }
    }
    top.map(|t| t.1)
}

/// Best match for something to scroll. A list often has a caption with the same words, so of equal names the largest wins.
pub fn best_to_scroll<'a>(query: &str, all: &'a [Candidate]) -> Option<&'a Candidate> {
    let hit = best(query, all, false)?;
    let (name, area) = (normalise(&hit.name), |c: &Candidate| c.rect.w * c.rect.h);
    all.iter().filter(|c| c.in_view && c.covered_by.is_none() && normalise(&c.name) == name).max_by(|a, b| area(a).total_cmp(&area(b))).filter(|c| area(c) > area(hit)).or(Some(hit))
}

/// 0..1 likeness, forgiving typos and word order.
pub fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (normalise(a), normalise(b));
    if a.is_empty() || b.is_empty() { return 0.0; }
    if a.contains(&b) || b.contains(&a) { return 0.9; }
    let pairs = |s: &str| { let c: Vec<char> = s.chars().collect(); c.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>() };
    let (pa, mut pb) = (pairs(&a), pairs(&b));
    let n = pa.len() + pb.len();
    if n == 0 { return 0.0; }
    let hit = pa.iter().filter(|p| pb.iter().position(|q| q == *p).map(|i| pb.swap_remove(i)).is_some()).count();
    2.0 * hit as f32 / n as f32
}

/// Up to `n` elements that look most like `query`, for error messages.
pub fn nearest<'a>(query: &str, all: &'a [Candidate], n: usize) -> Vec<&'a Candidate> {
    let mut v: Vec<_> = all.iter().filter(|c| !c.name.is_empty() || !c.selector.is_empty()).map(|c| {
        let s = c.alt.iter().chain([&c.name, &c.selector]).map(|t| similarity(query, t)).fold(0.0, f32::max);
        (s + if c.interactive { 0.12 } else { 0.0 }, c)
    }).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<&Candidate> = vec![];
    for (_, c) in v { if out.iter().all(|o| o.name != c.name || o.role != c.role) { out.push(c); } if out.len() == n { break; } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(role: &str, name: &str, interactive: bool) -> Candidate {
        Candidate { role: role.into(), name: name.into(), interactive, in_view: true, rect: Rect { x: 0.1, y: 0.1, w: 0.1, h: 0.05 }, ..Default::default() }
    }
    #[test]
    fn exact_beats_partial_and_buttons_beat_text() {
        let all = [c("text", "Add task", false), c("button", "Add task to list", true), c("button", "Add task", true)];
        assert_eq!(best("add task", &all, false).unwrap().role, "button");
        assert_eq!(best("add task", &all, false).unwrap().name, "Add task");
        assert_eq!(best("to list", &all, false).unwrap().name, "Add task to list");
        assert!(best("remove", &all, false).is_none());
    }
    #[test]
    fn typing_prefers_fields() {
        let mut field = c("textbox", "", true);
        field.alt = vec!["Search tasks".into()];
        field.editable = true;
        let all = [c("button", "Search tasks", true), field];
        assert_eq!(best("Search tasks", &all, true).unwrap().role, "textbox");
        assert_eq!(best("Search tasks", &all, false).unwrap().role, "button");
    }
    #[test]
    fn scrolling_prefers_the_list_over_its_caption() {
        let (mut label, mut list) = (c("text", "Invoices", false), c("list", "Invoices", false));
        label.rect = Rect { x: 0.3, y: 0.1, w: 0.06, h: 0.03 };
        list.rect = Rect { x: 0.3, y: 0.15, w: 0.5, h: 0.6 };
        label.in_view = true;
        list.in_view = true;
        let all = [label, list];
        assert_eq!(best("Invoices", &all, false).unwrap().role, "text");
        assert_eq!(best_to_scroll("Invoices", &all).unwrap().role, "list");
    }
    #[test]
    fn uncovered_wins_between_twins() {
        let mut a = c("button", "Save", true);
        a.covered_by = Some("dialog".into());
        a.index = 1;
        let mut b = c("button", "Save", true);
        b.index = 2;
        assert_eq!(best("Save", &[a, b], false).unwrap().index, 2);
    }
    #[test]
    fn nearest_survives_typos() {
        let all = [c("button", "Cancel", true), c("button", "New task", true), c("link", "Pricing", true)];
        assert_eq!(nearest("Nwe tsak", &all, 2)[0].name, "New task");
        assert_eq!(nearest("Priceing", &all, 1)[0].name, "Pricing");
    }
    #[test]
    fn normalises_menus_and_spacing() {
        assert_eq!(normalise("  &Save   As… "), "save as");
        assert_eq!(normalise("Name:"), "name");
    }
}
