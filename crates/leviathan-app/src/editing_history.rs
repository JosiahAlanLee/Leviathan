// SPDX-License-Identifier: BSD-3-Clause
//! Bounded configuration history and explicit keyboard undo ownership.
//! Samples and running DSP state never enter these histories.

use std::collections::VecDeque;

use eframe::egui;

pub const HISTORY_LIMIT: usize = 64;

struct Change<T> {
    before: T,
    after: T,
    label: String,
}

pub struct History<T> {
    undo: VecDeque<Change<T>>,
    redo: Vec<Change<T>>,
    gesture: Option<Change<T>>,
    text_focus: Option<egui::Id>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { undo: VecDeque::new(), redo: Vec::new(), gesture: None, text_focus: None }
    }
}

impl<T: Clone + PartialEq> History<T> {
    /// Calls during one pointer gesture or focused numeric edit share their
    /// initial snapshot. Discrete edits finish immediately.
    pub fn observe(&mut self, before: &T, after: &T, label: String, editing: bool) {
        if before != after {
            if let Some(gesture) = &mut self.gesture {
                gesture.after = after.clone();
            } else {
                self.gesture = Some(Change {
                    before: before.clone(), after: after.clone(), label,
                });
            }
        }
        if !editing {
            self.finish();
        }
    }

    pub fn finish(&mut self) {
        if let Some(change) = self.gesture.take().filter(|change| change.before != change.after) {
            self.redo.clear();
            if self.undo.len() == HISTORY_LIMIT {
                self.undo.pop_front();
            }
            self.undo.push_back(change);
        }
    }

    /// A hidden panel or canceled contact must not join the next gesture.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        let focus_changed = self.text_focus.is_some() && self.text_focus != text_focus(ctx);
        if focus_changed || ctx.input(|i| i.pointer.any_pressed() || !i.focused) {
            self.finish();
        }
    }

    pub fn end_frame(&mut self, ctx: &egui::Context) {
        if !gesture_active(ctx) {
            self.finish();
        }
        self.text_focus = text_focus(ctx);
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.gesture.as_ref().filter(|change| change.before != change.after)
            .or_else(|| self.undo.back()).map(|change| change.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        if self.gesture.as_ref().is_some_and(|change| change.before != change.after) {
            None
        } else {
            self.redo.last().map(|change| change.label.as_str())
        }
    }

    pub fn undo(&mut self, current: &mut T) -> Option<String> {
        self.finish();
        let change = self.undo.pop_back()?;
        *current = change.before.clone();
        let label = change.label.clone();
        self.redo.push(change);
        Some(label)
    }

    pub fn redo(&mut self, current: &mut T) -> Option<String> {
        self.finish();
        let change = self.redo.pop()?;
        *current = change.after.clone();
        let label = change.label.clone();
        self.undo.push_back(change);
        Some(label)
    }

    pub fn change_for(&self, action: Action) -> Option<(&T, &T)> {
        let change = match action {
            Action::Undo => self.undo.back(),
            Action::Redo => self.redo.last(),
        }?;
        Some((&change.before, &change.after))
    }
}

fn text_focus(ctx: &egui::Context) -> Option<egui::Id> {
    if crate::tracker_focus::owns_keyboard(ctx) { None } else { ctx.memory(|m| m.focused()) }
}

pub fn gesture_active(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.any_down()) || text_focus(ctx).is_some()
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Pattern,
    Patch,
    Song,
}

fn scope_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new(("editing_history_scope", ctx.viewport_id()))
}

pub fn scope(ctx: &egui::Context) -> Scope {
    let key = scope_id(ctx);
    ctx.data(|data| data.get_temp(key)).unwrap_or_default()
}

pub fn set_scope(ctx: &egui::Context, scope: Scope) {
    let key = scope_id(ctx);
    ctx.data_mut(|data| data.insert_temp(key, scope));
}

/// Scope changes do not take keyboard focus from text fields or menus.
pub fn mark_interaction(ui: &egui::Ui, scope: Scope) {
    if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect()) {
        set_scope(ui.ctx(), scope);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Undo, Redo }

impl Action {
    /// The caller also checks its menus/dialogs and whether its editor is visible.
    /// Leave TextEdit's own undo alone. Consume held-key repeats without
    /// stepping history again or letting them reach another editor.
    pub fn read(ctx: &egui::Context) -> Option<Self> {
        if !crate::tracker_focus::owns_keyboard(ctx)
            || ctx.memory(|memory| memory.any_popup_open())
            || !ctx.input(|input| input.focused)
        {
            return None;
        }
        let mut action = None;
        ctx.input_mut(|input| input.events.retain(|event| {
            let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event else {
                return true;
            };
            if !(modifiers.command || modifiers.ctrl) || modifiers.alt {
                return true;
            }
            let next = match key {
                egui::Key::Z if modifiers.shift => Some(Self::Redo),
                egui::Key::Z => Some(Self::Undo),
                egui::Key::Y if !modifiers.shift => Some(Self::Redo),
                _ => None,
            };
            if let Some(next) = next {
                if !repeat { action = Some(next); }
                false
            } else {
                true
            }
        }));
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_gesture_restores_both_endpoints_and_redo_branch_is_bounded() {
        let mut history = History::default();
        let mut value = 0;
        for next in 1..=20 {
            history.observe(&value, &next, "Move module".into(), true);
            value = next;
        }
        history.finish();
        assert_eq!(history.undo.len(), 1);
        assert_eq!(history.undo(&mut value).as_deref(), Some("Move module"));
        assert_eq!(value, 0);
        assert!(history.redo(&mut value).is_some());
        assert_eq!(value, 20);
        for next in 21..=100 {
            history.observe(&value, &next, "Edit".into(), false);
            value = next;
        }
        assert_eq!(history.undo.len(), HISTORY_LIMIT);
        history.undo(&mut value);
        history.observe(&value, &200, "New branch".into(), false);
        assert!(history.redo_label().is_none());
    }

    #[test]
    fn returning_to_gesture_origin_is_not_an_edit() {
        let mut history = History::default();
        let mut value = 1;
        history.observe(&0, &1, "First".into(), false);
        history.undo(&mut value);
        history.observe(&0, &2, "Drag".into(), true);
        history.observe(&2, &0, "Drag".into(), false);
        assert!(history.undo_label().is_none());
        assert_eq!(history.redo_label(), Some("First"));
    }
}
