# ByteBus Observer and end-of-burst cues

Observer accepts unsolicited USB MIDI events from the separate T40 Observer firmware. The rack can run freely. There is no host clock, ARM or FIRE on these connections. The [ticketed v1 simulator](BYTEBUS_USB.md) remains independent.

Try [two patterns without a controller](PERFORMANCE.md#two-patterns-no-controller) to check the musical transition before connecting a module.

## First rehearsal

1. Make two short, audibly different patterns. Loop the first with no chain, using the normal internal tempo. Leave MIDI REC off.
2. Start one module in ByteBus **OBS LOW**. Route a level-conditioned STEPS EOB signal to CV1. Confirm the module counts one EOB per burst. No Nibbler, clock or second module is required.
3. In **MIDI → ByteBus Observer**, select the LOW input by its OS ID. Use Refresh MIDI if necessary. Leave the normal instrument input free or choose another device. The two Observer inputs have independent clocks. A second unit can use HIGH.
4. Verify the EOB count increments once per burst while nothing changes musically. Pick LOW as EOB source and **Next pattern**, start playback and click **Arm EOB**. The toolbar shows MIDI · EOB. Trigger a burst well before the boundary. Expect the launch indicator, then the second pattern at the end of the first. The following burst can bring back the first pattern.
5. Disarm before repatching. Disarming blocks new cues. It does not cancel an already accepted launch. Port changes, project replacement, source or mapping changes and source faults require rearming. Stop pauses cue processing but keeps the arm setting. Monitor and arm settings are local to this session.

| Action | Effect at the next pattern boundary |
| --- | --- |
| Next pattern | Next project pattern by index, wrapping to the first |
| Bits → pattern | Absolute zero-based pattern index from the selected role's four bits on the EOB scan. Missing indices are ignored |
| Restart chain | Return to the beginning of a nonempty chain |

Pattern launches leave chain playback. A cue does not override a queued launch. The first eligible cue in a UI poll wins. While stopped or in a modal dialog, edges are monitored and discarded. The UI queues a guarded audio command. If the transport stopped or its song status changed before delivery, the command is discarded. Normal launch behavior includes ending shader take recording. An edge close to a boundary can miss it due to USB and UI latency. This is a composition control, not sample-accurate sync.

CV1 receives end of burst, CV2 carry, CV3 the local hardware clock and CV4 optional analog modulation. TR1–4 are bit weights 1, 2, 4 and 8. Verify levels on your own hardware before connecting. CV4, carry and clock are monitored only. An EOB coinciding with a register update may see either value. Settle the bits before EOB for deliberate pattern selection. No combined eight-bit capture is inferred.

## Wire format

One 19-byte SysEx frame per event, plus an idle heartbeat about every 50 ms. Each number uses least-significant seven-bit groups first. The fixed header is F0 7D 42 42 02. No traffic is sent back to the module.

| Offset | Field |
| --- | --- |
| 5 | Role, LOW 0 or HIGH 1 |
| 6–8 | Counter including heartbeats, modulo 2^21 |
| 9–12 | Local 60 µs scan ticks modulo 2^28 |
| 13 | Low four bits and carry level in bit 4 |
| 14 | Rising edges EOB 1, clock 2, carry 4, combined by OR. Zero heartbeat. Standalone begin 8 or overflow 16 |
| 15–16 | CV4 code, subtract 8192 then divide by 768 for volts |
| 17–18 | Negative sum of bytes 1–16 modulo 128, then F7 |

Example with LOW bits 5, carry high, all three rising edges and CV4 at −1 V

```
F0 7D 42 42 02 00 01 00 00 18 01 00 00 15 07 00 3A 0D F7
```

The first frame establishes a baseline. Exact duplicates bring no new event. Source restarts, gaps, role mismatches, overruns or 300 ms of silence disarm. If a uO_C shows OVERRUN, stop it and restart at a slower rate before arming again. A port may need manual reselection after reconnect. Sequence numbers detect losses within a stream. They cannot recover missed physical edges or distinguish every possible reboot that lost its begin frame.
