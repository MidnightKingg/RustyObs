# How RustyObs is made

A streaming and recording studio for Windows, written from scratch in Rust. It does the job OBS Studio
does, with the same ideas (scenes, sources, a mixer, outputs), and shares no code with it.

## Rules

- **One graphics device.** A captured display or window stays on the graphics card from the capture to the
  encoder and to the preview, and the window is drawn by the same device. Only webcams, and the encoder of
  Windows that is used if the graphics card has none, go through the processor's memory.
- **One clock.** The frames that are made and the sound are both placed on Windows' performance counter.
  Sound goes where its device says it was recorded, and is steered back if it drifts. Of a display or a
  webcam, a frame shows the latest picture there is.
- **A recording survives a crash.** The file is a row of pieces that can each be played, and one is written
  to the disk with each key picture, every two seconds.
- **Secrets are sealed.** Stream keys are encrypted by Windows for the user's account and never shown or
  logged.
- **Small.** One program file, no installer needed, no runtime to install.

## Parts

| Crate | What is in it | Knows Windows |
|---|---|---|
| `crates/core` | The project (inputs, scenes, layers, undo), turned boxes and snapping, mixing, MP4, FLV and RTMP | no |
| `crates/win` | Direct3D 11, capture, webcams, text and pictures, sound devices, encoders, sealed secrets | yes |
| `crates/app` | The studio that ties them together, and the window | yes |

`core` has no Windows in it, so everything that can go wrong in arithmetic or in a file format is tested
without a graphics card or a sound device.

An **input** is something that can be shown or heard: a display, a window, a webcam, a picture, a text, a
colour, a microphone, the desktop's sound. A **scene** is a stack of **layers**, and a layer puts an input
somewhere on the canvas. The same input can be in many scenes: it is captured once, and its volume is the
same everywhere.

```
 inputs ──► stage (one picture per frame) ──► NV12 ──► encoder ──► recording (MP4)
   │            │                                 └──► encoder ──► stream ──► Twitch, YouTube, Kick, …
   │            └──► preview and scene thumbnails
 sounds ──► mixer (10 ms blocks) ──► AAC ──────────────┴──► both
```

The recording and the stream have an encoder each, so a good file does not need a fast connection.

## Look

Machine enamel and rust: the green-grey paint of old studio equipment, and iron that glows where something
is running.

| Name | Colour | Used for |
|---|---|---|
| Enamel | `#1F2E2C` | the window |
| Panel | `#2A3C39` | panels |
| Raised | `#38504B` | buttons and fields |
| Bone | `#ECE6D6` | text |
| Lichen | `#9DB0A6` | quieter text |
| Rust | `#C9562B` | live, recording, sound that is cut off, and the one main button |
| Glow | `#F6AA44` | what to look out for: warnings, loud sound, locks, and lines that something snaps to |
| Patina | `#6FB8A2` | selected, on, in order |

Panels and buttons have a lighter shade under the mouse, and fields a darker one. They are in `look.rs`.

Type is Barlow, drawn after road signs and machine plates; its condensed cut is for numbers.

The one loud thing is the **tally**: a frame around the preview, dark while nothing runs, rust while you are
recording or live, as the light on a studio camera. Everything else stays quiet.

The window is scenes on the left as live pictures, the canvas in the middle, sources and what can be set
about the chosen one on the right, and the mixer with the two big buttons at the bottom. Settings of a
source are changed beside the canvas, not in a dialog over it.

## Order

1. **First version:** scenes, sources (display, window, webcam, picture, text, colour), desktop sound and
   microphones, recording to MP4, streaming to several platforms at once.
2. Studio Mode, transitions, filters, replay buffer, hotkeys.
3. Browser and media sources, groups, import of OBS collections.
4. Virtual camera, projectors, log-in with the platforms, chat, remote control.
