//! Lookup and Remap, after TouchDesigner's Lookup and Remap TOPs and Jitter's
//! `jit.charmap` and `jit.repos`. Lookup recolours its input through a table: a
//! gradient or a row of another bus. Remap reads its input at coordinates taken from
//! a map bus. Project files store enum names and bounded integers, never shader text.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Index {
    #[default]
    Luma,
    Red,
    Green,
    Blue,
    Alpha,
    /// Red, green and blue each look up their own channel of the table.
    PerChannel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Table {
    #[default]
    Gradient,
    Bus,
}

/// What happens past the ends of the table, from Offset or a Low/High range narrower
/// than the input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Ends {
    /// The end colours carry on.
    #[default]
    Hold,
    /// Round again from the start.
    Repeat,
    /// Back along the table.
    Mirror,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Stop {
    /// Percent along the table.
    at: u8,
    rgb: [u8; 3],
}

const fn stop(at: u8, rgb: u32) -> Stop {
    Stop { at, rgb: [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8] }
}

pub(super) const MAX_STOPS: usize = 8;
/// Palette cycling is capped at a quarter of the table a second. Even a table that
/// alternates light and dark four times then changes a pixel at most twice a second.
pub(super) const MAX_RATE: i8 = 25;

pub(super) const PRESETS: [(&str, &[Stop]); 7] = [
    ("Heat", &[stop(0, 0x000000), stop(35, 0x7a160c), stop(62, 0xe25a14), stop(85, 0xf8d050), stop(100, 0xffffff)]),
    ("Ice", &[stop(0, 0x000000), stop(40, 0x14286e), stop(75, 0x5aaadc), stop(100, 0xebfaff)]),
    ("Verdigris", &[stop(0, 0x0a1412), stop(50, 0x287a6e), stop(100, 0xdcebc8)]),
    ("Duotone", &[stop(0, 0x14183c), stop(100, 0xfac878)]),
    ("Grey", &[stop(0, 0x000000), stop(100, 0xffffff)]),
    ("Invert", &[stop(0, 0xffffff), stop(100, 0x000000)]),
    // Similar lightness all round, and the same colour at both ends, for cycling.
    (
        "Cycle",
        &[stop(0, 0xd85a5a), stop(20, 0xc0a03c), stop(40, 0x50b46e), stop(60, 0x46a0dc), stop(80, 0xaa6edc), stop(100, 0xd85a5a)],
    ),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Lookup {
    index: Index,
    table: Table,
    stops: Vec<Stop>,
    table_bus: u8,
    table_delay: u8,
    /// The row of the table bus read, percent down.
    row: u8,
    /// The input range spread across the table, percent.
    low: u8,
    high: u8,
    /// Quantise the table into this many flat steps; 0 is smooth.
    steps: u8,
    /// Shift along the table, percent.
    offset: u8,
    /// Palette cycling, percent of the table a second.
    rate: i8,
    /// Past the ends of the table. Cycling ignores it and always loops without a seam.
    ends: Ends,
    /// Percent of the looked-up colour over the input.
    mix: u8,
}

impl Default for Lookup {
    fn default() -> Self {
        Self {
            index: Index::Luma,
            table: Table::Gradient,
            stops: PRESETS[0].1.to_vec(),
            table_bus: 0,
            table_delay: 1,
            row: 50,
            low: 0,
            high: 100,
            steps: 0,
            offset: 0,
            rate: 0,
            ends: Ends::Hold,
            mix: 100,
        }
    }
}

pub(super) fn defaults<T: Default + PartialEq>(params: &[T; BUSES]) -> bool {
    params.iter().all(|p| *p == T::default())
}

fn valid_route(bus: usize, source: u8, delay: u8) -> bool {
    usize::from(source) < BUSES && delay <= MAX_DELAY && (delay > 0 || usize::from(source) < bus)
}

fn route_editor(ui: &mut egui::Ui, bus: usize, label: &str, source: &mut u8, delay: &mut u8) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (i, name) in LABELS.iter().enumerate() {
            ui.selectable_value(source, i as u8, *name);
        }
        let min = u8::from(usize::from(*source) >= bus);
        *delay = (*delay).max(min);
        ui.add(egui::DragValue::new(delay).range(min..=MAX_DELAY).prefix("Delay "));
    });
}

