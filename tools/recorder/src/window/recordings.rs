//! The recordings, what happens in each, and a copy to give away.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, RichText, Ui};

use super::{Clean, Loaded, MARK, NEW, Page, QUIET, Window, row_height};
use crate::clean::clean;
use crate::events::{Subject, title};
use crate::report::{clock, facts, quality};
use crate::source::Origin;

/// The form on which people send their cleaned recordings.
const SEND: &str =
    "https://github.com/apoguita/Kryta-Recordings/issues/new?template=recording.yml";

/// What this page remembers.
#[derive(Default)]
pub(super) struct State {
    pub(super) chosen: Option<usize>,
    search: String,
    cleaning: Option<(usize, Receiver<Clean>)>,
    cleaned: Option<(usize, Clean)>,
    saved: Option<String>,
}

impl State {
    pub(super) fn collect(&mut self) {
        let done = self
            .cleaning
            .as_ref()
            .and_then(|(index, receive)| receive.try_recv().ok().map(|clean| (*index, clean)));
        if done.is_some() {
            self.cleaned = done;
            self.cleaning = None;
        }
    }
}

impl Window {
    pub(super) fn recordings_page(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        context: &egui::Context,
    ) {
        egui::Panel::left("recordings")
            .default_size(400.0)
            .resizable(true)
            .show(ui, |ui| {
                self.recording_list(ui, loaded, context);
            });
        egui::CentralPanel::default().show(ui, |ui| match self.recordings.chosen {
            Some(index) => self.recording(ui, loaded, index, context),
            None if loaded.catalog.recordings.is_empty() => {
                ui.add_space(20.0);
                ui.heading("There are no recordings here yet");
                ui.label("Add the ones you have:");
                ui.horizontal(|ui| self.add_buttons(ui, context));
                ui.label("You can also drop files or a folder on this window.");
                ui.add_space(12.0);
                ui.label("Or make one:");
                if ui.button("Record the game").clicked() {
                    self.page = Page::Record;
                }
            }
            None => {
                ui.add_space(20.0);
                ui.heading("Which recording do you want to look at?");
                ui.label("Choose one on the left. To add yours, drop the files on this window.");
                ui.label(
                    "You do not have to say what is in them: that is what this program finds out.",
                );
            }
        });
    }

    /// Where recordings are read from, and a way to take one out again.
    fn places_read(&mut self, ui: &mut Ui, context: &egui::Context) {
        let mut remove = None;
        ui.collapsing(format!("Places it reads ({})", self.settings.folders.len()), |ui| {
            for folder in &self.settings.folders {
                ui.horizontal(|ui| {
                    if ui
                        .small_button("Remove")
                        .on_hover_text("Takes it off this list. Your files stay where they are.")
                        .clicked()
                    {
                        remove = Some(folder.clone());
                    }
                    ui.label(folder);
                });
            }
        });
        if let Some(folder) = remove {
            match self.settings.remove_folder(&self.home, &folder) {
                Ok(()) => self.read_folders(context),
                Err(why) => self.problem = Some(why),
            }
        }
    }

