//! Everything that happens in all recordings, its examples, and its name.

use std::sync::Arc;

use eframe::egui::{self, RichText, Ui};

use super::{Loaded, MARK, NEW, QUIET, Window, row_height};
use crate::catalog::Place;
use crate::events::{Subject, title};
use crate::names::shown;
use crate::report::event_matches;

/// What this page remembers.
#[derive(Default)]
pub(super) struct State {
    pub(super) search: String,
    only_new: bool,
    only_unnamed: bool,
    chosen: Option<usize>,
    example: usize,
    name: String,
    confirmed: bool,
}

impl Window {
    pub(super) fn events_page(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        context: &egui::Context,
    ) {
        egui::Panel::left("events")
            .default_size(460.0)
            .resizable(true)
            .show(ui, |ui| {
                self.event_list(ui, loaded, context);
            });
        egui::CentralPanel::default().show(ui, |ui| match self.events.chosen {
            Some(pattern) => self.event(ui, loaded, pattern, context),
            None => {
                ui.add_space(20.0);
                ui.heading("What happens in all recordings");
                ui.label("Messages that come together are one kind of event. Choose one to see examples.");
                ui.label("If you recognise it, give it a name. From then on every recording shows it by that name.");
            }
        });
    }

    /// Choose a pattern, on an example when one is given.
    pub(super) fn choose_pattern(
        &mut self,
        loaded: &Arc<Loaded>,
        pattern: usize,
        place: Option<Place>,
        context: &egui::Context,
    ) {
        let places = loaded.history.places(pattern);
        self.events.chosen = Some(pattern);
        self.events.example = place
            .and_then(|place| places.iter().position(|other| *other == place))
            .unwrap_or(0);
        let name = self.knowledge.name(&loaded.history.patterns()[pattern]);
        self.events.name = name.map(|name| name.name.clone()).unwrap_or_default();
        self.events.confirmed = name.is_some_and(|name| name.confirmed);
        self.around = None;
        if let Some(place) = places.get(self.events.example) {
            self.show_place(loaded, *place, context);
        }
    }

    fn event_list(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>, context: &egui::Context) {
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.events.search)
                .hint_text("Find: level, quest, skill")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.events.only_new, "Only new");
            ui.checkbox(&mut self.events.only_unnamed, "Only without a name");
        });
        ui.separator();
        let history = &loaded.history;
        let mut rows: Vec<usize> = (0..history.patterns().len())
            .filter(|pattern| !history.places(*pattern).is_empty())
            .filter(|pattern| !self.events.only_new || history.is_new(*pattern))
            .filter(|pattern| {
                !self.events.only_unnamed
                    || self.knowledge.name(&history.patterns()[*pattern]).is_none()
            })
            .filter(|pattern| {
                event_matches(history, &self.knowledge, *pattern, &self.events.search)
            })
            .collect();
        rows.sort_by_key(|pattern| {
            let named = self.knowledge.name(&history.patterns()[*pattern]).is_some();
            (
                !history.is_new(*pattern),
                !named,
                std::cmp::Reverse(history.places(*pattern).len()),
            )
        });
        let height = row_height(ui);
        egui::ScrollArea::vertical()
            .id_salt("events")
            .auto_shrink(false)
            .show_rows(ui, height, rows.len(), |ui, range| {
                for pattern in &rows[range] {
                    let one = &history.patterns()[*pattern];
                    let who = if one.subject == Subject::Other {
                        "others: "
                    } else {
                        ""
                    };
                    let text = format!(
                        "{:>7}  {who}{}",
                        history.places(*pattern).len(),
                        title(one, &self.knowledge)
                    );
                    let mut text = RichText::new(text);
                    if history.is_new(*pattern) {
                        text = text.color(NEW);
                    } else if self.knowledge.name(one).is_none() {
                        text = text.color(QUIET);
                    }
                    if ui
                        .selectable_label(self.events.chosen == Some(*pattern), text)
                        .clicked()
                    {
                        self.choose_pattern(loaded, *pattern, None, context);
                    }
                }
            });
    }

    fn event(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        pattern: usize,
        context: &egui::Context,
    ) {
        let history = &loaded.history;
        let one = &history.patterns()[pattern];
        let places = history.places(pattern);
        ui.add_space(4.0);
        ui.heading(title(one, &self.knowledge));
        let mut recordings: Vec<u32> = places.iter().map(|place| place.0).collect();
        recordings.dedup();
        ui.label(format!(
            "Happens {} times in {} recordings.",
            places.len(),
            recordings.len()
        ));
        if history.is_new(pattern) {
            ui.colored_label(NEW, "New: never seen before these recordings.");
        } else {
            ui.colored_label(
                QUIET,
                format!(
                    "Seen {} times before, on the live game.",
                    history.before(pattern)
                ),
            );
        }
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(
                egui::TextEdit::singleline(&mut self.events.name)
                    .hint_text("What would a player call this?")
                    .desired_width(260.0),
            );
            ui.checkbox(&mut self.events.confirmed, "I checked an example");
            if ui.button("Save the name").clicked() {
                let (name, confirmed) = (self.events.name.clone(), self.events.confirmed);
                if let Err(why) = self.knowledge.set_name(&self.home, one, &name, confirmed) {
                    self.problem = Some(why);
                }
            }
        });
        if let Some(name) = self.knowledge.name(one).filter(|name| !name.confirmed) {
            ui.colored_label(
                MARK,
                format!("A suggestion nobody has checked. Why: {}", name.why),
            );
        }
        ui.collapsing("The messages it is made of", |ui| {
            for kind in &one.kinds {
                ui.label(format!("{kind}  {}", shown(kind.header)));
            }
            if one.subject == Subject::Load {
                ui.label("Everything the server sends until the map is ready.");
            }
        });
        ui.separator();
        if places.is_empty() {
            ui.label("Not in these recordings.");
            return;
        }
        let mut wanted = None;
        ui.horizontal(|ui| {
            ui.strong(format!(
                "Example {} of {}",
                self.events.example + 1,
                places.len()
            ));
            if ui
                .add_enabled(self.events.example > 0, egui::Button::new("Previous"))
                .clicked()
            {
                wanted = Some(self.events.example - 1);
            }
            if ui
                .add_enabled(
                    self.events.example + 1 < places.len(),
                    egui::Button::new("Next"),
                )
                .clicked()
            {
                wanted = Some(self.events.example + 1);
            }
        });
        if let Some(number) = wanted {
            self.events.example = number;
            self.show_place(loaded, places[number], context);
        }
        egui::ScrollArea::vertical()
            .id_salt(("event", pattern))
            .auto_shrink(false)
            .show(ui, |ui| {
                self.moment(ui, loaded);
            });
    }
}
