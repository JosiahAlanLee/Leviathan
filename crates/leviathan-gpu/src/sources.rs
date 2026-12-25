//! Original procedural stages for the native feedback graph.
pub const COMMON: &str = include_str!("sources/common.wgsl");
pub const FIELDS: &str = include_str!("sources/fields.wgsl");
pub const MATERIALS: &str = include_str!("sources/materials.wgsl");
pub const COLONY: &str = include_str!("sources/colony.wgsl");
pub const HARMONOGRAPH: &str = include_str!("sources/harmonograph.wgsl");
pub const STROKE_VERTICES: u32 = 2048 * 6;
