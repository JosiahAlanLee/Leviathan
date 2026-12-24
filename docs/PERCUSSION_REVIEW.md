# Bessel membrane and Beater impulse percussion

## Scope and status

This candidate integrates the two Rust engines submitted in
`apply_leviathan_bessel_beater_percussion.py` into current main, based on `e7f9966`.
Implementation: [`3d73031`](https://github.com/JosiahAlanLee/Leviathan/commit/3d730313a4807502cc67a418332586856ba8e0e0).
It includes PERC lane backends, Modular Studio nodes, persistent editors, project
validation and native WAV integration. Existing projects select Classic PERC
unless their percussion configuration explicitly selects a new backend. No new
tracker machine ID or SoundLink wire format is introduced.

This is a synthesis feature with authored voicing. The membrane uses Bessel-root
frequency relationships and selected modal families; cavity tuning, snare contact,
tension glide, shell coupling and pickup blends are approximations. The code does
not establish acoustic, hardware or external plug-in parity.

## Using the engines

Choose **Electro Percussion / PERC** for a lane or a step override, then open
**Percussion model…** in the Voice / Trig inspector. Select Classic, Scanned, Membrane FOF, Bessel membrane
or Beater impulse. Preset and model edits remain a draft until **Apply to lane**;
**Revert** restores the stored lane configuration. The window scrolls its model
controls while keeping Apply and Revert visible.

The compact lane membrane uses eight modes and outputs mono before mixer pan.
The full Modular Studio membrane uses twelve selected mode families and exposes
separate pickup outputs. Both have a strike-position pad with numeric radius and
angle controls. A lane's configuration also applies when a step on another
machine explicitly switches to PERC.

Beater supplies six phase-reset transient formulas: split-window warp, feedback
phase modulation, folded impulse, ByteBus XOR phase, hard sync, and a delayed
fracture rebound. Its transient excites a two-mode body. **Click decay** shows the
actual exponential time constant, `0.45 + 17.5 × knob²` milliseconds; it is not a
finite click duration. Feedback is inactive for Hard Sync and its model-editor
control is disabled in that mode.

### Triadex Muse

Open **Triadex Muse · shared clock** under any PERC lane. Turn on
**Follow transport**. Select one of the twelve supplied panels or use
**Edit taps** to change the interval switches A–D, feedback switches W–Z
and zero-code rest. Square output 0 keeps the oscillator silent. Values
1–8 mix it into that lane before the fader. Use a spare lane when possible.

One Muse clocks the whole project. The first half of each beat sets C½.
The rising edge advances the register and counters. Stopping playback or
rewinding resets the sequence. A forward seek resumes at the current clock
level without reconstructing the missed steps. The panel displays a sampled
view of the audio clock. Closing Canvas does not stop modulation.

With Canvas enabled on Linux, open **Triadex Muse / Lamp matrix**.
Choose one of eight simultaneous routes, then select a source, destination
lane, PERC macro and signed depth. A high lamp adds the depth after step
locks, with independent glide per route. A value of 0 preserves the original 8 ms smoothing. Values from 1 to 8000 ms set the time to cover about 63% of a change. Routes sum before clamping. The PERC
model's macro depth still applies. All 40 sources are available to every
route. Off and On are constants. C½, C1, C2, C4, C8, C3 and C6 follow
the clock. B1 through B31 show the shift register, newest first.

For the Return Current choir, Scanned lanes 8, 4 and 5 drive FOF lanes
2, 6 and 7 respectively. The source faders are down. Routes 1–3 move
vowel P6, routes 4–6 adjust scan warp and bow, and routes 7–8 vary
formant levels. Save the project to retain the current routes. Native WAV
export runs the lamp sequence. Live edits are not recorded as automation.
Heavy export requires disabling the Muse.

### Scanned

Choose **Scanned** in the PERC editor and apply it to a lane. A strike
moves a mesh of 128 masses. The solver advances at 1500 Hz while the note
pitch sets how fast the scanner reads the shape. Each lane has one mesh.
Subsequent strikes add energy to the same mesh. Bow pressure follows the
gate. Output is mono before mixer pan.

Try Möbius ring with Figure eight. The seam reverses displacement and
velocity across its two ends. The scan path sets where the pickup reads.
P0–P3 adjust coupling, centering, hardening and damping. P4 is bow pressure.
P5 warps Figure eight or changes the height of the Lissajous orbit.
P6 and P7 set the position and width of the next strike. Macro depth
controls how far lane knobs and locks move these base values.

For a vocal sound, put Scanned on lane 8 and turn its fader to zero.
Use the same triggers on lane 2 with Membrane FOF. Select Lane 8 as its
exciter, full external mix, gain 3, long grains and vowel morph. Lock
P6 on lane 2 to articulate vowels independently of the mesh.

On Linux start Symbios Canvas and launch Leviathan with
`LEVIATHAN_CANVAS=1`. Each Scanned lane gets a board. The pad controls
coupling horizontally and scan warp vertically. Use the selectors to
change the mesh and path. Save the project to retain the current values.
Live pad gestures are not recorded as automation. Use tracker locks for
repeatable changes. Native WAV export supports the mesh. Heavy does not.

### Membrane FOF

Choose **Membrane FOF** and **Apply to lane**. Note pitch sets the repetition
rate. Each hit excites four circular membrane modes. Strike radius changes
their relative weights. Peak displacement over each pitch period drives
three damped formant grains with a raised cosine attack and release.
The Ah, Ee and Oo buttons change only the center frequencies.

With an external exciter, **Match exciter level** trims hot signals before
Input gain. It follows absolute amplitude with an 8 ms attack and 250 ms
release, leaving quiet tails at or below unity gain. New lanes enable it.
Older projects retain manual gain until you tick the box. Revisit any
manual cuts you made for a loud source such as the Muse square wave.

For a Möbius exciter, Circular and Figure eight read two laps per pitch
period. Displacement reverses on the second lap, including interpolation
across both seams.

| Lock | Control | Full range |
| --- | --- | --- |
| P0 | F1 | 100–1400 Hz |
| P1 | F2 | 350–3500 Hz |
| P2 | F3 | 900–6000 Hz |
| P3–P5 | F1, F2, F3 levels | 0–1 each |
| P6 | Shared bandwidth | 25–450 Hz |
| P7 | Membrane decay at strike | 0.04–3 seconds to −60 dB |

The editor sets the base values. The lane and step inspectors display the
mapped centers, bandwidth and decay. Set macro depth to 1 for full travel
or 0 to hear just the base settings. Changes to centers, levels and width
apply to subsequent pulses. Decay and strike radius apply on the next hit.
The original membrane voice holds up to four overlapping groups per lane. If a rapid retrigger
finds all four busy, it skips a pulse to preserve existing tails. At high pitch
the grain duration is capped at 3.9 periods, which broadens narrow bands.

Enable **Long grains** for up to eight overlapping groups. The effective
bandwidth falls to 40% of the selected width. The cap rises to 7.9 periods.
With **P6 vowel morph**, P6 moves through Ah, Ee and Oo at 0, 0.5 and 1.
Set bandwidth in the editor. At full macro depth the vowel supplies the
centers and P0–P2 trim them. The glide takes about 26 ms per time constant
and preserves phase. The extended modes update sounding resonators too.

To play Aquifer through FOF, route **Probes Dry** to lane 8 audio return in
Replace mode. Lower lane 8's fader to zero. On a different PERC lane choose
Membrane FOF, set **Exciter** to Lane 8 and **External mix** to 1. Start with
**Input gain** at 0.5. Trigger the FOF lane to open its membrane envelope.
The resonators receive the signed stereo average after the Modular Studio
return and before inserts and faders, delayed by one sample. With a silent
source, new hits at full external mix make no sound. Reduce the mix to blend
the membrane back in. Save both the routing and lane settings in the project.

FOF runs in the native lane and WAV renderer. Heavy export and Modular
Studio do not provide this engine.

### Macro knobs and step locks

The eight existing PERC macro slots retain their IDs and default values. The
selected backend changes their labels and interpretation:

| Slot | Classic | Bessel membrane | Beater impulse |
| --- | --- | --- | --- |
| P0 | Decay | Decay | Body decay |
| P1 | Mode | Strike radius | Algebra |
| P2 | BodyTune | Air cavity | C:M ratio |
| P3 | Snappy | Snare | Click mix |
| P4 | MetalSpread | Rim asymmetry | Body character |
| P5 | BandTone | Hardness | Algebra index |
| P6 | Drive | Shell mix | Feedback |
| P7 | PitchEnv | Tension glide | Pitch sweep |

For the new models, continuous macros offset the stored model relative to the
original PERC macro defaults; **Macro depth** scales both lane-knob and step-lock
changes. A depth of zero leaves the stored model unchanged. Beater's Algebra is
discrete: with depth above 0.05, moving P1 more than 0.08 away from its default
0.10 selects one of six equal normalized ranges; the default neighborhood retains
the stored algebra. Feedback has no effect while the resulting algebra is Hard
Sync, including when selected by a lock.

The PERC lane backend changes only when selected explicitly. Switching backend
clears its previous voice state; editing parameters within one backend preserves
its current tail. Reset retains the configured backend and clears running state.

## Modular Studio and stereo behavior

The module menu includes **Bessel Modal Membrane + Shell** and
**Beater-Algebra Transient Impulse**. Starter patch **5 · Beater → Bessel Sympathetic
Drum Rig** sends a Beater transient into a full membrane, with tracker gates and
ByteBus/Namagiri modulation. Use Fit patch for the whole graph and Focus selected
for detailed wiring.

The channel mapping is explicit and audible:

| Port | Channel meaning |
| --- | --- |
| Membrane Center L / Rim R | Center pickup on left, rim pickup on right; levels and timbres can differ. |
| Membrane Center | Center pickup duplicated to both channels. |
| Membrane Rim | Rim pickup duplicated to both channels. |
| Membrane Excite In | `(L+R)/2` becomes one excitation force. |
| Beater Drum Out / Click Spike | Each output is mono duplicated to both channels. |
| Membrane bypass | Preserves the incoming dry stereo pair. |

No channel rebalance is applied to the full membrane. Use the separate pickup
outputs when a patch needs a centered mono source.

The runtime admits up to **four full membranes**, counting bypassed nodes. A fifth
is rejected before execution. Membrane storage belongs to stable node IDs, so
reordering or removing another node cannot transfer its ringing state. Direct
tracker gate connections preserve adjacent-note and ratchet retriggers even while
the gate stays high. Other lanes' retrigger events do not trigger the module.

Stored base-frequency ranges are **22–1800 Hz** for Bessel and **24–3200 Hz** for
Beater. Editors cover those full ranges and do not clamp a valid saved value merely
because a control is drawn. Parameter validation rejects non-finite or out-of-range
stored values rather than silently repairing the sound.

## Defects corrected from the submission

| Finding | Correction and evidence |
| --- | --- |
| Installer expected the old monolithic patch runtime. | Ported nodes into the current graph model, compiler, runtime and editor. |
| Installer dry-run could mutate a linked worktree's real index/HEAD. | Did not execute that workflow. Extracted literal source and applied reviewed file changes directly. The supplied installer is not part of this feature. |
| Beater body gain rose about 6 dB for every doubling of sample rate. | Scaled body excitation by `48000 / sample_rate`, preserving the 48 kHz reference. Quiet body-tail RMS is 0.02941925 at 48 kHz, 0.02941913 at 96 kHz and 0.02941519 at 192 kHz. |
| Changing an exhausted ordinary Beater to Fracture could produce a new strike. | A pending rebound is armed only by a positive Fracture trigger, consumed once and canceled when leaving that algebra. Retrigger schedules replace the previous pending event. |
| Muting snare wires froze their envelope and filter history. | Muted state now decays and inactive filters clear; restoring wires after the regression's ten-second mute produces exact silence. |
| Shell depth and wall filters depended on samples rather than time. | Delay and attenuation scale from the 48 kHz reference; bounded storage covers processing through 384 kHz. The one-sample causal minimum remains. |
| `bessel_j(255, x)` could panic or loop indefinitely. | Bounded wider induction range, with high-order regressions. |
| Idle full membranes processed all modes continuously. | Fresh voices return immediately; spent voices retire after all modal, wire, filter and delay state becomes inaudible. |
| Slot assignment followed execution order. | Stable node-ID ownership with removal/reuse and reorder/bypass regressions. |
| Gate-edge-only handling lost held-gate retriggers. | Direct source-rail retrigger events are handled explicitly. |
| Narrow inspectors and pitch sliders could expand or alter stored settings. | Bounded responsive controls, complete pitch ranges and edit-only clamping. |
| Heavy export would have substituted Classic PERC. | Explicit rejection of active new backends; error directs native WAV or an explicitly selected Classic backend. |

The supplied `RMS < 0.45` test failed on its own Concert Kettle voicing
(approximately 0.484 RMS). That ceiling did not demonstrate passivity. The corrected
suite instead checks the recorded 48 kHz pickup levels, finite/bounded output,
mean bias and actual unforced decay at maximum decay/reflection with several
fundamentals. The tested extreme networks drained after forcing stopped. These
regressions are not a mathematical proof of passivity under every parameter
trajectory. Existing gain and center/rim balance were preserved.

Across the six Beater presets, fixed and submitted 48 kHz renders were bit-identical
at 24, 110, 440 and 3200 Hz with repeated strikes. The membrane reproduces all six
original 48 kHz per-pickup reference RMS pairs. The intended changes occur at other
sample rates and in previously faulty state transitions.

## Export and compatibility

Native WAV export initializes the same PERC settings and graph runtime as live
playback. Regression coverage compares save/reload and live/native-WAV samples
exactly at all supported export rates: 44.1, 48 and 96 kHz. It includes active new
backends, PERC machine overrides, macro locks, held gates and retriggers.

Heavy/Pure Data has no implementation of these new voices. It rejects a new
backend on a PERC lane default or an active PERC step in the selected pattern or
chain before creating output. Dormant settings on non-PERC lanes remain stored
and are accepted when the export never uses them. Selecting Classic explicitly
also permits export. Enabled nonempty Modular Studio graphs remain unsupported
by Heavy under the existing rule.

The new control message is `AudioCommand::SetPerc`. No new keyboard shortcut is
introduced; the existing Voice / Trig and F8 / Shift+F8 workflows apply.

## Verification and resource measurements

The local Linux workspace gates pass with zero compiler warnings:

```sh
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

The current suite contains 956 passing Rust tests and three existing ignored
probes. The focused regressions cover DSP rate/state behavior, lane resets and
locks, project persistence, graph admission/ownership, CV/ByteBus wiring, explicit
stereo mapping, UI bounds, native WAV equality and Heavy rejection.

The compact membrane is 384 bytes; the full membrane is 16,616 bytes. The six-lane
`SynthRack` is 262,256 bytes on this 64-bit target, 112 bytes above the previous
256 KiB bound. Its compile-time budget is now 258 KiB, retaining the complete
rate-scaled delay capacity. Against the same compiler's baseline build, the rack and optional release-tail
storage each grow by 2,256 bytes. `PatchState` grows from 171,384 to 238,888 bytes
(+67,504); its four full membrane slots account for 66,464 of those bytes and are
present even when no membrane node uses them. The existing external Séance rows
remain 1,264,448 bytes. These are fixed object sizes, not total process memory.

### Release runtime probe

The reproducible [percussion runtime probe](../tools/percussion-runtime-probe/README.md)
calls the actual rack/graph APIs and guards allocations across first attacks,
release settling, warmup and rendering. On the virtualized AMD EPYC 9V45 host,
three rounds of 256-device-frame blocks gave the following median per-round mean
block-budget use:

| Workload | 48 kHz direct | 96 kHz direct | Simulated 96 kHz device / 192 kHz DSP |
| --- | ---: | ---: | ---: |
| Six compact Bessel lanes, musical | 6.30% | 12.44% | 24.52% |
| Six Beater lanes, musical | 4.25% | 8.37% | 16.20% |
| Four full membranes, musical | 5.95% | 12.51% | 24.05% |
| Four membranes + four Beaters, musical | 10.91% | 21.53% | 44.12% |
| Four membranes + four Beaters, alternating-sample triggers | 14.23% | 27.63% | 56.76% |

All 368,640 measured blocks and guarded setup renders had zero allocations,
reallocations, deallocations and non-finite outputs. However, 157 wall-time blocks
exceeded their nominal deadline, with a worst observed 33.862 ms on this shared
host. This does not certify glitch-free playback. Graph rows exclude a simultaneous
six-lane rack; doubled-rate rows exclude a resampler and do not represent an
available global 2× host mode. The heaviest measured doubled-rate case had a
median per-round p95 of 1.645 ms against a 2.667 ms device-block budget.

### Listening examples

Generate the same deterministic demos locally:

```sh
cargo run --release -p leviathan-dsp --example percussion_demos -- /tmp/percussion-demos
python3 tools/percussion-runtime-probe/run_probe.py --repo . --out /tmp/percussion-timing
```

The two 18-second preset tours allocate three seconds per preset, with strikes at
0.100, 0.450 and 0.800 seconds within each section, A2/110 Hz, and normalized
velocities 0.45, 0.75 and 1.0. The compact tour is mono; the Beater tour is mono.
The eight-second full membrane demo combines direct strikes and external Beater
transients, preserving center-left/rim-right. Every demo uses the same 0.70 gain
on both channels, without normalization or added master processing. Exact event
schedules and per-channel metrics are written alongside the WAV files.

The separate excitation-only diagnostic is much quieter with the selected short
transient and unity connection: center RMS 0.000562, rim RMS 0.000342 over eight
seconds. Its level has not been boosted. The primary full-membrane example contains
direct strikes explicitly; it is not evidence that those transients alone produce
its output level. These are direct DSP-voice renders, not complete tracker mixes.

Native Xvfb/Lavapipe review checks window rendering and interaction without a
physical audio device. Desktop timing and an Android build do not establish
Pixel/Samsung audio deadlines or physical-device listening quality.

## FPGA and Muse ByteBus

Choose FPGA in the PERC editor. Each active voice clocks 32 logic blocks eight
times per sample. The five programs are models, with no hardware parity claim.
On Linux set `LEVIATHAN_CANVAS=1` with Canvas running. X controls die stress,
Y controls PWM width. Program and hard sync are independent of the pad.

P0–P7 adjust stress, oscillator B ratio (0.5–2.5), PWM width, ladder error,
16-bit LUT XOR, attack, release and level. A lock offsets the saved base
relative to the normal PERC knob center. Macro depth scales that movement.
Use Carry fault folder to hear P0 interrupt the adder. For a smooth approach
to the fault threshold, route Muse C2 to P0 with a few hundred ms of glide.
The square output may stay silent.

The Muse bank selector replaces the rack's internal ByteBus input while
the Muse follows a running transport. Off preserves normal input. Banks 1–5
send lamp indices 0–7 through 32–39, lowest index on bit 0. The ninth wire
is high during the first half of each beat. Clocked receivers latch on the
rising edge. Direct readers see current bits. Existing reset and lookup
settings still apply to the rack register. This does not transmit over a
physical interface or rewrite incoming SoundLink packets.

### Clocked logic rewriting

Select a Muse ByteBus bank and enable **ByteBus → LUTs** on an FPGA lane
(or choose ByteBus under LUT source in Canvas). The switch defaults off.
The lane samples the routed byte on each rising edge, even between notes.
Each active programmable slice XORs its factory truth table with the byte
rotated right by the slice index in rows 0–7 and its bit reversal in rows
8–15. Repeated words are stable. Zero restores the factory tables.
The manual P4 mask remains downstream. The dedicated carry slices stay
intact, so the adder-only Super NCO has no programmable rows to change.

Active voices bridge a change over 2 ms without retriggering the envelope
or resetting oscillator phase. Transport stop or reset clears the write.
With Muse off the lane can still read another clocked rack source.

### Multiple FPGA exciters

With ByteBus rewriting on, select **LUT input** on each FPGA lane in
PERC or Canvas. Routed bus (default) keeps the existing lane and rack
routing. Muse 1–5 read independent eight-bit banks from one running Muse
on the same rising edge. Direct taps bypass the global bank selector and
rack lookup. They clear when the Muse stops, even with an external bus
connected. The global Muse output can stay off.

For fully filtered voices, choose a separate FPGA source on each FOF lane,
set blend to full and turn the source faders down. FOF reads pre-fader.
