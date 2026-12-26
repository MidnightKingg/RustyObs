//! The pages of the settings on which the user makes Umbercast their own: its theme, and what is where in the window.

use egui::{Color32, ComboBox, CornerRadius, Id, Rect, Response, RichText, Sense, Slider, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2};

use super::deck::Tool;
use super::docks::{Area, Layout, Spot, USUAL};
use super::settings::{Sheet, heading, toggle};
use super::sources::field;
use super::{Desk, Purpose, quiet};
use crate::look::{self, Icon, LETTERS, ROUND, SPACE, Theme, contrast, tone};
use crate::settings::{Motion, Prefs, another};

/// What is there to choose from beside each other, as wide as there is room. Returns the one that was clicked.
pub(super) fn cards(ui: &mut Ui, least: f32, high: f32, all: &[(&str, bool)], mut draw: impl FnMut(&Ui, Rect, usize)) -> Option<usize> {
    let gap = 10.0;
    let columns = ((ui.available_width() + gap) / (least + gap)).floor().max(1.0);
    let wide = (ui.available_width() + gap) / columns - gap;
    let mut clicked = None;
    for (row, line) in all.chunks(columns as usize).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (n, (name, on)) in line.iter().enumerate() {
                let n = row * columns as usize + n;
                let (rect, response) = ui.allocate_exact_size(vec2(wide, high), Sense::click());
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, *on, *name));
                let lit = look::eased(ui.ctx(), response.id.with("on"), *on);
                let warm = look::eased(ui.ctx(), response.id, response.hovered() || response.has_focus());
                ui.painter().rect_filled(rect, look::corners(), tone().raised.lerp_to_gamma(tone().hover, warm));
                draw(ui, rect, n);
                let edge = tone().hover.lerp_to_gamma(tone().line, lit.max(if response.has_focus() { 1.0 } else { 0.0 }));
                ui.painter().rect_stroke(rect, look::corners(), Stroke::new(1.0 + lit, edge), StrokeKind::Inside);
                if response.clicked() {
                    clicked = Some(n);
                }
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    clicked
}

/// Ready-made choices that are said in words.
pub(super) fn ready_made(ui: &mut Ui, all: &[(&str, &str, bool)]) -> Option<usize> {
    let names: Vec<(&str, bool)> = all.iter().map(|(name, _, on)| (*name, *on)).collect();
    cards(ui, 150.0, 62.0, &names, |ui, rect, n| {
        let (name, what, on) = all[n];
        look::short_text(ui.painter(), rect.min + vec2(12.0, 17.0), rect.width() - 40.0, name, look::strong(13.0), tone().text);
        let job = egui::text::LayoutJob::simple(what.into(), look::plain(11.5), tone().dim, rect.width() - 22.0);
        let words = ui.painter().layout_job(egui::text::LayoutJob { wrap: egui::text::TextWrapping { max_rows: 2, ..job.wrap }, ..job });
        ui.painter().galley(rect.min + vec2(12.0, 28.0), words, tone().dim);
        if on {
            look::icon(ui.painter(), Rect::from_center_size(pos2(rect.right() - 16.0, rect.top() + 16.0), Vec2::splat(16.0)), Icon::Check, tone().line);
        }
    })
}

/// The name below the picture of a card, and the room of that picture.
fn below(ui: &Ui, rect: Rect, name: &str, on: bool) -> Rect {
    let line = pos2(rect.left() + 10.0, rect.bottom() - 13.0);
    look::short_text(ui.painter(), line, rect.width() - 34.0, name, look::strong(12.5), tone().text);
    if on {
        look::icon(ui.painter(), Rect::from_center_size(pos2(rect.right() - 15.0, line.y), Vec2::splat(16.0)), Icon::Check, tone().line);
    }
    Rect::from_min_max(rect.min + vec2(7.0, 7.0), pos2(rect.right() - 7.0, rect.bottom() - 26.0))
}

