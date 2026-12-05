//! Keep tracker navigation out of egui's widget-focus traversal.
//!
//! egui handles Tab/arrows before App::update. Route them around begin_pass
//! only while the root tracker owns the keyboard, then deliver them once to
//! the ordinary tracker handler. Text fields, menus and other viewports keep
//! egui's normal focus behavior, including immediately after a grid click.

use eframe::egui;

fn tracker_id() -> egui::Id {
    egui::Id::new("tracker_keyboard_focus")
}

pub fn owns_keyboard(ctx: &egui::Context) -> bool {
    let root = ctx.viewport_id() == egui::ViewportId::ROOT;
    ctx.memory(|memory| {
        memory.focused().is_none() || (root && memory.has_focus(tracker_id()))
    })
}

pub fn register(ui: &mut egui::Ui) {
    ui.interact(
        ui.max_rect(),
        tracker_id(),
        egui::Sense::focusable_noninteractive(),
    );
}

pub fn acquire(ctx: &egui::Context) {
    crate::editing_history::set_scope(ctx, crate::editing_history::Scope::Pattern);
    ctx.memory_mut(|memory| {
        if !memory.has_focus(tracker_id()) {
            memory.request_focus(tracker_id());
        }
    });
}

#[derive(Default)]
pub struct TrackerFocus {
    pending: Vec<egui::Event>,
}

impl TrackerFocus {
    pub fn route_navigation(
        &mut self,
        ctx: &egui::Context,
        input: &mut egui::RawInput,
        blocked: bool,
    ) {
        if input.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        self.pending.clear();
        if blocked || !input.focused || !owns_keyboard(ctx) {
            return;
        }
        input.events.retain(|event| {
            if matches!(event, egui::Event::Key {
                key: egui::Key::Tab | egui::Key::ArrowUp | egui::Key::ArrowDown
                    | egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::Escape,
                ..
            }) {
                self.pending.push(event.clone());
                false
            } else {
                true
            }
        });
    }

    pub fn deliver_navigation(&mut self, ctx: &egui::Context) {
        if self.pending.is_empty() || ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        ctx.input_mut(|input| {
            for mut event in self.pending.drain(..) {
                if let egui::Event::Key { key, pressed, repeat, .. } = &mut event {
                    if *pressed {
                        *repeat |= !input.keys_down.insert(*key);
                    } else {
                        input.keys_down.remove(key);
                    }
                }
                input.events.push(event);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn other_viewports_unfocused_windows_and_blocked_editors_keep_native_input() {
        let ctx = egui::Context::default();
        for (viewport_id, focused, blocked) in [
            (egui::ViewportId::from_hash_of("patch-window"), true, false),
            (egui::ViewportId::ROOT, false, false),
            (egui::ViewportId::ROOT, true, true),
        ] {
            let mut routing = TrackerFocus::default();
            let mut input = egui::RawInput {
                viewport_id,
                focused,
                events: vec![tab()],
                ..Default::default()
            };
            routing.route_navigation(&ctx, &mut input, blocked);
            assert_eq!(input.events, vec![tab()]);
            assert!(routing.pending.is_empty());
        }
    }
}
