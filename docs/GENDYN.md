# GENDYN stochastic oscillator

Open [Twelve Hinges](../examples/gendyn-demo.leviathan.json) in the native tracker and play the chain. The same 32 rows run three times. Listen for the change in the low C as the breakpoints keep moving. The upper answer sits slightly right and a ByteBus-controlled voice sits slightly left. No effects or sample banks are required.

Select **GEND** (machine 36, slug `gendyn`) or **+ Synths & Capture → GENDYN** in Patch Studio. Both use the same original Rust oscillator. This is a pitch-normalized interpretation of dynamic stochastic synthesis, with no SuperCollider source or binary dependency.

## Playing the walks

Twelve straight segments initially trace a rounded sine-like cycle. At each wrap the eleven interior heights and twelve positive durations can take independent random steps. A step that exceeds its range reflects inward. The endpoints stay at zero. Scaling phase by the sum of the durations fits every new shape into one period. The period stays tuned even when the strongest audible component moves away from the fundamental.

| Slot | Control | Effect |
|---|---|---|
| 0 | Amp walk | Height step size, squared for fine control near zero |
| 1 | Time walk | Duration step size, also squared |
| 2 | Memory | High values weaken the pull toward the starting shape |
| 3 | Amp law | Uniform, triangular, sparse or binary, in four equal zones |
| 4 | Time law | Same choices, independent random stream |
| 5 | Bus depth | Zero ignores ByteBus. At full depth the word controls both walks |
| 6 | Seed | 65,536 starting pairs of deterministic streams. A change takes effect at a non-held wrap |
| 7 | Release | Gain release time constant from 3 to 803 ms with a squared response |

A sparse step moves on approximately 17.5% of draws. Binary steps always move by the selected amount with random sign. Turn a walk down to zero to stop that axis, including its random stream. With Bus depth at zero, locking both walks to zero holds the current shape. Try a short burst of binary height changes, then hold the result over a melodic passage.

The low nibble drives amplitude and the high nibble drives duration. In each nibble the bottom two bits select 0, 1/3, 2/3 or full walk amount, blended with the knob before squaring. The top two select the law in table order when depth reaches 50%. With full depth, 0x03 moves heights only, 0x30 moves durations only, 0xFF drives both with binary steps, and a connected 0x00 holds both. An absent bus leaves the knobs in charge.

## Patch Studio

Pitch is 1 V/oct with 0 V at C4. Gate is open when unpatched. It controls amplitude with a short attack and the selected release. The oscillator continues evolving behind a closed gate. Amp and Time CV add 0.1 per volt before bus blending. Hold at 1 V or above stops both walks while phase and envelope continue. A rising Reset clears the oscillator including its filter history and returns to the seeded starting cycle.

Audio is mono on both sides before host mixing. Cycle is a one-sample gate at each wrap. Point 1 is the first interior height scaled to ±5 V. Try routing Point 1 to another oscillator's Time CV, or Cycle to a counter. The CV and pulse report the oscillator before the 4× decimation filter, which delays the audio slightly. The FIR reduces aliasing but extreme walks at high pitch can still sound rough.

## State and export

Tracker notes update velocity and pitch without restarting the walk. A fresh voice, machine change into GENDYN or voice reset starts from the saved seed. A transport clock reset alone need not recreate a fresh tracker voice. Projects save parameters and locks, not the current breakpoint array. Reproduce a passage from the same initial state, sample rate, control history and bus input. Native WAV and stems use the rack engine. Heavy/hvcc export rejects the machine.

One oscillator owns 528 bytes on the tested 64-bit build, including FIR history. It shares existing mutually exclusive tracker backend storage and the Patch Studio dual A/V oscillator slot. The tracker rack stays at 327,744 bytes and the 16-node PatchState grows by 128 bytes on the measured base. No allocation is required to play a note.
