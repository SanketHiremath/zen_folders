//! Explorer selection semantics, keyed by entry name so it survives re-sorts and live updates.

use compact_str::CompactString;
use std::collections::HashSet;

#[derive(Clone, Debug, Default)]
pub struct Selection {
    selected: HashSet<CompactString>,
    anchor: Option<CompactString>,
    cursor: Option<CompactString>,
}

impl Selection {
    pub fn is_selected(&self, name: &str) -> bool {
        self.selected.contains(name)
    }
    pub fn len(&self) -> usize {
        self.selected.len()
    }
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
    }

    pub fn select_only(&mut self, name: &str) {
        self.selected.clear();
        self.selected.insert(name.into());
        self.anchor = Some(name.into());
        self.cursor = Some(name.into());
    }

    pub fn select_many<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        self.selected.clear();
        for n in names {
            self.selected.insert(n.into());
            if self.anchor.is_none() {
                self.anchor = Some(n.into());
            }
            self.cursor = Some(n.into());
        }
    }

    pub fn toggle(&mut self, name: &str) {
        if !self.selected.remove(name) {
            self.selected.insert(name.into());
        }
        self.anchor = Some(name.into());
        self.cursor = Some(name.into());
    }

    /// Shift-click: select the contiguous range between the anchor and `name` in `order`.
    pub fn extend_to(&mut self, name: &str, order: &[&str]) {
        let anchor = self.anchor.clone().unwrap_or_else(|| name.into());
        let a = order.iter().position(|n| *n == anchor.as_str());
        let b = order.iter().position(|n| *n == name);
        self.selected.clear();
        if let (Some(a), Some(b)) = (a, b) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            for n in &order[lo..=hi] {
                self.selected.insert((*n).into());
            }
        } else {
            self.selected.insert(name.into());
        }
        self.anchor = Some(anchor);
        self.cursor = Some(name.into());
    }

    /// Click with modifiers (cmd toggles, shift extends).
    pub fn click(&mut self, name: &str, cmd: bool, shift: bool, order: &[&str]) {
        if shift {
            self.extend_to(name, order);
        } else if cmd {
            self.toggle(name);
        } else {
            self.select_only(name);
        }
    }

    /// Arrow keys. Returns the new cursor index in `order`.
    pub fn move_cursor(&mut self, delta: isize, extend: bool, order: &[&str]) -> Option<usize> {
        if order.is_empty() {
            return None;
        }
        let cur = self.cursor.as_deref().and_then(|c| order.iter().position(|n| *n == c));
        let last = order.len() as isize - 1;
        // With no cursor, stepping starts just outside the list: ↓ lands on the first item,
        // ↑ on the last, and Home/End (huge steps) clamp to the right end.
        let start = cur.map(|i| i as isize).unwrap_or(if delta >= 0 { -1 } else { last + 1 });
        let next = start.saturating_add(delta).clamp(0, last) as usize;
        let name = order[next];
        if extend {
            self.extend_to(name, order);
        } else {
            self.select_only(name);
        }
        Some(next)
    }

    pub fn select_all(&mut self, order: &[&str]) {
        self.select_many(order.iter().copied());
    }

    /// Drops names that no longer exist.
    pub fn retain(&mut self, exists: impl Fn(&str) -> bool) {
        self.selected.retain(|n| exists(n));
        if self.anchor.as_deref().is_some_and(|a| !exists(a)) {
            self.anchor = None;
        }
        if self.cursor.as_deref().is_some_and(|c| !exists(c)) {
            self.cursor = None;
        }
    }

    /// Renames a selected item in place (after a rename operation).
    pub fn rename(&mut self, from: &str, to: &str) {
        if self.selected.remove(from) {
            self.selected.insert(to.into());
        }
        if self.anchor.as_deref() == Some(from) {
            self.anchor = Some(to.into());
        }
        if self.cursor.as_deref() == Some(from) {
            self.cursor = Some(to.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: &[&str] = &["a", "b", "c", "d", "e"];

    #[test]
    fn click_toggle_extend() {
        let mut s = Selection::default();
        s.click("b", false, false, ORDER);
        s.click("d", false, true, ORDER);
        assert_eq!(s.len(), 3);
        assert!(s.is_selected("c"));
        s.click("c", true, false, ORDER);
        assert!(!s.is_selected("c"));
        assert_eq!(s.len(), 2);
        // Shift-click after cmd-click extends from the new anchor (c).
        s.click("e", false, true, ORDER);
        assert_eq!(s.len(), 3);
        assert!(s.is_selected("c") && s.is_selected("d") && s.is_selected("e"));
    }

    #[test]
    fn arrows() {
        let mut s = Selection::default();
        assert_eq!(s.move_cursor(1, false, ORDER), Some(0));
        assert_eq!(s.move_cursor(1, false, ORDER), Some(1));
        assert_eq!(s.move_cursor(1, true, ORDER), Some(2));
        assert_eq!(s.len(), 2);
        assert_eq!(s.move_cursor(10, false, ORDER), Some(4));
        assert_eq!(s.len(), 1);
        assert_eq!(s.move_cursor(-10, false, ORDER), Some(0));
    }

    #[test]
    fn home_end_without_cursor() {
        let mut s = Selection::default();
        assert_eq!(s.move_cursor(isize::MIN / 2, false, ORDER), Some(0), "Home → first");
        let mut s = Selection::default();
        assert_eq!(s.move_cursor(isize::MAX / 2, false, ORDER), Some(4), "End → last");
        let mut s = Selection::default();
        assert_eq!(s.move_cursor(-1, false, ORDER), Some(4), "↑ with nothing selected → last");
    }

    #[test]
    fn retain_and_rename() {
        let mut s = Selection::default();
        s.select_all(ORDER);
        s.retain(|n| n != "c");
        assert_eq!(s.len(), 4);
        s.rename("a", "z");
        assert!(s.is_selected("z") && !s.is_selected("a"));
    }
}
