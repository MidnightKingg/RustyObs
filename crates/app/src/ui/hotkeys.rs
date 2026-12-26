//! The page of the settings on which keys are chosen for what Umbercast can do.

use egui::{Button, Event, RichText, Sense, TextEdit, Ui, vec2};
use rusty_core::keys::{Act, Combo, Held, Hotkey, clash};
use rusty_core::project::{Project, Source};
use rusty_win::keys::say;

use super::settings::{Sheet, heading};
use super::{Desk, quiet};
use crate::look::{self, Icon, tone};

const ESCAPE: Combo = Combo { key: 0x1B, held: Held { ctrl: false, alt: false, shift: false, win: false } };

/// Keys are chosen just now: for what, and in place of which of those it has.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Choosing {
    act: Act,
    at: usize,
    ear: Ear,
}

#[derive(Clone, Copy, PartialEq)]
enum Ear {
    /// What is pressed is still what began it.
    Shut,
    Open,
    /// It has been chosen, and is still held.
    Full,
}

/// All that can have keys, in groups. The names of the scenes can be another scene's sources too, so each
/// says what it is.
fn groups(project: &Project) -> Vec<(String, Vec<(Act, String)>)> {
    let named = |acts: &[Act]| acts.iter().map(|act| (*act, act.name().to_owned())).collect::<Vec<_>>();
    let mut out = vec![("General".to_owned(), named(&Act::GENERAL))];
    let quick = project.quick.iter().filter_map(|q| {
        let name = &project.transitions.iter().find(|t| t.id == q.timed.transition)?.name;
        Some((Act::Quick(q.id), format!("{name}{} ({} ms)", if q.black { " to Black" } else { "" }, q.timed.millis)))
    });
    out.push(("Quick Transitions".into(), quick.collect()));
    for scene in &project.scenes {
        let mut acts = named(&[Act::Scene(scene.id)]);
        // What is in a group is below it.
        let layers = scene.layers.iter().rev().flat_map(|l| std::iter::once(l).chain(project.group(l.input).into_iter().flat_map(|g| g.layers.iter().rev())));
        for layer in layers {
            let Some(input) = project.input(layer.input) else { continue };
            acts.extend([Act::Show(layer.id), Act::Hide(layer.id)].map(|act| (act, format!("{} \"{}\"", act.name(), input.name))));
        }
        out.push((format!("Scene \"{}\"", scene.name), acts));
    }
    for input in project.sounds() {
        let id = input.id;
        out.push((format!("Audio \"{}\"", input.name), named(&[Act::Mute(id), Act::Unmute(id), Act::PushToMute(id), Act::PushToTalk(id)])));
    }
    for input in project.inputs.iter().filter(|i| matches!(i.source, Source::Game(_))) {
        out.push((format!("Game Capture \"{}\"", input.name), named(&[Act::Grab(input.id), Act::LetGo(input.id)])));
    }
    for input in project.inputs.iter().filter(|i| i.source.is_played()) {
        let id = input.id;
        out.push((format!("Playback \"{}\"", input.name), named(&[Act::Play(id), Act::Halt(id), Act::Restart(id), Act::End(id), Act::Next(id), Act::Previous(id)])));
    }
    out
}

