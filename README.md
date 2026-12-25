<p align="center"><img src="assets/logo.svg" width="112" alt=""></p>

<h1 align="center">RustyObs</h1>

<p align="center">A streaming and recording studio for Windows, written from scratch in Rust.</p>

![The RustyObs window: scenes on the left, the canvas in the middle, sources on the right, sound and the two buttons to record and go live below](docs/window.png)

RustyObs puts displays, windows, webcams, pictures and texts on a canvas, mixes the sound of your computer
and your microphones, and records it or streams it. It can stream to Twitch, YouTube, Kick and others **at
the same time**, while it records.

> **RustyObs is not OBS Studio.** It is a separate program with its own code and its own look. It is not
> made by, connected to, or endorsed by the OBS Project. "OBS" and "OBS Studio" belong to their owners.

This is the first version, 0.1. It does the core job; the [plan](#what-comes-next) says what is still
missing.

## What it does

- **Scenes** as live pictures: one click changes what is on.
- **Sources:** a display, a window, a webcam, a picture, a text, a color. Move, size, turn and crop them on
  the canvas, with snapping and undo.
- **Sound:** what your computer plays and any number of microphones, each with a meter, a volume and mute.
- **Several platforms at once.** Each has a connection of its own: if one is lost, it is tried again and
  the others do not notice. If a platform refuses your key, RustyObs says so, and you can correct it while
  the others go on. Platforms can be switched on and off while you are live.
- **Recording** to MP4, with its own quality beside the stream's. It is written to the disk every two
  seconds, so if the computer stops in the middle, the film up to then can still be played.
- **Light:** displays and windows stay on the graphics card from the capture to its encoder. One program
  file, no installer.

## Your keys and your privacy

- Stream keys are encrypted by Windows for your user account. They work on your computer only, and are never
  shown or written to a log.
- Twitch, YouTube and Kick are streamed to over an encrypted connection. You are warned if you enter a
  server of your own that is not encrypted.
- RustyObs connects to nothing but the servers you stream to. It has no telemetry, no account and no update
  check.
- A microphone, a webcam or a display is only opened after you add it. What your computer plays is there
  from the start, and can be muted or removed.
- Your scenes, with the names of the windows and files in them, are kept as plain text on your computer.

## What you need

- Windows 10 (version 2004 or newer) or Windows 11, 64-bit. The N editions need Microsoft's Media Feature
  Pack. So far it was only tried on Windows 11.
- A graphics card with Direct3D 11. RustyObs uses its H.264 encoder (NVIDIA, AMD or Intel), or that of
  Windows if there is none.

## Build it

Install [Rust](https://rustup.rs) 1.95 or newer with the MSVC build tools, then:

```powershell
git clone https://github.com/MidnightKingg/RustyObs
cd RustyObs
cargo build --release
```

The program is `target\release\rustyobs.exe`.

The tests run with `cargo test`, and need a graphics card. Some more need [FFmpeg](https://ffmpeg.org) and
the internet, or use this computer's displays and sound. They only run when asked:
`cargo test -- --include-ignored`.

## Use it

1. Add what you want to show with the plus at **Sources**.
2. Press **Record**. Films are kept in `Videos\RustyObs`.
3. To stream, open the settings (the nut at the top right), add your platforms and paste their stream keys,
   then press **Go live**.

On the canvas, hold **Shift** to let the shape go, **Alt** to cut a side, and **Ctrl** to place something
without snapping. The arrow keys move the chosen source, with Shift by ten.

Your scenes and settings are in `%APPDATA%\RustyObs`.

## What comes next

- Studio Mode, transitions, filters, a replay buffer, hotkeys
- Web pages and videos as sources, groups, import of OBS scene collections
- A virtual camera, projectors, log-in with the platforms, their chats together, remote control

How it is made is in [docs/DESIGN.md](docs/DESIGN.md).

## Licence

RustyObs is free software under the [GNU General Public License, version 3](LICENSE). It comes with no
warranty.

The typeface is [Barlow](https://github.com/jpt/barlow) by Jeremy Tribby, under the
[SIL Open Font License](assets/fonts/OFL.txt).
