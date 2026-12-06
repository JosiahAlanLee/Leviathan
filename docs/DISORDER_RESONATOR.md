# Disorder Resonator

Disorder Resonator is a Patch Studio instrument with 32 coupled complex
resonators. A strike or external signal enters selected sites; two pickups read
the resulting motion. Coupling changes how energy travels between sites, while
seeded disorder detunes the individual sites. Every strike on a node shares its
existing body and tail. Changing pitch retunes that body.

The implementation is original Rust in
[`disorder_resonator.rs`](../crates/leviathan-dsp/src/disorder_resonator.rs).
It draws on finite disordered-operator ideas reviewed in `openai/math`; it does
not implement that collection's infinite-lattice proofs. A 32-site body always
has a finite, discrete set of modes. Concentration of energy in a few sites can
be explored here without claiming an infinite-system phase transition or a new
mathematical result. [Provenance](../CLEANROOM.md#disorder-resonator).

## Start playing

In Patch Studio, choose **Starter Patches → Disorder Resonator · tracker
strikes**. The preset connects tracker lane 1's pitch, gate and velocity to the
body, and sends its stereo output to lane 4 with the return mode set to Replace.
Lane 4 retains its mixer path. This preset uses Composition mode.
For an isolated audition, set lane 1's audio level to zero and lane 4's level to
one; lane 1's notes still supply pitch, gate and velocity. The included example
already has these mixer settings.

To build a patch manually, choose **+ Synths & Capture → Disorder Resonator ·
32-site body**. Connect a gate to Strike and Audio to a lane return or the
master AUX return. A newly added node uses the normal Free policy. An audio
source connected to Excite L/R can also drive the body continuously.

The default centre is 261.62558 Hz. The V/Oct inlet transposes the displayed
centre, with 0 V leaving it unchanged. With coupling and disorder both zero, the
body follows a sinusoid at that frequency. Otherwise it is a reference centre:
the individual resonances differ, and it is not the lowest mode or a guaranteed
perceived fundamental.

The default distance between excitation and pickups can give a slow bloom.
For a more immediate attack, put Excitation Position and Pickup Centre at the
same location before striking, then separate them to explore propagation.

The editor exposes topology, seed, excitation and pickups, together with a live
view of relative site energy. That display shows internal state energy, not the
loudness of a pickup or a left/right balance meter.

### Included demonstration

[`disorder-resonator-demo.leviathan.json`](../examples/disorder-resonator-demo.leviathan.json)
has four 32-row patterns at 108 BPM. Lane 1 supplies visible notes and control
events with its own audio level set to zero; lane 4 plays the body, centred and
without mixer effect sends. A validator warning named `silent_lane_with_notes`
is expected for this intentional control lane.

| Pattern | Variation |
| --- | --- |
| 00 | Grid, C4 centre, 3 s RT60, coincident pickups |
| 01 | Pickup separation 0.35 |
| 02 | Excitation moves 0.3 to 0.7 and coupling 0.6 to 0.75 over four beats |
| 03 | Disorder moves from 0.15 to 0.75 |

The example uses strikes, allowing its excitation to be reconstructed from the
score. All parts share the same body rather than launching separate note voices.

## Controls and addresses

The following IDs address this patch node in named score controls and morphs.
The ordinary note lane SoundLock still belongs to its selected tracker voice.

| ID | Named key | Range | Default | Effect |
| --- | --- | --- | --- | --- |
| `0xE00` | `disorder.base_hz` | 20–2,000 Hz | 261.62558 | Nominal centre before V/Oct |
| `0xE01` | `disorder.coupling` | 0–1 | 0.6 | Neighbor coupling |
| `0xE02` | `disorder.disorder` | 0–1 | 0.35 | Seeded site detuning |
| `0xE03` | `disorder.decay_s` | 0.05–20 s | 4 | Amplitude decay to −60 dB |
| `0xE04` | `disorder.excite_position` | 0–1 | 0.2 | Strike and left-input position |
| `0xE05` | `disorder.excite_width` | 0–1 | 0.08 | Excitation profile width |
| `0xE06` | `disorder.pickup_position` | 0–1 | 0.5 | Centre of both pickups |
| `0xE07` | `disorder.pickup_spread` | 0–1 | 0 | Separation of the pickups |
| `0xE08` | `disorder.input_gain` | 0–2 | 1 | External drive before decay normalization |
| `0xE09` | `disorder.strike_level` | 0–1 | 0.8 | Strength of subsequent strikes |
| `0xEFF` | `disorder.output_gain` | 0–2 | 1 | Host gain on the audio return |

Strike level takes effect on the next strike. Other scalar parameters update
the current body. Score and morph overlays operate on effective parameters;
the authored settings remain saved separately. CV offsets are applied afterward.
Topology and seed are saved editor settings; they are not scalar control IDs.
Their edits preserve the ringing state while changing subsequent evolution.

### Ports

| Input | Name | Contract |
| --- | --- | --- |
| 0 | V/Oct | Transposes the centre; unpatched is 0 V |
| 1 | Strike | Rising gate produces one strike; tracker retriggers are forwarded |
| 2 | Excite L/R | Stereo external excitation, with no dry signal mixed into this output |
| 3 | Strength | 0–10 V becomes 0–1 strike strength; unpatched is full strength |
| 4 | Coupling CV | Adds V/10 to coupling, clamped to 0–1 |
| 5 | Disorder CV | Adds V/10 to disorder, clamped to 0–1 |
| 6 | Excite position | Adds V/10 to excitation position, clamped to 0–1 |
| 7 | Pickup position | Adds V/10 to pickup centre, clamped to 0–1 |
| 8 | Reset | Rising gate clears this body's state |

Output 0 is stereo Audio. Output 1 is Energy CV:
`10 * clamp(sum_of_site_energies, 0, 1)` volts. This is squared complex state
amplitude, rather than the instantaneous power of either audio pickup.

A held Strike gate does not repeatedly excite the body. Gate-off leaves the
tail decaying. Named Trigger adds a strike, and named Reset clears the body.
When Reset and Strike coincide, Reset wins for that sample.

## Position and stereo behavior

Chain connects sites 0 through 31. Ring also connects site 31 to site 0; positions
0 and 1 identify that same site. Grid has four rows of eight sites, with horizontal
and vertical neighbor connections. Its position control follows a serpentine
path: the first row runs left to right, the next right to left, and so on.
Excitation width follows this site order, rather than a circular distance across
the grid drawing.

Exciters use triangular, L2-normalized weights. At width zero they interpolate
the nearest two sites; width one covers the body. A full-strength strike adds a
state vector with norm `strike_level`, independent of its position or width.
Strikes add to an existing tail and may reinforce or cancel parts of it.

External L enters at `excite_position`; external R independently enters at
`1 - excite_position`. Both drive the same body. They are not averaged first,
but overlapping antiphase drives can cancel physically. Each has gain
`input_gain * (1 - damping)`. This normalization keeps the bounded-input state
bound independent of the selected decay; it is not an automatic loudness match
between different timbres. Broadband excitation can be much quieter than a
strike, especially at long decay times. The drive is normalized for bounded,
resonant input; it is not an envelope follower that boosts a quiet source.

Pickups use normalized two-site interpolation at
`pickup_position - pickup_spread / 2` and
`pickup_position + pickup_spread / 2`, with each position clamped to 0–1.
**The default spread is zero and the two outputs are exactly identical.**
Separating the pickups deliberately changes stereo level and timbre because
they read different parts of the body. There is no automatic channel balancing.
On the ring, endpoints coincide: a centre of 0.5 and spread of 1 returns both
pickups to that same location.

After initial setup, pickup position, spread and topology edits crossfade the
observation weights with a fixed **5 ms one-pole time constant**. This deliberately
softens audio-rate pickup CV. The crossfade is convex, so its weight norm never
exceeds one; moving between distant pickups can temporarily attenuate the
output. It does not change the stored body energy. Initial setup and Reset adopt
the requested pickups immediately. Sample-rate changes preserve the current
weights and update the smoothing coefficient. Pitch, coupling, disorder,
excitation and strikes have no additional smoothing in this processor.

## Tail, transport and ownership

Up to two Disorder nodes fit in a patch, including bypassed nodes. Each owns its
body by stable node ID. Reordering nodes or changing unrelated cables preserves
that ownership. Removing a node or reusing its processor slot clears the old
body. Bypass clears its ringing state and produces a silent return; it does not
pass external excitation through as dry audio.

Free mode continues processing while transport is stopped. Composition mode
suspends the body, including its decay, and fades the audible return over four
milliseconds. Resume continues the retained state with a short fade in. An
explicit Reset is separate from suspension. See the shared
[score-control transport policy](score-controls.md#transport-policy).

Saved projects retain the seed, topology, controls and routing. Internal ringing
state is reconstructed from playback events rather than serialized as a tail
snapshot. Repeatable rendering requires the same excitation and event history.
The node runs in native playback and native WAV/stem rendering. Heavy export
currently rejects active Modular Studio graphs, including this instrument.

## Numerical model and limits

Let `c` be coupling, `d` disorder, and `A` the selected adjacency matrix. The
underlying finite Hermitian generator, in Hz, is

\[
H=f_c\left[\operatorname{diag}(1+0.4d\,\xi_j)
 + \frac{0.3c}{d_{\max}}A\right],
\]

where seeded offsets have zero mean and absolute value at most one, and
`d_max` is two for Chain/Ring or four for Grid. The seed uses Leviathan's existing
`lowbias32`. Each audio sample uses a symmetric split of diagonal and disjoint
two-site rotations, followed by homogeneous damping and injection. It is a
second-order approximation to the continuous generator, so coupled modal
frequencies can differ between sample rates.

The damping factor is

\[
\rho=\exp\left(-\frac{\ln 1000}{f_s T_{60}}\right).
\]

An unforced body's vector norm falls by 60 dB in `decay_s`; its summed squared
state falls by a factor of one million. Individual pickup envelopes can beat
and fluctuate during that decay. The f64 rotations preserve norm before
roundoff, even when parameters change. Injection and output controls remain
separate: repeated coherent strikes can build amplitudes above one. There is no
hidden normal-audio limiter or per-sample loudness renormalization in this node.

The core accepts 8–384 kHz sample rates. After pitch transposition, its centre is
bounded to 1–20,000 Hz and then limited to

\[
f_c\leq\frac{0.45 f_s}{1+0.4d+0.3c}.
\]

This keeps the sum of static rotation-angle bounds at most 0.9 pi per sample.
High notes can therefore stop tracking further upward transposition when that
guard is reached. Rapid modulation still generates sidebands; norm preservation
is not an antialiasing guarantee. Abrupt topology, seed or pickup changes can
also produce audible transitions. Invalid saved parameter values are rejected
by project/graph validation; the core separately sanitizes invalid floating
inputs as a last safeguard.

Storage and loops are fixed capacity. Coefficients and spatial profiles are
cached until their controls change; continuously moving these controls costs
more than sustained playback. No eigensolver, heap allocation, lock or I/O runs
inside this processor. Site snapshots are assembled at host telemetry time.

## Verification record

The Linux x86_64 build was checked with Rust 1.100.1, based on main `b096620`
with this feature applied. All four repository gates passed with zero compiler
warnings: `cargo check -p leviathan-core --no-default-features`,
`cargo check -p leviathan-dsp --no-default-features`,
`cargo build --workspace --all-targets`, and `cargo test --workspace`.
The workspace reported **1,795 passed, zero failed, four existing ignored**.

The new host regression saves and reloads a real project and compares native
master and lane-stem samples against Float32 WAV exports at 44.1, 48 and 96 kHz.
It also exercises the actual host callback with block sizes 1, 127 and 1,024 at
48 kHz. Those comparisons are sample-exact and require audible, distinct stereo
pickups, equal channels at zero separation, and a Free-mode export tail.

The headless egui test clicks the real topology selector in a 420-point-wide
inspector, verifies the saved graph change, and selects energy telemetry by node
ID. A native X11 window could not be opened because local socket creation was
blocked in the execution environment. No physical audio-device scheduling or
hardware audition is claimed.

The regression suite covers analytic uncoupled and coupled-ring motion, RT60,
energy contraction under structural edits, spatial normalization, stereo drive,
repeatability, invalid inputs, ownership, retriggers, resets and transport.
The [modular runtime probe](../tools/modular-runtime-probe/README.md) contains
one-body, two-body, continuously modulated and eight-control-overlay fixtures
with heap instrumentation. Its native path is a synthesis computation
measurement, not a physical audio-device scheduling guarantee.

### Optimized throughput and allocation measurements

The [raw measurements](../tools/modular-runtime-probe/results/disorder-linux-2026-12-06.txt)
record 120 render cases at 48 and 96 kHz, using 64-, 128- and 256-sample blocks.
Each case renders 96,000 measured frames after 8,192 warmup frames; 48 kHz has
three repetitions and 96 kHz has one. All measured render, installation,
reinstallation, parameter-edit and reset windows recorded **zero allocations,
deallocations and reallocations**. Host construction precedes those windows.

At 48 kHz with 128-sample blocks, the following mean times span the three runs.
The nominal block duration is 2,666.7 microseconds. Native computation includes
the probe's six active tracker lanes, transport, mixer, delay/BEND and master
processing; it excludes CPAL, MIDI, command delivery and telemetry publication.

| Fixture | Graph mean, microseconds | Native mean, microseconds | Worst run's native p99, microseconds |
| --- | ---: | ---: | ---: |
| Patch disabled | 9.3–10.3 | 442.7–470.1 | 796.1 |
| One Chain body | 64.5–76.7 | 540.2–635.7 | 2,104.0 |
| Ring and Grid bodies | 126.0–134.3 | 605.4–636.9 | 1,199.3 |
| Two bodies, continuous CV modulation | 308.1–316.1 | 780.5–856.2 | 1,420.4 |
| Two bodies, eight named control overlays | 334.7–351.8 | 896.3–977.9 | 2,045.5 |

At 96 kHz/128 samples, the two modulated bodies averaged 315.5 microseconds in
the isolated graph and 821.2 microseconds in native computation; the eight-
overlay case averaged 338.7 and 930.4 microseconds respectively. The nominal
block duration there is 1,333.3 microseconds.

Some measured blocks exceeded their nominal duration: 68 of 78,750 blocks at
48 kHz and 131 of 26,250 at 96 kHz across all fixtures and scopes. The native
disabled-graph baseline also exceeded budget. Keep those scheduling outliers
alongside the mean times: these measurements establish useful throughput and
heap evidence, not a guarantee of glitch-free operation on an audio device.
