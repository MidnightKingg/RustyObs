# What is new

## 1.0.1 (27 December 2026)

- **If you update from 1.0.0 on Windows:** your scenes and settings stay, but log in to your platforms once more, and enter your
  stream keys and the addresses of web pages again, before you go live. The password for a Stream Deck is a new one.
- Hide Everything: one hotkey, and streams, recordings and the virtual camera have a black picture and no sound until you take it
  back. You still see your scenes. If your stream has a delay, viewers never see what waited there either, and the delay is
  back before anything is shown again. Choose the keys in **Settings, Hotkeys**; it is also in the menu Tools and for a
  Stream Deck.
- Check for Missing Files, in the menu Scene Collection: choose a folder, and Umbercast finds your moved pictures, videos, masks
  and stingers in it by their names. It also tells you when you open scenes whose files are gone.
- Graphite is the theme that a new Umbercast begins with, and the status bar is shown. If you have Umbercast already, yours
  stays as you set it. They are in **Settings, Appearance** and **Settings, Layout**.
- The menus begin at the left edge: the logo beside them is gone.

### Windows

- A stream gets fewer bits while your connection is too slow for all of them, instead of losing frames, and all of them again
  once it is well. A platform with a good connection and a recording keep their quality. It works with the encoders of the
  graphics card and of Windows, not with those of FFmpeg, and you can turn it off in **Settings, Advanced, Network**.
- A heavy game takes fewer frames from your stream and recording. Umbercast goes before the game while it streams or
  records, and half a second of frames can wait while the graphics card is busy. If a game stutters from that, turn it off in
  **Settings, Advanced, Process Priority**.
- Minimize to the system tray. Umbercast is then an icon beside the clock and not in the taskbar: click it to get the
  window back, right-click it to stream, record, hide everything or exit, and hold the pointer on it to see what is going on.
  Turn it on in **Settings, General, Window**.
- Choose the size and frame rate of a webcam in its properties. If it shows nothing, it says why and what helps:
  no camera is there, another program uses it, or Windows does not allow it.
- A maximized window stays maximized when you start Umbercast a second time.

## 1.0.0 (26 December 2026)

The first version of Umbercast, for Windows, Linux and the Mac.

- Streams to Twitch, YouTube, Kick and others at the same time while it records, with one chat for all of them.
- Scenes as live pictures, one bar with the buttons under the picture, and panels around it: sources, sound, platforms, chat.
- Filters, transitions, Studio Mode, an audio mixer with six tracks, a replay buffer, projectors and a virtual camera.
- Make it yours: eight themes, or your own colours, font, roundness, spacing and text size, which you can give to others.
  Three layouts, or your own: panels go to any side, float, or stand behind each other as tabs, and you choose the
  buttons of the bar.
- Panels, buttons and pages move smoothly. In **Settings, Appearance, Motion** you make it faster, slower, or turn it off.
- Settings with a search, and with ready-made choices for quality, size and colours.
- It fits every display: small, ultrawide and upright ones, with any scale, and it opens on the display where it was.
- Game Capture that puts nothing into the game, and a bar with what you need most of the chosen source.
- 42 codecs for recordings and 9 for streams, each only offered where it works.
- Shows how each connection takes the stream: bars, bitrate, and dropped frames with their share.
- Live Delay, in **Tools, Plugin Manager**: add a delay while you are live, against stream snipers, and drop it again to talk
  with your chat. The stream never stops. With a button, hotkeys and from a Stream Deck.
- Imports OBS: profiles, scene collections, hotkeys and settings. Speaks OBS' WebSocket protocol, so a Stream Deck can
  control it.
- Log Files and Crash Reports, in the menu Help. They stay on your computer until you show them to somebody, and stream
  keys, log-ins and the addresses of web pages are not in them.
- Tells you when there is a newer version. On Windows it updates itself with one click.

### Windows

- A setup of its own, which needs no administrator and removes everything again.
- Fixed: with an NVIDIA graphics card, it could crash now and then when a recording or a stream ended.

### Linux

- A package for Debian 13, Ubuntu 24.04 and newer, and an archive for others.
- It has nearly all that the one for Windows has, but was not yet tried on a real desktop.

### Mac

- An app for macOS 14 and newer, on Apple's own processors. It records and streams displays, windows and sound.
- Web pages, webcams and the virtual camera are still missing, and it was only tested by automatic tests.
- macOS stops it the first time: allow it in System Settings, Privacy & Security, with **Open Anyway**.
