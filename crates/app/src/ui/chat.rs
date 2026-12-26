//! The docks with the chat of all platforms and with what happens at them, and how accounts are connected.

use egui::text::{LayoutJob, TextFormat};
use egui::{Button, Color32, CornerRadius, Label, RichText, ScrollArea, Sense, TextEdit, Ui, vec2};
use rusty_win::secret;

use super::docks::{Dock, hint, with_tools};
use super::settings::Page;
use super::sources::field;
use super::{Desk, quiet};
use crate::accounts::{Accounts, Ids, KICK_COMES_BACK_TO, Login};
use crate::chat::{Message, longest};
use crate::look::{self, tone};
use crate::settings::{Destination, Platform, Privacy};

const KICK_CHAT: &str = "Kick Chat";

/// How the user gets the ID of an app of their own, once.
struct Guide {
    page: &'static str,
    steps: &'static [&'static str],
    /// What has to be entered there to the letter.
    back: &'static str,
    has_secret: bool,
}

fn guide(platform: Platform) -> Guide {
    match platform {
        Platform::Twitch => Guide {
            page: "https://dev.twitch.tv/console/apps/create",
            steps: &[
                "Open the page and register an application. Any name will do.",
                "OAuth Redirect URL: the one below. Category: Broadcaster Suite. Client Type: Public.",
                "Choose Create, then Manage, and copy the Client ID to here.",
            ],
            back: "http://localhost",
            has_secret: false,
        },
        Platform::YouTube => Guide {
            page: "https://console.cloud.google.com/apis/library/youtube.googleapis.com",
            steps: &[
                "Open the page, create a project, and enable the YouTube Data API v3 in it.",
                "Under Google Auth Platform, choose External, and publish the app under Audience. If it is only in testing, you have to log in again every week.",
                "Under Clients, create one of the type Desktop app, and copy its ID and its secret to here.",
                "When you log in, Google warns that it has not verified the app. It means this one of yours: go on under Advanced.",
            ],
            back: "",
            has_secret: true,
        },
        _ => Guide {
            page: "https://kick.com/settings/developer",
            steps: &[
                "Open the page and create an app. Kick wants two-factor authentication to be on for that.",
                "Redirect URL: the one below. Allow it to read your user, your channel and your stream key, and to write to the chat.",
                "Copy its client ID and its client secret to here.",
            ],
            back: KICK_COMES_BACK_TO,
            has_secret: true,
        },
    }
}

/// The ID of an app while it is entered.
pub(super) struct Setup {
    platform: Platform,
    ids: Ids,
}

fn message(ui: &mut Ui, message: &Message) {
    let t = tone();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (mark, _) = ui.allocate_exact_size(vec2(15.0, 18.0), Sense::hover());
        look::platform_mark(ui.painter(), mark, message.platform, 1.0);
        let mut job = LayoutJob::default();
        let mut add = |text: &str, font: egui::FontId, color: Color32| job.append(text, 0.0, TextFormat { font_id: font, color, ..Default::default() });
        if !message.failed {
            if !message.role.is_empty() {
                add(&format!("{} ", message.role), egui::FontId::proportional(11.0), t.dim);
            }
            add(&message.name, look::strong(13.0), look::name_color(message.color, &message.name, t.sunk));
            add(": ", egui::FontId::proportional(13.0), t.dim);
        }
        add(&message.text, egui::FontId::proportional(13.0), if message.failed { t.warn } else { t.text });
        ui.add(Label::new(job).wrap()).on_hover_text(format!("{}, {}", message.platform.name(), message.time));
    });
}

impl Desk {
    /// Listens to the platforms while one of the docks is there, and shows them once there is something to show.
    pub(super) fn watch_chat(&mut self) {
        if !self.prefs.met_chat && Accounts::PLATFORMS.iter().any(|p| self.accounts.user(*p).is_some()) {
            self.prefs.met_chat = true;
            for dock in [Dock::Chat, Dock::Activity] {
                self.prefs.layout.place_mut(dock).into_iter().for_each(|place| place.shown = true);
            }
        }
        let wanted = self.prefs.layout.places.iter().any(|p| p.shown && matches!(p.dock, Dock::Chat | Dock::Activity));
        self.chat.listen(wanted);
    }

    /// Those that are connected.
    fn connected(&self) -> Vec<Platform> {
        Accounts::PLATFORMS.into_iter().filter(|p| self.accounts.user(*p).is_some()).collect()
    }

