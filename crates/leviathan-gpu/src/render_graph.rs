//! Bounded multi-bus schedule. Zero latency edges run in bus order. A delayed
//! edge always addresses completed ticks, including across the last bus -> A boundary.
//!
//! Each bus keeps its own ring of history textures, just deep enough for the longest
//! delay anything reads from it. Every ring length divides one common period, so a
//! single tick counter modulo that period addresses every ring, and the bind groups for
//! each tick of the period can be built once.
pub const MAX_BUSES: usize = 16;
pub const MAX_DELAY: u8 = 16;
const LIMIT: u64 = 256 * 1024 * 1024;

/// A bus and how many ticks back to read it.
pub type Route = (usize, u8);

#[derive(Debug)]
pub struct Plan {
    inputs: Vec<Route>,
    secondary: Vec<Option<Route>>,
    tertiary: Vec<Option<Route>>,
    rings: Vec<usize>,
    period: usize,
    pub target_bytes: u64,
}

/// Ring lengths for buses that must hold `depths` past frames, and the common period.
/// A ring of n slots holds n - 1 past frames besides the one being written. Among the
/// periods from the deepest ring to twice that, take the one whose divisors waste the
/// fewest textures.
fn rings(depths: &[u8]) -> (usize, Vec<usize>) {
    let need = |depth: u8| usize::from(depth) + 1;
    let deepest = depths.iter().map(|&d| need(d)).max().unwrap_or(2);
    (deepest..=2 * deepest)
        .map(|period| {
            let rings: Vec<usize> = depths
                .iter()
                .map(|&d| (need(d)..=period).find(|n| period % n == 0).unwrap_or(period))
                .collect();
            (period, rings)
        })
        .min_by_key(|(period, rings)| (rings.iter().sum::<usize>(), *period))
        .unwrap_or((2, Vec::new()))
}

impl Plan {
    pub fn new(width: u32, height: u32, half_float: bool, inputs: &[Route], output: usize) -> Result<Self, String> {
        let none = vec![None; inputs.len()];
        Self::with_routes(width, height, half_float, inputs, &none, &none, output)
    }

    /// A pass may read up to three buses: its main input, an auxiliary input and a
    /// third (a matte, for example). Every edge obeys the same order and history rules.
    pub fn with_routes(
        width: u32,
        height: u32,
        half_float: bool,
        inputs: &[Route],
        secondary: &[Option<Route>],
        tertiary: &[Option<Route>],
        output: usize,
    ) -> Result<Self, String> {
        let buses = inputs.len();
        if !(1..=MAX_BUSES).contains(&buses) || secondary.len() != buses || tertiary.len() != buses {
            return Err(format!("A visual graph has 1 to {MAX_BUSES} buses"));
        }
        if output >= buses || width == 0 || height == 0 || width > 1920 || height > 1080 {
            return Err("Invalid graph output or resolution".into());
        }
        // Every pass reads its own previous output.
        let mut depths = vec![1; buses];
        for (bus, primary) in inputs.iter().enumerate() {
            let extra = secondary[bus].iter().chain(tertiary[bus].iter());
            for &(source, delay) in std::iter::once(primary).chain(extra) {
                if source >= buses || delay > MAX_DELAY || (delay == 0 && source >= bus) {
                    return Err(format!("Invalid input or delay for visual bus {}", bus + 1));
                }
                depths[source] = depths[source].max(delay);
            }
        }
        let (period, rings) = rings(&depths);
        let bpp = if half_float { 8 } else { 4 };
        // Include the pair of RGBA8 scan/presentation targets.
        let textures: usize = rings.iter().sum();
        let target_bytes = u64::from(width) * u64::from(height) * (8 + (textures * bpp) as u64);
        if target_bytes > LIMIT {
            return Err("Visual targets exceed 256 MiB. Lower resolution, delay or the number of buses.".into());
        }
        Ok(Self {
            inputs: inputs.to_vec(),
            secondary: secondary.to_vec(),
            tertiary: tertiary.to_vec(),
            rings,
            period,
            target_bytes,
        })
    }

