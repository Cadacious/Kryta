//! The messages themselves: for whoever knows them.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, RichText, Ui};

use super::{Loaded, MARK, QUIET, Window, row_height};
use crate::catalog::{About, Place, Query};
use crate::decode::Fit;
use crate::names::{self, FROM_CLIENT, Source, shown};
use crate::report::{WINDOW, clock, header, matches};
use crate::source::Origin;

/// How many messages a search for a number shows.
const MOST: usize = 5000;

/// What this page remembers.
#[derive(Default)]
pub(super) struct State {
    by_number: bool,
    search: String,
    never_recorded: bool,
    chosen: Option<u16>,
    about: Option<About>,
    asking_about: Option<Receiver<About>>,
    /// Which occurrence is shown, by its number.
    example: usize,
    value: String,
    of_message: String,
    map: String,
    origin: Option<Origin>,
    searching: Option<Receiver<Vec<Place>>>,
    found: Option<Vec<Place>>,
}

impl State {
    pub(super) fn collect(&mut self) {
        if let Some(about) = self
            .asking_about
            .as_ref()
            .and_then(|receive| receive.try_recv().ok())
        {
            self.about = Some(about);
            self.asking_about = None;
        }
        if let Some(found) = self
            .searching
            .as_ref()
            .and_then(|receive| receive.try_recv().ok())
        {
            self.found = Some(found);
            self.searching = None;
        }
    }

    /// Answers name recordings by number, which changes when the folders are read again.
    pub(super) fn forget_answers(&mut self) {
        (self.chosen, self.about, self.asking_about) = (None, None, None);
        (self.searching, self.found) = (None, None);
    }
}

