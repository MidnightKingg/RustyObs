# Plan

RustyObs is to have the layout, the style and the features of OBS Studio 33, and what OBS needs plugins
for: several platforms at once, one chat for all of them. Every line is new, and the name, the logo and the
icons are RustyObs' own.

`[x]` is built and tested, `[ ]` is not yet.

## 1. Layout

- [ ] Menus: File, Edit, View, Docks, Profile, Scene Collection, Tools, Help
- [ ] Preview above; docks below: Scenes, Sources, Audio Mixer, Scene Transitions, Controls
- [ ] Docks can be moved to the left, right or bottom, resized, hidden, locked and reset
- [ ] Toolbar for the chosen source: Properties, Filters, and play and pause for media
- [ ] Status bar: each platform, lost pictures, LIVE and REC time, CPU, FPS
- [ ] Stats, full screen, always on top, scenes as a grid
- [ ] Profiles and scene collections: new, duplicate, rename, remove, import, export

## 2. Settings and dialogs

- [ ] Settings with General, Appearance, Stream, Output, Audio, Video, Hotkeys, Accessibility, Advanced, and
      OK, Cancel, Apply
- [ ] Properties, with a preview; Add Source with what there already is; Edit Transform
- [ ] Copy, paste and duplicate sources, filters and transforms; flip, rotate, order

## 3. Encoders

- [ ] H.264, HEVC and AV1 of NVIDIA, AMD and Intel, and Windows' own on the processor, to choose from
- [ ] An encoder for each: the recording, the streams, and each platform that wants its own
- [ ] Rate control (CBR, VBR, CQP), key pictures, profile; more than one encoder at once
- [ ] Split files, file names, stream delay, reconnecting

## 4. Studio Mode, transitions, filters

- [ ] Studio Mode with quick transitions, a T-bar and swapping
- [ ] Cut, Fade, Slide, Swipe, Fade to Color, Luma Wipe, Stinger; one of its own for a scene
- [ ] Filters for pictures: crop, colour correction, chroma, colour and luma key, sharpen, scroll, mask, LUT,
      delay, scaling
- [ ] Filters for sound: gain, noise suppression, noise gate, expander, compressor, limiter, equalizer, invert

## 5. Sound, hotkeys, replay

- [ ] Six tracks, monitoring, sync offset, balance, mono, push-to-talk and push-to-mute, application audio
- [ ] Hotkeys for everything, also while a game is in front
- [ ] Replay buffer, pause, screenshots

## 6. Sources

- [ ] Browser (alerts, overlays, chat), also as docks
- [ ] Media with video, sound and see-through WebM; image slide show
- [ ] Groups, scenes in scenes, text with outline and from a file, colour with opacity
- [ ] Import of OBS scene collections and of overlay packs such as Cybernetik; scripts are read, never run

## 7. Platforms

- [ ] Log in to Twitch, YouTube and Kick instead of entering a key; the best server is found by itself
- [ ] One chat for all platforms with the mark of each, and a choice of where to write
- [ ] One list of follows, subscriptions, gifts and raids
- [ ] What is kept is encrypted by Windows on this computer; nothing goes through a server of ours

## 8. Outputs

- [ ] Virtual camera; projectors, multiview; upright 9:16 canvas beside the main one
- [ ] Control from a Stream Deck through OBS' WebSocket protocol; output timer, automatic scene switcher

## Left out

OBS' own plugins and scripts (they need OBS itself), and capture that injects into a game: displays and
windows take games too, and anti-cheat systems have nothing to object to.