fn srgb(rgb: [u8; 3]) -> [f32; 3] {
    rgb.map(|c| f32::from(c) / 255.0)
}

impl Lookup {
    pub(super) fn validate(&self, bus: usize) -> Result<(), String> {
        if !(2..=MAX_STOPS).contains(&self.stops.len())
            || self.stops.iter().any(|s| s.at > 100)
            || !valid_route(bus, self.table_bus, self.table_delay)
            || self.row > 100
            || self.low >= self.high
            || self.high > 100
            || self.steps == 1
            || self.steps > 64
            || self.offset > 100
            || !(-MAX_RATE..=MAX_RATE).contains(&self.rate)
            || self.mix > 100
        {
            return Err(format!("Invalid lookup settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    pub(super) fn route(&self) -> Option<(usize, u8)> {
        (self.table == Table::Bus).then_some((usize::from(self.table_bus), self.table_delay))
    }

    /// Whether the table's two ends are the same colour, so it can go round and round.
    /// A bus table can change at any time, so it never counts.
    fn seamless(&self) -> bool {
        let stops = self.sorted();
        self.table == Table::Gradient && stops[0].rgb == stops[stops.len() - 1].rgb
    }

    /// The ends the shader uses. Cycling never jumps from one end of the table to the
    /// other, which would flip a flat area from one colour to another in one frame: it
    /// goes round a seamless table and there and back along any other.
    fn ends_used(&self) -> Ends {
        match (self.rate, self.seamless()) {
            (0, _) => self.ends,
            (_, true) => Ends::Repeat,
            (_, false) => Ends::Mirror,
        }
    }

    /// Stops in table order, for the shader and the preview.
    fn sorted(&self) -> Vec<Stop> {
        let mut stops = self.stops.clone();
        stops.sort_by_key(|s| s.at);
        stops
    }

    /// The gradient at `t` in 0..1, as the shader computes it.
    fn colour_at(stops: &[Stop], t: f32) -> [f32; 3] {
        let at = |s: &Stop| f32::from(s.at) / 100.0;
        if t <= at(&stops[0]) {
            return srgb(stops[0].rgb);
        }
        for pair in stops.windows(2) {
            if t <= at(&pair[1]) {
                let f = (t - at(&pair[0])) / (at(&pair[1]) - at(&pair[0])).max(1.0e-6);
                let (a, b) = (srgb(pair[0].rgb), srgb(pair[1].rgb));
                return [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * f);
            }
        }
        srgb(stops[stops.len() - 1].rgb)
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Index");
            egui::ComboBox::from_id_salt("lookup index")
                .width(96.0)
                .selected_text(if self.index == Index::PerChannel { "Per channel".into() } else { format!("{:?}", self.index) })
                .show_ui(ui, |ui| {
                    for (choice, label) in [
                        (Index::Luma, "Luma"),
                        (Index::Red, "Red"),
                        (Index::Green, "Green"),
                        (Index::Blue, "Blue"),
                        (Index::Alpha, "Alpha"),
                        (Index::PerChannel, "Per channel"),
                    ] {
                        ui.selectable_value(&mut self.index, choice, label);
                    }
                });
            ui.label("Table");
            ui.selectable_value(&mut self.table, Table::Gradient, "Gradient");
            ui.selectable_value(&mut self.table, Table::Bus, "Bus");
        });
        if self.table == Table::Bus {
            route_editor(ui, bus, "Table bus", &mut self.table_bus, &mut self.table_delay);
            ui.add(egui::DragValue::new(&mut self.row).range(0..=100).prefix("Row ").suffix("%"))
                .on_hover_text("The row of the table bus read, from the top.");
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label("Presets");
                for (name, stops) in PRESETS {
                    if ui.small_button(name).clicked() {
                        self.stops = stops.to_vec();
                    }
                }
            });
            let stops = self.sorted();
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(320.0), 14.0), egui::Sense::hover());
            let columns = rect.width().max(1.0) as usize;
            for x in 0..columns {
                let [r, g, b] = Self::colour_at(&stops, x as f32 / (columns - 1).max(1) as f32).map(|c| (c * 255.0).round() as u8);
                let left = rect.left() + x as f32;
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(left + 1.0, rect.bottom())),
                    0.0,
                    egui::Color32::from_rgb(r, g, b),
                );
            }
            let mut remove = None;
            let count = self.stops.len();
            for (i, stop) in self.stops.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut stop.rgb);
                    ui.add(egui::DragValue::new(&mut stop.at).range(0..=100).suffix("%"));
                    if count > 2 && ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.stops.remove(i);
            }
            if self.stops.len() < MAX_STOPS && ui.small_button("Add stop").clicked() {
                let stops = self.sorted();
                // Halve the widest gap, in the colour already there.
                let (gap, _) = stops.windows(2).enumerate().max_by_key(|(_, p)| p[1].at - p[0].at).unwrap();
                let at = (stops[gap].at + stops[gap + 1].at) / 2;
                let rgb = Self::colour_at(&stops, f32::from(at) / 100.0).map(|c| (c * 255.0).round() as u8);
                self.stops.push(Stop { at, rgb });
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.low).range(0..=99).prefix("Low ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.high).range(1..=100).prefix("High ").suffix("%"))
                .on_hover_text("The input range spread across the table.");
            self.high = self.high.max(self.low + 1);
            let mut stepped = self.steps > 0;
            if ui.checkbox(&mut stepped, "Steps").on_hover_text("Flat bands, like a posterise.").changed() {
                self.steps = if stepped { 4 } else { 0 };
            }
            if self.steps > 0 {
                ui.add(egui::DragValue::new(&mut self.steps).range(2..=64));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.offset).range(0..=100).prefix("Offset ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.rate).range(-MAX_RATE..=MAX_RATE).prefix("Cycle ").suffix("%/s"))
                .on_hover_text(
                    "Palette cycling: moves along the table this much a second. It goes round a table whose ends are \
                     the same colour, and there and back along any other, so no colour ever snaps to another.",
                );
            ui.add_enabled_ui(self.rate == 0, |ui| {
                ui.label("Ends");
                egui::ComboBox::from_id_salt("lookup ends")
                    .width(72.0)
                    .selected_text(format!("{:?}", self.ends_used()))
                    .show_ui(ui, |ui| {
                        for ends in [Ends::Hold, Ends::Repeat, Ends::Mirror] {
                            ui.selectable_value(&mut self.ends, ends, format!("{ends:?}"));
                        }
                    });
            })
            .response
            .on_hover_text("Past the ends of the table: hold the end colours, go round again, or come back. Cycling sets it.");
            ui.add(egui::DragValue::new(&mut self.mix).range(0..=100).prefix("Mix ").suffix("%"));
        });
    }

    pub(super) fn shader(&self) -> String {
        let stops = self.sorted();
        let list = |f: &dyn Fn(&Stop) -> String| stops.iter().map(f).collect::<Vec<_>>().join(", ");
        format!(
            "{helpers}
const STOPS = {n};
fn gradient(t: f32) -> vec3f {{
    var at = array<f32, {n}>({at});
    var rgb = array<vec3f, {n}>({rgb});
    if t <= at[0] {{ return rgb[0]; }}
    for (var i = 1; i < STOPS; i++) {{
        if t <= at[i] {{
            return mix(rgb[i - 1], rgb[i], (t - at[i - 1]) / max(at[i] - at[i - 1], 0.000001));
        }}
    }}
    return rgb[STOPS - 1];
}}
const index = {index}u;
const from_bus = {from_bus};
const row = {row:?};
const low = {low:?};
const high = {high:?};
const steps = {steps:?};
const offset = {offset:?};
const rate = {rate:?};
const ends = {ends}u;
const amount = {amount:?};
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            n = stops.len(),
            at = list(&|s| format!("{:?}", f32::from(s.at) / 100.0)),
            rgb = list(&|s| {
                let [r, g, b] = srgb(s.rgb);
                format!("vec3f({r:?}, {g:?}, {b:?})")
            }),
            index = self.index as u32,
            from_bus = self.table == Table::Bus,
            row = f32::from(self.row) / 100.0,
            low = f32::from(self.low) / 100.0,
            high = f32::from(self.high) / 100.0,
            steps = f32::from(self.steps),
            offset = f32::from(self.offset) / 100.0,
            rate = f32::from(self.rate),
            ends = self.ends_used() as u32,
            amount = f32::from(self.mix) / 100.0,
            body = LOOKUP_WGSL,
        )
    }
}

