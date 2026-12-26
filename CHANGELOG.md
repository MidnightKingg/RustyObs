# What is new

## Next version

- Plugin Manager, in the menu Tools: extras that come with RustyObs, each off until you turn it on.
- Live Delay, the first plugin: add a delay while you are live, against stream snipers, and drop it again to talk with
  your chat. The stream never stops. With a button, hotkeys and from a Stream Deck.
- Log Files and Crash Reports, in the menu Help: what RustyObs did, and what happened if it crashed. They stay on your
  computer until you show them to somebody, and stream keys, log-ins and the addresses of web pages are not in them.
- What's New, in the menu Help: this list.
- A first version for Linux, to build yourself. It has nearly all that the one for Windows has, but was not yet tried on a real
  desktop.
- A first version for the Mac, to build yourself. It records and streams displays, windows and sound. Web pages, webcams and the
  virtual camera are still missing, and it was only tested by automatic tests.
- Fixed: in the properties of a source, the field you typed in could lose the keyboard when a message above it came or went.
- Fixed: after a click into a page in a dock, the keyboard stayed there when you clicked somewhere else in RustyObs.
- Fixed: a recording with an encoder of FFmpeg could lose the first pictures.
- Fixed: an FFmpeg that no longer answers is stopped after 30 seconds. Before, a recording with it never came to its end.

## 1.0.0 (26 December 2026)

The first version, for Windows.

- Streams to Twitch, YouTube, Kick and others at the same time while it records, with one chat for all of them.
- Scenes, sources, filters, transitions, Studio Mode, an audio mixer with six tracks, a replay buffer and a virtual camera.
- Game Capture that puts nothing into the game, and a bar with what you need most of the chosen source.
- 42 codecs for recordings and 9 for streams, each only offered where it works.
- The status bar shows how each connection takes the stream: bars, bitrate, and dropped frames with their share.
- Imports OBS: profiles, scene collections, hotkeys and settings.
- Speaks OBS' WebSocket protocol, so a Stream Deck can control it.
- A setup of its own, which needs no administrator and removes everything again.
- Tells you when there is a newer version, and updates itself with one click.
