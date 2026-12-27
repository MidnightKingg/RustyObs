<p align="center"><img src="assets/logo.svg" width="112" alt=""></p>

<h1 align="center">Umbercast</h1>

<p align="center">Stream to several platforms at once while you record.<br>A free studio for Windows, Linux and the Mac, written from scratch in Rust.</p>

<p align="center">
  <a href="https://github.com/MidnightKingg/Umbercast/releases/latest"><img src="assets/download.svg" alt="Download Umbercast"></a>
  <a href="https://streamelements.com/midnightkingg/tip"><img src="assets/tip.svg" alt="Leave a tip"></a>
</p>

![The Umbercast window: scenes as live pictures on the left, the preview in the middle with one bar of buttons and the sound under it, sources and platforms on the right](docs/window.png)

Umbercast has scenes, sources and an audio mixer, as you know them from streaming programs, in a window that you make
your own. It streams to Twitch, YouTube, Kick and others **at the same time** while it records, logs in to them so that
you need no stream key, and shows their chats together in one panel.

> Umbercast is a program of its own, and every line of its code is new. It is not made by, connected to, or endorsed by
> the OBS Project, whose name is only used here to say which files and programs Umbercast works with.

[Install](#install) · [First steps](#use-it) · [What it does](#what-it-does) · [Privacy](#your-keys-and-your-privacy) · [Build it yourself](#build-it-yourself) · [What is new](CHANGELOG.md)

## Install

Everything is on the page of the [newest release](https://github.com/MidnightKingg/Umbercast/releases/latest):

| System | File | How well it was tried |
|---|---|---|
| [Windows](#on-windows) | `Umbercast-1.0.0-Setup.exe` | On a real computer, and by automatic tests |
| [Linux](#on-linux) | `Umbercast-1.0.0-Linux-x86_64.deb` or `.tar.gz` | By automatic tests, not yet on a real desktop |
| [Mac](#on-a-mac) | `Umbercast-1.0.0-Mac-arm64.dmg` | By automatic tests on the Macs of GitHub. Nobody has sat in front of it yet |

This is the first version, so make a test recording before something that matters, and please
[tell what does not work](https://github.com/MidnightKingg/Umbercast/issues/new/choose).

All of them are built by GitHub from the source you see here, not on somebody's computer. GitHub's own program can prove it:
`gh attestation verify <the file> --repo MidnightKingg/Umbercast`

When there is a newer version, Umbercast tells you at its start, with what is new. **Help, Check for Updates** looks at any
time. On Windows, press **Update Now**, and it fetches it, closes, and opens again as the new one. On Linux and on a Mac you
get it from its page. Your scenes and settings stay.

### On Windows

1. Start the setup and press **Install**. It needs no administrator.
2. Open Umbercast from the start menu.

**Windows may say that it does not know this program.** Nobody has paid for a signature yet, so this is expected: choose
**More info, Run anyway**, but only if you got it from this page. Some virus protection asks too. If you would rather trust
nobody, [build it yourself](#build-it-yourself): that takes a double-click.

To remove Umbercast, open Windows' **Settings, Apps, Installed apps**. It asks whether your scenes and settings should go too.

You need:
- Windows 11, 64-bit. Windows 10 (version 2004 or newer) should do, but nobody has tried it. The N editions need
  Microsoft's Media Feature Pack.
- A graphics card with Direct3D 11. NVIDIA and AMD encoders were tested, Intel's were not.
- For web pages, Microsoft's WebView2, which comes with Windows 11.
- Optional: [FFmpeg](https://ffmpeg.org), for the codecs that Windows does not have. It was tested with version 9. Put
  `ffmpeg.exe` on the `PATH`, beside Umbercast, or choose it in the settings. Without it those codecs are not offered.

### On Linux

It does nearly all that it does on Windows, with the same window. On Debian 13, Ubuntu 24.04, their relatives and newer ones:

```sh
sudo apt install ./Umbercast-1.0.0-Linux-x86_64.deb
```

That brings along what it needs, and `sudo apt remove umbercast` removes it again. On other systems, unpack the archive and start
`usr/bin/umbercast` in it.

You need:
- A 64-bit processor by Intel or AMD, a graphics card with Vulkan, and PipeWire or PulseAudio for sound.
- FFmpeg with its `ffprobe`: here it encodes everything and reads the videos. With an NVIDIA card it uses NVENC. For AMD and Intel
  it uses VA-API, which nobody has tried yet. Otherwise the processor encodes. Fedora's own FFmpeg comes without H.264:
  take the one of RPM Fusion.
- For web pages, WebKitGTK 4.1 (2.42 or newer). Scripts of a page run locked up in a sandbox if your system has `bubblewrap` and
  lets it: Ubuntu does if you install the package, not if you unpack the archive.
- For the virtual camera, `v4l2loopback`: `sudo apt install v4l2loopback-dkms`. The first time after each start of the computer,
  your system asks for your password, because it is a part of Linux itself.
- Webcams that Linux knows by itself (V4L2), which nearly all with a USB plug are. Those that only give H.264 are not used yet.
- On Wayland, your desktop asks you what Umbercast may show: Choose Again, in the properties of the source, asks once more. It
  needs XWayland, and hotkeys only work while a window that runs through it has the keyboard.

### On a Mac

It records and streams displays, windows and sound with the same window. **Web pages, webcams and the virtual camera are still
missing.**

1. Open the disk image, and pull Umbercast into the folder Applications.
2. Install FFmpeg with [Homebrew](https://brew.sh): `brew install ffmpeg`. Here it encodes everything and reads the videos. H.264 and
   H.265 are made by the Mac's own VideoToolbox, the others by the processor.
3. Open Umbercast. **macOS stops it the first time**, as the app is not signed by a member of Apple's paid programme: allow it in
   System Settings, Privacy & Security, with **Open Anyway**, but only if you got it from this page.
4. Allow what it asks for, also there: Screen & System Audio Recording for displays, windows and what the computer plays,
   Microphone, and Input Monitoring for hotkeys while you use another program. Start it again after that.

After each new version macOS may ask for all of this again. To remove Umbercast, put it in the bin.

You need macOS 14 or newer, and a Mac with one of Apple's own processors.

## Use it

1. Open **Settings, Stream**, add your platforms, and choose **Connect Account** or **Use Stream Key**.
2. Add what you want to show with the plus in the panel **Sources**.
3. Press **Go Live** or **Record** in the bar under the picture. Recordings are kept in the folder `Umbercast` of your videos.

To bring your OBS along: **File, Import from OBS…**

### Log in

The platforms only let a program log in that is registered with them. As Umbercast has no server that could keep
a secret, you register your own copy once. It is free, and the dialog shows each step and the address to enter:

| Platform | Where | Good to know |
|---|---|---|
| Twitch | [dev.twitch.tv/console](https://dev.twitch.tv/console) | Client type "Public" |
| YouTube | [console.cloud.google.com](https://console.cloud.google.com) | Turn on "YouTube Data API v3" and create a "Desktop app" client. Publish the app, or Google ends the log-in after 7 days |
| Kick | [Kick's settings, Developer](https://kick.com/settings/developer) | Needs two-factor authentication. Kick lets no program read its chat, so there you can write, and its own chat page fits in a panel |

With a stream key you need none of this, but there is no chat then.

### Virtual camera

Start it with the camera in the bar under the picture, and choose "Umbercast Virtual Camera" in the other program. A program that
was open when the camera was first started has to be started again. On Windows, 32-bit programs, programs that run as
administrator, and those that only know Windows' newest camera interface do not see it. There is none for the Mac yet.

### Stream Deck and other programs

Turn it on in **Tools, WebSocket Server Settings**, and enter the port and the password in the other program, where it asks
for those of OBS. Programs that instead need a plugin inside OBS cannot work.

With Live Delay on, the hotkeys `Umbercast.AddStreamDelay` and `Umbercast.BackToLive` add the delay and drop it.
`Umbercast.HideEverything` and `Umbercast.ShowEverything` hide all that viewers see and hear, and take it back.

## What it does

**Several platforms at once**
- Each platform has its own connection. If one is lost it is tried again, and the others do not notice.
- Log in to Twitch, YouTube or Kick, or paste a stream key. The best server is found for you.
- What is best for each platform is chosen by itself: codec, encoder, size, bitrate. Or choose it yourself,
  also with an encoder of its own for each platform.
- If your connection gets too slow, the bitrate goes down until it is well again, instead of frames being lost. A platform
  with a good connection and your recording keep their quality. This needs an encoder of Windows or of the graphics card,
  not one of FFmpeg, so it is not there on Linux and the Mac yet.
- Hide Everything: one hotkey, and viewers see a black picture and hear nothing until you take it back. If your stream has a
  delay, they never see what waited there either.
- On Windows, streams and recordings go before a heavy game, so that it does not take their frames.
- One chat and one list of follows, subscriptions, gifts and raids, each line with the mark of its
  platform. You choose where your message goes.

**Scenes and sources**
- Games, displays, windows, webcams, pictures, slide shows, videos (also see-through WebM), web pages for alerts and
  overlays, texts, colours, groups, and scenes inside scenes.
- Game Capture: any game that fills a display, one that you choose, or the one in front when you press a hotkey.
  The system takes the picture, nothing is put into the game. If a game stays black, set it to borderless window.
- A bar below the preview has what you need most of the chosen source: its game, window, display or camera, its volume, its
  text, its colour, play and pause. If nothing is seen, it says why.
- Filters for pictures and for sound, Studio Mode, transitions with stingers, undo for everything.
- Files that you moved are found again: choose a folder, and Umbercast looks for all of them in it.

**Outputs**
- Recording to MKV, MP4, MOV, WebM and others, in 42 codecs from H.264, H.265 and AV1 to ProRes and FFV1. Streams have 9
  codecs of their own. Each is only offered with what it can really do.
- Six audio tracks, replay buffer, pause, chapters, splitting, stream delay.
- Live Delay: add a delay while you are live, against stream snipers, and drop it again to talk with your chat. The stream
  never stops. Turn it on in **Tools, Plugin Manager**.
- The bar with the buttons shows how your connection takes the stream: bars, frames, and bitrate. Hover over it to see
  each platform and its dropped frames.
- A virtual camera for video calls, projectors in windows or on whole displays, a multiview.

**Make it yours**
- Eight themes, and your own: every colour, the font, how round, wide and large things are. Give them to others as files.
- Three layouts, and your own: panels go to any side, float over the picture, or stand behind each other as tabs. You
  choose which buttons the bar has.
- On Windows it can minimize to the system tray, with a menu to stream and record.
- It fits every display: small and large ones, ultrawide and upright ones, and comes back on the one where it was.
- Things move smoothly, faster, slower, or not at all.

**Coming from OBS**
- Import the OBS on your computer, or any folder of one: profiles, scene collections, hotkeys, browser docks
  and settings, and stream keys if you tick them. OBS itself is not changed.
- Import overlay packs. Their scripts are read, never run.
- Control it from a Stream Deck or another program that speaks OBS' WebSocket protocol, version 5.

What is planned and what is left out is in [docs/PLAN.md](docs/PLAN.md).

## Your keys and your privacy

- Stream keys, log-ins, the addresses of web pages and the control password are encrypted for your
  user account. A copy of the files is worth nothing on another computer. Stream keys and log-ins are never
  written to a log or handed to FFmpeg.
- Umbercast writes a log each time it runs, and a report if it crashes, for when you ask somebody for help: **Help, Log
  Files** and **Crash Reports**. They stay with your scenes, the newest ten of each, and are sent nowhere. In them are
  your system and graphics card, when streams and recordings began and ended, what went wrong, and the names of
  your sources and of files that are missing. Look through them before you show them to others.
- Twitch, YouTube and Kick are only spoken to over encrypted connections, and only if the server proves who it is.
  A server without encryption is refused until you allow it for that one server.
- Umbercast speaks to the platforms, to the web pages you add, and at its start to GitHub: it asks there which version is the
  newest. That tells GitHub your internet address, as opening this page does, and nothing else about you. You can turn it
  off in **Settings, General**. There is no server of ours and no telemetry. Links, such as the one for a tip, open in your
  browser when you click them. (On Windows, web pages are shown by Microsoft's WebView2, which may contact Microsoft by itself.)
- An update only comes from this project's releases, over an encrypted connection, and is thrown away if its SHA-256 is not
  the one that GitHub names. Nothing is fetched or installed before you press **Update Now**.
- Web pages get no camera and no microphone, cannot save files, and cannot open other programs. What the web engine
  notes about their addresses is deleted when they are loaded.
- Profiles and scenes that somebody gives you start nothing by themselves. Their platforms are switched off and bring no
  servers, and before scenes open web pages, cameras, microphones or displays, you are asked. A log-in only ever goes
  to servers of its own platform. An OBS from another folder brings its servers, and its keys if you tick them, but its
  platforms are switched off too.
- The control server is off until you turn it on. It then only listens to your own computer and always wants a
  password. It gives nobody your keys.
- Your scenes, with the names of the windows and files in them, are kept as plain text in
  `%APPDATA%\Umbercast` on Windows.
- On Windows, Windows itself encrypts all this. On Linux the key for it is in your desktop's keyring, and the files are in
  `~/.config/Umbercast`, which only you can open. Without a keyring no stream key and no log-in is kept, and web pages forget
  theirs too. On a Mac the key is in your keychain, and the files are in `~/Library/Application Support/Umbercast`.

Encryption protects your keys on a stolen disk or in a backup. It does not protect them from a program that
already runs as you on your computer: nothing that a program keeps can.

## Build it yourself

[Download the source code](https://github.com/MidnightKingg/Umbercast/archive/refs/heads/main.zip) and unpack it, or clone it with
Git, and install [Rust](https://rustup.rs).

- **Windows:** say yes when Rust offers the Visual Studio build tools, then double-click **`build.bat`**. The program and its setup
  are then in `target\release`. If you copy the program somewhere else, take `umbercast_camera.dll` along, and give both a folder
  of their own, not the one for downloads: Windows also looks for parts of a program beside it.
- **Linux:** run `./build.sh`. The package and the archive are then in `target/release`. On Debian 13, Ubuntu 24.04 and their
  relatives, the build needs:

  ```sh
  sudo apt install build-essential pkg-config clang libpipewire-0.3-dev libssl-dev ffmpeg
  ```
- **Mac:** run `./build.sh`. The disk image is then in `target/release`. An app that you built yourself opens without a question.

[docs/DESIGN.md](docs/DESIGN.md) says how the parts fit together, and [CONTRIBUTING.md](CONTRIBUTING.md) how to run the tests
and send a change.

## Leave a tip

Umbercast is free, without adverts and without a paid version. If it is worth something to you,
[leave a tip](https://streamelements.com/midnightkingg/tip). A star on GitHub or a bug report helps too.

## Licence

Umbercast is free software under the [GNU General Public License, version 3](LICENSE). It comes with no
warranty.

It is built with the work of others, all listed with their licences in
[THIRD-PARTY.txt](THIRD-PARTY.txt); among them [egui](https://github.com/emilk/egui) for the
window, [windows-rs](https://github.com/microsoft/windows-rs), [wgpu](https://github.com/gfx-rs/wgpu) for Linux and the Mac, [objc2](https://github.com/madsmtm/objc2) for the Mac, [webview2-com](https://github.com/wravery/webview2-rs) for web
pages on Windows and [nnnoiseless](https://github.com/jneem/nnnoiseless) for noise suppression (BSD 3-Clause). The typeface
[Barlow](https://github.com/jpt/barlow) by Jeremy Tribby, under the [SIL Open Font License](assets/fonts/OFL.txt), stands in
where Windows' own is missing.