    /// Says how a dock gets something to show.
    fn unconnected(&mut self, ui: &mut Ui, list: egui::Rect, text: &str) {
        hint(ui, list.with_max_y(list.bottom() - 30.0), text);
        let button = egui::Rect::from_center_size(list.center() + vec2(0.0, 40.0), vec2(150.0, 26.0)).intersect(list);
        if ui.put(button, Button::new("Connect Account")).clicked() {
            self.open_settings();
            self.dialogs.sheet.iter_mut().for_each(|s| s.page = Page::Stream);
        }
    }

    pub(super) fn chat_dock(&mut self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        let connected = self.connected();
        let (mut list, tools) = with_tools(ui);
        if connected.is_empty() {
            list.max.y = tools.max.y;
            ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
            return self.unconnected(ui, list, "The chats of Twitch, YouTube and Kick together, once your accounts are connected.");
        }
        let troubles: Vec<(Platform, String)> = connected.iter().filter_map(|p| Some((*p, self.chat.said().troubles.get(p)?.clone()))).collect();
        let kick = connected.contains(&Platform::Kick) && !self.prefs.layout.pages.iter().any(|p| p.name == KICK_CHAT);
        let below = egui::UiBuilder::new().id_salt("notes").max_rect(list).layout(egui::Layout::bottom_up(egui::Align::Min));
        let top = ui.scope_builder(below, |ui| {
            for (platform, why) in &troubles {
                ui.add(Label::new(quiet(why.as_str())).wrap()).on_hover_text(platform.name());
            }
            if kick {
                if ui.add(Button::new("Show Kick's Own Chat").small()).clicked() {
                    self.show_kick_chat();
                }
                ui.add(Label::new(quiet("Kick lets programs write to its chat, but not read it.")).wrap());
            }
            ui.min_rect().top()
        });
        if kick || !troubles.is_empty() {
            list.max.y = (top.inner - 4.0).max(list.min.y);
        }
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        if self.chat.said().messages.is_empty() {
            hint(ui, list, "Nothing was written yet.");
        }
        ui.scope_builder(egui::UiBuilder::new().id_salt("messages").max_rect(list.shrink(5.0)), |ui| {
            let out = ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                self.chat.said().messages.iter().for_each(|one| message(ui, one));
            });
            let at_end = out.state.clamped_offset().y + out.inner_rect.height() > out.content_size.y - 8.0;
            self.chat.said().held = !at_end;
        });
        ui.scope_builder(egui::UiBuilder::new().id_salt("write").max_rect(tools).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| self.write_chat(ui, &connected));
    }

    fn write_chat(&mut self, ui: &mut Ui, connected: &[Platform]) {
        ui.spacing_mut().item_spacing.x = 2.0;
        for platform in connected {
            let mut on = !self.prefs.chat_not_to.contains(platform);
            if look::platform_toggle(ui, *platform, &mut on, &format!("Write to {}", platform.name())).clicked() {
                self.prefs.chat_not_to.retain(|p| p != platform);
                if !on {
                    self.prefs.chat_not_to.push(*platform);
                }
            }
        }
        let to: Vec<Platform> = connected.iter().copied().filter(|p| !self.prefs.chat_not_to.contains(p)).collect();
        ui.add_space(4.0);
        ui.add_enabled_ui(!to.is_empty(), |ui| {
            let names: Vec<&str> = to.iter().map(|p| p.name()).collect();
            let hint = if to.is_empty() { "Choose where to write".to_owned() } else { format!("Write to {}", names.join(", ")) };
            let most = to.iter().map(|p| longest(*p)).min().unwrap_or(0);
            let text = TextEdit::singleline(&mut self.writing).id_salt("chat").hint_text(hint).desired_width(ui.available_width() - 56.0).char_limit(most);
            let typed = ui.add(text);
            let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            // Written before a platform was switched on that takes less.
            let over = self.writing.chars().count().saturating_sub(most);
            let can = !self.writing.trim().is_empty() && over == 0;
            let mut send = ui.add_enabled(can, Button::new("Send").min_size(vec2(50.0, 24.0)));
            if over > 0 {
                send = send.on_disabled_hover_text(format!("{over} characters too many for one of these platforms."));
            }
            if can && (entered || send.clicked()) {
                self.chat.say(&to, &std::mem::take(&mut self.writing));
            }
            if entered {
                typed.request_focus();
            }
        });
    }

    /// The page with the chat of Kick alone, in a dock of its own.
    fn show_kick_chat(&mut self) {
        match self.accounts.kick_chat().and_then(|page| secret::seal(&page)) {
            Some(sealed) => {
                self.prefs.layout.add_page(KICK_CHAT, sealed);
                self.prefs.layout.places.iter_mut().rev().take(1).for_each(|place| place.shown = true);
            }
            None => self.notice("The page of your chat at Kick cannot be shown here."),
        }
    }

    pub(super) fn activity_dock(&mut self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        let list = ui.available_rect_before_wrap();
        ui.painter().rect_filled(list, CornerRadius::same(4), tone().sunk);
        let connected = self.connected();
        if connected.is_empty() {
            return self.unconnected(ui, list, "Who follows, subscribes, cheers or raids, once your accounts are connected.");
        }
        let said = self.chat.said();
        if said.happenings.is_empty() {
            let kick = if connected.contains(&Platform::Kick) { " Kick does not tell programs about it." } else { "" };
            hint(ui, list, &format!("Nothing has happened yet. Follows, subscriptions, cheers, raids and Super Chats are shown here.{kick}"));
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(5.0)), |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for one in &said.happenings {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (mark, _) = ui.allocate_exact_size(vec2(15.0, 18.0), Sense::hover());
                        look::platform_mark(ui.painter(), mark, one.platform, 1.0);
                        let mut job = LayoutJob::default();
                        for (text, font, color) in [(&one.time, look::numbers(11.0), tone().dim), (&one.name, look::strong(13.0), tone().text), (&one.what, egui::FontId::proportional(13.0), tone().text)] {
                            let space = if job.is_empty() { 0.0 } else { 5.0 };
                            job.append(text, space, TextFormat { font_id: font, color, ..Default::default() });
                        }
                        ui.add(Label::new(job).wrap());
                    });
                }
            });
        });
    }

    /// How a destination gets its key: from the account, or from the user.
    pub(super) fn edit_connection(&mut self, ui: &mut Ui, destination: &mut Destination) {
        let platform = destination.platform;
        field(ui, "", |ui| {
            let account = ui.radio_value(&mut destination.account, true, "Connect Account (recommended)");
            account | ui.radio_value(&mut destination.account, false, "Use Stream Key")
        });
        if !destination.account {
            return;
        }
        self.edit_account(ui, platform);
        if platform == Platform::YouTube {
            field(ui, "Title", |ui| ui.add(TextEdit::singleline(&mut destination.title).hint_text("Live").desired_width(ui.available_width()).char_limit(100)));
            field(ui, "Privacy", |ui| {
                let all = [(Privacy::Public, "Public"), (Privacy::Unlisted, "Unlisted"), (Privacy::Private, "Private")];
                let now = all.iter().find(|(one, _)| *one == destination.privacy).map_or("", |(_, name)| name);
                egui::ComboBox::from_id_salt("privacy").width(140.0).selected_text(now).show_ui(ui, |ui| {
                    for (one, name) in all {
                        ui.selectable_value(&mut destination.privacy, one, name);
                    }
                }).response
            });
        }
    }

    /// Who is logged in, and how to change that.
    fn edit_account(&mut self, ui: &mut Ui, platform: Platform) {
        let name = platform.name();
        if self.dialogs.setup.as_ref().is_some_and(|s| s.platform == platform) {
            return self.edit_setup(ui);
        }
        let (login, who) = (self.accounts.login_of(platform), self.accounts.name(platform));
        if let Some(Login::Waiting { page, code }) = &login {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            let said = match (page.is_empty(), code.is_empty()) {
                (true, _) => format!("Asking {name}…"),
                (_, true) => format!("Log in on the page of {name} that has opened in your browser, and come back."),
                _ => format!("{name} shows a code in your browser. Say yes there if it is this one:"),
            };
            field(ui, "Account", |ui| ui.add(Label::new(said).wrap()));
            if !code.is_empty() {
                field(ui, "", |ui| ui.label(RichText::new(code).font(look::strong(20.0))));
            }
            field(ui, "", |ui| {
                if ui.add_enabled(!page.is_empty(), Button::new("Open the Page Again")).clicked() {
                    self.accounts.show_again(platform);
                }
                let cancel = ui.button("Cancel Login");
                if cancel.clicked() {
                    self.accounts.cancel(platform);
                }
                cancel
            });
            return;
        }
        let (mut connect, mut leave, mut change) = (false, false, false);
        let known = !self.accounts.ids(platform).id.is_empty();
        field(ui, "Account", |ui| {
            let said = match &who {
                Some((who, false)) => ui.label(format!("Connected as {who}")),
                Some((who, true)) => ui.colored_label(tone().warn, format!("{name} has ended the login of {who}")),
                None => ui.label(quiet("Not connected")),
            };
            if who.as_ref().is_none_or(|(_, lapsed)| *lapsed) {
                connect = ui.button(if who.is_some() { "Connect Again" } else { "Connect Account" }).clicked();
                change = known && ui.button("Change App").on_hover_text("Another ID, if this one is wrong").clicked();
            }
            leave = who.is_some() && ui.button("Disconnect").clicked();
            said
        });
        if let Some(Login::Failed(why)) = login {
            field(ui, "", |ui| ui.add(Label::new(RichText::new(format!("That did not work: {why}")).color(tone().warn)).wrap()));
        }
        if leave && let Err(why) = self.accounts.logout(platform) {
            self.notice(why);
        }
        if change || connect && !known {
            self.dialogs.setup = Some(Setup { platform, ids: self.accounts.ids(platform) });
        } else if connect {
            self.accounts.login(platform);
        }
    }

    /// The steps to an ID, and the fields for it.
    fn edit_setup(&mut self, ui: &mut Ui) {
        let Some(mut setup) = self.dialogs.setup.take() else { return };
        let (platform, name) = (setup.platform, setup.platform.name());
        let guide = guide(platform);
        field(ui, "Account", |ui| ui.add(Label::new(quiet(format!("{name} wants to know which program asks for your account. You register it there yourself: it is free, takes a few minutes, and has to be done only once."))).wrap()));
        for (n, step) in guide.steps.iter().enumerate() {
            field(ui, "", |ui| ui.add(Label::new(format!("{}. {step}", n + 1)).wrap()));
        }
        field(ui, "", |ui| {
            let open = ui.button(format!("Open the Page of {name}"));
            if open.clicked() {
                self.accounts.browse(guide.page);
            }
            open
        });
        if !guide.back.is_empty() {
            field(ui, "Redirect URL", |ui| {
                let label = ui.label(guide.back);
                if ui.button("Copy").clicked() {
                    ui.copy_text(guide.back.into());
                }
                label
            });
        }
        field(ui, "Client ID", |ui| ui.add(TextEdit::singleline(&mut setup.ids.id).desired_width(ui.available_width()).char_limit(200)));
        if guide.has_secret {
            field(ui, "Client Secret", |ui| {
                let typed = ui.add(TextEdit::singleline(&mut setup.ids.secret).password(true).desired_width(ui.available_width()).char_limit(200));
                look::forget(ui, &typed);
                typed
            });
        }
        let (mut save, mut cancel) = (false, false);
        field(ui, "", |ui| {
            let ready = !setup.ids.id.trim().is_empty() && (!guide.has_secret || !setup.ids.secret.trim().is_empty());
            let button = ui.add_enabled(ready, Button::new("Save and Connect").fill(tone().select));
            (save, cancel) = (button.clicked(), ui.button("Not Now").clicked());
            button
        });
        if save {
            let ids = Ids { id: setup.ids.id.trim().into(), secret: setup.ids.secret.trim().into() };
            if let Err(why) = self.accounts.set_ids(platform, ids) {
                self.notice(why);
            }
            self.accounts.login(platform);
        } else if !cancel {
            self.dialogs.setup = Some(setup);
        }
    }

    /// The server: found by itself, or the one that the user names.
    pub(super) fn edit_server(&mut self, ui: &mut Ui, destination: &mut Destination) {
        let twitch = destination.platform == Platform::Twitch;
        let near = if twitch { self.accounts.servers() } else { Vec::new() };
        let known = |one: &crate::accounts::Server| format!("{}, {} ms", one.name, one.time.as_millis());
        let hint = match near.first() {
            Some(best) => format!("Auto: {}", known(best)),
            None if twitch || destination.account => "Auto".into(),
            None => destination.platform.server().into(),
        };
        field(ui, "Server", |ui| {
            let wide = ui.available_width() - if near.is_empty() { 0.0 } else { 78.0 };
            let typed = ui.add(TextEdit::singleline(&mut destination.server).hint_text(hint).desired_width(wide).char_limit(300));
            if !near.is_empty() {
                let choose = ui.button("Choose…");
                egui::Popup::menu(&choose).show(|ui| {
                    if ui.button("Auto (recommended)").clicked() {
                        destination.server.clear();
                    }
                    near.iter().for_each(|one| {
                        if ui.button(known(one)).clicked() {
                            destination.server.clone_from(&one.address);
                        }
                    });
                });
            }
            typed
        });
    }
}
