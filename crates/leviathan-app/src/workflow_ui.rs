use eframe::egui;
use leviathan_core::{CvFrame, LaunchTarget, SongStatus};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum Deck {
    Grid,
    #[default]
    Voice,
    Mixer,
    Routing,
    Samples,
    Scene,
    Song,
    Performance,
    Output,
}

impl Deck {
    const SHORTCUTS: [(Self, egui::Key, &str); 7] = [
        (Self::Grid, egui::Key::F1, "Grid"),
        (Self::Voice, egui::Key::F2, "Voice / Trig"),
        (Self::Mixer, egui::Key::F3, "Mixer"),
        (Self::Routing, egui::Key::F4, "Routing"),
        (Self::Samples, egui::Key::F5, "Samples"),
        (Self::Scene, egui::Key::F6, "Scene"),
        (Self::Song, egui::Key::F7, "Song"),
    ];

    pub fn read_shortcuts(&mut self, ctx: &egui::Context) {
        if !crate::tracker_focus::owns_keyboard(ctx) {
            return;
        }
        for (deck, key, _) in Self::SHORTCUTS {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key)) {
                self.select(ctx, deck);
            }
        }
    }

    pub fn draw_tabs(&mut self, ui: &mut egui::Ui) {
        for (index, (deck, _, name)) in Self::SHORTCUTS.into_iter().enumerate() {
            if ui
                .selectable_label(*self == deck, name)
                .on_hover_text(format!("F{}", index + 1))
                .clicked()
            {
                self.select(ui.ctx(), deck);
            }
        }
    }
}

pub enum TransportShortcut {
    Toggle,
    FromCursor,
}

impl TransportShortcut {
    pub fn read(ctx: &egui::Context) -> Option<Self> {
        let mut shortcut = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key: egui::Key::Space,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if *modifiers == egui::Modifiers::NONE || *modifiers == egui::Modifiers::SHIFT {
                    if !repeat {
                        shortcut = Some(if modifiers.shift {
                            Self::FromCursor
                        } else {
                            Self::Toggle
                        });
                    }
                    false
                } else {
                    true
                }
            });
        });
        shortcut
    }
}

pub fn transport_status(
    ui: &mut egui::Ui,
    editing: usize,
    song: SongStatus,
    playing: bool,
    position: (f64, usize),
) {
    let (beat, row) = position;
    ui.monospace(format!("Edit {editing:02X}"));
    let state = if playing { "▶" } else { "Paused" };
    ui.monospace(format!("{state} {:02X}/{row:02X}", song.pattern))
        .on_hover_text("Transport pattern / row");
    ui.monospace(format!("Beat {beat:.2}"));
    if let Some(entry) = song.chain_entry {
        ui.monospace(format!("Chain {:02} · pass {}", entry + 1, song.chain_pass));
        if song.auto_fill {
            ui.strong("Auto FILL");
        }
    }
    if let Some(target) = song.queued {
        let label = match target {
            LaunchTarget::Pattern(index) => format!("Queued {index:02X}"),
            LaunchTarget::Chain => "Queued chain".to_owned(),
        };
        ui.strong(label);
    }
}

