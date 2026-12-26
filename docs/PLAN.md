# Plan

Umbercast is to have all the features of a streaming studio, and what others need plugins for: several platforms at
once, one chat for all of them. Every line is new, and the name, the logo, the icons, the layout and the look are
Umbercast's own.

`[x]` is built and tested, `[ ]` is not yet.

## 1. Layout

- [x] Menus: File, Edit, View, Panels, Profile, Scene Collection, Tools, Help
- [x] Scenes as live pictures, the preview, one bar with the buttons under it, and panels around it: Sources, Sound,
      Platforms, Transitions, Chat, Activity, Stats
- [x] Panels go to any side, float, or stand behind each other as tabs; they can be resized, hidden and locked
- [x] Layouts: Deck, Strip, Focus and the user's own. The bar has the buttons that the user wants, in their order
- [x] Themes: eight, and the user's own with all colours, font, roundness, spacing and text size, as files to share
- [x] Motion: smooth, faster, slower or off
- [x] Every display: small, large, wide and upright ones, with any scale; the window comes back where it was
- [x] A bar for the chosen source: Properties, Filters, Fit to Screen, and what is needed most of each kind: the list of
      games, windows, displays or cameras, volume, text, colour, play and pause; and why nothing is seen
- [x] Status bar, which can be turned off: how good the connections are, bitrate, dropped pictures with their share, LIVE and REC time, CPU, FPS
- [x] Stats, full screen, always on top, scenes as a list
- [x] Profiles and scene collections: new, duplicate, rename, remove, import, export

## 2. Settings and dialogs

- [x] Settings with General, Appearance, Layout, Stream, Output, Audio, Video, Hotkeys, Accessibility, Advanced, and
      OK, Cancel, Apply
- [x] Properties, with a preview; Add Source with what there already is; Edit Transform
- [x] Copy, paste and duplicate sources, filters and transforms; flip, rotate, order

## 3. Encoders

- [x] Two lists of codecs, one for streams (9) and one for recordings (42): primary, next generation, editing,
      lossless, capture and legacy. H.264, H.265 and AV1 by the graphics card or Windows, the others through
      FFmpeg if it is there; each is only offered with the files and sizes it takes
- [x] What is best for a platform by itself: codec, encoder, size, pictures a second and bitrate
- [x] An encoder for each: the recording, the streams, and each platform that wants its own
- [x] Rate control (CBR, quality), key pictures, profile; more than one encoder at once
- [x] Reconnecting; a server without encryption only if the user allows it
- [x] Split files, file names, stream delay

## 4. Studio Mode, transitions, filters

- [x] Studio Mode with quick transitions, a T-bar and swapping
- [x] Cut, Fade, Slide, Swipe, Fade to Color, Luma Wipe; one of its own for a scene
- [x] Stinger: a video over the change of scenes, with its sound
- [x] Filters for pictures: crop, colour correction, chroma, colour and luma key, sharpen, scroll, mask, LUT,
      delay, scaling
- [x] Filters for sound: gain, noise suppression, noise gate, expander, compressor, limiter, equalizer, invert

## 5. Sound, hotkeys, replay

- [x] Six tracks, monitoring, sync offset, balance, mono, push-to-talk and push-to-mute, application audio
- [x] Hotkeys for everything, also while a game is in front
- [x] Replay buffer, pause, screenshots

## 6. Sources

- [x] Game Capture: any game that fills a display, a chosen one, or the one in front at a hotkey. Windows takes the
      picture, nothing is put into the game
- [x] Browser (alerts, overlays, chat), also as panels. A page gets no camera, saves nothing, opens nothing, and
      its address is encrypted
- [x] Media with video, sound and see-through WebM; image slide show
- [x] Groups, scenes in scenes, text with outline and from a file, colour with opacity
- [x] Import of OBS scene collections and of overlay packs; scripts are read, never run. What is
      missing or different is listed, and nothing on another computer is opened

## 7. Platforms

- [x] Import of a whole OBS, the installed one or one in any folder: profiles with stream keys (encrypted at once),
  scene collections, hotkeys, browser docks (as panels) and the settings of the program. Each part can be left out, and what is
  different here is listed
- [x] Log in to Twitch, YouTube and Kick instead of entering a key; the best server is found by itself
- [x] One chat for all platforms with the mark of each, and a choice of where to write. Kick lets no program read
  its chat: there it is only written to, and its own page fits in a panel
- [x] One list of follows, subscriptions, gifts and raids
- [x] What is kept is encrypted by Windows on this computer; nothing goes through a server of ours