const LOOKUP_WGSL: &str = r#"
// Where a value falls on the table, 0..1.
fn place(value: f32) -> f32 {
    // Rate is percent a second; the visual clock runs 60 frames a second, and any whole
    // rate repeats within 6000 frames, which keeps the clock exact in f32.
    let cycle = f32(u.frame % 6000u) * rate / 6000.0;
    var t = (value - low) / (high - low);
    // Steps band the input, not the table, so cycling moves each band's colour smoothly
    // instead of making whole bands jump.
    if steps > 0.0 { t = min(floor(clamp(t, 0.0, 1.0) * steps), steps - 1.0) / (steps - 1.0); }
    t += offset + cycle;
    if ends == 1u { return fract(t); }
    if ends == 2u { return 1.0 - abs(1.0 - 2.0 * fract(0.5 * t)); }
    return clamp(t, 0.0, 1.0);
}

fn table(t: f32, size: vec2f) -> vec3f {
    if from_bus {
        // Texel centres: 0 is the first column and 1 the last.
        let x = (0.5 + t * (size.x - 1.0)) / size.x;
        let y = (0.5 + row * (size.y - 1.0)) / size.y;
        return textureSampleLevel(auxiliary_image, linear_filter, vec2f(x, y), 0.0).rgb;
    }
    return gradient(t);
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let c = textureLoad(primary_image, vec2i(pos.xy), 0);
    var looked: vec3f;
    if index == 5u {
        looked = vec3f(table(place(c.r), size).r, table(place(c.g), size).g, table(place(c.b), size).b);
    } else {
        var v = luma(c.rgb);
        if index == 1u { v = c.r; }
        if index == 2u { v = c.g; }
        if index == 3u { v = c.b; }
        if index == 4u { v = c.a; }
        looked = table(place(v), size);
    }
    return vec4f(mix(c.rgb, looked, amount), c.a);
}
"#;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Coords {
    /// Red and green are x and y, 0..1 across and down the frame.
    #[default]
    RedGreen,
    /// Luma chooses the column; each pixel keeps its row.
    LumaAcross,
    /// Luma chooses the row; each pixel keeps its column.
    LumaDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Edges {
    #[default]
    Mirror,
    Repeat,
    Clamp,
    Transparent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Remap {
    map_bus: u8,
    map_delay: u8,
    coords: Coords,
    /// Percent of the way from each pixel's own place to the mapped one.
    amount: u8,
    edges: Edges,
    /// Nearest pixel instead of a smooth blend, for a hard pixel shuffle.
    nearest: bool,
}

impl Default for Remap {
    fn default() -> Self {
        Self { map_bus: 0, map_delay: 1, coords: Coords::RedGreen, amount: 100, edges: Edges::Mirror, nearest: false }
    }
}

impl Remap {
    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        if !valid_route(bus, self.map_bus, self.map_delay) || self.amount > 100 {
            return Err(format!("Invalid remap settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    pub(super) fn route(self) -> Option<(usize, u8)> {
        Some((usize::from(self.map_bus), self.map_delay))
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize) {
        route_editor(ui, bus, "Map bus", &mut self.map_bus, &mut self.map_delay);
        ui.horizontal_wrapped(|ui| {
            for (choice, label) in [
                (Coords::RedGreen, "Red/green as x/y"),
                (Coords::LumaAcross, "Luma across"),
                (Coords::LumaDown, "Luma down"),
            ] {
                ui.selectable_value(&mut self.coords, choice, label);
            }
        })
        .response
        .on_hover_text("Red and green give the place each pixel reads from, 0..1 across and down. Luma moves pixels along one axis.");
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.amount).range(0..=100).prefix("Amount ").suffix("%"))
                .on_hover_text("0% leaves the picture alone; 100% reads exactly where the map says.");
            egui::ComboBox::from_id_salt("remap edges")
                .width(88.0)
                .selected_text(format!("{:?}", self.edges))
                .show_ui(ui, |ui| {
                    for edges in [Edges::Mirror, Edges::Repeat, Edges::Clamp, Edges::Transparent] {
                        ui.selectable_value(&mut self.edges, edges, format!("{edges:?}"));
                    }
                });
            ui.checkbox(&mut self.nearest, "Nearest").on_hover_text("Moves whole pixels without blending them.");
        });
    }

    pub(super) fn shader(self) -> String {
        format!(
            "{helpers}
const coords = {coords}u;
const amount = {amount:?};
const edges = {edges}u;
const nearest = {nearest};
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            coords = self.coords as u32,
            amount = f32::from(self.amount) / 100.0,
            edges = self.edges as u32,
            nearest = self.nearest,
            body = REMAP_WGSL,
        )
    }
}