pub fn bytebus_status(ui: &mut egui::Ui, cv: &CvFrame, routed_byte: Option<u8>) {
    let word = cv.bytebus_v[..8]
        .iter()
        .enumerate()
        .fold(0u8, |word, (bit, voltage)| {
            word | (u8::from(*voltage > 5.0) << bit)
        });
    ui.monospace(format!("BUS {word:02X}"))
        .on_hover_text("Tracker ByteBus word before routing");
    for (bit, voltage) in cv.bytebus_v.iter().enumerate() {
        let label = if bit == 8 {
            "CLK".to_owned()
        } else {
            bit.to_string()
        };
        ui.label(if *voltage > 5.0 {
            egui::RichText::new(label)
                .monospace()
                .strong()
                .color(ui.visuals().selection.stroke.color)
        } else {
            egui::RichText::new(label).monospace().weak()
        });
    }
    if let Some(routed) = routed_byte {
        ui.monospace(format!("Held {routed:02X}"))
            .on_hover_text("Word held by the clocked register after lookup");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Workspace {
    Tracker,
    Studio,
    Mixer,
    Visuals,
    Song,
    Performance,
    Output,
}

impl Deck {
    // Derive the highlight from the actual editor. Keys, the feedback
    // thumbnail and the detached patch window can all change it directly.
    fn workspace(self, lane_patch: bool) -> Workspace {
        match self {
            Self::Grid => Workspace::Tracker,
            Self::Voice if !lane_patch => Workspace::Tracker,
            Self::Voice | Self::Routing | Self::Samples => Workspace::Studio,
            Self::Mixer => Workspace::Mixer,
            Self::Scene => Workspace::Visuals,
            Self::Song => Workspace::Song,
            Self::Performance => Workspace::Performance,
            Self::Output => Workspace::Output,
        }
    }

    fn select(&mut self, ctx: &egui::Context, deck: Self) {
        *self = deck;
        crate::editing_history::set_scope(
            ctx,
            if deck == Self::Song {
                crate::editing_history::Scope::Song
            } else {
                crate::editing_history::Scope::Pattern
            },
        );
    }

    pub fn desktop_tabs(&mut self, ui: &mut egui::Ui, lane_patch: &mut bool) {
        use Workspace::*;
        let current = self.workspace(*lane_patch);
        for (space, name, deck, tip) in [
            (
                Tracker,
                "Tracker",
                Self::Voice,
                "Enter notes and edit individual steps · F1 grid · F2 voice",
            ),
            (
                Studio,
                "Studio",
                Self::Voice,
                "Choose a lane instrument, route signals or load samples",
            ),
            (
                Mixer,
                "Mixer",
                Self::Mixer,
                "Levels, pan, sends and effects · F3",
            ),
            (
                Visuals,
                "Visuals",
                Self::Scene,
                "Scene, shaders, video patching and projection · F6",
            ),
            (
                Song,
                "Song",
                Self::Song,
                "Arrange patterns, repeats and visual cues · F7",
            ),
            (
                Performance,
                "Performance",
                Self::Performance,
                "Morph snapshots, connect ByteBus and project live",
            ),
            (
                Output,
                "Output",
                Self::Output,
                "Master and export audio, video or a Heavy score",
            ),
        ] {
            let active = current == space;
            let title = if active {
                egui::RichText::new(name)
                    .strong()
                    .color(crate::ui_style::ACCENT_CYAN)
            } else {
                egui::RichText::new(name)
            };
            if ui
                .selectable_label(active, title)
                .on_hover_text(tip)
                .clicked()
                && !active
            {
                if deck == Self::Voice {
                    *lane_patch = space == Studio;
                }
                self.select(ui.ctx(), deck);
            }
        }
        ui.separator();
        match self.workspace(*lane_patch) {
            Tracker => {
                for (deck, label) in [(Self::Grid, "Grid"), (Self::Voice, "Step editor")] {
                    if ui.selectable_label(*self == deck, label).clicked() {
                        *lane_patch = false;
                        self.select(ui.ctx(), deck);
                    }
                }
            }
            Studio => {
                for (deck, label, hint) in [
                    (
                        Self::Voice,
                        "Lane sound",
                        "Edit the instrument for the whole lane",
                    ),
                    (Self::Routing, "Routing", "Signal routing and ByteBus · F4"),
                    (
                        Self::Samples,
                        "Samples",
                        "Load, record and edit samples · F5",
                    ),
                ] {
                    if ui
                        .selectable_label(*self == deck, label)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        *lane_patch = true;
                        self.select(ui.ctx(), deck);
                    }
                }
            }
            _ => {}
        }
    }
}