/// The window in the colours of a theme, very small.
fn sample(ui: &Ui, rect: Rect, theme: &Theme) {
    let (t, painter) = (&theme.tone, ui.painter());
    let round = |much: f32| CornerRadius::same((t.round * much).round() as u8);
    painter.rect_filled(rect, round(0.5), t.window);
    let inner = rect.shrink(5.0);
    let side = inner.with_max_x(inner.left() + inner.width() * 0.26);
    painter.rect_filled(side, round(0.4), t.panel);
    for n in 0..3 {
        let high = (side.height() - 10.0) / 3.0 - 1.0;
        let tile = Rect::from_min_size(side.min + vec2(3.0, 3.0 + (high + 3.0) * n as f32), vec2(side.width() - 6.0, high));
        painter.rect_filled(tile, round(0.3), if n == 0 { t.select } else { t.raised });
    }
    let rest = inner.with_min_x(side.right() + 4.0);
    painter.rect_filled(rest.with_max_y(rest.bottom() - 17.0), round(0.4), t.sunk);
    painter.text(rest.min + vec2(7.0, 6.0), egui::Align2::LEFT_TOP, "Aa", look::strong(15.0), t.text);
    painter.text(rest.min + vec2(31.0, 11.0), egui::Align2::LEFT_TOP, "Aa", look::plain(10.0), t.dim);
    let bar = rest.with_min_y(rest.bottom() - 13.0);
    painter.rect_filled(bar, round(0.4), t.panel);
    for (n, color) in [t.live, t.select, t.good, t.line].into_iter().enumerate() {
        let button = Rect::from_min_size(bar.min + vec2(3.0 + 15.0 * n as f32, 3.0), vec2(12.0, 7.0));
        painter.rect_filled(button, CornerRadius::same(2), color);
    }
}

/// A field for a name. It counts once the user is done with it.
fn name_box(ui: &mut Ui, id: Id, name: &str) -> Option<String> {
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| name.to_owned());
    let typed = ui.add(TextEdit::singleline(&mut text).id_salt(id).desired_width(220.0).char_limit(40));
    ui.ctx().accesskit_node_builder(typed.id, |node| node.set_label("Name"));
    if typed.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
        return None;
    }
    ui.data_mut(|d| d.remove_temp::<String>(id));
    (typed.lost_focus() && !text.trim().is_empty() && text.trim() != name).then(|| text.trim().to_owned())
}

/// What cannot be read well, in the user's own colours.
fn hard_to_read(theme: &Theme) -> Option<&'static str> {
    let t = &theme.tone;
    let pairs = [
        (t.text, t.panel, 4.5, "The text is hard to read on the panels."),
        (t.text, t.window, 4.5, "The text is hard to read on the window."),
        (t.text, t.raised, 4.5, "The text is hard to read on buttons."),
        (t.text, t.sunk, 4.5, "The text is hard to read in lists and fields."),
        (t.text, t.select, 3.0, "The text is hard to read on the accent colour."),
        (t.dim, t.panel, 3.0, "The quiet text is hard to read on the panels."),
        (t.warn, t.panel, 3.0, "Warnings are hard to read on the panels."),
    ];
    pairs.into_iter().find(|(ink, ground, least, _)| contrast(*ink, *ground) < *least).map(|(.., why)| why)
}

/// How the parts of the window that are not panels are.
fn edit_theme(ui: &mut Ui, theme: &mut Theme) {
    heading(ui, "Colors");
    let wide = ui.available_width() / 3.0;
    let mut colors = theme.tone.colors();
    for line in colors.chunks_mut(3) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (name, color) in line {
                ui.allocate_ui_with_layout(vec2(wide, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(wide);
                    let mut rgb = [color.r(), color.g(), color.b()];
                    let button = ui.push_id(*name, |ui| ui.color_edit_button_srgb(&mut rgb)).inner;
                    ui.add_space(8.0);
                    let label = ui.label(*name);
                    **color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    button.labelled_by(label.id);
                });
            }
        });
    }
    if let Some(why) = hard_to_read(theme) {
        ui.colored_label(tone().warn, why);
    }
    heading(ui, "Shape and Letters");
    field(ui, "Roundness", |ui| ui.add(Slider::new(&mut theme.tone.round, ROUND).max_decimals(0)));
    field(ui, "Spacing", |ui| ui.add(Slider::new(&mut theme.tone.space, SPACE).step_by(0.05).max_decimals(2)));
    field(ui, "Text Size", |ui| ui.add(Slider::new(&mut theme.tone.letters, LETTERS).step_by(0.5).max_decimals(1)));
    field(ui, "Font", |ui| {
        ComboBox::from_id_salt("font").width(220.0).selected_text(theme.font.as_str()).show_ui(ui, |ui| {
            for font in look::fonts() {
                ui.selectable_value(&mut theme.font, font.to_owned(), font);
            }
        }).response
    });
}