    fn recording_list(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>, context: &egui::Context) {
        ui.add_space(4.0);
        self.places_read(ui, context);
        ui.add(
            egui::TextEdit::singleline(&mut self.recordings.search)
                .hint_text("Find by file name or map")
                .desired_width(f32::INFINITY),
        );
        let search = self.recordings.search.trim().to_ascii_lowercase();
        let catalog = &loaded.catalog;
        let rows: Vec<usize> = (0..catalog.recordings.len())
            .filter(|index| {
                let recording = &catalog.recordings[*index];
                recording.name.to_ascii_lowercase().contains(&search)
                    || recording.visits.iter().any(|visit| {
                        visit.map.is_some()
                            && catalog
                                .map_name(visit.map)
                                .to_ascii_lowercase()
                                .contains(&search)
                    })
            })
            .collect();
        if !catalog.refused.is_empty() {
            ui.collapsing(
                format!("Files that are no recording ({})", catalog.refused.len()),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("refused")
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for (name, why) in &catalog.refused {
                                let file = name.rsplit('/').next().unwrap_or(name);
                                ui.label(format!("{file}: {why}")).on_hover_text(name);
                            }
                        });
                },
            );
        }
        ui.separator();
        let height = row_height(ui);
        egui::ScrollArea::vertical()
            .id_salt("recordings")
            .auto_shrink(false)
            .show_rows(ui, height, rows.len(), |ui, range| {
                for index in &rows[range] {
                    let recording = &catalog.recordings[*index];
                    let file = recording.name.rsplit('/').next().unwrap_or(&recording.name);
                    let text = format!("{file}   {}", clock(recording.length()));
                    let chosen = self.recordings.chosen == Some(*index);
                    if ui
                        .selectable_label(chosen, text)
                        .on_hover_text(&recording.name)
                        .clicked()
                    {
                        self.recordings.chosen = Some(*index);
                        self.recordings.saved = None;
                    }
                }
            });
    }

    fn recording(
        &mut self,
        ui: &mut Ui,
        loaded: &Arc<Loaded>,
        index: usize,
        context: &egui::Context,
    ) {
        let recording = &loaded.catalog.recordings[index];
        ui.add_space(4.0);
        ui.heading(recording.name.rsplit('/').next().unwrap_or(&recording.name));
        ui.colored_label(QUIET, &recording.name);
        ui.label(facts(recording));
        if let Some(tool) = &recording.found.tool {
            ui.colored_label(QUIET, format!("Recorded with {tool}"));
        }
        for line in quality(recording, self.knowledge.known.as_ref()) {
            ui.colored_label(MARK, line);
        }
        let mut stated = None;
        ui.horizontal(|ui| {
            ui.label("Recorded on");
            for (origin, text) in [
                (Origin::Live, "the live game"),
                (Origin::OwnServer, "a private server"),
                (Origin::Unknown, "not known"),
            ] {
                if ui
                    .selectable_label(recording.origin == origin, text)
                    .clicked()
                    && recording.origin != origin
                {
                    stated = Some(origin);
                }
            }
        });
        self.share(ui, loaded, index, context);
        ui.separator();
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt(("recording", index))
            .auto_shrink(false)
            .show(ui, |ui| {
                if !recording.notes.is_empty() {
                    ui.strong("Notes");
                    for (time, text) in &recording.notes {
                        ui.label(format!("{}  {text}", clock(*time)));
                    }
                    ui.add_space(8.0);
                }
                open = self.story(ui, loaded, index);
                ui.add_space(8.0);
                ui.collapsing("Maps", |ui| {
                    egui::Grid::new("visits")
                        .striped(true)
                        .spacing([18.0, 4.0])
                        .show(ui, |ui| {
                            for (number, visit) in recording.visits.iter().enumerate() {
                                let next = recording.visits.get(number + 1);
                                let end = next.map_or(recording.messages.len(), |next| next.first);
                                if end == visit.first {
                                    continue;
                                }
                                ui.monospace(clock(recording.messages[visit.first].time));
                                ui.label(loaded.catalog.map_name(visit.map));
                                ui.label(format!("{} messages", end - visit.first));
                                ui.end_row();
                            }
                        });
                });
                if !recording.copies.is_empty() {
                    ui.collapsing(
                        format!("{} copies or pieces of it", recording.copies.len()),
                        |ui| {
                            for copy in &recording.copies {
                                ui.colored_label(QUIET, copy);
                            }
                        },
                    );
                }
            });
        if let Some((pattern, first)) = open {
            self.page = Page::Events;
            self.choose_pattern(loaded, pattern, Some((index as u32, first)), context);
        }
        if let Some(origin) = stated {
            let name = recording.name.clone();
            match self.settings.set_origin(&self.home, &name, origin) {
                Ok(()) => self.read_folders(context),
                Err(why) => self.problem = Some(why),
            }
        }
    }

    /// What happens in it: what is new, what has a name, and the rest folded away. The answer is
    /// what was clicked, and where it is first.
    fn story(&self, ui: &mut Ui, loaded: &Loaded, index: usize) -> Option<(usize, u32)> {
        let history = &loaded.history;
        let story = history.story(index);
        let mut open = None;
        let mut table = |ui: &mut Ui, id: &str, rows: &[&(usize, Vec<u32>)]| {
            egui::Grid::new((id, index))
                .striped(true)
                .spacing([18.0, 4.0])
                .show(ui, |ui| {
                    for (pattern, times) in rows {
                        let one = &history.patterns()[*pattern];
                        if ui.link(title(one, &self.knowledge)).clicked() {
                            open = Some((*pattern, times[0]));
                        }
                        ui.label(if times.len() == 1 {
                            "once".to_string()
                        } else {
                            format!("{} times", times.len())
                        });
                        ui.colored_label(
                            QUIET,
                            if one.subject == Subject::Other {
                                "others"
                            } else {
                                ""
                            },
                        );
                        ui.end_row();
                    }
                });
        };
        let named = |pattern: usize| {
            let one = &history.patterns()[pattern];
            one.subject == Subject::Load || self.knowledge.name(one).is_some()
        };
        let (new, seen): (Vec<_>, Vec<_>) = story
            .iter()
            .partition(|(pattern, _)| history.is_new(*pattern));
        let (known, rest): (Vec<_>, Vec<_>) =
            seen.into_iter().partition(|(pattern, _)| named(*pattern));
        if !new.is_empty() {
            ui.label(
                RichText::new(format!("New: {} things we have never seen", new.len()))
                    .strong()
                    .color(NEW),
            );
            table(ui, "new", &new);
            ui.add_space(8.0);
        }
        ui.strong("What happens in it");
        if known.is_empty() {
            ui.label("Nothing that has a name yet.");
        }
        table(ui, "known", &known);
        ui.add_space(8.0);
        if !rest.is_empty() {
            ui.collapsing(
                format!(
                    "{} more, seen before, that nobody has named yet",
                    rest.len()
                ),
                |ui| {
                    table(ui, "rest", &rest);
                },
            );
        }
        open
    }

    /// Making a copy without names, and saving it.
    fn share(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>, index: usize, context: &egui::Context) {
        ui.horizontal(|ui| {
            let busy = self.recordings.cleaning.is_some();
            if ui
                .add_enabled(!busy, egui::Button::new("Make a copy to share..."))
                .on_hover_text("Takes out names and chat. The recording itself is not changed.")
                .clicked()
            {
                let (send, receive) = channel();
                let (shared, repaint) = (loaded.clone(), context.clone());
                std::thread::spawn(move || {
                    let _ = send.send(clean(&shared.catalog, index));
                    repaint.request_repaint();
                });
                self.recordings.cleaning = Some((index, receive));
                self.recordings.saved = None;
            }
            if busy {
                ui.spinner();
            }
            if let Some(saved) = &self.recordings.saved {
                ui.colored_label(NEW, saved);
                ui.hyperlink_to("Send it to us...", SEND)
                    .on_hover_text("Opens a page on GitHub. Put the copy in a zip first.");
            }
        });
        let Some((_, clean)) = self
            .recordings
            .cleaned
            .as_ref()
            .filter(|(of, _)| *of == index)
        else {
            return;
        };
        let mut done = false;
        ui.group(|ui| {
            ui.monospace(clean.report());
            ui.label("Names are taken out by rule. If you typed something private in a note, do not share it.");
            ui.horizontal(|ui| {
                if ui.button("Save the copy...").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name("recording-to-share.jsonl")
                        .add_filter("Recording", &["jsonl"])
                        .save_file()
                {
                    match clean.save(&path) {
                        Ok(()) => self.recordings.saved = Some(format!("Saved as {}", path.display())),
                        Err(why) => self.problem = Some(why),
                    }
                    done = true;
                }
                done |= ui.button("Cancel").clicked();
            });
        });
        if done {
            self.recordings.cleaned = None;
        }
    }
}
