<p align="center"><img src="assets/logo.svg" width="112" alt=""></p>

<h1 align="center">RustyObs</h1>

<p align="center">A streaming and recording studio for Windows, written from scratch in Rust.</p>

![The RustyObs window: menus and the preview above; below it the docks for scenes, sources, the audio mixer, the platforms, scene transitions and controls](docs/window.png)

RustyObs is laid out like OBS Studio and works like it, so if you know one you know the other. On top of
that it streams to Twitch, YouTube, Kick and others **at the same time** while it records, logs in to them so
that you need no stream key, and shows their chats together in one dock.

> **RustyObs is not OBS Studio.** It is a separate program, and every line of its code is new. It is not
> made by, connected to, or endorsed by the OBS Project. "OBS" and "OBS Studio" belong to their owners.

This is the first version, 0.1. It runs on **Windows only**; Linux and macOS are next, see [the plan](docs/PLAN.md). It
has been tested with automatic tests and on one computer with Windows 11, not yet by many people. Make a test recording
before something that matters.

## What it does

**Several platforms at once**
- Each platform has its own connection. If one is lost it is tried again, and the others do not notice.
- Log in to Twitch, YouTube or Kick, or paste a stream key. The best server is found for you.
- What is best for each platform is chosen by itself: codec, encoder, size, bitrate. Or choose it yourself,
  also with an encoder of its own for each platform.
- One chat and one list of follows, subscriptions, gifts and raids, each line with the mark of its
  platform. You choose where your message goes.

**Scenes and sources**
- Games, displays, windows, webcams, pictures, slide shows, videos (also see-through WebM), web pages for alerts and
  overlays, texts, colours, groups, and scenes inside scenes.
- Game Capture as in OBS: any game that fills a display, one that you choose, or the one in front when you press a hotkey.
  Windows takes the picture, nothing is put into the game. If a game stays black, set it to borderless window.
- A bar below the preview has what you need most of the chosen source: its game, window, display or camera, its volume, its
  text, its colour, play and pause. If nothing is seen, it says why.
- Filters for pictures and for sound, Studio Mode, transitions with stingers, undo for everything.

**Outputs**
- Recording to MKV, MP4, MOV, WebM and others, in 42 codecs from H.264, H.265 and AV1 to ProRes and FFV1. Streams have 9
  codecs of their own. Each is only offered with what it can really do.
- Six audio tracks, replay buffer, pause, chapters, splitting, stream delay.
- A virtual camera for video calls, projectors in windows or on whole displays, a multiview.

**Coming from OBS**
- Import the OBS on your computer, or any folder of one: profiles, scene collections, hotkeys, browser docks
  and settings, and stream keys if you tick them. OBS itself is not changed.
- Import overlay packs. Their scripts are read, never run.
- Control it from a Stream Deck or another program that speaks OBS' WebSocket protocol, version 5.

What is planned and what is left out is in [docs/PLAN.md](docs/PLAN.md).

## Your keys and your privacy

- Stream keys, log-ins, the addresses of web pages and the control password are encrypted by Windows for your
  user account. A copy of the files is worth nothing on another computer. Stream keys and log-ins are never
  written to a log or handed to FFmpeg.
- Twitch, YouTube and Kick are only spoken to over encrypted connections, and only if the server proves who it is.
  A server without encryption is refused until you allow it for that one server.
- RustyObs speaks to the platforms and to the web pages you add, and to nobody else. There is no server of
  ours, no telemetry and no update check. (Web pages are shown by Microsoft's WebView2, which may contact
  Microsoft by itself.)
- Web pages get no camera and no microphone, cannot save files, and cannot open other programs. What the web engine
  notes about their addresses is deleted when they are loaded.
- Profiles and scenes that somebody gives you start nothing by themselves. Their platforms are switched off and bring no
  servers, and before scenes open web pages, cameras, microphones or displays, you are asked. A log-in only ever goes
  to servers of its own platform. An OBS from another folder brings its servers, and its keys if you tick them, but its
  platforms are switched off too.
