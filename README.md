# Stepify

A small Windows app that processes **all system audio** in real time and applies:

- loudness equalization (compression + makeup gain),
- a high-pass filter to remove rumble,
- three adjustable peaking EQ bands for footstep detail,
- a final soft limiter to avoid clipping.

It is built with Rust, `wasapi` for audio I/O, `fundsp` for DSP, and `eframe`/`egui` for the UI.

## How the routing works

Stepify does not use WASAPI loopback on the playback device. Instead it uses a
virtual audio cable, which avoids feedback and keeps the setup simple:

```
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

**Important:** in Stepify's *Output* dropdown, select your physical headphones,
not `CABLE Input`. If you render back into `CABLE Input`, you will create a
feedback loop. Stepify checks for this and refuses to start if the selected
output is the virtual cable input.

When the input dropdown is left on *Default device*, Stepify automatically
looks for a capture endpoint whose name contains `CABLE Output` and uses it.
Otherwise it falls back to the Windows default capture device.

## Setup

1. Install [VB-CABLE](https://vb-audio.com/Cable/) (or a compatible virtual
   cable) and reboot if prompted.
2. In Windows Sound settings, set **CABLE Input** as the default output device.
   All system/game audio will then flow into the cable.
3. Connect your headphones to a physical output, not to the cable.
4. Start Stepify, pick the input/output devices if needed, and click **Start audio**.

## Presets

- **Flat** — no EQ, no meaningful compression. Useful as a reference.
- **Loudness equalizer** — similar in spirit to Windows' *Loudness
  Equalization*: gentle broadband compression with makeup gain and a small
  treble lift.
- **Footsteps** — the PUBG-oriented preset. It high-passes at ~140 Hz and
  boosts the 2.4 kHz, 4.5 kHz, and 7.5 kHz regions where footstep cues live.

All preset values can then be tweaked with the sliders. Changes apply
immediately while audio is running.

## Build

On Windows, with the MSVC toolchain installed:

```powershell
cargo build --release
```

The binary will be at `target\release\stepify.exe`.

To cross-check from another host (requires the Windows Rust target):

```bash
cargo check --target x86_64-pc-windows-msvc
```

## Latency notes

Stepify uses event-driven shared-mode WASAPI streams at 48 kHz / stereo f32,
with automatic format conversion enabled. Capture and render run on separate
threads with a small lock-free ring buffer between them, so the added latency
is roughly the WASAPI buffer plus the processing block (a few tens of
milliseconds on typical hardware). If you hear dropouts, increase the buffer
duration in `src/audio/windows.rs` or close other audio-heavy applications.

## Settings

Settings are saved to `%APPDATA%\stepify\settings.json`.

## Caveats

- The app needs a virtual cable for system-wide capture; it deliberately does
  not use a loopback client on the render endpoint.
- This is an accessibility/EQ tool, not an anti-cheat-safe game modification.
  It does not read or alter game memory or network traffic.
