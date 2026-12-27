//! What hotkeys do, also while the window is not seen; replays and screenshots.

use std::thread;
use std::time::Duration;

use umbercast_core::keys::{Act, Held, pressed};
use umbercast_core::project::{Id, Pick, Source};
use umbercast_win::gpu::Picture;
use umbercast_win::player::{Order, Phase as Deck};
use umbercast_win::{draw, say};

use super::Desk;
use crate::record::{Replay, free_file};
use crate::reel::Phase;
use crate::settings::When;
use crate::stream::Broadcast;

/// What a thread did for the user: the file it wrote, or why there is none.
pub(super) type Said = Vec<Result<String, String>>;

/// Everything is hidden.
#[derive(Clone, Copy)]
pub(super) struct Cover {
    /// What the stream had, and gets back.
    pub(super) delay: Duration,
    /// It is to be shown again.
    ends: bool,
}

impl Desk {
    /// One of the keys that are looked after went down or up.
    pub fn key(&mut self, key: u16, down: bool, held: Held) {
        if !down {
            // Also if its hotkey is gone, or does nothing now: nobody should stay silent.
            let ended: Vec<Act> = self.holding.extract_if(.., |(k, _)| *k == key).map(|(_, act)| act).collect();
            return ended.into_iter().for_each(|act| self.hold(act, false));
        }
        let wrong = match self.prefs.hotkeys {
            When::Always => false,
            When::Behind => self.in_front,
            When::InFront => !self.in_front,
        };
        if wrong || self.in_front && self.typing {
            return;
        }
        let acts = pressed(self.settings.hotkeys.iter().chain(&self.project.hotkeys), key, held);
        // All at first: one key can start and stop.
        let mut can: Vec<Act> = acts.into_iter().filter(|act| self.can(*act)).collect();
        // One key for both only lets go of a game: what is in front by then is perhaps not for others.
        let gone: Vec<Act> = can.iter().filter_map(|act| if let Act::LetGo(id) = act { Some(Act::Grab(*id)) } else { None }).collect();
        can.retain(|act| !gone.contains(act));
        for act in can {
            if let Act::PushToMute(_) | Act::PushToTalk(_) = act {
                self.holding.push((key, act));
                self.hold(act, true);
            } else {
                self.act(act);
            }
        }
        // The window may not be drawn for a while.
        self.direct();
    }

    fn hold(&self, act: Act, held: bool) {
        match act {
            Act::PushToMute(id) => self.studio.mixer.press(id, true, held),
            Act::PushToTalk(id) => self.studio.mixer.press(id, false, held),
            _ => {}
        }
    }

    /// Whether there is anything to do.
    pub(super) fn can(&self, act: Act) -> bool {
        let recording = self.recording.as_ref().map(|r| (r.phase(), r.paused()));
        let seen = |id| self.project.all_layers().find(|l| l.id == id).map(|l| l.visible);
        let muted = |id| self.project.input(id).map(|i| i.muted);
        let phase = |id| self.played(id).and_then(|live| Some(live.player()?.status().phase));
        match act {
            Act::StartStream => self.broadcast.is_none(),
            Act::StopStream => self.broadcast.is_some(),
            Act::AddDelay => self.delayed() == Some(false) && self.broadcast.as_ref().is_some_and(|b| b.kept() >= self.prefs.live_delay.long()),
            Act::DropDelay => self.delayed() == Some(true),
            Act::HideAll => self.cover.is_none_or(|c| c.ends),
            Act::ShowAll => self.cover.is_some_and(|c| !c.ends),
            Act::StartRecording => recording.is_none(),
            Act::StopRecording => recording.is_some_and(|(phase, _)| phase != Phase::Stopping),
            Act::Pause => recording == Some((Phase::On, false)),
            Act::Unpause => recording.is_some_and(|(_, paused)| paused),
            Act::SplitFile => recording == Some((Phase::On, false)),
            Act::AddChapter => recording == Some((Phase::On, false)) && self.recording.as_ref().is_some_and(|r| r.chapters),
            Act::StartReplay => self.replay.is_none() && self.settings.replay.on,
            Act::StopReplay | Act::SaveReplay => self.replay.is_some(),
            Act::StartCamera => !self.camera_on(),
            Act::StopCamera => self.camera_on(),
            Act::StartStudioMode => !self.prefs.studio.on,
            Act::StopStudioMode | Act::Transition | Act::Quick(_) => self.prefs.studio.on,
            Act::Show(id) => seen(id) == Some(false),
            Act::Hide(id) => seen(id) == Some(true),
            Act::Mute(id) => muted(id) == Some(false),
            Act::Unmute(id) => muted(id) == Some(true),
            Act::Play(id) => phase(id).is_some_and(|p| p != Deck::Playing),
            Act::Halt(id) => phase(id) == Some(Deck::Playing),
            Act::Restart(id) | Act::End(id) | Act::Next(id) | Act::Previous(id) => phase(id).is_some(),
            Act::Grab(id) => self.project.input(id).is_some_and(|i| matches!(&i.source, Source::Game(game) if game.pick == Pick::Front)),
            Act::LetGo(id) => self.studio.sources.has_grabbed(id),
            Act::Scene(_) | Act::Screenshot | Act::ScreenshotSource | Act::ResetStats | Act::PushToMute(_) | Act::PushToTalk(_) => true,
        }
    }

