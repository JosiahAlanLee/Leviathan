//! Bounded four-bus schedule. Zero latency edges run in bus order. A delayed
//! edge always addresses completed ticks, including across the D -> A boundary.
pub const BUSES: usize = 4;
pub const MAX_DELAY: u8 = 16;
const LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub struct Plan {
    inputs: [(usize, u8); BUSES],
    secondary: [Option<(usize, u8)>; BUSES],
    tertiary: [Option<(usize, u8)>; BUSES],
    slots: usize,
    pub target_bytes: u64,
}

impl Plan {
    pub fn new(
        width: u32,
        height: u32,
        half_float: bool,
        inputs: [(usize, u8); BUSES],
        output: usize,
    ) -> Result<Self, String> {
        Self::with_secondary(width, height, half_float, inputs, [None; BUSES], output)
    }

    pub fn with_secondary(
        width: u32,
        height: u32,
        half_float: bool,
        inputs: [(usize, u8); BUSES],
        secondary: [Option<(usize, u8)>; BUSES],
        output: usize,
    ) -> Result<Self, String> {
        Self::with_routes(width, height, half_float, inputs, secondary, [None; BUSES], output)
    }

    /// A pass may read up to three buses: its main input, an auxiliary input and a
    /// third (a matte, for example). Every edge obeys the same order and history rules.
    pub fn with_routes(
        width: u32,
        height: u32,
        half_float: bool,
        inputs: [(usize, u8); BUSES],
        secondary: [Option<(usize, u8)>; BUSES],
        tertiary: [Option<(usize, u8)>; BUSES],
        output: usize,
    ) -> Result<Self, String> {
        if output >= BUSES || width == 0 || height == 0 || width > 1920 || height > 1080 {
            return Err("Invalid graph output or resolution".into());
        }
        let mut depth = 1;
        for (bus, primary) in inputs.iter().enumerate() {
            let extra = secondary[bus].iter().chain(tertiary[bus].iter());
            for &(source, delay) in std::iter::once(primary).chain(extra) {
                if source >= BUSES || delay > MAX_DELAY || (delay == 0 && source >= bus) {
                    return Err(format!("Invalid input or delay for visual bus {}", bus + 1));
                }
                depth = depth.max(delay);
            }
        }
        let slots = usize::from(depth) + 1;
        let bpp = if half_float { 8 } else { 4 };
        // Include the pair of RGBA8 scan/presentation targets.
        let target_bytes =
            u64::from(width) * u64::from(height) * (8 + (slots * BUSES * bpp) as u64);
        if target_bytes > LIMIT {
            return Err("Visual targets exceed 256 MiB. Lower resolution or reduce delay.".into());
        }
        Ok(Self {
            inputs,
            secondary,
            tertiary,
            slots,
            target_bytes,
        })
    }

    /// Count persistent simulation storage alongside the graph textures.
    pub fn reserve(mut self, bytes: u64) -> Result<Self, String> {
        if bytes > LIMIT - self.target_bytes {
            return Err("Visual history and simulation storage exceed 256 MiB. Reduce resolution, delay or agent count.".into());
        }
        self.target_bytes += bytes;
        Ok(self)
    }

    pub fn slots(&self) -> usize {
        self.slots
    }

    /// Absent auxiliary edges alias the primary binding, without reserving history.
    pub fn second_read(&self, bus: usize, write: usize) -> (usize, usize) {
        let (source, delay) = self.secondary[bus].unwrap_or(self.inputs[bus]);
        (
            source,
            (write + self.slots - usize::from(delay)) % self.slots,
        )
    }

    /// An absent third edge also aliases the primary binding.
    pub fn third_read(&self, bus: usize, write: usize) -> (usize, usize) {
        let (source, delay) = self.tertiary[bus].unwrap_or(self.inputs[bus]);
        (
            source,
            (write + self.slots - usize::from(delay)) % self.slots,
        )
    }

    /// (input bus, input slot, previous slot of the destination bus).
    pub fn reads(&self, bus: usize, write: usize) -> (usize, usize, usize) {
        let (source, delay) = self.inputs[bus];
        (
            source,
            (write + self.slots - usize::from(delay)) % self.slots,
            (write + self.slots - 1) % self.slots,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_and_delayed_edges_wrap_without_sampling_the_render_target() {
        for delay in 1..=MAX_DELAY {
            let p = Plan::new(640, 360, true, [(3, delay), (0, 0), (2, 1), (1, 0)], 3).unwrap();
            for w in 0..p.slots() {
                let prev = (w + p.slots() - 1) % p.slots();
                assert_eq!(p.reads(0, w), (3, (w + 1) % p.slots(), prev));
                assert_eq!(p.reads(1, w), (0, w, prev));
                assert_eq!(p.reads(2, w), (2, prev, prev));
                assert_ne!(prev, w);
            }
        }
    }

    #[test]
    fn auxiliary_input_obeys_bus_order_and_history_budget() {
        let plan = |w, h, edge| {
            Plan::with_secondary(w, h, true, [(0, 1); 4], [None, Some(edge), None, None], 1)
        };
        for edge in [(1, 0), (2, 0), (4, 1), (0, 17)] {
            assert!(plan(640, 360, edge).is_err());
        }
        assert!(plan(1920, 1080, (3, 16)).is_err());
        let p = plan(640, 360, (3, 6)).unwrap();
        assert_eq!(p.slots(), 7);
        for w in 0..7 {
            assert_eq!(p.second_read(1, w), (3, (w + 1) % 7));
            assert_eq!(p.second_read(2, w), (0, (w + 6) % 7));
        }
        assert_eq!(plan(640, 360, (0, 0)).unwrap().second_read(1, 1), (0, 1));
    }

    #[test]
    fn third_input_obeys_bus_order_and_history_budget() {
        let plan = |edge| {
            Plan::with_routes(640, 360, true, [(0, 1); 4], [None; 4], [None, None, Some(edge), None], 2)
        };
        for edge in [(2, 0), (3, 0), (4, 1), (0, 17)] {
            assert!(plan(edge).is_err());
        }
        let p = plan((1, 0)).unwrap();
        assert_eq!(p.slots(), 2);
        let p = plan((3, 9)).unwrap();
        assert_eq!(p.slots(), 10);
        for w in 0..10 {
            assert_eq!(p.third_read(2, w), (3, (w + 1) % 10));
            assert_eq!(p.third_read(1, w), (0, (w + 9) % 10));
            assert_eq!(p.second_read(2, w), (0, (w + 9) % 10));
        }
    }

    #[test]
    fn rejects_cycles_bad_indices_and_oversized_allocations() {
        for bad in [(0, 0), (1, 0), (4, 1), (0, 17)] {
            assert!(Plan::new(640, 360, false, [bad; 4], 0).is_err());
        }
        assert!(Plan::new(640, 360, false, [(0, 1); 4], 4).is_err());
        assert!(Plan::new(1920, 1080, true, [(0, 16); 4], 0).is_err());
        assert!(Plan::new(1920, 1080, true, [(0, 1); 4], 0).is_ok());
    }
}
