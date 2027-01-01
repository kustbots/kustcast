//! Undo/redo by snapshot. Continuous edits (slider drags, typing) with the same key join one step.
pub struct History<T: Clone> {
    committed: T,
    undo: Vec<(String, T)>,
    redo: Vec<(String, T)>,
    last: Option<(String, f64)>,
    limit: usize,
}
/// Same-key edits closer than this (seconds) are one step.
const JOIN: f64 = 0.7;

impl<T: Clone> History<T> {
    pub fn new(now: T) -> Self { Self { committed: now, undo: vec![], redo: vec![], last: None, limit: 200 } }
    /// The state changed to `now`. `key` names the edit; an empty key never joins.
    pub fn record(&mut self, key: &str, now: &T, time: f64, dragging: bool) {
        let join = !key.is_empty() && self.last.as_ref().is_some_and(|(k, t)| k == key && (dragging || time - t < JOIN));
        let before = std::mem::replace(&mut self.committed, now.clone());
        if !join {
            self.undo.push((key.to_owned(), before));
            if self.undo.len() > self.limit { self.undo.remove(0); }
        }
        self.redo.clear();
        self.last = Some((key.to_owned(), time));
    }
    /// Tidy the current state without adding a step.
    pub fn amend(&mut self, now: &T) { self.committed = now.clone(); }
    /// End the current drag so the next edit with the same key starts a new step.
    pub fn seal(&mut self) { self.last = None; }
    pub fn undo(&mut self) -> Option<T> {
        let (k, s) = self.undo.pop()?;
        self.last = None;
        self.redo.push((k, std::mem::replace(&mut self.committed, s.clone())));
        Some(s)
    }
    pub fn redo(&mut self) -> Option<T> {
        let (k, s) = self.redo.pop()?;
        self.last = None;
        self.undo.push((k, std::mem::replace(&mut self.committed, s.clone())));
        Some(s)
    }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drags_coalesce() {
        let mut h = History::new(0);
        for i in 1..=10 { h.record("pad", &i, i as f64 * 0.05, true); }
        h.record("radius", &11, 0.6, true);
        assert_eq!(h.undo(), Some(10));
        assert_eq!(h.undo(), Some(0));
        assert_eq!(h.undo(), None);
        assert_eq!(h.redo(), Some(10));
        assert_eq!(h.redo(), Some(11));
        assert_eq!(h.redo(), None);
    }
    #[test]
    fn seal_and_pause_split_steps() {
        let mut h = History::new(0);
        h.record("a", &1, 0.0, true);
        h.seal();
        h.record("a", &2, 0.1, true);
        h.record("a", &3, 5.0, false);
        assert_eq!(h.undo(), Some(2));
        assert_eq!(h.undo(), Some(1));
        assert_eq!(h.undo(), Some(0));
    }
    #[test]
    fn empty_key_never_joins_and_edit_clears_redo() {
        let mut h = History::new(0);
        h.record("", &1, 0.0, false);
        h.record("", &2, 0.0, false);
        assert_eq!(h.undo(), Some(1));
        h.record("x", &9, 0.0, false);
        assert!(!h.can_redo());
        assert_eq!(h.undo(), Some(1));
        assert_eq!(h.undo(), Some(0));
    }
    #[test]
    fn edit_after_undo_does_not_join_old_step() {
        let mut h = History::new(0);
        h.record("a", &1, 0.0, true);
        h.undo();
        h.record("a", &2, 0.1, true);
        assert_eq!(h.undo(), Some(0));
    }
    #[test]
    fn limited() {
        let mut h = History::new(0);
        for i in 1..=500 { h.record("", &i, 0.0, false); }
        let mut n = 0;
        while h.undo().is_some() { n += 1; }
        assert_eq!(n, 200);
    }
}