const REMAP_WGSL: &str = r#"
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let here = pos.xy / size;
    let m = textureLoad(auxiliary_image, vec2i(pos.xy), 0);
    var there = m.rg;
    if coords == 1u { there = vec2f(luma(m.rgb), here.y); }
    if coords == 2u { there = vec2f(here.x, luma(m.rgb)); }
    var t = mix(here, there, amount);
    if edges == 0u { t = 1.0 - abs(1.0 - 2.0 * fract(0.5 * t)); }
    if edges == 1u { t = fract(t); }
    if edges == 2u { t = clamp(t, vec2f(0.0), vec2f(1.0)); }
    if edges == 3u && (any(t < vec2f(0.0)) || any(t > vec2f(1.0))) { return vec4f(0.0); }
    if nearest {
        return textureLoad(primary_image, vec2i(min(floor(t * size), size - 1.0)), 0);
    }
    return textureSampleLevel(primary_image, linear_filter, t, 0.0);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_and_remap_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("lookups") && !saved.contains("remaps"));
        cfg.passes[3] = Pass { effect: Effect::Lookup, source: 2, delay: 0 };
        cfg.lookups[3] = Lookup { table: Table::Bus, table_bus: 1, table_delay: 0, steps: 6, rate: -12, ..Default::default() };
        cfg.passes[2] = Pass { effect: Effect::Remap, source: 0, delay: 0 };
        cfg.remaps[2] = Remap { map_bus: 1, map_delay: 0, coords: Coords::LumaAcross, ..Default::default() };
        assert!(cfg.plan().is_ok());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""effect":"Lookup""#) && saved.contains(r#""coords":"LumaAcross""#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        let partial: Lookup = serde_json::from_str(r#"{"index":"PerChannel","stops":[{"at":0,"rgb":[1,2,3]},{"at":100,"rgb":[4,5,6]}]}"#).unwrap();
        assert_eq!(partial.index, Index::PerChannel);
        assert_eq!(partial.stops, vec![Stop { at: 0, rgb: [1, 2, 3] }, Stop { at: 100, rgb: [4, 5, 6] }]);
        assert!(serde_json::from_str::<Lookup>(r#"{"shader":"x"}"#).is_err());
        let base = cfg.lookups[3].clone();
        for bad in [
            Lookup { stops: vec![stop(0, 0)], ..base.clone() },
            Lookup { stops: vec![stop(0, 0); 9], ..base.clone() },
            Lookup { stops: vec![stop(0, 0), stop(101, 0)], ..base.clone() },
            Lookup { table_bus: 3, table_delay: 0, ..base.clone() },
            Lookup { row: 101, ..base.clone() },
            Lookup { low: 50, high: 50, ..base.clone() },
            Lookup { high: 101, ..base.clone() },
            Lookup { steps: 1, ..base.clone() },
            Lookup { steps: 65, ..base.clone() },
            Lookup { offset: 101, ..base.clone() },
            Lookup { rate: 26, ..base.clone() },
            Lookup { rate: -26, ..base.clone() },
            Lookup { mix: 101, ..base.clone() },
        ] {
            let mut broken = cfg.clone();
            broken.lookups[3] = bad.clone();
            assert!(broken.plan().is_err(), "{bad:?}");
        }
        for bad in [Remap { map_bus: 2, map_delay: 0, ..Default::default() }, Remap { amount: 101, ..Default::default() }] {
            let mut broken = cfg.clone();
            broken.remaps[2] = bad;
            assert!(broken.plan().is_err(), "{bad:?}");
        }
        // A gradient table needs no second input.
        assert_eq!(Lookup::default().route(), None);
    }

    #[test]
    fn every_lookup_and_remap_shader_validates() {
        let check = |source: String| {
            let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{e}"));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{e:?}"));
        };
        for (_, stops) in PRESETS {
            for index in [Index::Luma, Index::Red, Index::Alpha, Index::PerChannel] {
                for table in [Table::Gradient, Table::Bus] {
                    check(Lookup { index, table, stops: stops.to_vec(), steps: 5, rate: 10, ..Default::default() }.shader());
                }
            }
        }
        check(Lookup { stops: vec![stop(0, 0); MAX_STOPS], ..Default::default() }.shader());
        for coords in [Coords::RedGreen, Coords::LumaAcross, Coords::LumaDown] {
            for edges in [Edges::Mirror, Edges::Repeat, Edges::Clamp, Edges::Transparent] {
                for nearest in [false, true] {
                    check(Remap { coords, edges, nearest, ..Default::default() }.shader());
                }
            }
        }
    }

    #[test]
    fn the_gradient_preview_matches_the_shader_formula() {
        let stops = Lookup::default().sorted();
        assert_eq!(Lookup::colour_at(&stops, 0.0), [0.0; 3]);
        assert_eq!(Lookup::colour_at(&stops, 1.0), [1.0; 3]);
        let mid = Lookup::colour_at(&[stop(20, 0x000000), stop(60, 0xff8000)], 0.4);
        assert!((mid[0] - 0.5).abs() < 1.0e-6 && (mid[1] - 0.25098).abs() < 1.0e-4 && mid[2] == 0.0);
        // Out of order stops are sorted, and the ends hold their colours.
        let shuffled = Lookup { stops: vec![stop(80, 0xffffff), stop(20, 0x000000)], ..Default::default() };
        assert_eq!(Lookup::colour_at(&shuffled.sorted(), 0.1), [0.0; 3]);
        assert_eq!(Lookup::colour_at(&shuffled.sorted(), 0.9), [1.0; 3]);
    }

    const W: usize = 256;
    const H: usize = 144;

    fn read(gpu: &mut GpuPingPong, frame: u32) -> Vec<u8> {
        gpu.step(
            &VisualUniforms { frame_index: frame, width: gpu.width as f32, height: gpu.height as f32, ..Default::default() },
            &Default::default(),
            &Default::default(),
            None,
            Some(Default::default()),
        );
        let _ = gpu.render_state.device.poll(wgpu::Maintain::Wait);
        let readback = gpu.optical_readback.as_mut().unwrap();
        let (_, rx) = readback.pending.take().unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = readback.buffer.slice(..).get_mapped_range().to_vec();
        readback.buffer.unmap();
        bytes
    }

    fn pixel(image: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * W + x) * 4;
        image[i..i + 4].try_into().unwrap()
    }

    fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
    }

    // A is a UV ramp: red is x and green is y at pixel centres, blue 0.5. It serves as
    // the picture, the lookup index, a bus table and a remap map.
    const UV: &str = "return vec4<f32>(p.x / 256.0, p.y / 144.0, 0.5, 1.0);";

    fn graph(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, configure: impl FnOnce(&mut Settings)) {
        let mut cfg = Settings { width: W as u32, height: H as u32, output: 2, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Scene, source: 0, delay: 1 };
        cfg.passes[1] = Pass { effect: Effect::Copy, source: 0, delay: 0 };
        configure(&mut cfg);
        let mut graph = Graph::new(gpu, cfg, &TRANSFER.replace("return value;", UV)).unwrap();
        graph.clear(rs);
        gpu.graph = Some(graph);
    }

    // The value of A's red (and of x) at column `x`.
    fn ramp(x: usize) -> f32 {
        (x as f32 + 0.5) / W as f32
    }

    fn byte(v: f32) -> u8 {
        (v * 255.0).round() as u8
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn lookup_recolours_and_remap_moves_pixels() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        let mut lookup = |params: Lookup, frame: u32| {
            graph(&rs, &mut gpu, |cfg| {
                cfg.passes[2] = Pass { effect: Effect::Lookup, source: 0, delay: 0 };
                cfg.lookups[2] = params;
            });
            read(&mut gpu, frame)
        };
        // Index by red: A's red runs across the frame.
        let red = || Lookup { index: Index::Red, ..Default::default() };
        let grey = || Lookup { stops: PRESETS[4].1.to_vec(), ..red() };
        // Heat: the ends are black and white, and 62% is the orange stop.
        let image = lookup(red(), 0);
        assert!(near(pixel(&image, 0, 70), [0, 0, 0, 255], 2));
        assert!(near(pixel(&image, 255, 70), [255, 255, 255, 255], 2));
        let x = (0.62 * W as f32 - 0.5).round() as usize;
        assert!(near(pixel(&image, x, 70), [0xe2, 0x5a, 0x14, 255], 3), "{:?}", pixel(&image, x, 70));
        // Four steps: four flat bands, black to white.
        let image = lookup(Lookup { steps: 4, ..grey() }, 0);
        let levels: Vec<u8> = [10, 80, 170, 245].iter().map(|&x| pixel(&image, x, 70)[0]).collect();
        assert_eq!(levels, [0, 85, 170, 255]);
        assert_eq!(pixel(&image, 10, 70), pixel(&image, 50, 70));
        // Low and high spread 25..75% across the whole table.
        let image = lookup(Lookup { low: 25, high: 75, ..grey() }, 0);
        assert_eq!(pixel(&image, 40, 70)[0], 0);
        assert!(pixel(&image, 128, 70)[0].abs_diff(byte((ramp(128) - 0.25) * 2.0)) <= 2);
        assert_eq!(pixel(&image, 220, 70)[0], 255);
        // Offset past the end: held, round again, or back.
        for (ends, value) in [(Ends::Hold, 1.0), (Ends::Repeat, ramp(192) - 0.5), (Ends::Mirror, 1.5 - ramp(192))] {
            let image = lookup(Lookup { offset: 50, ends, ..grey() }, 0);
            assert!(pixel(&image, 192, 70)[0].abs_diff(byte(value)) <= 2, "{ends:?}");
        }
        // Cycling at 25% a second: 120 frames on is half the table on. Black to white
        // has different ends, so it comes back rather than snapping round, whatever
        // Ends says.
        let image = lookup(Lookup { rate: 25, ends: Ends::Repeat, ..grey() }, 120);
        assert!(pixel(&image, 64, 70)[0].abs_diff(byte(ramp(64) + 0.5)) <= 2);
        assert!(pixel(&image, 192, 70)[0].abs_diff(byte(1.5 - ramp(192))) <= 2);
        // Black, white at 30%, black: the ends match, so it goes round.
        let peak = Lookup { stops: vec![stop(0, 0), stop(30, 0xffffff), stop(100, 0)], rate: 25, ..red() };
        let image = lookup(peak, 120);
        let t = ramp(192) - 0.5;
        assert!(pixel(&image, 192, 70)[0].abs_diff(byte(t / 0.3)) <= 2, "{:?}", pixel(&image, 192, 70));
        // Steps band the input before cycling: a band keeps one colour, and moves
        // smoothly. A quarter second on, the black band is 6.25% along the table.
        let image = lookup(Lookup { steps: 4, rate: 25, ..grey() }, 15);
        assert_eq!(pixel(&image, 10, 70), pixel(&image, 50, 70));
        assert!(pixel(&image, 10, 70)[0].abs_diff(byte(0.0625)) <= 1, "{:?}", pixel(&image, 10, 70));
        // Mix 0 leaves the input alone.
        let image = lookup(Lookup { mix: 0, ..red() }, 0);
        assert!(near(pixel(&image, 128, 70), [byte(ramp(128)), byte(70.5 / 144.0), 128, 255], 2));
        // Per channel through Invert: each channel is inverted on its own.
        let image = lookup(Lookup { index: Index::PerChannel, stops: PRESETS[5].1.to_vec(), ..Default::default() }, 0);
        assert!(near(pixel(&image, 40, 100), [byte(1.0 - ramp(40)), byte(1.0 - 100.5 / 144.0), 127, 255], 2));
        // A bus table: B copies A, so its rows run from green 0 at the top to 1 at the
        // bottom. Indexing by red reads red back, with the chosen row's green.
        for (row, green) in [(0, 0), (100, 255)] {
            let image = lookup(Lookup { table: Table::Bus, table_bus: 1, table_delay: 0, row, ..red() }, 0);
            assert!(near(pixel(&image, 30, 70), [byte(ramp(30)), green, 128, 255], 3), "row {row}: {:?}", pixel(&image, 30, 70));
        }

        graph(&rs, &mut gpu, |cfg| cfg.output = 0);
        let input = read(&mut gpu, 0);
        let mut remap = |params: Remap, constant: bool| {
            graph(&rs, &mut gpu, |cfg| {
                if constant {
                    // B is one colour everywhere: (64, 192, 0), a map to (0.25, 0.75).
                    cfg.passes[1] = Pass { effect: Effect::Lookup, source: 0, delay: 0 };
                    cfg.lookups[1] = Lookup { stops: vec![stop(0, 0x40c000), stop(100, 0x40c000)], ..Default::default() };
                }
                cfg.passes[2] = Pass { effect: Effect::Remap, source: 0, delay: 0 };
                cfg.remaps[2] = Remap { map_bus: 1, map_delay: 0, ..params };
            });
            read(&mut gpu, 0)
        };
        // A UV map is the identity, smooth or nearest.
        for nearest in [false, true] {
            let image = remap(Remap { nearest, ..Default::default() }, false);
            assert!(image.iter().zip(&input).all(|(a, b)| a.abs_diff(*b) <= 1), "identity, nearest {nearest}");
        }
        // A constant map fills the frame with the colour at (0.25, 0.75).
        let image = remap(Remap::default(), true);
        let target = [byte(64.0 / 255.0), byte(192.0 / 255.0), 128, 255];
        for (x, y) in [(5, 5), (128, 70), (250, 140)] {
            assert!(near(pixel(&image, x, y), target, 2), "{:?}", pixel(&image, x, y));
        }
        // Amount 0 ignores the map; halfway lands halfway.
        assert!(remap(Remap { amount: 0, ..Default::default() }, true).iter().zip(&input).all(|(a, b)| a.abs_diff(*b) <= 1));
        let image = remap(Remap { amount: 50, ..Default::default() }, true);
        assert!(pixel(&image, 0, 0)[0].abs_diff(byte(0.5 * ramp(0) + 0.5 * 64.0 / 255.0)) <= 2);
        // Luma across: every pixel reads the column at the map's luma and keeps its row.
        let luma = 0.2126 * 64.0 / 255.0 + 0.7152 * 192.0 / 255.0;
        let image = remap(Remap { coords: Coords::LumaAcross, ..Default::default() }, true);
        assert!(near(pixel(&image, 10, 30), [byte(luma), byte(30.5 / 144.0), 128, 255], 2), "{:?}", pixel(&image, 10, 30));
        assert!(pixel(&image, 200, 30) == pixel(&image, 10, 30));
    }
}
