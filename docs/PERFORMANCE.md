# Rehearse a performance

## Two patterns, no controller

1. Open [first-session.leviathan.json](../examples/first-session.leviathan.json) and select **Performance**. Leave the MIDI ports off.
2. While paused, click **P00**, then **Play**. The tracker can stay on the pattern you were editing.
3. Under **Hardware**, click **Test end of burst** once. With the default **Next pattern** mapping, **Next 01** appears in amber. Pattern 00 finishes before 01 takes over. Click again after the change to return to 00.
4. Try **M1** to mute lane 1 or **S2** to solo lane 2. **Clear mutes and solos** clears both sets. **Fill** toggles conditional fills. These controls also work while a launch is pending.
5. Click **Queue song** to resume arranged playback from the beginning of the chain at the next pattern boundary. Clicking a pattern pad during song playback leaves the chain at that boundary.

![Performance showing pattern 00 playing with pattern 01 queued](media/performance-actions.png)

Pattern numbers are hexadecimal. A cyan pad marks the current pattern. Amber marks a pending launch. While paused, selecting a pad cues it immediately. While running, a manual launch can replace a pending one. A burst cannot.

**Test end of burst** exercises the selected [Observer mapping](BYTEBUS_OBSERVER.md) and the same guarded launch used after a valid burst. It leaves the hardware arm setting alone. **Bits → pattern** tests with zero. **Restart chain** needs a nonempty chain. The test checks musical behavior only. It bypasses USB, firmware, packet validation and arming. A project with a single pattern can only launch that same pattern.

## Turn a rehearsal into a song

1. Open [first-session.leviathan.json](../examples/first-session.leviathan.json). In **Performance**, cue **P00** while paused, click **Capture order**, then press **Play**.
2. Let 00 loop a few times. Queue **P01** or use **Test end of burst**. Watch the take grow when the pattern starts. If you change your mind before the boundary, only the pattern that actually starts goes into the take.
3. **Pause** ends capture. **Stop take** ends capture while playback continues. The red Take button in the top bar also stops capture from another workspace.
4. While paused, choose **Append to song** to keep existing entries, **Replace song** to start over from this take, or **Use as song** for an empty chain. Leviathan opens Song and cues the first entry. Song Undo restores the previous chain in one step. **Discard…** asks before deleting an unused take.
5. Clear live mutes, solos and Fill before listening back. Adjust repeats, scene assignments and fills in **Song**. Save the project, then choose the chain in **Output → Export…**.

![Four passes condensed into two editable entries in Performance](media/performance-take.png)

Each start counts as one whole pattern, even if you pause partway through it. Starting capture mid-loop waits for the next start. Cue the first pad before Play to capture from the beginning. Identical consecutive passes combine into repeats, up to 16 per entry. The take preserves the lane mutes (including lanes silenced by solo), Fill, chain transpose and scene at each start. **M** lists muted lanes and **F** marks Fill. Mid-pattern gestures, morph movements and audio are outside this capture. Editing the source patterns changes their playback in the song.

A take stays in memory until you add it to Song, discard it, load another project or quit. Saving alone does not keep a pending take. A second capture cannot overwrite it. If a start goes missing or the next entry would exceed the 64-entry limit, capture stops with a warning and keeps the reliable portion. Append is disabled if the combined song would exceed 64 entries.

## Generic MIDI pad input

After opening your project, use **MIDI → Refresh MIDI** and select a dedicated port under **Performance input**. The normal input remains available for notes, recording and clock. Choose different ports for the controller and instrument. The toolbar shows **Pads** when the controller port is open. The input stays active across workspaces. Choose **Off** to disconnect. Loading another project disconnects it as well.

This fixed map accepts all MIDI channels. Use momentary pads that send one positive-velocity Note On per press. Releases, velocity-zero Note On, clock and transport bytes on this port are ignored. Use the regular MIDI input for external clock. Note numbers below are decimal.

| MIDI input | Action |
| --- | --- |
| Notes 36–51 | Cue or queue patterns 00–0F |
| Notes 52–59 | Toggle mutes on lanes 1–8 |
| Notes 60–67 | Toggle solos on lanes 1–8 |
| Notes 68–75 | Select snapshot A, slots 1–8 |
| Notes 76–83 | Select snapshot B, slots 1–8 |
| CC 1 | Set live morph from A at 0 to B at 127 |
| Notes 84, 85, 86 | Play, pause, reset respectively |
| Note 87 | Toggle Fill |
| Note 88 | Cue or queue the song |
| Note 89 | Clear all mutes and solos |
| Note 90 | Start or stop order capture |

Selecting an absent pattern or an empty chain has no effect. Selecting an A or B slot changes the pair without changing the crossfade position. Automation can change the effective mix.

## Original Launchpad (MK1)

Open [first-session.leviathan.json](../examples/first-session.leviathan.json) before connecting ports. Leave Observer off for this rehearsal.

1. In **MIDI**, click **Refresh MIDI**, set **Pad profile** to **Launchpad MK1**, then choose the Launchpad under **Performance input**. Leave the normal note input free for your keyboard. **MK1** in the toolbar indicates the controller input is open.
2. For lights, click **Refresh outputs** and select the Launchpad under **MK1 LED output**. Only select the Launchpad here. LED messages can play notes on a synth. Leviathan reserves the selected port and leaves the musical output and clock settings alone.
3. Press the top left pad to cue 00. Press the bottom left pad to play. Press the second pad on the top row to queue 01. Watch 01 flash amber while 00 stays green. At the pattern boundary, 01 turns green. Try **Test end of burst** in Performance to queue the return from the screen.
4. Pause with the second pad on the bottom row. To disconnect, choose **Off** under **Performance input**. Changing profiles also closes both ports. Loading a project restores the generic profile with ports off.

| Controls (top to bottom) | Left to right | Lights |
| --- | --- | --- |
| Right edge | Select one of eight banks of 16 patterns, 00–0F through 70–7F | Selected bank amber, other populated banks dim green |
| Rows 1–2 | First eight patterns in the bank, then next eight | Current green, queued flashing amber, available dim green, absent dark |
| Row 3 | Toggle mute for lanes 1–8 | Muted red |
| Row 4 | Toggle solo for lanes 1–8 | Solo amber |
| Rows 5–6 | Select snapshots A and B | Selected A bright green, B bright amber |
| Row 7 | Morph in eight steps from A to B | Nearest effective mix position green |
| Row 8 | Play, pause, reset, Fill, song, clear mutes and solos, capture order, unused | Active transport bright, Fill includes automatic fills, song flashes when queued, clear red when needed, capture red while armed |

Bank changes only change the view. The top round buttons are unused. Inputs use channel 1 in the original [Novation X-Y layout](https://fael-downloads-prod.focusrite.com/customer/prod/downloads/launchpad-programmers-reference.pdf). Connecting LED output resets the device to that layout. Disconnecting it clears the lights. For input alone, start in X-Y mode. If the lights lose sync, toggle **MK1 LED output** off and select it again. Avoid sharing the Launchpad with another application that changes layouts or writes LEDs.

## Timing and recovery

Controller actions run on the UI thread and use the existing audio command queue. Allow time before a pattern boundary. Incoming clock synchronization stays in the audio worker. Consecutive morph messages in a UI batch keep their last value. Events older than 500 ms or drained during a modal dialog are discarded. A controller queue overflow closes the input and displays an error. Use **Refresh MIDI** after unplugging a device and select it again to reconnect. Disconnecting a controller leaves the current mix and transport in place.

Performance does not record a take. Save a copy if you want to keep the original mix and snapshot settings.