impl Desk {
    pub(super) fn appearance_page(&mut self, ui: &mut Ui, sheet: &mut Sheet) {
        let prefs = &mut sheet.prefs;
        heading(ui, "Theme");
        let all = prefs.all_themes();
        let names: Vec<(&str, bool)> = all.iter().map(|t| (t.name.as_str(), t.name == prefs.theme)).collect();
        if let Some(n) = cards(ui, 150.0, 112.0, &names, |ui, rect, n| sample(ui, below(ui, rect, names[n].0, names[n].1), &all[n])) {
            prefs.theme.clone_from(&all[n].name);
        }
        let mine = prefs.themes.iter().position(|t| t.name == prefs.theme);
        ui.horizontal(|ui| {
            if let Some(at) = mine {
                if let Some(name) = name_box(ui, Id::unique(("theme name", at)), &prefs.theme) {
                    let name = another(&name, |name| prefs.all_themes().iter().any(|t| t.name == name));
                    prefs.themes[at].name.clone_from(&name);
                    prefs.theme = name;
                }
                if look::icon_button(ui, Icon::Remove, "Delete This Theme").clicked() {
                    prefs.themes.remove(at);
                    prefs.theme = Theme::default().name;
                }
            }
            if ui.button("Duplicate").clicked() {
                let theme = prefs.look();
                prefs.add_theme(theme);
            }
            if ui.button("Import…").clicked() {
                self.ask(Purpose::ImportTheme);
            }
            if ui.button("Export…").on_hover_text("As a file, to give to others").clicked() {
                self.ask(Purpose::ExportTheme(prefs.look()));
            }
        });
        if !sheet.told.is_empty() {
            ui.colored_label(tone().warn, &sheet.told);
        }
        if mine.is_none() {
            ui.label(quiet("Change anything below, and it becomes a theme of your own. This one stays as it is."));
        }
        let was = prefs.look();
        let mut theme = was.clone();
        edit_theme(ui, &mut theme);
        if theme != was {
            let own = prefs.own_theme();
            *own = Theme { name: std::mem::take(&mut own.name), ..theme };
        }
        heading(ui, "Motion");
        let about = ["Everything is there at once", "Short and quick", "Smooth", "Slow and soft"];
        let all: Vec<(&str, &str, bool)> = Motion::ALL.iter().zip(about).map(|((motion, name), about)| (*name, about, *motion == prefs.motion())).collect();
        if let Some(n) = ready_made(ui, &all) {
            prefs.motion = Some(Motion::ALL[n].0);
        }
        if prefs.motion.is_none() && prefs.motion() == Motion::Off {
            ui.label(quiet("Your system is set to show no animations, and Umbercast does the same. Choose one here to have them all the same."));
        }
        heading(ui, "Size");
        field(ui, "Size of Everything", |ui| {
            ComboBox::from_id_salt("zoom").width(220.0).selected_text(format!("{} %", prefs.zoom)).show_ui(ui, |ui| {
                for zoom in [75, 90, 100, 110, 125, 150, 175, 200] {
                    ui.selectable_value(&mut prefs.zoom, zoom, format!("{zoom} %"));
                }
            }).response
        });
    }

    /// A theme from a file, for the settings that are open.
    pub(super) fn import_theme(&mut self, file: &std::path::Path) {
        let read = std::fs::read(file).map_err(|e| format!("{} cannot be read: {e}", file.display()));
        let theme = read.and_then(|bytes| parse_theme(&bytes).ok_or_else(|| format!("{} is not a theme of Umbercast.", file.display())));
        let Some(sheet) = &mut self.dialogs.sheet else { return };
        sheet.told.clear();
        match theme {
            Ok(theme) => sheet.prefs.add_theme(theme),
            Err(why) => sheet.told = why,
        }
    }
}

fn parse_theme(bytes: &[u8]) -> Option<Theme> {
    // Without this, any other file of its kind would be the usual theme.
    let all: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    all.get("tone")?;
    let mut theme = serde_json::from_value::<Theme>(all).ok()?.mended();
    theme.name = theme.name.chars().filter(|c| !c.is_control()).take(40).collect();
    Some(theme)
}

