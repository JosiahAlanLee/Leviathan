//! Reduce the existing 32×18 output probe into one recordable ByteBus word.
use super::{LumaGrid, LUMA_GRID_H as H, LUMA_GRID_W as W};
use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Wedges,
    Brightness,
    Coverage,
    CentreX,
    CentreY,
    Motion,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Source {
    pub fn region(self) -> Option<usize> {
        match self {
            Self::TopLeft => Some(0),
            Self::TopRight => Some(1),
            Self::BottomLeft => Some(2),
            Self::BottomRight => Some(3),
            _ => None,
        }
    }
}

const SOURCES: [(Source, &str); 10] = {
    use Source::*;
    [
        (Wedges, "Wedge bits"),
        (Brightness, "Mean brightness"),
        (Coverage, "Lit area"),
        (CentreX, "Centroid X"),
        (CentreY, "Centroid Y"),
        (Motion, "Centroid motion"),
        (TopLeft, "Upper left"),
        (TopRight, "Upper right"),
        (BottomLeft, "Lower left"),
        (BottomRight, "Lower right"),
    ]
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mapping {
    pub source: Source,
    pub morph: u8,
    pub boost: u8,
    pub invert: bool,
}
impl Mapping {
    pub fn empty(&self) -> bool {
        *self == Self::default()
    }
    pub fn valid(self) -> bool {
        self.morph <= 100 && self.boost <= 15
    }
    pub fn blend(self, base: f32, word: Option<u8>) -> f32 {
        if self.morph == 0 {
            return base;
        }
        let Some(word) = word else { return base };
        let depth = f32::from(self.morph.min(100)) * 0.01;
        base + (f32::from(word) / 255. - base) * depth
    }
    pub fn draw(&mut self, ui: &mut egui::Ui, held: Option<u8>) {
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_label("Return source")
                .selected_text(SOURCES.iter().find(|(k, _)| *k == self.source).unwrap().1)
                .show_ui(ui, |ui| {
                    for (k, name) in SOURCES {
                        ui.selectable_value(&mut self.source, k, name);
                    }
                });
            if self.source != Source::Wedges {
                let mut gain = self.boost + 1;
                ui.add(
                    egui::DragValue::new(&mut gain)
                        .range(1..=16)
                        .prefix("Gain ×"),
                );
                self.boost = gain - 1;
                ui.checkbox(&mut self.invert, "Invert");
            }
            ui.add(
                egui::DragValue::new(&mut self.morph)
                    .range(0..=100)
                    .prefix("To Morph A/B ")
                    .suffix("%"),
            );
        });
        if self.source != Source::Wedges {
            ui.small("Measures the final picture at each return pulse. Lit area counts cells at 25% brightness or higher. Quadrants split at the probe centre.");
        }
        if self.morph > 0 {
            ui.small("Mixes the held byte into performance morph. Record the return to replay this modulation in export.");
        }
        ui.add(
            egui::ProgressBar::new(f32::from(held.unwrap_or_default()) / 255.)
                .desired_width(230.)
                .text(held.map_or("Waiting for return".into(), |n| {
                    format!("SHADER RET   {n} / 255")
                })),
        );
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measures {
    mean: f32,
    lit: f32,
    centre: Option<[f32; 2]>,
    regions: [f32; 4],
}
impl Measures {
    pub fn read(grid: &LumaGrid, split: [f32; 2]) -> Self {
        let mut out = Self::default();
        let mut sum = 0.;
        let mut xy = [0.; 2];
        let mut counts = [0u32; 4];
        for (i, &v) in grid.iter().enumerate() {
            let v = if v.is_finite() { v.clamp(0., 1.) } else { 0. };
            let x = ((i % W) as f32 + 0.5) / W as f32;
            let y = ((i / W) as f32 + 0.5) / H as f32;
            sum += v;
            if v >= 0.25 {
                out.lit += 1.;
            }
            xy[0] += v * x;
            xy[1] += v * y;
            let region = usize::from(x >= split[0]) + 2 * usize::from(y >= split[1]);
            counts[region] += 1;
            out.regions[region] += v;
        }
        out.mean = sum / (W * H) as f32;
        out.lit /= (W * H) as f32;
        if sum > 1e-6 {
            out.centre = Some([xy[0] / sum, xy[1] / sum]);
        }
        for (v, n) in out.regions.iter_mut().zip(counts) {
            *v /= n.max(1) as f32;
        }
        out
    }
    pub fn word(self, map: Mapping, last: &mut Option<[f32; 2]>) -> Option<u8> {
        use Source::*;
        let value = match map.source {
            Wedges => return None,
            Brightness => self.mean,
            Coverage => self.lit,
            CentreX => self.centre.map_or(0.5, |p| p[0]),
            CentreY => self.centre.map_or(0.5, |p| p[1]),
            Motion => self.centre.zip(*last).map_or(0., |(a, b)| {
                let dx = a[0] - b[0];
                let dy = a[1] - b[1];
                ((dx * dx + dy * dy) * 0.5).sqrt()
            }),
            TopLeft => self.regions[0],
            TopRight => self.regions[1],
            BottomLeft => self.regions[2],
            BottomRight => self.regions[3],
        };
        *last = self.centre;
        let n = (value * (1. + f32::from(map.boost)) * 255.)
            .round()
            .clamp(0., 255.) as u8;
        Some(if map.invert { 255 - n } else { n })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half_frame_and_dark_motion() {
        use Source::*;
        let map = |source| Mapping {
            source,
            ..Default::default()
        };
        let half = Measures::read(
            &std::array::from_fn(|i| if i % W < W / 2 { 1. } else { 0. }),
            [0.5; 2],
        );
        let mut last = None;
        for (src, val) in [
            (Brightness, 128),
            (Coverage, 128),
            (CentreX, 64),
            (CentreY, 128),
            (TopLeft, 255),
            (BottomRight, 0),
        ] {
            assert_eq!(half.word(map(src), &mut last), Some(val));
        }
        let dark = Measures::default();
        assert_eq!(dark.word(map(Motion), &mut last), Some(0));
        assert_eq!(half.word(map(Motion), &mut last), Some(0));
        let white = Measures::read(&[1.; W * H], [0.5; 2]);
        assert_eq!(white.word(map(Motion), &mut last), Some(45));
        assert_eq!(
            half.word(
                Mapping {
                    invert: true,
                    boost: 3,
                    ..map(Coverage)
                },
                &mut last
            ),
            Some(0)
        );
        assert_eq!(half.word(map(Wedges), &mut last), None);
    }
    #[test]
    fn morph_is_optional_and_distinguishes_missing_from_zero() {
        let mut m = Mapping::default();
        assert_eq!(m.blend(0.7, Some(0)), 0.7);
        m.morph = 50;
        assert_eq!(m.blend(0.8, None), 0.8);
        assert_eq!(m.blend(0.8, Some(0)), 0.4);
        m.morph = 100;
        assert_eq!(m.blend(0.8, Some(255)), 1.);
    }
}

#[test]
fn scene_return_example_loads_with_distinct_cues_and_morph_routing() {
    let project = crate::project::decode(include_bytes!(
        "../../../../examples/scene-return.leviathan.json"
    ))
    .unwrap();
    let p = &project.instruments;
    assert_eq!(p.shader_bus.mapping.source, Source::Brightness);
    assert_eq!(p.shader_bus.mapping.morph, 100);
    assert!(p.shader_bus.take.is_none());
    assert_eq!(project.chain.entry_overrides(0).unwrap().repeats, 2);
    assert_eq!(project.chain.entry_overrides(2).unwrap().scene, 3);
    assert!(!p.scenes.empty());
    assert!(p.visual_graph.is_some());
    assert!(p.mastering.is_some());
}
