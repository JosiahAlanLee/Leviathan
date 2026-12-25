//! Original procedural stages for the native feedback graph.
pub const COMMON: &str = include_str!("sources/common.wgsl");
pub const FIELDS: &str = include_str!("sources/fields.wgsl");
pub const MATERIALS: &str = include_str!("sources/materials.wgsl");
/// Reads and paints the cells; one of the next two draws them.
pub const COLONY: &str = include_str!("sources/colony_cells.wgsl");
pub const COLONY_FLAT: &str = include_str!("sources/colony_flat.wgsl");
pub const COLONY_SOLID: &str = include_str!("sources/colony_solid.wgsl");
pub const POND: &str = include_str!("sources/pond.wgsl");
pub const HARMONOGRAPH: &str = include_str!("sources/harmonograph.wgsl");
pub const STROKE_VERTICES: u32 = 2048 * 6;