impl Window {
    pub(super) fn advanced_page(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        context: &egui::Context,
    ) {
        egui::Panel::left("messages")
            .default_size(440.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.advanced.by_number, false, "Messages");
                    ui.selectable_value(&mut self.advanced.by_number, true, "Find a number");
                });
                if self.advanced.by_number {
                    self.number_search(ui, loaded, context);
                } else {
                    self.message_list(ui, loaded, context);
                }
            });
        egui::CentralPanel::default().show(ui, |ui| {
            if self.advanced.by_number {
                if self.around.is_some() || self.asking_around.is_some() {
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| self.moment(ui, loaded));
                }
            } else if let Some(message) = self.advanced.chosen {
                self.message(ui, loaded, message, context);
            } else {
                ui.add_space(20.0);
                ui.label("Choose a message on the left.");
            }
        });
    }

    pub(super) fn choose_message(
        &mut self,
        loaded: &Arc<Loaded>,
        message: u16,
        context: &egui::Context,
    ) {
        self.advanced.chosen = Some(message);
        self.advanced.about = None;
        self.around = None;
        let (send, receive) = channel();
        let (shared, repaint) = (loaded.clone(), context.clone());
        std::thread::spawn(move || {
            let _ = send.send(shared.catalog.about(message, WINDOW, &shared.usual));
            repaint.request_repaint();
        });
        self.advanced.asking_about = Some(receive);
        self.show_example(loaded, message, 0, context);
    }

    fn show_example(
        &mut self,
        loaded: &Arc<Loaded>,
        message: u16,
        number: usize,
        context: &egui::Context,
    ) {
        let place = loaded
            .catalog
            .places
            .get(&message)
            .and_then(|all| all.get(number))
            .copied();
        if let Some(place) = place {
            self.advanced.example = number;
            self.show_place(loaded, place, context);
        }
    }

    fn number_search(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>, context: &egui::Context) {
        egui::Grid::new("query")
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let state = &mut self.advanced;
                for (label, text, hint) in [
                    (
                        "Number",
                        &mut state.value,
                        "a skill, an item, a character: 910",
                    ),
                    ("In message", &mut state.of_message, "any, or 0x00D9"),
                    ("In map", &mut state.map, "any, or a name or number"),
                ] {
                    ui.label(label);
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .hint_text(hint)
                            .desired_width(240.0),
                    );
                    ui.end_row();
                }
                ui.label("Recorded on");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut state.origin, None, "any");
                    ui.selectable_value(&mut state.origin, Some(Origin::Live), "the live game");
                    ui.selectable_value(
                        &mut state.origin,
                        Some(Origin::OwnServer),
                        "a private server",
                    );
                });
                ui.end_row();
            });
        let state = &self.advanced;
        let value = state.value.trim().parse::<u32>().ok();
        let message = header(&state.of_message);
        let readable = (value.is_some() || state.value.trim().is_empty())
            && (message.is_some() || state.of_message.trim().is_empty())
            && (value.is_some() || message.is_some());
        ui.horizontal(|ui| {
            let ready = readable && self.advanced.searching.is_none();
            if ui.add_enabled(ready, egui::Button::new("Find")).clicked() {
                let query = Query {
                    header: message,
                    value,
                    map: self.advanced.map.clone(),
                    origin: self.advanced.origin,
                };
                let (send, receive) = channel();
                let (shared, repaint) = (loaded.clone(), context.clone());
                std::thread::spawn(move || {
                    let _ = send.send(shared.catalog.search(&query, MOST));
                    repaint.request_repaint();
                });
                self.advanced.searching = Some(receive);
            }
            if self.advanced.searching.is_some() {
                ui.spinner();
            }
        });
        ui.separator();
        let Some(found) = self.advanced.found.clone() else {
            return;
        };
        let more = if found.len() == MOST {
            ", the first of more"
        } else {
            ""
        };
        ui.colored_label(QUIET, format!("{} messages{more}", found.len()));
        let height = row_height(ui);
        egui::ScrollArea::vertical()
            .id_salt("found")
            .auto_shrink(false)
            .show_rows(ui, height, found.len(), |ui, range| {
                for place in &found[range] {
                    let recording = &loaded.catalog.recordings[place.0 as usize];
                    let at = loaded.catalog.message(*place);
                    let file = recording.name.rsplit('/').next().unwrap_or(&recording.name);
                    let text = format!("{}  {file} {}", shown(at.header), clock(at.time));
                    let chosen = self
                        .around
                        .as_ref()
                        .is_some_and(|(shown, _)| shown == place);
                    if ui.selectable_label(chosen, text).clicked() {
                        self.show_place(loaded, *place, context);
                    }
                }
            });
    }

    fn message_list(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>, context: &egui::Context) {
        ui.add(
            egui::TextEdit::singleline(&mut self.advanced.search)
                .hint_text("A name or a number: attribute, 0x0039")
                .desired_width(f32::INFINITY),
        );
        ui.checkbox(
            &mut self.advanced.never_recorded,
            "Only messages that were never recorded",
        );
        ui.separator();
        let height = row_height(ui);
        let count = |message: u16| loaded.catalog.places.get(&message).map_or(0, Vec::len);
        let mut rows: Vec<(u16, usize)> = loaded
            .catalog
            .places
            .keys()
            .copied()
            .chain(names::known_headers().filter(|message| count(*message) == 0))
            .filter(|message| matches(*message, &self.advanced.search))
            .map(|message| (message, count(message)))
            .filter(|(_, count)| !self.advanced.never_recorded || *count == 0)
            .collect();
        rows.sort_by_key(|(message, count)| (std::cmp::Reverse(*count), *message));
        egui::ScrollArea::vertical()
            .id_salt("messages")
            .auto_shrink(false)
            .show_rows(ui, height, rows.len(), |ui, range| {
                for (message, count) in &rows[range] {
                    let side = if message & FROM_CLIENT != 0 {
                        "client"
                    } else {
                        "server"
                    };
                    let text = RichText::new(format!("{count:>8}  {side}  {}", shown(*message)))
                        .monospace();
                    let text = if *count == 0 { text.color(QUIET) } else { text };
                    if ui
                        .selectable_label(self.advanced.chosen == Some(*message), text)
                        .clicked()
                    {
                        self.choose_message(loaded, *message, context);
                    }
                }
            });
    }

    fn message(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        message: u16,
        context: &egui::Context,
    ) {
        let catalog = &loaded.catalog;
        ui.add_space(4.0);
        let (name, source) = names::name(message);
        ui.heading(name);
        let from = if message & FROM_CLIENT != 0 {
            "sent by the client"
        } else {
            "sent by the server"
        };
        ui.colored_label(QUIET, format!("0x{message:04X}, {from}"));
        if source == Source::Label {
            let why = names::reason(message).unwrap_or("a name another project uses");
            ui.colored_label(MARK, format!("The name is a lead and not proven. {why}"));
        }
        let Some(places) = catalog.places.get(&message) else {
            ui.add_space(12.0);
            ui.label("Never recorded. A recording of this is still needed.");
            return;
        };
        let mut recordings: Vec<u32> = places.iter().map(|place| place.0).collect();
        recordings.dedup();
        let origin = |wanted| {
            recordings
                .iter()
                .filter(|index| catalog.recordings[**index as usize].origin == wanted)
                .count()
        };
        ui.label(format!(
            "Recorded {} times in {} recordings: {} live, {} private server, {} not known.",
            places.len(),
            recordings.len(),
            origin(Origin::Live),
            origin(Origin::OwnServer),
            origin(Origin::Unknown)
        ));
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("message", message))
            .auto_shrink(false)
            .show(ui, |ui| {
                match self.advanced.about.take() {
                    None => {
                        ui.label("Reading...");
                    }
                    Some(about) => {
                        let next = self.answers(ui, loaded, &about);
                        self.advanced.about = Some(about);
                        if let Some(next) = next {
                            self.choose_message(loaded, next, context);
                            return;
                        }
                    }
                }
                ui.add_space(8.0);
                let example = self.advanced.example;
                let mut wanted = None;
                ui.horizontal(|ui| {
                    ui.strong(format!("Example {} of {}", example + 1, places.len()));
                    if ui
                        .add_enabled(example > 0, egui::Button::new("Previous"))
                        .clicked()
                    {
                        wanted = Some(example - 1);
                    }
                    if ui
                        .add_enabled(example + 1 < places.len(), egui::Button::new("Next"))
                        .clicked()
                    {
                        wanted = Some(example + 1);
                    }
                });
                if let Some(number) = wanted {
                    self.show_example(loaded, message, number, context);
                }
                self.moment(ui, loaded);
            });
    }

    /// What comes with a message and what its fields held. The answer is a message that was clicked.
    fn answers(&self, ui: &mut Ui, loaded: &Loaded, about: &About) -> Option<u16> {
        let mut next = None;
        let total = loaded.catalog.places.get(&about.header).map_or(0, Vec::len);
        if about.looked_at < total {
            ui.colored_label(
                QUIET,
                format!("From {} of them, spread evenly.", about.looked_at),
            );
        }
        for (fit, count) in about.fits.iter().filter(|(fit, _)| *fit != Fit::Whole) {
            ui.colored_label(
                MARK,
                format!("{count} of {} {}.", about.looked_at, fit.text()),
            );
        }
        ui.strong(format!("What comes with it, within {WINDOW} ms"));
        ui.colored_label(
            QUIET,
            "Usual is how often it is near any moment. Near by chance is possible: check the examples.",
        );
        if about.companions.is_empty() {
            ui.label("Nothing more often than usual.");
        }
        egui::Grid::new("companions")
            .striped(true)
            .spacing([18.0, 4.0])
            .show(ui, |ui| {
                for title in ["message", "near it", "usual", "order"] {
                    ui.colored_label(QUIET, title);
                }
                ui.end_row();
                for companion in about.companions.iter().take(15) {
                    if ui.link(shown(companion.header)).clicked() {
                        next = Some(companion.header);
                    }
                    ui.label(format!("{} of {}", companion.with, about.looked_at));
                    ui.label(format!("{:.1}%", companion.usual * 100.0));
                    ui.label(match companion.before {
                        0 => "after".to_string(),
                        before if before == companion.with => "before".to_string(),
                        before => format!("before in {before}"),
                    });
                    ui.end_row();
                }
            });
        ui.add_space(8.0);
        ui.strong("What its fields held");
        if about.fields.is_empty() {
            ui.label("It has no fields that could be read.");
        }
        egui::Grid::new("fields")
            .striped(true)
            .spacing([18.0, 4.0])
            .show(ui, |ui| {
                for field in &about.fields {
                    ui.label(format!("{} {}", field.place, field.kind));
                    ui.label(match field.range {
                        Some((low, high)) if low != high => format!("{low} to {high}"),
                        _ => String::new(),
                    });
                    let more = if field.many { "+" } else { "" };
                    ui.label(format!("{}{more} different", field.values.len()));
                    let top: Vec<String> = field
                        .values
                        .iter()
                        .take(6)
                        .map(|(value, count)| format!("{value} (x{count})"))
                        .collect();
                    ui.label(top.join(",  "));
                    ui.end_row();
                }
            });
        next
    }
}
