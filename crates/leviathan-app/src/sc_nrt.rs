//! Render an immutable SC control snapshot before the ordinary mix pass.
//! Keep only the current frame in memory, including for long chain exports.
use super::{Project, RenderPlan, NUM_LANES};
use crate::sc_lane::Gates;
use leviathan_core::SongPlayer;
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(serde::Deserialize)]
struct Snapshot {
    active: bool,
    lane: String,
    double: bool,
    replace: bool,
    color: f32,
    decay: f32,
    air: f32,
    gain: f32,
    depth: f32,
    rate: f32,
    def: String,
    #[serde(default)]
    play_motion: bool,
    // Beat, colour, decay, spread, gain, LFO depth and frequency.
    #[serde(default)]
    motion: Vec<[f64; 7]>,
}
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s.into())
}
impl Snapshot {
    fn mask(&self) -> io::Result<u8> {
        if !self.active {
            return Ok(0);
        }
        let mut previous = -1.;
        for &[beat, color, decay, air, gain, depth, rate] in &self.motion {
            if !beat.is_finite()
                || beat < 0.
                || beat <= previous
                || [color, decay, air, depth]
                    .iter()
                    .any(|v| !(0.0..=100.).contains(v))
                || !(0.0..=12.).contains(&gain)
                || !(0.0..=4.).contains(&rate)
            {
                return Err(bad("Invalid Canvas automation point"));
            }
            previous = beat;
        }
        let lane = self
            .lane
            .parse::<u8>()
            .map_err(|_| bad("Invalid SC lane"))?;
        if !(1..=NUM_LANES as u8).contains(&lane)
            || self.def.is_empty()
            || !self
                .def
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || [self.color, self.decay, self.air, self.depth]
                .iter()
                .any(|v| !(0.0..=100.).contains(v))
            || !(0.0..=12.).contains(&self.gain)
            || !(0.0..=4.).contains(&self.rate)
        {
            return Err(bad("Invalid SuperCollider export snapshot"));
        }
        Ok((1 << (lane - 1)) | if self.double { 64 } else { 0 })
    }
    // Hold until the next sampled gesture, just like the live OSC updates.
    fn controls(&self, beat: f64, t: f64) -> [f32; 4] {
        let [color, decay, air, gain, depth, rate] = if self.play_motion && !self.motion.is_empty()
        {
            let i = self
                .motion
                .partition_point(|p| p[0] <= beat)
                .saturating_sub(1);
            let [_, c, d, a, g, h, r] = self.motion[i].map(|x| x as f32);
            [c, d, a, g, h, r]
        } else {
            [
                self.color, self.decay, self.air, self.gain, self.depth, self.rate,
            ]
        };
        let c = ((color + depth * (t * std::f64::consts::TAU * rate as f64).sin() as f32) / 100.)
            .clamp(0., 1.);
        [c, decay / 100., air / 100., gain / 6.]
    }
}
fn string(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    buf.resize(buf.len().next_multiple_of(4), 0);
}
enum Arg<'a> {
    S(&'a str),
    I(i32),
    F(f32),
}
use Arg::*;
fn packet(path: &str, args: &[Arg]) -> Vec<u8> {
    let mut b = Vec::new();
    string(&mut b, path);
    let mut tags = String::from(",");
    for a in args {
        tags.push(match a {
            S(_) => 's',
            I(_) => 'i',
            F(_) => 'f',
        })
    }
    string(&mut b, &tags);
    for a in args {
        match a {
            S(s) => string(&mut b, s),
            I(n) => b.extend(n.to_be_bytes()),
            F(x) => b.extend(x.to_be_bytes()),
        }
    }
    b
}
// NRT scores use length-prefixed OSC bundles and relative 32.32 times.
fn bundle(
    out: &mut impl Write,
    frame: u64,
    rate: u32,
    messages: &mut Vec<Vec<u8>>,
) -> io::Result<()> {
    let bytes = 16 + messages.iter().map(|m| 4 + m.len()).sum::<usize>();
    out.write_all(&(bytes as u32).to_be_bytes())?;
    out.write_all(b"#bundle\0")?;
    out.write_all(&((((frame as u128) << 32) / rate as u128) as u64).to_be_bytes())?;
    for msg in messages.drain(..) {
        out.write_all(&(msg.len() as u32).to_be_bytes())?;
        out.write_all(&msg)?;
    }
    Ok(())
}
fn score(
    file: File,
    def: &Path,
    s: &Snapshot,
    mask: u8,
    plan: RenderPlan,
    p: &Project,
    mut player: SongPlayer,
) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    let rate = plan.settings.sample_rate;
    let mut messages = vec![
        packet(
            "/d_load",
            &[S(def
                .to_str()
                .ok_or_else(|| bad("Invalid SynthDef path"))?)],
        ),
        packet("/g_new", &[I(100), I(0), I(0)]),
    ];
    let mut gates = Gates::default();
    let mut nodes = [0; NUM_LANES];
    let mut node = 1000;
    let mut controls = s.controls(0., 0.);
    let morph = &p.instruments.performance_morph;
    let bank = morph.to_bank();
    let pair = [bank.active_a, bank.active_b];
    let mut epoch = None;
    for frame in 0..plan.frames {
        if frame == plan.music_frames {
            player.evaluator.playing = false;
        }
        let (cv, retrigger, _, motion) =
            crate::gestures::step(&mut player, &p.patterns, &p.instruments.gestures);
        let state = crate::gestures::State::resolve(
            motion,
            morph.live_morph,
            pair,
            p.lane_mix.audible_mask(),
            false,
        );
        // Match the audition's 256-frame JACK blocks. rcMix accepts
        // an offset in samples; delay the voice only once.
        let offset = frame % 256;
        if frame < plan.music_frames
            && epoch
                .replace(cv.transport_epoch)
                .is_some_and(|old| old != cv.transport_epoch)
        {
            messages.push(packet("/g_freeAll", &[I(100)]));
            gates = Gates::default();
        }
        if offset == 0 {
            let next = s.controls(cv.beat, frame as f64 / rate as f64);
            if next != controls {
                controls = next;
                messages.push(packet(
                    "/n_set",
                    &[
                        I(100),
                        S("color"),
                        F(next[0]),
                        S("decay"),
                        F(next[1]),
                        S("air"),
                        F(next[2]),
                        S("level"),
                        F(next[3]),
                    ],
                ));
            }
        }
        let [color, decay, air, level] = controls;
        gates.step(
            &cv,
            retrigger,
            mask & !state.muted,
            &player.evaluator.config,
            |k, i, f, v| {
                if k == 0 {
                    messages.push(packet("/n_set", &[I(nodes[i]), S("gate"), F(0.)]));
                } else {
                    node += 1;
                    nodes[i] = node;
                    let channel = 2 * (mask & ((1u8 << i) - 1)).count_ones() as i32;
                    messages.push(packet(
                        "/s_new",
                        &[
                            S(&s.def),
                            I(node),
                            I(0),
                            I(100),
                            S("out"),
                            I(channel),
                            S("offset"),
                            F(offset as f32),
                            S("freq"),
                            F(f),
                            S("amp"),
                            F(v * 0.21),
                            S("color"),
                            F(color),
                            S("decay"),
                            F(decay),
                            S("air"),
                            F(air),
                            S("level"),
                            F(level),
                        ],
                    ));
                }
            },
        );
        if (offset == 255 || frame + 1 == plan.frames) && !messages.is_empty() {
            bundle(&mut out, (frame - offset) as u64, rate, &mut messages)?;
        }
    }
    messages.push(packet("/g_freeAll", &[I(100)]));
    bundle(&mut out, plan.frames as u64 + 64, rate, &mut messages)?;
    out.flush()
}
pub(super) struct Returns {
    audio: BufReader<File>,
    mask: u8,
    replace: u8,
    _work: tempfile::TempDir,
}
impl Returns {
    pub(super) fn prepare(
        project: &Project,
        plan: RenderPlan,
        player: impl FnOnce() -> SongPlayer,
    ) -> io::Result<Option<Self>> {
        let Some(path) = std::env::var_os("LEV_SC_STATE") else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        let s: Snapshot = serde_json::from_reader(
            File::open(&path).map_err(|e| bad(format!("SC snapshot {}: {e}", path.display())))?,
        )?;
        let mask = s.mask()?;
        if mask == 0 {
            return Ok(None);
        }
        let dir = path.canonicalize()?.parent().unwrap().to_owned();
        let root = std::env::var_os("LEV_SC_ROOT")
            .map(PathBuf::from)
            .ok_or_else(|| bad("Set LEV_SC_ROOT to the SuperCollider installation prefix"))?;
        let def = dir
            .join(format!("{}.scsyndef", s.def))
            .canonicalize()
            .map_err(|e| bad(format!("SC definition {}: {e}", s.def)))?;
        let work = tempfile::tempdir()?;
        let input = work.path().join("score.osc");
        let output = work.path().join("lanes.raw");
        score(
            File::create(&input)?,
            &def,
            &s,
            mask,
            plan,
            project,
            player(),
        )?;
        let channels = mask.count_ones() * 2;
        let lib = root.join("lib");
        let result = Command::new(root.join("bin/scsynth"))
            .env(
                "LD_LIBRARY_PATH",
                std::env::join_paths([lib.clone(), lib.join("x86_64-linux-gnu")])
                    .map_err(io::Error::other)?,
            )
            .args([
                "-i",
                "0",
                "-o",
                &channels.to_string(),
                "-z",
                "64",
                "-D",
                "0",
                "-R",
                "0",
                "-V",
                "-1",
                "-U",
            ])
            .arg(lib.join("SuperCollider/plugins"))
            .arg("-N")
            .arg(input)
            .arg("_")
            .arg(&output)
            .args([&plan.settings.sample_rate.to_string(), "raw", "float"])
            .output()
            .map_err(|e| bad(format!("Unable to run offline scsynth: {e}")))?;
        let log = format!(
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if !result.status.success()
            || ["FAILURE", "ERROR", "exception", "not found"]
                .iter()
                .any(|m| log.contains(m))
        {
            return Err(bad(format!(
                "Offline SuperCollider failed: {}",
                log.chars().take(600).collect::<String>()
            )));
        }
        let f = File::open(output)?;
        if f.metadata()?.len() < plan.frames as u64 * channels as u64 * 4 {
            return Err(bad("Short SC render"));
        }
        Ok(Some(Self {
            audio: BufReader::new(f),
            mask,
            replace: if s.replace { mask } else { 0 },
            _work: work,
        }))
    }
    pub(super) fn feed(&mut self, rack: &mut leviathan_dsp::SynthRack) -> io::Result<()> {
        let mut frame = [[0.; 2]; NUM_LANES];
        for (i, pair) in frame.iter_mut().enumerate() {
            if self.mask & (1 << i) == 0 {
                continue;
            }
            for v in pair {
                let mut b = [0; 4];
                self.audio.read_exact(&mut b)?;
                let x = f32::from_le_bytes(b);
                if !x.is_finite() {
                    return Err(bad("Non-finite SC return"));
                }
                *v = x.clamp(-8., 8.);
            }
        }
        rack.set_live_returns(frame, self.mask, self.replace);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Snapshot {
        Snapshot {
            active: true,
            lane: "6".into(),
            double: false,
            replace: true,
            color: 35.,
            decay: 55.,
            air: 20.,
            gain: 6.,
            depth: 0.,
            rate: 0.35,
            def: "rcMix".into(),
            motion: vec![],
            play_motion: false,
        }
    }
    #[test]
    fn selection_is_one_based_and_can_be_disarmed() {
        let mut s = example();
        assert_eq!(s.mask().unwrap(), 32);
        s.double = true;
        assert_eq!(s.mask().unwrap(), 96);
        s.lane = "7".into();
        assert_eq!(s.mask().unwrap(), 64);
        s.lane = "9".into();
        assert!(s.mask().is_err());
        s.active = false;
        assert_eq!(s.mask().unwrap(), 0);
    }
    #[test]
    fn modulation_starts_on_the_selected_colour_and_is_bounded() {
        let mut s = example();
        s.rate = 1.;
        s.depth = 100.;
        assert_eq!(s.controls(0., 0.)[0], 0.35);
        assert_eq!(s.controls(0., 0.25)[0], 1.);
        assert_eq!(s.controls(0., 0.75)[0], 0.);
    }
    #[test]
    fn motion_holds_and_can_be_bypassed() {
        let mut s = example();
        s.motion = vec![
            [0., 20., 40., 60., 6., 0., 0.],
            [2., 80., 70., 10., 3., 0., 0.],
        ];
        assert_eq!(s.controls(3., 0.)[0], 0.35);
        s.play_motion = true;
        assert!(s.mask().is_ok());
        assert_eq!(s.controls(1.999, 4.), [0.2, 0.4, 0.6, 1.]);
        assert_eq!(s.controls(2., 1.), [0.8, 0.7, 0.1, 0.5]);
        assert_eq!(s.controls(24., 1.)[0], 0.8);
        s.motion[1][0] = 0.;
        assert!(s.mask().is_err());
        s.motion[1][0] = 1.;
        s.motion[0][4] = 13.;
        assert!(s.mask().is_err());
    }
    #[test]
    fn score_uses_relative_sample_times() {
        let mut out = Vec::new();
        bundle(
            &mut out,
            24000,
            48000,
            &mut vec![packet("/g_freeAll", &[I(100)])],
        )
        .unwrap();
        assert_eq!(
            u32::from_be_bytes(out[..4].try_into().unwrap()) as usize,
            out.len() - 4
        );
        assert_eq!(&out[4..12], b"#bundle\0");
        assert_eq!(&out[12..20], &(1u64 << 31).to_be_bytes());
    }
}
