# Live visuals for Apple Music on macOS

Status: stages 2 to 4 are implemented, behind a setting that is off by default. The real-world pass is done on one Mac, with gaps listed under [Results](#results-of-the-real-world-pass). Measurements are from that Mac on macOS 27.3, 26 and 27 December 2026.

## Summary

Rune plays Apple Music through MusicKit's `ApplicationMusicPlayer`, whose audio never reaches Rune's player. The visualizer and the playback bar's spectrum therefore get no sound from those tracks.

The proposal is to capture that audio with a Core Audio process tap and pass it to the PCM ring and FFT that already serve Rune's own tracks. It is opt-in, works on macOS 14.4 and later, and keeps no audio. Without it, Apple Music tracks look as they do today.

Of the three checks (see [Checks](#checks)), the hardened runtime passed, and Rune's own volume turned out to change what the tap hears, so the capture corrects for it. Apple has to answer before the Mac App Store build can have this.

## What was measured

| Question | Result |
|---|---|
| Does a tap hear Apple Music? | Yes. Every sample was non-zero, and levels moved with the music |
| Which process plays Rune's Apple Music audio? | `com.apple.MediaPlayer.RemotePlayerService`, a system XPC service. Rune's own process was silent |
| Does the app sandbox block it? | No. A sandboxed probe measured the same levels |
| Is the tap accurate? | Yes. A tone made at -30.3 dBFS peak measured -30.3 dBFS |
| Does the hardened runtime block it? | No. With Rune's entitlements and no other, the tone measured the same |
| Does the system volume change it? | No. The tone's RMS was -33.3 dBFS at 72%, 36% and 0% |
| Does Rune's own volume change it? | Yes. The level is proportional to it: from 31% to 15% it fell by about 6 dB, twice, and from 31% to 8% by about 12 dB. At 0 there are pure zeros |
| Format | 48 kHz stereo `f32` |

The probes had ad hoc signatures. The hardened one left out the three entitlements that need a provisioning profile, none of which is about audio. The system volume was measured on one virtual output device. The Music app's track was very likely a subscription stream, but Music does not report its DRM status.

## Goals and limits

- The visualizer and the playback bar's spectrum react to Apple Music tracks played on this Mac.
- Audio is held only in memory, for as long as the analysis needs it. It is never written, sent or turned into a chart.
- Other apps' audio is never used, even when it is unclear which process is Rune's.
- Out of scope: iOS and Android (the API is macOS only), beat and section charts for Apple Music tracks, and the Music app's own playback.

Without a chart, scenes get live beats from `BeatTracker`, but not the bars and sections that a chart gives.

## Design

### Data flow

```
RemotePlayerService -> process tap -> private aggregate device
  -> callback on a dispatch queue -> PcmTap ring  -> visualizer
                                  -> RealTimeFFT  -> playback bar spectrum
```

### Where the code goes

The capture lives in the `playback` crate, in the macOS-only module `hosted_capture.rs`, with the Core Audio calls in `hosted_capture/macos.rs`. `Playable::set_hosted_capture` turns it on for a host. That crate's player already knows everything that decides whether to capture: the hosted track, whether it plays or buffers, the volume, and who wants samples. Doing it in Swift would mean sending audio through Dart or adding a second native bridge.

`objc2-core-audio` 0.3.2 is already in the lockfile through `cpal` and has the bindings. The module makes it a direct macOS dependency, along with `objc2`, `block2` and `dispatch2`, which are also in the lockfile.

`cpal`'s own loopback cannot be used: it captures everything an output device plays, not one process.

### When to capture

Capture runs only while all of these hold:

1. The user turned the setting on.
2. The system is macOS 14.4 or later.
3. The current track is hosted by `appleMusic`, and its host reported that it plays since Rune last told it to start.
4. Something wants samples: `PcmTap` is enabled or the realtime FFT is on.

The player checks this after every command, host event and progress update, and stops capturing as soon as one no longer holds. It closes a gate itself, so no sample arrives after that even while the worker thread is still stopping the tap. Each time the gate opens it lets only a tap through that was started for it, so one that still ends cannot reach the next track. Pausing therefore also stops capture. A stop destroys the callback, the aggregate device and the tap, in that order.

Creating and starting a tap runs on a worker thread, never in the player loop: in the probe, no audio arrived until the permission prompt was answered.

### Choosing the process

Another MusicKit app can have a `RemotePlayerService` of its own. macOS knows which app each one serves, but only a private call tells, so Rune must not depend on it.

Rune decides once its host reports that the track plays:

1. List the audio processes whose bundle ID is `com.apple.MediaPlayer.RemotePlayerService` and that are running output.
2. Leave out those known to be other apps': the ones that ran output just before Rune's hand-over, and the ones that ran beside Rune's own service while it was captured. They are never used, however long the search takes. Those that ran beside Rune's own stay left out until the setting is turned off, also when they pause in between. The note from before a hand-over is replaced at the next one, because Rune's own service can be in it by mistake.
3. **None left:** look again every 250 ms for up to 5 s, then fall back. This is expected if the audio goes to another device.
4. **Exactly one left:** tap it.
5. **More than one left:** fall back. Never guess, and never tap several at once.

For step 2, the player asks the worker to note which services run output just before it sends a hand-over or a resume. The note is dropped if it was taken more than 100 ms late, and is not taken within 2 s of Rune's host playing, because a paused service may keep running output briefly.

A process that was once chosen stays the choice for as long as it runs output. When it stops, the capture ends and the search starts over with its full time. A new process can then be chosen only after the old one stayed away for 2 s, as it may just have paused its output.

Rune polls the process list for this. It registers no Core Audio listeners.

The remaining risk is step 4 when Rune's audio plays elsewhere, such as over AirPlay, while another MusicKit app starts here after Rune did, or while the setting is turned on in the middle of a track. The visuals would then follow the other app. Nothing is stored or sent as audio, but the AirPlay test must cover this case.

### Reading the audio

- The tap is private, unmuted, and a stereo mixdown of the one chosen process.
- The aggregate device is private and holds only the tap, so no microphone can be read along with it.
- The callback runs on a dispatch queue, not on a real-time audio thread. The capture plays nothing, so a late callback can only drop visual frames. The probe worked this way without visible loss.
- The format comes from `kAudioTapPropertyFormat`. Anything other than 32-bit float ends in the fallback.

### Feeding the ring and the FFT

`PcmTap::begin(channels, sample_rate)` starts a source that does not come through the player, and returns a `PcmTapWriter`. Its `write(&[f32])` copies whole frames in batches, never blocks or allocates, and does nothing while the tap is disabled. It shares the format, generation and mark handling with `wrap`.

Every `begin` marks a new track in the ring, which the visualizer uses to keep the end of one track apart from the start of the next. The capture therefore calls `begin` again when the hosted track changes, even though the tap keeps running.

The visualizer needs no change. It already copes with a new ring and a new sample rate. `start_hosted` stops Rune's own output before the host plays, and capture must stop before a local track begins, so the ring has one source at a time. A source of the same format is not shut out by a new one, so this order matters.

The realtime FFT has a ring of its own. `RealTimeFFT::feed` gives the capture a writer of the same kind for it. Its worker already takes one sample every 12 ms by itself. Its results also go to devices connected to this player, as they do for local tracks. Those are spectrum values, not audio.

### Volume

Rune's own tracks are tapped before the volume applies. For Apple Music there are two volumes:

- **The system volume.** Rune's control moves it when MusicKit's player has no relative volume. It does not change what the tap hears, so nothing has to be done.
- **The relative volume of MusicKit's player**, which `AppleMusicHost.swift` sets where it exists. It applies before the tap, so quiet playback gives weak visuals, and zero volume gives silence.

The capture therefore divides the samples by that volume while the host reports a volume of its own (`ownVolume`). Below 5% it divides by 5%, so the visuals get weaker there instead of amplifying next to nothing. The result is limited to full scale, because MusicKit takes a new volume a moment later than the capture does. At 0 the samples stay as they are, and silence says nothing about the permission.

### Telling the visualizer

The hub tells the visualizer that a hosted track has no inputs, which hides the scenes. While the setting is on, it reports full inputs for tracks of Apple Music instead. It does not report "spectrum only", although there is no chart: every built-in scene asks for a chart and would be hidden, yet runs without one, as it does while a local track is still being analysed.

The inputs are withdrawn when the capture is `Unavailable`, or `Silent` with nothing heard since the setting was turned on. As the capture runs only while something wants samples, hiding the scenes can stop it, so its next state must not bring them straight back. They return when sound arrives or the setting is turned on again, and, unless the reason was silence, with the next track or when playing goes on after a pause.

## Permission

`macos/Runner/Info.plist` gets `NSAudioCaptureUsageDescription`:

> Rune listens to the Apple Music track it is playing so that visuals can follow the music. No audio is saved.

**The setting.** A new setting, "React to Apple Music", sits next to the visualizer scenes setting. It is off by default and shown only on macOS 14.4 and later when Apple Music can play, or while it is on. It is about this device only, so no other device can change it. Its description says that Rune saves no audio.

**The prompt.** macOS asks when the user turns the setting on. No public call asks for this permission, but starting a tap does, also one of no process at all, which hears nothing. A setting that was saved as on brings up no question when Rune starts. If the question is still unanswered then, macOS asks when the first track plays. In a probe on macOS 27.3, the start of the tap waited for the answer, while sound that the same app played went on, and stopping and starting it took no longer than before.

**Finding out that it was denied.** There is no public way to ask for the state. Reports say that a denied tap succeeds and returns only zeros. Rune therefore treats capture as silent after 5 s of nothing but zeros while the host plays at a volume above zero. A long silent passage looks the same, so this state is only a hint:

- The tap keeps running, and the first non-zero sample clears the state.
- The setting shows "No sound is coming through", says how to allow Rune in System Settings, and has a button that opens the right page there. It then asks to turn the setting off and on again. macOS offers to quit and reopen Rune, but the sound came back without that.
- There is no pop-up while music plays, and never a toast.

| State | Meaning | What the user sees |
|---|---|---|
| `Off` | Setting off or system too old | Today's visuals |
| `Waiting` | Nothing to capture, or looking for the process | Today's visuals |
| `Capturing` | Samples arrive | Live visuals |
| `Silent` | Only zeros for 5 s | Today's visuals and a hint in the setting, unless sound came before: then a silent passage |
| `Unavailable` | Process unclear, format unknown or a Core Audio error | Today's visuals, and the reason in the setting and the log |

## Fallback

The fallback is what Apple Music tracks have today: the scenes run on the playback state and covers, with no sound. It covers macOS 12 to 14.3, the setting being off, a denied permission, and any failure. No failure here may affect playback.

Two alternatives were rejected:

- **30-second previews.** They are not in sync with the song, and App Review guideline 5.2.5 says previews may not be used for their entertainment value.
- **A made-up beat.** It would look like a reaction to the music without being one.

On macOS 12, the tap functions do not exist. The shipped Rune already refers to them through `cpal`. In both builds the linker binds them lazily, at the first call, so launching should be unaffected; this was read from the binaries and not tried on such a system. Rune must check the version before the first call.

## Checks

1. **Hardened runtime: passed.** The sandboxed probe was signed with the hardened runtime and Rune's release entitlements. It heard the test tone at its exact level, so `com.apple.security.device.audio-input` is not needed. The real-world pass used a development signature; a Developer ID or App Store one is untested.
2. **Volume: done.** The system volume has no effect, and Rune's own volume does. See [Volume](#volume) for the correction.
3. **App Review: open.** The rules were read on 26 December 2026. None of the clauses read mentions analysing playback, visualizers or process taps. No public report was found of an app with this permission being accepted or rejected for the Mac App Store.

| Rule | What it says | Reading |
|---|---|---|
| License agreement, MusicKit section | MusicKit content may not be modified, nor synchronized with other content, unless the documentation permits it | **The main risk.** Visuals that follow the beat could be read as synchronized content |
| License agreement, MusicKit section | Content may be played only as the MusicKit APIs render it | Met: the tap plays and changes nothing |
| License agreement 3.3.3(A) | Recordings need a conspicuous indicator. The wording covers what is saved or sent, and ends in "other recording" | Probably not a recording, as nothing is kept |
| Guideline 2.5.14 | Consent and a clear indication when making a record of user activity | The setting and the system's prompt ask first |
| Guidelines 4.5.2 and 5.2.3 | No downloading, saving, converting or sharing | Met |
| Guideline 4.5.2 | No payment for, or indirect monetizing of, access to Apple Music | Do not sell the visuals for Apple Music on their own |

These are readings, not legal advice or an approval. The license agreement also binds an app outside the store that uses MusicKit, so the question about synchronized content is not only one for the Mac App Store build. Ask Apple that question before release.

A separate matter: the relative volume above calls `setRelativeVolume:` on macOS, where Apple does not declare it. Guideline 2.5.1 and section 3.3.1(A) of the agreement allow only public APIs. That is in Rune today and has nothing to do with the capture, but a review could raise it.

## Stages

Each stage is tested before the next starts.

1. **Checks.** The hardened runtime and volume are done; Apple's answer is open.
2. **PCM entry (done).** `PcmTap::begin` and `PcmTapWriter`. No change in behaviour.
3. **Capture module (done).** A writer for the realtime FFT, and the tap's life cycle, process choice and states, behind a player command.
4. **Setting (done).** The volume correction, the `Info.plist` text, the setting, its states and its translations. The feature can now be used.
5. **Real-world pass (done, with gaps).** The manual tests below on a signed build.

## Tests

**Automated**

- `PcmTapWriter` (done): order and format, whole frames only, disabled tap, full ring, busy producer, track marks, and a change of format in both directions.
- The realtime FFT's writer (done): the same spectrum as a source gives, whole frames only, a disabled analyzer, a reset, and a superseded writer.
- Process choice (done) over process snapshots: none, one, several with one new, several unclear, the chosen one gone, and another app's that stays when it goes.
- The state machine with a fake capture (done): every condition switching on and off, only zeros and then sound, zero volume, a start that hangs, and an error.
- A failing capture never changes the playback state (done).
- The volume correction (done): proportional, the floor, the limit, and only for a host with a volume of its own.
- The setting (done): when it is offered, each state's text, and what the visualizer is given as tracks, problems and the setting change.
- The tap itself, against a test tone (done, run by hand): it heard the tone at its exact peak, and nothing after it was dropped. The test is ignored by default because it needs the permission.

**Manual, on a signed build**

`integration_test/apple_music_visuals_check.dart` drives the app through most of this and writes down what it sees. Its header says how to run it.

## Results of the real-world pass

A release build with the hardened runtime, the app sandbox and a development signature, on a Mac mini with macOS 27.3.

| What | Result |
|---|---|
| Pause and resume, seek, next, previous, volume, a local file and back, a scene without the spectrum, setting off | All 54 steps passed. After a resume the visuals follow within about 0.4 s |
| An hour of playback | All 720 windows of 5 s had a moving spectrum. Memory was 243 MB at the start, 99 MB at the end and 251 MB at most |
| Changing the output device while playing, built-in speakers and HDMI | The capture recovers by itself. One change left a gap of 0.6 s, the change back none that was noticed |
| The Music app playing at the same time | The visuals kept following Rune's track |
| Another MusicKit app playing at the same time | With both already playing, the setting says that another app plays, and nothing is captured. The capture starts by itself once the other app stops, which the system reports some seconds after a pause |
| Permission denied | "No sound is coming through" after 5 s. Playback goes on |
| Allowed again while Rune runs | The sound came back without a restart. The check turned the setting off and on every 20 s, so whether that is needed is unknown |

**Delay.** One song was played from Apple Music and from its file, with the window and the system's sound recorded on one clock. The visuals ran about 60 ms later for Apple Music than for the file (50 to 65 ms, by spectrum, energy and bass, in two scenes), at 60 frames a second in both. A song from the catalogue ran behind its own sound by the same amount as the uploaded one. The delay of the display is not included.

**What looks different from a local file.** There is no chart of the whole song, so beats are found live and sections are unknown. The tempo came out as 108 instead of 105. Scenes also make random choices, seeded by the file's path or the track's id, so the two never look the same.

**Not tested**

- AirPlay and Bluetooth, and an output device with another sample rate.
- Another MusicKit app that starts after Rune's track did.
- Lossless and Dolby Atmos tracks on purpose; what the tested tracks were played as is unknown.
- macOS 12 to 14.4, any other Mac, and a Developer ID or App Store signature.

**Known and left as it is**

- A start that takes longer than 5 s can show that the music plays elsewhere, as the host does not report that it buffers.
- After the system refused a capture, the same track is not tried again until it is played anew or goes on after a pause. The next track is a new try.
- The still cover wall starts the capture although it does not need the sound.
- Silence at the very start of a track hides a scene that is shown without the spectrum.
- The capture stops while Rune's window has no focus and no scene is shown, as Rune then asks for no spectrum. That is how Rune treats every source.

**A crash that is not from the capture.** Run as an integration test, the app crashed at launch in Flutter 3.50.1: the test framework draws a frame before Rune sizes its window, and the engine then draws into a texture of the old size. Started as usual, it did not crash in any run. This is why the check is a normal app and not a widget test.

## Open decisions

1. **Default.** Proposed: off, so that nobody meets a recording prompt they did not ask for.
2. **Mac App Store.** Proposed: leave it out until Apple answers.
3. **Other builds.** Whether to wait for Apple's answer there too, as the license agreement applies to them.

## References

- [Capturing system audio with Core Audio taps](https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps)
- [App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/)
- [Apple Developer Program License Agreement](https://developer.apple.com/support/terms/apple-developer-program-license-agreement/)
- [AudioCap](https://github.com/insidegui/AudioCap): sample code for macOS 14.4 and later
- [A report of denied taps that return zeros](https://dev.to/nickdelv/2000-buffers-of-nothing-3i8)
- [A report of taps that go silent](https://developer.apple.com/forums/thread/825780)
- [A request for level metering in MusicKit](https://developer.apple.com/forums/thread/852190) (FB25234486)
