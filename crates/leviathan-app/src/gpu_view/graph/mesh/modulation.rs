//! Compile the routing once. The input values already travel with each visual
//! tick, including the held byte, tracker overlays and live morph snapshots.
use super::*;
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Source {
    Lane(u16),
    Prism(u8),
    Level,
    Low,
    Mid,
    High,
    Onset,
}
impl Source {
    const AUDIO: [Self; 5] = [Self::Level, Self::Low, Self::Mid, Self::High, Self::Onset];
    fn label(self) -> &'static str {
        match self {
            Self::Lane(id) => VISUAL_PARAMETERS
                .iter()
                .find(|p| p.id == id)
                .map_or("Unknown lane", |p| p.label),
            Self::Prism(i) => [
                "Harp D · red",
                "Harp E · orange",
                "Harp F · yellow",
                "Harp G · green",
                "Harp A · blue",
                "Harp B · indigo",
                "Harp C · violet",
            ]
            .get(i as usize)
            .copied()
            .unwrap_or("Unknown string"),
            Self::Level => "Audio level",
            Self::Low => "Low band",
            Self::Mid => "Mid band",
            Self::High => "High band",
            Self::Onset => "Onset",
        }
    }
    fn signal(self) -> &'static str {
        match self {
            Self::Lane(1) => "u.zoom",
            Self::Lane(2) => "u.roll / 3.14159265",
            Self::Lane(3) => "u.feedback / 0.98",
            Self::Lane(4) => "u.gates.x",
            Self::Lane(5) => "u.gates.y",
            Self::Lane(6) => "u.gates.z",
            Self::Lane(7) => "u.gates.w",
            Self::Lane(8) => "u.pitches.x / 5.0",
            Self::Lane(9) => "u.pitches.y / 5.0",
            Self::Lane(10) => "f32(u.mask & 255u) / 255.0",
            Self::Lane(_) => unreachable!("validated visual parameter"),
            Self::Prism(i) => [
                "audio.prism[0].x",
                "audio.prism[1].x",
                "audio.prism[2].x",
                "audio.prism[3].x",
                "audio.prism[4].x",
                "audio.prism[5].x",
                "audio.prism[6].x",
            ][i as usize],
            Self::Level => "audio.reactive * audio.level",
            Self::Low => "audio.reactive * audio.low",
            Self::Mid => "audio.reactive * audio.mid",
            Self::High => "audio.reactive * audio.high",
            Self::Onset => "audio.reactive * audio.onset",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Target {
    Off,
    Twist,
    Bend,
    Taper,
    Stretch,
    Yaw,
    Tilt,
    Size,
    Light,
    Power,
    TextureMix,
    Tiles,
    Spin,
    History,
}
impl Target {
    const ALL: [Self; 14] = [
        Self::Off,
        Self::Twist,
        Self::Bend,
        Self::Taper,
        Self::Stretch,
        Self::Yaw,
        Self::Tilt,
        Self::Size,
        Self::Light,
        Self::Power,
        Self::TextureMix,
        Self::Tiles,
        Self::Spin,
        Self::History,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Route {
    target: Target,
    source: Source,
    depth: i16,
}
impl Default for Route {
    fn default() -> Self {
        Self {
            target: Target::Off,
            source: Source::Lane(6),
            depth: 50,
        }
    }
}
pub(super) type Routes = [Route; 4];

// The modeling viewport owns a private uniform buffer. Camera gestures
// use the same projection as a performance without changing its controls.
pub(super) fn preview_routes() -> Routes {
    [
        Route {
            target: Target::Yaw,
            source: Source::Lane(8),
            depth: 100,
        },
        Route {
            target: Target::Tilt,
            source: Source::Lane(9),
            depth: 100,
        },
        Route {
            target: Target::Size,
            source: Source::Lane(4),
            depth: 100,
        },
        Route::default(),
    ]
}
pub(super) fn defaults(routes: &Routes) -> bool {
    *routes == Routes::default()
}
pub(super) fn validate(routes: &Routes) -> Result<(), String> {
    for route in routes {
        if matches!(route.source, Source::Prism(7..)) {
            return Err("Unknown Prism Harp string".into());
        }
        if let Source::Lane(id) = route.source {
            if !(1..=10).contains(&id) {
                return Err("Unknown mesh control lane".into());
            }
        }
        if !(-100..=100).contains(&route.depth) {
            return Err("Mesh modulation depth outside ±100%".into());
        }
    }
    Ok(())
}

fn edit_row(ui: &mut egui::Ui, i: usize, r: &mut Route, lock: Option<&mut u16>) {
    ui.label(format!("{}", i + 1));
    egui::ComboBox::from_id_salt("target")
        .width(85.)
        .selected_text(format!("{:?}", r.target))
        .show_ui(ui, |ui| {
            for t in Target::ALL {
                ui.selectable_value(&mut r.target, t, format!("{t:?}"));
            }
        });
    if r.target == Target::Off {
        return;
    }
    ui.label("from");
    egui::ComboBox::from_id_salt("source")
        .width(142.)
        .selected_text(r.source.label())
        .show_ui(ui, |ui| {
            for p in VISUAL_PARAMETERS {
                ui.selectable_value(&mut r.source, Source::Lane(p.id), p.label);
            }
            ui.separator();
            for i in 0..7 {
                let source = Source::Prism(i);
                ui.selectable_value(&mut r.source, source, source.label());
            }
            ui.separator();
            for s in Source::AUDIO {
                ui.selectable_value(&mut r.source, s, s.label());
            }
        });
    ui.add(
        egui::DragValue::new(&mut r.depth)
            .range(-100..=100)
            .suffix("%"),
    )
    .on_hover_text("Signed depth. Negative values reverse the movement.");
    if let (Source::Lane(id), Some(selected)) = (r.source, lock) {
        if ui
            .button("Use lane")
            .on_hover_text("Select this input in the row lock and Morph A/B controls below")
            .clicked()
        {
            *selected = id;
        }
    }
}
pub(super) fn edit(ui: &mut egui::Ui, routes: &mut Routes, mut lock: Option<&mut u16>) {
    let active = routes.iter().filter(|r| r.target != Target::Off).count();
    egui::CollapsingHeader::new(format!("Mesh modulation · {active}/4"))
        .id_salt("mesh modulation")
        .default_open(active > 0)
        .show(ui, |ui| {
            for (i, r) in routes.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| edit_row(ui, i, r, lock.as_deref_mut()));
                });
            }
            ui.small("Apply once, then play the lanes with locks or Morph A/B.");
            ui.small("Audio inputs follow the reactive switch.");
        });
}

// Generate only expressions from the closed enums and validated integers.
// An inactive target becomes a constant, so disabled geometry work folds out.
pub(super) fn shader(routes: &Routes) -> String {
    use std::fmt::Write;
    let mut code = String::new();
    for t in Target::ALL.into_iter().skip(1) {
        write!(code, "fn drive_{t:?}() -> f32 {{ return clamp(0.0").unwrap();
        for r in routes.iter().filter(|r| r.target == t && r.depth != 0) {
            write!(
                code,
                " + ({}.0 / 100.0) * clamp({}, -1.0, 1.0)",
                r.depth,
                r.source.signal()
            )
            .unwrap();
        }
        code.push_str(", -1.0, 1.0); }\n");
    }
    code
}

#[test]
fn prism_sources_compile_only_valid_string_indices() {
    let mut routes = Routes::default();
    routes[0] = Route {
        source: Source::Prism(6),
        target: Target::Twist,
        depth: 75,
    };
    validate(&routes).unwrap();
    assert!(shader(&routes).contains("audio.prism[6].x"));
    routes[0].source = Source::Prism(7);
    assert!(validate(&routes).is_err());
}