pub(super) fn layout_page(ui: &mut Ui, prefs: &mut Prefs) {
    heading(ui, "Ready-made Layouts");
    let all = prefs.all_layouts();
    let names: Vec<(&str, bool)> = all.iter().map(|l| (l.name.as_str(), l.name == prefs.layout.name)).collect();
    if let Some(n) = cards(ui, 150.0, 118.0, &names, |ui, rect, n| all[n].sketch(ui.painter(), below(ui, rect, names[n].0, names[n].1))) {
        prefs.layout.wear(&all[n]);
    }
    let mine = prefs.layouts.iter().position(|l| l.name == prefs.layout.name);
    ui.horizontal(|ui| {
        if let Some(at) = mine {
            if let Some(name) = name_box(ui, Id::unique(("layout name", at)), &prefs.layout.name) {
                let name = another(&name, |name| prefs.all_layouts().iter().any(|l| l.name == name));
                prefs.layouts[at].name.clone_from(&name);
                prefs.layout.name = name;
            }
            if look::icon_button(ui, Icon::Remove, "Delete This Layout").clicked() {
                prefs.layouts.remove(at);
                // The panels stay where they are.
                prefs.layout.name.clear();
            } else if ui.add_enabled(prefs.layouts[at] != prefs.layout, egui::Button::new("Save Changes")).on_hover_text("Keeps the panels in this layout as they are now").clicked() {
                prefs.layouts[at] = prefs.layout.clone();
            }
        }
        if ui.button("Save as New Layout").clicked() {
            prefs.keep_layout();
        }
    });
    control_bar(ui, &mut prefs.layout);
    panels(ui, &mut prefs.layout);
    heading(ui, "More in the Window");
    toggle(ui, &mut prefs.scene_grid, "Scenes as live pictures");
    toggle(ui, &mut prefs.toolbar, "Source toolbar under the preview");
    toggle(ui, &mut prefs.source_icons, "Icons in the list of sources");
    toggle(ui, &mut prefs.mixer_upright, "Sound channels stand upright");
    toggle(ui, &mut prefs.status_bar, "Status bar with every number at the bottom");
}

/// Where the bar with the buttons is, and what it has.
fn control_bar(ui: &mut Ui, layout: &mut Layout) {
    heading(ui, "Control Bar");
    let sets: [(&str, &str, &[Tool]); 3] = [("Usual", "What most streams need", &Tool::USUAL), ("Little", "Live, record and settings", &Tool::FEW), ("Everything", "All buttons there are", &Tool::ALL)];
    let all: Vec<(&str, &str, bool)> = sets.iter().map(|(name, about, tools)| (*name, *about, layout.tools == *tools)).collect();
    if let Some(n) = ready_made(ui, &all) {
        layout.tools = sets[n].2.to_vec();
    }
    field(ui, "Place", |ui| {
        let name = Spot::ALL.iter().find(|(spot, _)| *spot == layout.bar).map_or("", |(_, name)| name);
        ComboBox::from_id_salt("bar place").width(220.0).selected_text(name).show_ui(ui, |ui| {
            for (spot, name) in Spot::ALL {
                ui.selectable_value(&mut layout.bar, spot, name);
            }
        }).response
    });
    ui.label(quiet("What it has, from left to right. Drag to change the order."));
    let used = layout.tools.len();
    let rows: Vec<Tool> = layout.tools.iter().copied().chain(Tool::ALL.into_iter().filter(|t| !layout.tools.contains(t))).collect();
    let top = ui.cursor().top();
    ui.spacing_mut().item_spacing.y = 0.0;
    for (n, tool) in rows.iter().enumerate() {
        let on = n < used;
        ui.push_id(tool, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let grip = |ui: &mut Ui| {
                    let (rect, response) = ui.allocate_exact_size(vec2(24.0, ORDER), if on { Sense::drag() } else { Sense::hover() });
                    if on {
                        look::icon(ui.painter(), rect, Icon::Grip, if response.hovered() || response.dragged() { tone().text } else { tone().dim });
                    }
                    response
                };
                let held: Response = grip(ui).on_hover_cursor(egui::CursorIcon::Grab);
                if let Some(at) = held.interact_pointer_pos().filter(|_| held.dragged()) {
                    let to = (((at.y - top) / ORDER).max(0.0) as usize).min(used - 1);
                    let tool = layout.tools.remove(n);
                    layout.tools.insert(to, tool);
                }
                for (icon, tip, can, to) in [(Icon::Up, "Move Left", on && n > 0, n.saturating_sub(1)), (Icon::Down, "Move Right", on && n + 1 < used, n + 1)] {
                    if ui.add_enabled_ui(can, |ui| look::icon_button(ui, icon, &format!("{tip}: {}", tool.name()))).inner.clicked() {
                        layout.tools.swap(n, to);
                    }
                }
                let mut shown = on;
                if toggle(ui, &mut shown, tool.name()).changed() {
                    layout.use_tool(*tool, shown);
                }
            });
        });
    }
    ui.spacing_mut().item_spacing.y = 5.0 * tone().space;
}