    /// Whether viewers see everything later, if the plugin can change that now.
    fn delayed(&self) -> Option<bool> {
        self.broadcast.as_ref().filter(|b| self.prefs.live_delay.on && b.leaving.is_none()).map(|b| !b.delay().is_zero())
    }

    pub(super) fn act(&mut self, act: Act) {
        match act {
            Act::StartStream => self.go_live(),
            Act::StopStream => self.leave_stream(),
            Act::AddDelay => self.broadcast.iter().for_each(|b| b.set_delay(self.prefs.live_delay.long())),
            Act::DropDelay => self.broadcast.iter().for_each(|b| b.set_delay(Duration::ZERO)),
            Act::HideAll => self.hide_all(),
            Act::ShowAll => {
                self.cover.iter_mut().for_each(|c| c.ends = true);
                self.uncover();
            }
            Act::StartRecording => self.record(),
            Act::StopRecording => self.recording.iter().for_each(|r| r.stop()),
            Act::Pause | Act::Unpause => self.recording.iter().for_each(|r| r.pause(act == Act::Pause)),
            Act::SplitFile => self.recording.iter().for_each(|r| r.split()),
            Act::AddChapter => self.recording.iter().for_each(|r| r.mark()),
            Act::StartReplay => self.start_replay(),
            Act::StopReplay => self.stop_replay(),
            Act::SaveReplay => self.replay.iter().for_each(|r| r.save()),
            Act::StartCamera => self.start_camera(),
            Act::StopCamera => self.stop_camera(),
            Act::StartStudioMode | Act::StopStudioMode => self.set_studio(act == Act::StartStudioMode),
            Act::Transition => self.take(),
            Act::Screenshot => self.shoot(self.studio.view().program),
            Act::ScreenshotSource => self.shoot_source(self.chosen.unwrap_or(0)),
            Act::ResetStats => self.reset_stats(),
            Act::Quick(id) => {
                if let Some(quick) = self.project.quick.iter().find(|q| q.id == id).cloned()
                    && self.program.passing.is_none()
                {
                    self.quick(&quick);
                }
            }
            Act::Scene(id) => {
                if self.project.scenes.iter().any(|s| s.id == id) {
                    self.show_scene(id);
                }
            }
            Act::Show(id) | Act::Hide(id) => self.project.all_layers_mut().filter(|l| l.id == id).for_each(|l| l.visible = act == Act::Show(id)),
            Act::Mute(id) | Act::Unmute(id) => self.project.input_mut(id).into_iter().for_each(|i| i.muted = act == Act::Mute(id)),
            Act::Play(id) => self.command(id, Order::Play),
            Act::Halt(id) => self.command(id, Order::Pause),
            Act::Restart(id) => self.command(id, Order::Restart),
            Act::End(id) => self.command(id, Order::Stop),
            Act::Next(id) => self.command(id, Order::Next),
            Act::Previous(id) => self.command(id, Order::Previous),
            Act::Grab(id) => self.studio.sources.grab(id),
            Act::LetGo(id) => self.studio.sources.let_go(id),
            Act::PushToMute(_) | Act::PushToTalk(_) => {}
        }
    }

    /// Nobody sees or hears anything from now on, nor what a delay still holds back.
    fn hide_all(&mut self) {
        self.studio.hide(true);
        // Hidden anew before the stream had its delay back, that is still to come.
        let mut delay = self.cover.map_or(Duration::ZERO, |c| c.delay);
        if let Some(broadcast) = self.broadcast.as_ref().filter(|b| !b.delay().is_zero()) {
            delay = broadcast.delay();
            broadcast.keep(delay);
            broadcast.give_up();
        }
        self.cover = Some(Cover { delay, ends: false });
        self.log.say("Everything is hidden");
    }