- The control server is off until you turn it on. It then only listens to your own computer and always wants a
  password. It gives nobody your keys.
- Your scenes, with the names of the windows and files in them, are kept as plain text in
  `%APPDATA%\RustyObs`.

Encryption protects your keys on a stolen disk or in a backup. It does not protect them from a program that
already runs as you on your computer: nothing that a program keeps can.

## What you need

- Windows 11, 64-bit. Windows 10 (version 2004 or newer) should do, but nobody has tried it. The N editions need
  Microsoft's Media Feature Pack.
- A graphics card with Direct3D 11. NVIDIA and AMD encoders were tested, Intel's were not.
- For web pages, Microsoft's WebView2, which comes with Windows 11.
- Optional: [FFmpeg](https://ffmpeg.org), for the codecs that Windows does not have. It was tested with version 9. Put
  `ffmpeg.exe` on the `PATH`, beside RustyObs, or choose it in the settings. Without it those codecs are not offered.

## Build it

Install [Rust](https://rustup.rs) 1.95 or newer with the MSVC build tools, then:

```powershell
git clone https://github.com/MidnightKingg/RustyObs
cd RustyObs
cargo build --release
```

The program is `target\release\rustyobs.exe`. Keep `rustyobs_camera.dll` beside it: that is the virtual camera. Both are
only built if you build the whole project, as above.

If you copy them somewhere else, give them a folder of their own, not the one for downloads: Windows also looks for parts
of a program beside it. Nobody has signed the program, so Windows or your virus protection may warn about it.

The tests run with `cargo test` and need a graphics card. Some more use FFmpeg, the internet, or this
computer's displays and sound, and only run by name:
`cargo test -p rustyobs several_platforms -- --ignored`.

## Use it

1. Open **Settings, Stream**, add your platforms, and choose **Connect Account** or **Use Stream Key**.
2. Add what you want to show with the plus in the **Sources** dock.
3. Press **Start Streaming** or **Start Recording** in **Controls**. Recordings are kept in `Videos\RustyObs`.

To bring your OBS along: **File, Import from OBS…**

### Log in

The platforms only let a program log in that is registered with them. As RustyObs has no server that could keep
a secret, you register your own copy once. It is free, and the dialog shows each step and the address to enter:

| Platform | Where | Good to know |
|---|---|---|
| Twitch | [dev.twitch.tv/console](https://dev.twitch.tv/console) | Client type "Public" |
| YouTube | [console.cloud.google.com](https://console.cloud.google.com) | Turn on "YouTube Data API v3" and create a "Desktop app" client. Publish the app, or Google ends the log-in after 7 days |
| Kick | [Kick's settings, Developer](https://kick.com/settings/developer) | Needs two-factor authentication. Kick lets no program read its chat, so there you can write, and its own chat page fits in a dock |

With a stream key you need none of this, but there is no chat then.

### Virtual camera

Press **Start Virtual Camera** and choose "RustyObs Virtual Camera" in the other program. A program that was open
when the camera was first started has to be started again. 32-bit programs, programs that run as administrator, and those that
only know Windows' newest camera interface do not see it.

### Stream Deck and other programs

Turn it on in **Tools, WebSocket Server Settings**, and enter the port and the password in the other program, where it asks
for those of OBS. Programs that instead need a plugin inside OBS cannot work.

## How it is made

[docs/DESIGN.md](docs/DESIGN.md) says how the parts fit together.

## Licence

RustyObs is free software under the [GNU General Public License, version 3](LICENSE). It comes with no
warranty.

It is built with the work of others, all listed in `Cargo.lock`; among them [egui](https://github.com/emilk/egui) for the
window, [windows-rs](https://github.com/microsoft/windows-rs), [webview2-com](https://github.com/wravery/webview2-rs) for web
pages and [nnnoiseless](https://github.com/jneem/nnnoiseless) for noise suppression (BSD 3-Clause). The typeface
[Barlow](https://github.com/jpt/barlow) by Jeremy Tribby, under the [SIL Open Font License](assets/fonts/OFL.txt), stands in
where Windows' own is missing.
