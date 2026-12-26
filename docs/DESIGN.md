# How Umbercast is made

A streaming and recording studio for Windows, Linux and the Mac, written from scratch in Rust: scenes, sources, a mixer,
outputs, panels. It shares no code with other studios.

## Rules

- **One graphics device.** A captured display or window stays on the graphics card from the capture to the
  encoder and to the preview, and the window is drawn by the same device. Webcams, web pages, the encoder of
  Windows that is used if the graphics card has none, and FFmpeg go through the processor's memory.
- **One clock.** The frames that are made and the sound are both placed on the one clock of the system that never jumps.
  Sound goes where its device says it was recorded, and is steered back if it drifts. Of a display or a
  webcam, a frame shows the latest picture there is.
- **A recording survives a crash.** The file is a row of pieces that can each be played, and one is written
  to the disk with each key picture.
- **One platform's trouble stays its own.** Each has its connection, its queue and its threads.
- **Secrets are sealed.** Keys, log-ins and page addresses are encrypted by Windows for the user's account before
  they reach a file, are never logged, and are never given to FFmpeg: what it encodes comes back to Umbercast, which
  sends it, or goes through a door on this computer that only opens once.
- **What comes from outside is only read.** Overlay packs, collections, chat lines and videos can be broken or
  hostile. Scripts are not run, nothing on another computer is opened, and every length is checked.
- **Small.** One program file and the camera, no runtime to install. The setup is a program of our own, too.

## Parts

| Crate | What is in it | Knows Windows |
|---|---|---|
| `crates/core` | The project (inputs, scenes, layers, undo), geometry, mixing and sound filters, the lists of codecs, MP4, MKV, FLV, RTMP, reading of OBS files, the remote protocol | no |
| `crates/win` | All that is done with a system: drawing, capture, webcams, videos, web pages, text and pictures, sound devices, encoders, FFmpeg, sealed secrets | yes, and the others |
| `crates/camera` | The virtual camera of Windows: a DirectShow filter that other programs load, and the memory it shares with Umbercast | yes, but for how a picture fits into it |
| `crates/look` | How Umbercast looks: colours, letters, icons, a few controls, and the windows they are drawn in | hardly |
| `crates/app` | The studio that ties them together, the platforms, and the window | hardly |
| `crates/setup` | Installs Umbercast for one user and removes it again. `build.bat` puts the program and the camera behind it in one file; without them it is the uninstaller | yes |

`crates/win` is made once for each system, behind the same functions, so that `crates/app` is one for all. Files that lie in
`src` are for all systems or for Windows, those in `src/unix` for the others, and those in `src/linux` and `src/mac` for one
of these: `lib.rs` says which of them stands for which part.

On Linux, web pages are shown by a process of their own, which is the same program started with `--pages`: WebKitGTK wants to
rule a thread and a display, and a page that brings it down must not take a recording along. It paints into memory that both
share. Log-ins of pages reach the disk only sealed, by Umbercast and not by the engine.

On a Mac, ScreenCaptureKit gives the pictures of displays and windows, and also what the computer and single programs play, so no
driver has to be installed. A picture stays on the graphics card: it is memory that Metal can read as it is. FFmpeg encodes
there, with Apple's VideoToolbox where it can.

Its engine of web pages, WebKit, puts each page in a process of its own by itself, and wants to be spoken to by the thread that
has the windows. A page that is a source is in a window below the picture of the desktop, where nobody sees it, and
ScreenCaptureKit gives its pictures: macOS lets a program see its own windows without asking the user.

`core` has no Windows in it, so everything that can go wrong in arithmetic or in a file format is tested
without a graphics card or a sound device.

An **input** is something that can be shown or heard. A **scene** is a stack of **layers**, and a layer puts an
input somewhere on the canvas. The same input can be in many scenes: it is captured once, and its volume is the
same everywhere.

```
 inputs ──► stage (one picture per frame) ──► encoder ──► recording, replay buffer
   │            │                        ├──► encoder ──► streams that share it ──► Twitch, YouTube, …
   │            │                        ├──► encoder ──► a platform that wants its own
   │            │                        └──► virtual camera
   │            └──► preview, projectors, scenes as a grid
 sounds ──► mixer (10 ms blocks, 6 tracks) ──► AAC ──► all of them
```

What does not change is not made twice: platforms with the same settings share an encoder, and what is not seen is
not drawn.

## Look

The window is a deck: scenes as live pictures at one side, what is on air in the middle, and one bar with the buttons
under it. All else is in panels around it. The names in the menus and settings are the usual ones, so that nobody has
to learn them anew; how it looks and where things are is Umbercast's own. At first it wears Graphite: dark grey, narrow
letters, and teal where something is chosen. The rust of the mark is in the theme Umbercast.

| In Umbercast | Colour | Used for |
|---|---|---|
| Window | `#151618` | between the panels, and around the canvas |
| Panels | `#212326` | panels and dialogs |
| Buttons | `#303338` | buttons |
| Lists and Fields | `#191B1D` | lists and fields |
| Accent | `#0C6B62` | what is chosen, and the main button |
| Outlines | `#35C2B1` | around what is chosen or has the focus |
| On Air | `#D02F49` | live, recording, sound that is cut off |
| Warnings | `#F2B134` | what to look out for |
| All Is Well | `#3FB56B` | in order |

- **Themes** are in `crates/look`: twelve colours, a font, and how round, wide and large things are. Eight come with the
  program. A change to one of them makes a copy, which is the user's. A test checks that all of them can be read.
- **Layouts** are in `crates/app/src/ui/docks.rs`: where each panel is, and what the bar has. `Layout::split` works out the
  room of each, and nothing else does. In an upright window, what is at the sides is below the picture.
- **Motion** says where something went or that it changed, and nothing else moves. It takes 0.16 s and is quick at
  first; the user makes it faster, slower, or turns it off. Until they choose, Windows is asked. All of it is `eased`,
  `glide` and `arrived` in `crates/look`, and the way of the panels in `docks.rs`.
- **Nothing moves by itself under the mouse.** What comes and goes, as why a source shows nothing, has its room before.
- **Every display.** The window fits from 480 by 320 points on, comes back on the display where it was, and is never
  larger than that. A test goes through ten kinds of them.

Type is Segoe UI on Windows, Noto Sans or DejaVu Sans on Linux and Helvetica Neue on a Mac, as in the user's other programs; Barlow stands in where it is missing.
