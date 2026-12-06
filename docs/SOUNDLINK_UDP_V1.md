# SoundLink loopback formats

LINK defaults to native UDP v3 and sends eight lanes in a 432-byte datagram
on IPv4 loopback, port 9477 by default. The 48-byte header and each 48-byte
lane record use the native v2 field layout. The version field is 3 and the
size field is 432.

Disable LINK to select a compatibility mode. Both legacy UDP v2 and
GORGLNK2 v1 send the first six lanes in their original 336-byte wire formats.
The decoder expands either format with two silent lanes. The mode is
session-local and resets to native UDP v3 when the app restarts.

GORGLNK2 v1 follows the [Gorgon snapshot format](https://github.com/JosiahAlanLee/Gorgon/pull/80)
at commit `3b38ad35bbb400f6624a25947d0ac45d681b84e3`.
It validates machine IDs, masks, normalized present controls, beat, and CV.
Absent slots become positive zero. The app uses C4 as 0 V and 10 V for
high gates. The encoder can convert alternate evaluator pitch origins and
5 V gates. Invalid present values drop the frame and show a LINK error.

SoundLink publishes state at the UI telemetry cadence. Continuous-gate
retriggers and pulses between snapshots can go unobserved. Receivers
choose their own machine mappings and programs. ByteBus separately
carries eight data bits and its clock.