impl Desk {
    pub(super) fn hotkeys_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        ui.label(quiet("Click a field and press the keys together. They also work while another program is in front, but not while one that runs as administrator is."));
        let search = ui.add(TextEdit::singleline(&mut sheet.wanted).hint_text("Search").desired_width(ui.available_width()).char_limit(60));
        ui.ctx().accesskit_node_builder(search.id, |node| node.set_label("Search"));
        let wanted = sheet.wanted.trim().to_lowercase();
        let all = groups(&self.project);
        let mut found = false;
        for (title, acts) in &all {
            let mine = title.to_lowercase().contains(&wanted);
            let acts: Vec<_> = acts.iter().filter(|(_, name)| mine || name.to_lowercase().contains(&wanted)).collect();
            if acts.is_empty() {
                continue;
            }
            found = true;
            heading(ui, title);
            for (act, name) in acts {
                ui.push_id(act, |ui| row(ui, sheet, *act, name, title, &all));
            }
        }
        if !found {
            ui.label(quiet("Nothing has this name."));
        }
        if ui.input(|i| i.pointer.primary_pressed()) && sheet.choosing.is_some_and(|c| c.ear == Ear::Open) {
            sheet.choosing = None;
        }
    }

    /// Takes the keys that are pressed for the hotkey that is chosen, and keeps them from everything else.
    pub(super) fn choose_keys(&mut self, ctx: &egui::Context) {
        let Some(sheet) = &mut self.dialogs.sheet else { return };
        let Some(Choosing { act, at, ear }) = &mut sheet.choosing else { return };
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_))));
        match ((self.any_key)(), *ear) {
            (None, Ear::Shut) => *ear = Ear::Open,
            (Some(combo), Ear::Open) => {
                *ear = Ear::Full;
                if combo != ESCAPE {
                    let new = Hotkey { act: *act, combo };
                    let place = sheet.hotkeys.iter().enumerate().filter(|(_, h)| h.act == *act).nth(*at).map(|(n, _)| n);
                    match place {
                        _ if sheet.hotkeys.contains(&new) => {}
                        Some(place) => sheet.hotkeys[place] = new,
                        None => sheet.hotkeys.push(new),
                    }
                }
            }
            (None, Ear::Full) => sheet.choosing = None,
            _ => {}
        }
    }
}

/// One thing that can be done, and the keys that do it.
fn row(ui: &mut Ui, sheet: &mut Sheet, act: Act, name: &str, group: &str, all: &[(String, Vec<(Act, String)>)]) {
    let mine: Vec<Combo> = sheet.hotkeys.iter().filter(|h| h.act == act).map(|h| h.combo).collect();
    let choosing = sheet.choosing.filter(|c| c.act == act && c.ear != Ear::Full).map(|c| c.at);
    let lines = mine.len().max(1).max(choosing.map_or(0, |at| at + 1));
    for at in 0..lines {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() * 0.45, 24.0), Sense::hover());
            if at == 0 {
                look::short_text(ui.painter(), rect.left_center() + vec2(8.0, 0.0), rect.width() - 12.0, name, egui::FontId::proportional(13.0), tone().text);
            }
            let combo = mine.get(at).copied();
            let other = combo.and_then(|combo| clash(&sheet.hotkeys, &Hotkey { act, combo }));
            let (text, ink) = match combo {
                _ if choosing == Some(at) => ("Press the keys…".to_owned(), tone().text),
                Some(combo) => (say(combo), if other.is_some() { tone().warn } else { tone().text }),
                None => ("None".to_owned(), tone().dim),
            };
            let said = format!("{group}, {name}: {text}");
            let button = ui.add(Button::new(RichText::new(text).color(ink)).selected(choosing == Some(at)).truncate().min_size(vec2(ui.available_width() - 56.0, 24.0)));
            ui.ctx().accesskit_node_builder(button.id, |node| node.set_label(said));
            if button.clicked() {
                sheet.choosing = Some(Choosing { act, at, ear: Ear::Shut });
                button.request_focus();
            }
            if choosing == Some(at) {
                // Tab and the arrows can be chosen too.
                ui.memory_mut(|m| m.set_focus_lock_filter(button.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            }
            if let Some(other) = other {
                let what = all.iter().find_map(|(title, acts)| acts.iter().find(|(a, _)| *a == other).map(|(_, name)| format!("{title}, {name}")));
                button.on_hover_text(format!("Has the same keys: {}", what.unwrap_or_else(|| other.name().into())));
            }
            ui.spacing_mut().item_spacing.x = 2.0;
            let Some(combo) = combo else { return };
            if look::icon_button(ui, Icon::Close, &format!("Clear {}", say(combo))).clicked() {
                sheet.hotkeys.retain(|h| *h != Hotkey { act, combo });
                sheet.choosing = None;
            }
            if at + 1 == mine.len() && look::icon_button(ui, Icon::Add, &format!("Other Keys for {name}")).clicked() {
                sheet.choosing = Some(Choosing { act, at: at + 1, ear: Ear::Shut });
            }
        });
    }
}