/// How high a line is whose order can be changed.
const ORDER: f32 = 30.0;

/// Which panels are shown, and where.
fn panels(ui: &mut Ui, layout: &mut Layout) {
    heading(ui, "Panels");
    ui.label(quiet("In the window, drag a panel by its name: to a side, onto another one to have both as tabs, or into the picture to let it float."));
    for dock in layout.all() {
        let Some((area, shown)) = layout.place_mut(dock).map(|p| (p.area, p.shown)) else { continue };
        let name = layout.name(dock);
        ui.push_id(dock, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(ui.available_width() * 0.5, 28.0), |ui| {
                    let mut on = shown;
                    if toggle(ui, &mut on, &name).changed() {
                        if on { layout.show(dock) } else { layout.place_mut(dock).into_iter().for_each(|p| p.shown = false) }
                    }
                });
                let mine = Area::ALL.iter().find(|(a, _)| *a == area).map_or("", |(_, name)| name);
                let combo = ui.add_enabled_ui(shown, |ui| ComboBox::from_id_salt("area").width(160.0).selected_text(RichText::new(mine)).show_ui(ui, |ui| {
                    for (one, name) in Area::ALL {
                        if ui.selectable_label(one == area, name).clicked() && one != area {
                            layout.put(dock, one, usize::MAX);
                        }
                    }
                }));
                ui.ctx().accesskit_node_builder(combo.inner.response.id, |node| node.set_label(format!("Where {name} is")));
            });
        });
    }
    toggle(ui, &mut layout.tall, "Panels at the sides reach from the top to the bottom");
    toggle(ui, &mut layout.fade, "Floating panels fade while the mouse is away");
    toggle(ui, &mut layout.locked, "Lock the panels where they are");
}

impl Layout {
    /// Where everything is, very small.
    fn sketch(&self, painter: &egui::Painter, rect: Rect) {
        let split = self.split(USUAL);
        let small = |r: Rect| Rect::from_min_max(rect.lerp_inside(r.min.to_vec2() / USUAL.size()), rect.lerp_inside(r.max.to_vec2() / USUAL.size())).shrink(0.5);
        let corners = CornerRadius::same(2);
        painter.rect_filled(rect, corners, tone().window);
        painter.rect_filled(small(split.middle), corners, tone().sunk);
        look::icon(painter, small(split.middle), Icon::Play, tone().hover);
        for (area, place) in split.stacks() {
            let ground = if area == Area::Float { tone().hover } else { tone().panel };
            painter.rect(small(place), corners, ground, Stroke::new(1.0, tone().hover), StrokeKind::Inside);
        }
        split.bar.into_iter().for_each(|bar| _ = painter.rect_filled(small(bar), corners, tone().select));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_to_a_ready_made_theme_makes_a_copy() {
        let mut prefs = Prefs::default();
        prefs.own_theme().tone.round = 3.0;
        assert_eq!((prefs.theme.as_str(), prefs.look().tone.round), ("My Umbercast", 3.0));
        prefs.own_theme().tone.round = 4.0;
        assert_eq!((prefs.themes.len(), prefs.look().tone.round), (1, 4.0));
        prefs.theme = "Umbercast".into();
        prefs.own_theme();
        assert_eq!((prefs.theme.as_str(), prefs.themes.len()), ("My Umbercast 2", 2));
        prefs.theme = "Gone".into();
        assert_eq!(prefs.look(), Theme::default());
    }

    #[test]
    fn only_a_theme_is_taken_for_one() {
        let theme = Theme { name: "From a Friend\n".into(), ..Theme::default() };
        assert_eq!(parse_theme(&serde_json::to_vec(&theme).unwrap()).unwrap().name, "From a Friend");
        assert_eq!(parse_theme(b"{\"name\": \"Something\"}"), None);
        assert_eq!(parse_theme(b"nothing"), None);
    }

    #[test]
    fn it_says_what_cannot_be_read() {
        assert!(Theme::all().iter().all(|t| hard_to_read(t).is_none()));
        let mut theme = Theme::default();
        theme.tone.text = theme.tone.panel;
        assert!(hard_to_read(&theme).is_some());
    }
}