    /// Count persistent simulation storage alongside the graph textures.
    pub fn reserve(mut self, bytes: u64) -> Result<Self, String> {
        if bytes > LIMIT - self.target_bytes {
            return Err("Visual history and simulation storage exceed 256 MiB. Reduce resolution, delay, stored frames or agent count.".into());
        }
        self.target_bytes += bytes;
        Ok(self)
    }

    pub fn buses(&self) -> usize {
        self.rings.len()
    }

    /// Ticks before every ring's addressing repeats: the tick counter runs modulo this.
    pub fn period(&self) -> usize {
        self.period
    }

    /// History textures kept for `bus`.
    pub fn ring(&self, bus: usize) -> usize {
        self.rings[bus]
    }

    /// The slot of `bus` written at tick `tick`.
    pub fn slot(&self, bus: usize, tick: usize) -> usize {
        tick % self.rings[bus]
    }

    /// The slot holding `bus` as it was `delay` ticks before `tick`.
    fn back(&self, bus: usize, tick: usize, delay: u8) -> usize {
        let ring = self.rings[bus];
        (tick % ring + ring - usize::from(delay)) % ring
    }

    /// Absent auxiliary edges alias the primary binding, without reserving history.
    pub fn second_read(&self, bus: usize, tick: usize) -> (usize, usize) {
        let (source, delay) = self.secondary[bus].unwrap_or(self.inputs[bus]);
        (source, self.back(source, tick, delay))
    }

    /// An absent third edge also aliases the primary binding.
    pub fn third_read(&self, bus: usize, tick: usize) -> (usize, usize) {
        let (source, delay) = self.tertiary[bus].unwrap_or(self.inputs[bus]);
        (source, self.back(source, tick, delay))
    }

