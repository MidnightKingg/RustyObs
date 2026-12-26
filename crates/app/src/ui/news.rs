//! What is new in each version, from the list that is also in the project.

use egui::{RichText, ScrollArea, Ui};

use super::dialogs::{answers, modal};
use super::{Desk, look};
use crate::update::plain;

const NEWS: &str = include_str!("../../../../CHANGELOG.md");

#[derive(PartialEq, Debug)]
enum Line {
    Version(String),
    /// A system that the points below are about.
    Part(String),
    Point(String),
}

/// The versions and what is new in them. A point can go over several lines.
fn lines(text: &str) -> Vec<Line> {
    let mut all = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("# ")) {
        if let Some(version) = line.strip_prefix("## ") {
            all.push(Line::Version(version.into()));
        } else if let Some(part) = line.strip_prefix("### ") {
            all.push(Line::Part(part.into()));
        } else if let Some(point) = line.strip_prefix("- ") {
            all.push(Line::Point(point.into()));
        } else if let Some(Line::Point(point)) = all.last_mut() {
            *point = format!("{point} {line}");
        } else {
            all.push(Line::Point(line.into()));
        }
    }
    all
}

impl Desk {
    pub(super) fn news_dialog(&mut self, ui: &mut Ui) {
        if !self.dialogs.news {
            return;
        }
        let mut open = true;
        let escape = modal(ui, "What's New", 520.0, |ui| {
            ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                for line in lines(NEWS) {
                    match line {
                        Line::Version(name) => {
                            ui.add_space(6.0);
                            ui.label(RichText::new(name).font(look::strong(14.0)));
                        }
                        Line::Part(name) => _ = ui.label(RichText::new(name).font(look::strong(13.0))),
                        Line::Point(text) => _ = ui.horizontal_top(|ui| {
                            ui.label("•");
                            ui.add(egui::Label::new(plain(&text)).wrap());
                        }),
                    }
                }
            });
            open = answers(ui, true, &["Close"]).is_none();
        });
        self.dialogs.news = open && !escape;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_their_points_are_read() {
        let (version, point) = (|text: &str| Line::Version(text.into()), |text: &str| Line::Point(text.into()));
        let text = "# What is new\n\n## 1.1.0 (1 January 2027)\n\n- One that\r\n  goes on.\n- Two.\n\n### Mac\n\n- Three.\n\n## 1.0.0\n\nThe first.\n\n- Four.\n";
        assert_eq!(lines(text), [version("1.1.0 (1 January 2027)"), point("One that goes on."), point("Two."), Line::Part("Mac".into()), point("Three."), version("1.0.0"), point("The first."), point("Four.")]);
        assert!(matches!(lines(NEWS)[..], [Line::Version(_), Line::Point(_), ..]), "the list of the project is one of these");
    }
}
