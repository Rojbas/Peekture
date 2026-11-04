//! Picking several items of a list with the mouse, as file browsers do: a
//! click picks one, Ctrl+click adds or removes one, Shift+click picks the
//! run from the last plain or Ctrl click (Ctrl+Shift adds the run).

/// The picked items, in the order they were picked, and the anchor that
/// Shift+click counts from.
#[derive(Clone, Debug)]
pub struct MultiSelect<T> {
    items: Vec<T>,
    anchor: Option<T>,
}

impl<T> Default for MultiSelect<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            anchor: None,
        }
    }
}

impl<T: Clone + PartialEq> MultiSelect<T> {
    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn contains(&self, t: &T) -> bool {
        self.items.contains(t)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.anchor = None;
    }

    pub fn select_only(&mut self, t: T) {
        self.items = vec![t.clone()];
        self.anchor = Some(t);
    }

    /// Adds `t` (if missing) without moving the anchor.
    pub fn add(&mut self, t: T) {
        if !self.items.contains(&t) {
            self.items.push(t);
        }
    }

    /// Everything in `order` (Ctrl+A).
    pub fn select_all(&mut self, order: &[T]) {
        self.items = order.to_vec();
        if self.anchor.as_ref().is_none_or(|a| !order.contains(a)) {
            self.anchor = order.first().cloned();
        }
    }

    /// A click on `t`; `order` is the list as shown, for Shift's runs.
    pub fn click(&mut self, t: T, order: &[T], ctrl: bool, shift: bool) {
        let run = || {
            let at = order.iter().position(|x| *x == t)?;
            let from = order.iter().position(|x| Some(x) == self.anchor.as_ref())?;
            order.get(from.min(at)..=from.max(at)).map(<[T]>::to_vec)
        };
        match (shift, run()) {
            (true, Some(run)) if ctrl => {
                for x in run {
                    if !self.items.contains(&x) {
                        self.items.push(x);
                    }
                }
            }
            (true, Some(run)) => self.items = run,
            // No anchor to count from: a plain click.
            _ if ctrl => {
                if let Some(i) = self.items.iter().position(|x| *x == t) {
                    self.items.remove(i);
                } else {
                    self.items.push(t.clone());
                }
                self.anchor = Some(t);
            }
            _ => self.select_only(t),
        }
    }

    /// What a right-click on `t` acts on: the whole selection when `t` is
    /// part of it, otherwise `t` alone, which then becomes the selection.
    pub fn context(&mut self, t: &T) -> Vec<T> {
        if !self.contains(t) {
            self.select_only(t.clone());
        }
        self.items.clone()
    }

    /// Forget items that are gone (deleted, closed).
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.items.retain(&mut keep);
        if self.anchor.as_ref().is_some_and(|a| !keep(a)) {
            self.anchor = None;
        }
    }
}

/// The modifier keys held for this frame's click: those of the button
/// release when there is one (they travel with it), the current ones
/// otherwise.
pub fn click_modifiers(ctx: &egui::Context) -> egui::Modifiers {
    ctx.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::PointerButton {
                    pressed: false,
                    modifiers,
                    ..
                } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(i.modifiers)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: [char; 6] = ['a', 'b', 'c', 'd', 'e', 'f'];

    fn pick(clicks: &[(char, bool, bool)]) -> Vec<char> {
        let mut s = MultiSelect::default();
        for (t, ctrl, shift) in clicks {
            s.click(*t, &ORDER, *ctrl, *shift);
        }
        s.items().to_vec()
    }

    #[test]
    fn clicks_pick_as_a_file_browser_does() {
        // A click picks one; another click picks another instead.
        assert_eq!(pick(&[('b', false, false)]), ['b']);
        assert_eq!(pick(&[('b', false, false), ('d', false, false)]), ['d']);
        // Ctrl adds and removes.
        assert_eq!(pick(&[('b', false, false), ('d', true, false)]), ['b', 'd']);
        assert_eq!(
            pick(&[('b', false, false), ('d', true, false), ('b', true, false)]),
            ['d']
        );
        // Shift picks the run from the anchor, either way round.
        assert_eq!(
            pick(&[('b', false, false), ('e', false, true)]),
            ['b', 'c', 'd', 'e']
        );
        assert_eq!(
            pick(&[('e', false, false), ('c', false, true)]),
            ['c', 'd', 'e']
        );
        // A second Shift+click counts from the same anchor.
        assert_eq!(
            pick(&[('c', false, false), ('f', false, true), ('a', false, true)]),
            ['a', 'b', 'c']
        );
        // Ctrl+Shift adds the run to what is picked.
        assert_eq!(
            pick(&[('a', false, false), ('d', true, false), ('f', true, true)]),
            ['a', 'd', 'e', 'f']
        );
        // Shift without an anchor is a plain click.
        assert_eq!(pick(&[('c', false, true)]), ['c']);
    }

    #[test]
    fn right_clicks_act_on_the_selection_they_hit() {
        let mut s = MultiSelect::default();
        s.click('a', &ORDER, false, false);
        s.click('c', &ORDER, true, false);
        assert_eq!(s.context(&'c'), ['a', 'c']);
        assert_eq!(s.context(&'e'), ['e']);
        assert_eq!(s.items(), ['e']);
    }

    #[test]
    fn gone_items_leave_the_selection() {
        let mut s = MultiSelect::default();
        s.select_all(&ORDER);
        assert_eq!(s.len(), 6);
        s.retain(|c| *c != 'a' && *c != 'd');
        assert_eq!(s.items(), ['b', 'c', 'e', 'f']);
        // The anchor ('a') went too: Shift+click starts afresh.
        s.click('c', &ORDER, false, true);
        assert_eq!(s.items(), ['c']);
        s.clear();
        assert!(s.is_empty());
    }
}