    /// (input bus, input slot, previous slot of the destination bus).
    pub fn reads(&self, bus: usize, tick: usize) -> (usize, usize, usize) {
        let (source, delay) = self.inputs[bus];
        (source, self.back(source, tick, delay), self.back(bus, tick, 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run `ticks` ticks writing each tick's number into each bus's ring, in bus order,
    /// and check that every read sees exactly the tick it asked for.
    fn simulate(p: &Plan, ticks: usize) {
        let mut rings: Vec<Vec<Option<usize>>> = (0..p.buses()).map(|b| vec![None; p.ring(b)]).collect();
        for tick in 0..ticks {
            let t = tick % p.period();
            for bus in 0..p.buses() {
                let expect = |delay: u8| tick.checked_sub(usize::from(delay));
                let (source, slot, previous) = p.reads(bus, t);
                assert_eq!(rings[source][slot], expect(p.inputs[bus].1), "bus {bus} main at {tick}");
                assert_eq!(rings[bus][previous], expect(1), "bus {bus} history at {tick}");
                let (source, slot) = p.second_read(bus, t);
                let delay = p.secondary[bus].unwrap_or(p.inputs[bus]).1;
                assert_eq!(rings[source][slot], expect(delay), "bus {bus} auxiliary at {tick}");
                let (source, slot) = p.third_read(bus, t);
                let delay = p.tertiary[bus].unwrap_or(p.inputs[bus]).1;
                assert_eq!(rings[source][slot], expect(delay), "bus {bus} third at {tick}");
                rings[bus][p.slot(bus, t)] = Some(tick);
            }
        }
    }

    #[test]
    fn every_read_sees_exactly_the_tick_it_asks_for() {
        // The default four-bus graph: A feeds back on itself, D taps C two ticks back.
        let p = Plan::new(640, 360, true, &[(0, 1), (0, 0), (1, 0), (2, 2)], 3).unwrap();
        assert_eq!((p.period(), (0..4).map(|b| p.ring(b)).collect::<Vec<_>>()), (6, vec![2, 2, 3, 2]));
        simulate(&p, 40);
        for delay in 1..=MAX_DELAY {
            let p = Plan::new(640, 360, true, &[(3, delay), (0, 0), (2, 1), (1, 0)], 3).unwrap();
            simulate(&p, 3 * p.period() + 5);
        }
        // Sixteen buses with a spread of delays on all three kinds of edge.
        let inputs: Vec<Route> = (0..MAX_BUSES).map(|b| ((b + 7) % MAX_BUSES, (b * 5 % 16) as u8 | 1)).collect();
        let secondary: Vec<_> = (0..MAX_BUSES).map(|b| (b % 3 == 0).then_some(((b * 3) % MAX_BUSES, (b % 7) as u8 + 1))).collect();
        let tertiary: Vec<_> = (0..MAX_BUSES).map(|b| (b % 4 == 1).then(|| (b - 1, 0))).collect();
        let p = Plan::with_routes(640, 360, false, &inputs, &secondary, &tertiary, 15).unwrap();
        simulate(&p, 3 * p.period() + 5);
    }

    #[test]
    fn rings_are_only_as_deep_as_their_readers_need() {
        // One deep tap on A; every other bus keeps two textures.
        let mut inputs = vec![(0, 1); MAX_BUSES];
        inputs[5] = (0, 16);
        let p = Plan::new(640, 360, true, &inputs, 0).unwrap();
        assert_eq!((p.ring(0), p.period()), (17, 34));
        assert!((1..MAX_BUSES).all(|b| p.ring(b) == 2));
        // 17 + 15 × 2 textures instead of 16 × 17.
        assert_eq!(p.target_bytes, 640 * 360 * (8 + 47 * 8));
        simulate(&p, 80);
        // Middling depths share divisors of the period instead of all taking the deepest.
        let (period, rings) = rings(&[1, 2, 4, 8, 16]);
        assert!(rings.iter().zip([1, 2, 4, 8, 16]).all(|(&n, d)| n > d && period % n == 0));
        assert!(rings.iter().sum::<usize>() < 5 * 17);
    }

    #[test]
    fn auxiliary_and_third_inputs_obey_bus_order() {
        let plan = |aux: Option<Route>, third: Option<Route>| {
            Plan::with_routes(640, 360, true, &[(0, 1); 4], &[None, aux, None, None], &[None, None, third, None], 2)
        };
        for edge in [(1, 0), (2, 0), (4, 1), (0, 17)] {
            assert!(plan(Some(edge), None).is_err());
        }
        for edge in [(2, 0), (3, 0), (4, 1), (0, 17)] {
            assert!(plan(None, Some(edge)).is_err());
        }
        let p = plan(Some((3, 6)), Some((1, 0))).unwrap();
        assert_eq!(p.ring(3), 7);
        simulate(&p, 50);
    }

    #[test]
    fn rejects_cycles_bad_indices_and_oversized_allocations() {
        for bad in [(0, 0), (1, 0), (4, 1), (0, 17)] {
            assert!(Plan::new(640, 360, false, &[bad; 4], 0).is_err());
        }
        assert!(Plan::new(640, 360, false, &[(0, 1); 4], 4).is_err());
        assert!(Plan::new(640, 360, false, &[], 0).is_err());
        assert!(Plan::new(640, 360, false, &[(0, 1); MAX_BUSES], 15).is_ok());
        assert!(Plan::new(640, 360, false, &[(0, 1); MAX_BUSES + 1], 0).is_err());
        assert!(Plan::new(1920, 1080, true, &[(0, 16); 4], 0).is_err());
        assert!(Plan::new(1920, 1080, true, &[(0, 1); 4], 0).is_ok());
        // Sixteen half-float buses at 1080p need 528 MiB of history.
        assert!(Plan::new(1920, 1080, true, &[(0, 1); MAX_BUSES], 0).is_err());
        assert!(Plan::new(1280, 720, true, &[(0, 1); MAX_BUSES], 0).is_ok());
    }
}
