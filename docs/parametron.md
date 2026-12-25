# Parametron Ring

Eight pumped coils that ring and remember a byte. Open [Majority](../examples/parametron-majority.leviathan.json) and play the chain, or choose **Patch Studio → Starter Patches → Parametron Ring · Namagiri votes**. To add one to your own patch, use **+ Synths & Capture → Parametron Ring**.

## How it works

Eiichi Goto built the parametron in 1954 as a logic element for computers. It is a tuned circuit whose inductance is pumped at twice its own frequency. Past a threshold it rings at half the pump frequency, an octave below, and it can do so in two phases half a cycle apart. The phase it settles into is one bit, and it holds that bit for as long as the pump runs.

To write a new bit, the pump rests and the core falls quiet. As the pump returns, whatever small signal is in the core decides which phase grows. Add several signals and the core takes their majority.

This module has eight cores in a ring. On each **Quench**:

1. All eight cores rest for **Rest** milliseconds.
2. They restart in three groups, half a rest apart, so neighbours never restart together.
3. Each core adds up its ByteBus bit, **Vote** × its two neighbours and **Memory** × its own last bit. The sign wins. A tie is settled by noise.

The noise is seeded, so a render always repeats.

## Hearing the byte

With **Pairs** on, two cores share each harmonic: bits 0–1 the first, 2–3 the second, 4–5 the third and 6–7 the fourth. Equal bits add. Opposite bits cancel.

| Byte | Sounding harmonics |
|---|---|
| `FF` or `00` | 1, 2, 3, 4 |
| `AB` | 1 |
| `AF` | 1, 2 |
| `AA` | none |

Cancelling is complete at **Width** 0. Wider settings leave an out-of-phase remainder at the sides, which disappears in mono.

With **Pairs** off every core gets its own harmonic, 1 to 8. The byte is still stored and sent out, but you will barely hear it change, because the ear mostly ignores the phase of steady harmonics.

With **Spread** at 0 all eight cores share one pitch, and the level follows the size of the majority.

## Controls

| Control | Effect |
|---|---|
| Drive | Pump depth. The cores ring by themselves above 2 ÷ Ring; more drive starts them faster and louder. |
| Ring | How long a core rings on, and how little drive it needs. |
| Vote | Negative values make neighbours disagree. |
| Bite | 0 hears the smooth flux, 1 the peaked coil current. |
| Tilt, Width, Gain | Level of the upper harmonics, stereo spread and output. |

Below threshold the module is a resonator: play audio into **Excite In** and the cores echo it. Low notes and low drive take longer to settle, so allow more time between quenches there. Cores tuned above 5 kHz stay silent.

## Jacks

| Input | |
|---|---|
| Excite In | Audio that drives every core |
| Quench | A rising edge starts a new vote. Unpatched, a clocked ByteBus quenches the ring itself |
| V/Oct | 0 V plays Base Hz |
| Drive CV, Vote CV | Add 0.1 per volt |
| ByteBus | One vote per core, latched at the quench |

| Output | |
|---|---|
| Audio | Stereo |
| Phase Byte | The stored byte. Its clock rises when the ring settles |
| Tally | −5 to 5 V: how lopsided the vote was. 0 V is four against four |
| Settled | High once every core has decided |

Patch **Phase Byte** into another ring's **ByteBus** and that ring votes on the first one's decision. *Majority* chains three this way.

The [iron pond](visual-composition.md#iron-pond) can write the byte for you, from coils that silt up on screen.

## Provenance

An original behavioural model of pumped, saturating tuned circuits, written from the published principle (Goto, *Proceedings of the IRE* 47(8), 1959). It is not a model of a particular machine, and hardware parity has not been established.
