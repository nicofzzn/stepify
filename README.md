# Stepify

Stepify is a small Windows app that processes **all system audio** in real time
and applies:

- loudness equalization (compression + makeup gain),
- a high-pass filter to remove rumble,
- three adjustable peaking EQ bands for footstep detail,
- a final soft limiter to avoid clipping.

It is built with Rust, `wasapi` for audio I/O, `fundsp` for DSP, and
`eframe`/`egui` for the UI.

## Requirements

- Windows 10 or 11.
- [Rust](https://rustup.rs/) with the MSVC toolchain.
- Visual Studio Build Tools 2022 with **Desktop development with C++**, the
  MSVC v143 x64/x86 tools, and the Windows SDK.
- [VB-CABLE](https://vb-audio.com/Cable/) or a compatible virtual audio cable.
- Headphones connected to a physical output (not to the virtual cable).

VB-CABLE is needed to **run** the app, not to compile it.

## Install / build

```powershell
git clone <this-repository-url>
cd stepify
cargo build --release
```

The executable is created at:

```text
target\release\stepify.exe
```

Run it with:

```powershell
.\target\release\stepify.exe
```

If Stepify is already running, close it before rebuilding — Windows locks the
`.exe` while it is open.

## How the routing works

Stepify does not use WASAPI loopback on the playback device. It uses a virtual
audio cable instead, which avoids feedback:

```text
Windows system output  ──►  CABLE Input
                               │
                               ▼
                         CABLE Output  ──►  Stepify (capture)
                                              │
                                              ▼
                                       DSP processing
                                              │
                                              ▼
                                      Physical headphones
                                     (Stepify render)
```

**Important:** in Stepify's **Output** dropdown, select your physical
headphones, not `CABLE Input`. Rendering back into `CABLE Input` would create a
feedback loop, so Stepify refuses to start if that endpoint is selected.

When the input dropdown is left on **Default device**, Stepify automatically
looks for a capture endpoint whose name contains `CABLE Output`. Otherwise it
falls back to the Windows default capture device.

## First-time setup

1. Install VB-CABLE and reboot if prompted.
2. Open **Settings → System → Sound → Output** and set **CABLE Input** as the
   default output device. All system/game audio will then flow into the cable.
3. Connect your headphones to a physical output, not to the cable.
4. Start Stepify. Select:
   - **Input**: `CABLE Output` (the recording side of the cable), or leave it on
     *Default device* for automatic detection.
   - **Output**: your physical headphones, for example
     `Speakers (Realtek(R) Audio)`.
5. Click **Start audio**.

Changing either device dropdown while audio is running automatically reopens
the audio streams.

## Daily use

1. Make sure Windows' default output is still `CABLE Input`.
2. Start Stepify and click **Start audio**.
3. Play your game/video. You should hear the processed audio through your
   headphones only.
4. Use **Stop audio** when finished.

If you are unsure whether the headphones themselves work, click **Play test
tone**. That sends a 2-second 440 Hz tone directly to the selected output,
bypassing capture and DSP.

## Presets

- **Flat** — no EQ boost, no compression. Useful as a clean reference.
- **Loudness equalizer** — gentle broadband compression with makeup gain and a
  small treble lift, similar in spirit to Windows' *Loudness Equalization*.
- **Footsteps** — the PUBG-oriented preset. It high-passes around 140 Hz and
  boosts the 2.4 kHz, 4.5 kHz, and 7.5 kHz regions where footstep cues live.

Presets preserve your selected input/output devices. All values can be tweaked
with the sliders and apply immediately while audio is running.

## Controls

Every slider has a small `(?)` marker next to it. Hover over it to see a
popover explaining what the control does and how to tune it.

| Control | What changing it does |
| --- | --- |
| **Processing enabled** | Turns all EQ, compression, and gain on or off. Off passes audio through unchanged. |
| **Buffer profile** | Low latency (~3–10 ms), Normal (~10–50 ms), or Stable (~30–100 ms). Lower means less delay but more chance of dropouts. Changing it reopens the audio streams. |
| **High-pass Hz** | Cuts everything below this frequency. Raise it to remove rumble and controller vibration; too high thins bass and footstep body. |
| **Low-pass Hz** | Cuts everything above this frequency. Lower it to dull grenade ringing and harsh treble; 20 kHz is off. Set too low, it removes footstep and gunfire detail. |
| **Band 1/2/3 – Hz** | Center frequency of the EQ band. Footsteps usually live between 1.5–8 kHz. |
| **Band 1/2/3 – Q** | Width of the boost/cut. Low Q affects a wide range; high Q affects a narrow slice and can sound ringy. |
| **Band 1/2/3 – Gain dB** | Positive values boost, negative values cut. Around ±6 dB is already a strong change. |
| **Threshold dB** | Level where compression starts. Lower values compress more of the audio; higher values only catch loud peaks. |
| **Knee dB** | Softens the start of compression. 0 dB is a hard knee; larger values (6–12 dB) ease compression in gradually and sound more natural. |
| **Ratio** | Amount of compression above the threshold. 1:1 is off; 4:1 turns 4 dB over the threshold into 1 dB out. |
| **Attack ms** | How fast compression reacts. Short values catch sudden footsteps but can pump; longer values sound smoother. |
| **Release ms** | How fast compression lets go. Short values can pump; longer values keep quiet details raised longer. |
| **Makeup dB** | Gain added after compression. More makeup makes quiet parts easier to hear but also raises room noise and can clip. |

The window is scrollable, so all controls remain reachable even when the window
is resized vertically.

## Settings

Settings are saved automatically to:

```text
%APPDATA%\stepify\settings.json
```

To reset everything, close Stepify, delete that file, and start it again.

## Troubleshooting

- **No sound at all**: click **Play test tone**. If the tone is silent, check
  Windows Volume Mixer, headphone volume/mute, and the selected output device.
- **Test tone works, but game audio is silent**: check that Windows' default
  output is `CABLE Input` and that Stepify's input is `CABLE Output`.
- **Feedback/howling**: the output is routed back into the cable. Select the
  physical headphones as Stepify's output.
- **Dropouts**: close other audio-heavy applications, or increase the WASAPI
  buffer duration in `src/audio/windows.rs`.

## Latency

Stepify uses event-driven shared-mode WASAPI streams at 48 kHz / stereo f32,
with automatic format conversion enabled. Capture and render run on separate
threads with a small lock-free ring buffer between them.

The **Latency** section in the app shows an estimate calculated from the buffer
sizes WASAPI actually negotiated:

```text
capture_buffer_ms = capture_buffer_frames × 1000 / 48000
render_buffer_ms  = render_buffer_frames  × 1000 / 48000
typical_added_ms  = capture_buffer_ms + render_buffer_ms + one processing block
worst_case_ms     = capture_buffer_ms + render_buffer_ms + full ring buffer
```

At 48 kHz each processing block is about 10.7 ms and the full ring buffer is
about 85 ms. The **Buffer profile** setting changes the two WASAPI buffer sizes:

- **Low latency** — about 3–10 ms per buffer. Best for monitoring, but more
  likely to glitch if the PC is busy.
- **Normal** — about 10–50 ms per buffer. Recommended for video and casual use.
- **Stable** — about 30–100 ms per buffer. Most resistant to dropouts.

The DSP filters and compressor are causal and add no lookahead, so the
EQ/compression settings do not change this estimate.

On typical hardware the added delay is a few tens of milliseconds. This does
**not** include YouTube/network buffering, video/audio sync in the player, or
Bluetooth headphone latency. If the delay is noticeable while watching video,
that is usually from those sources rather than Stepify.

## Caveats

- System-wide capture requires a virtual cable; Stepify deliberately does not
  use a loopback client on the render endpoint.
- This is an accessibility/EQ tool, not a game modification. It does not read or
  alter game memory or network traffic.