    /// How long it takes until the stream can have the delay back that it had. Shown before that, viewers would see at once
    /// what the delay is there to hold back.
    fn owed(&self) -> Option<(&Broadcast, Duration)> {
        let (cover, broadcast) = (self.cover?, self.broadcast.as_ref()?);
        let runs = broadcast.leaving.is_none() && broadcast.channels.iter().any(|c| c.status.lock().unwrap().phase != Phase::Off);
        (runs && broadcast.delay().is_zero() && !cover.delay.is_zero()).then(|| (broadcast, cover.delay.saturating_sub(broadcast.kept())))
    }

    /// Shows everything again if that is wanted, as soon as it can be.
    pub(super) fn uncover(&mut self) {
        let Some(Cover { delay, ends: true }) = self.cover else { return };
        if let Some((broadcast, wait)) = self.owed() {
            if !wait.is_zero() {
                return;
            }
            broadcast.set_delay(delay);
        }
        self.studio.hide(false);
        self.cover = None;
        self.log.say("Everything is shown again");
    }

    /// What there is to say while everything is hidden, and what can be done about it.
    pub(super) fn covered(&self) -> Option<(String, Act)> {
        let cover = self.cover?;
        Some(match self.owed() {
            Some((_, wait)) if cover.ends => (format!("Everything is shown again in {} s: the stream needs its delay back first.", wait.as_secs() + 1), Act::HideAll),
            _ => ("Everything is hidden: streams, recordings and the virtual camera have a black picture and no sound.".into(), Act::ShowAll),
        })
    }

    /// The keys that have to be looked after now.
    pub(super) fn watched_keys(&self) -> Vec<u16> {
        let mut keys: Vec<u16> = self.settings.hotkeys.iter().chain(&self.project.hotkeys).map(|h| h.combo.key).collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    pub(super) fn start_replay(&mut self) {
        let take = self.settings.recording(self.project.canvas, &self.devices.backend_now());
        match take.and_then(|take| Replay::start(self.studio.kit(), take, self.settings.replay.clone(), &self.settings.folder)) {
            Ok(replay) => self.replay = Some(replay),
            Err(why) => self.notice(why),
        }
    }

    pub(super) fn stop_replay(&mut self) {
        if let Some(replay) = self.replay.take() {
            // What it writes may take a moment.
            self.ending.push(thread::spawn(move || replay.end().into_iter().map(said).collect()));
        }
    }

    /// Hears from the replay buffer.
    pub(super) fn watch_replay(&mut self) {
        let Some(replay) = &self.replay else { return };
        let (new, status) = (replay.saved(), replay.status.lock().unwrap().clone());
        if let Some(Ok(file)) = new.last() {
            self.remote.replay = Some(file.clone());
        }
        let new = new.into_iter().map(said).collect();
        self.heard(new);
        if status.phase == Phase::Off {
            status.trouble.into_iter().for_each(|why| self.notice(why));
            self.stop_replay();
        }
    }

    pub(super) fn heard(&mut self, all: Said) {
        for one in all {
            match one {
                Ok(text) => self.said = text,
                Err(why) => self.notice(why),
            }
        }
    }

    /// Saves the picture of a source, after its filters.
    pub(super) fn shoot_source(&mut self, layer: Id) {
        let input = self.project.layer(layer).map_or(0, |l| l.input);
        self.shoot(self.studio.view().inputs.remove(&input));
    }

    /// Saves a picture beside the recordings.
    pub(super) fn shoot(&mut self, picture: Option<Picture>) {
        let Some(picture) = picture else { return };
        let (gpu, folder, naming) = (self.studio.gpu.clone(), self.settings.folder.clone(), self.settings.naming.clone());
        let name = naming.name("Screenshot", "", self.settings.fps, picture.size);
        self.ending.push(thread::spawn(move || {
            let (path, made) = free_file(&folder, &name, "png", &naming);
            let done = made.map_err(|e| e.to_string()).and_then(|empty| {
                drop(empty);
                draw::save(&gpu, &picture, &path).map_err(|e| {
                    _ = std::fs::remove_file(&path);
                    say(&e)
                })
            });
            vec![done.map(|()| format!("Screenshot saved to {}", path.display())).map_err(|why| format!("The screenshot cannot be saved: {why}"))]
        }));
    }
}

fn said(saved: Result<std::path::PathBuf, String>) -> Result<String, String> {
    saved.map(|file| format!("Replay saved to {}", file.display())).map_err(|why| format!("The replay was not saved: {why}"))
}