## 8. Outputs

- [x] Virtual camera; projectors, multiview
- [x] Control from a Stream Deck through OBS' WebSocket protocol; output timer, automatic scene switcher
- [x] A setup of our own; updates from the releases at GitHub, with what is new in each
- [x] Plugin Manager for extras that come with Umbercast; the first is Live Delay, which is added and dropped while the
      stream runs. How the players of the platforms take the jump has to be seen on real streams
- [x] What's New: the list of changes in the window
- [x] A log for each time that it ran and a report of each crash, on the user's computer only: nothing is uploaded, and
      `umbercast_win::secret::hide` takes every secret out before a line is written
- [ ] Later: an upright 9:16 canvas beside the main one

## 9. Linux and macOS

Umbercast is to run on all three. `crates/core` has no Windows in it. What is in `crates/win` and `crates/camera` has to be
built once more for each of the others, behind the same functions, so that `crates/app` stays one for all.

| Part | Windows, built | Linux | macOS |
|---|---|---|---|
| Drawing, and the window | Direct3D 11 | Vulkan | Metal |
| Displays, windows, games | Windows.Graphics.Capture | PipeWire after a question of the desktop; X11 | ScreenCaptureKit |
| Sound | WASAPI | PipeWire and PulseAudio, through PulseAudio's protocol | Core Audio, ScreenCaptureKit |
| Webcams | Media Foundation | V4L2 | AVFoundation |
| Encoders | Media Foundation (with those of the graphics card), FFmpeg | NVENC, VA-API, x264 and all others through FFmpeg | VideoToolbox and all others through FFmpeg |
| Videos | Media Foundation | FFmpeg | FFmpeg |
| Web pages | WebView2 | WebKitGTK | WKWebView |
| Keys and log-ins | Data Protection API | Secret Service | Keychain |
| Virtual camera | DirectShow | v4l2loopback | Camera extension: Apple only allows it to members of its paid developer programme |

- [x] `crates/core` builds for macOS
- [x] Linux: the window, scenes and pictures; displays and windows; sound; videos; recording and streaming; keys; a package
- [x] Linux: web pages, webcams, the virtual camera
- [ ] Linux: hotkeys on Wayland while another window is used, webcams that only PipeWire knows or that only give H.264, a try on
      real desktops
- [x] macOS, first part, as below
- [x] macOS, second part: web pages, webcams
- [x] The tests run on all three for every change

### macOS

For Macs with Apple's own processors and macOS 14 or newer. Nobody here has a Mac: everything is tested on those that GitHub
lends. Whatever needs a person in front of it is untested until somebody has tried it.

First part, so that it records and streams:

- [x] What Linux and macOS have in common lies in `src/unix`: sealing, crash reports, signals, the only one that runs
- [x] Drawing through Metal; the window, with the shortcuts on Cmd and a menu whose Quit asks as the red button does
- [x] Displays and windows through ScreenCaptureKit, whose pictures stay on the graphics card; what to do if macOS does not
      allow it is said
- [x] Sound: microphones and monitoring through audio queues; what the computer and single programs play through
      ScreenCaptureKit, so that no driver has to be installed
- [x] H.264 and H.265 through VideoToolbox by way of FFmpeg, which is also found where Homebrew puts it. ProRes is made by the
      processor for now
- [x] Keys sealed with a key in the Keychain; hotkeys while another program is in front
- [x] An app in a disk image, built by `build.sh` and by GitHub

Second part:

- [x] Web pages as sources and in docks, through WKWebView
- [x] Webcams, through AVFoundation. GitHub has none, so no real one was ever tried
- [ ] What pages keep besides cookies, which macOS 26 can give out and take back

Not without Apple's paid programme (99 dollars a year), which is the owner's decision:

- The virtual camera: an extension of the system has to be signed by a member.
- An app that opens by a double click after the download. Without it, each user has to allow it once in the settings of
  macOS, and macOS asks again for the display and the microphone after each update.

## Left out

OBS' own plugins and scripts (they need OBS itself), plugins by other people (their code would run beside the stream
keys), and capture that injects into a game: Windows
takes the picture of games too, and anti-cheat systems have nothing to object to. So Game Capture has no choices for
overlays of other programs, for SLI or for a limit of pictures a second.

Of OBS' WebSocket protocol: everything that reads or changes the settings of the stream, of a source or of a profile,
as there are keys and addresses among them, and everything that writes a file where another program wants it. The
server only listens to this computer and always wants a password.
