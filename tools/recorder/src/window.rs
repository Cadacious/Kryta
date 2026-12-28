//! The window: five pages over one catalogue.
//!
//! *Recordings*, *Events*, *Still needed* and *Record* speak as a player would. *Advanced* is for
//! whoever knows the messages. Reading the folders and answering a question both happen on their own
//! threads, so the window never waits for the disk.

mod advanced;
mod events;
mod record;
mod recordings;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, Color32, RichText, Ui};

use crate::catalog::{Catalog, Near, Place, Progress, shown_path};
use crate::clean::Clean;
use crate::events::{Coverage, History};
use crate::home::Home;
use crate::knowledge::Knowledge;
use crate::names::{FROM_CLIENT, shown};
use crate::report::{BACKGROUND, WINDOW, clock, coverage, event_matches, fields, header};
use crate::settings::Settings;

const QUIET: Color32 = Color32::from_gray(150);
const MARK: Color32 = Color32::from_rgb(235, 190, 90);
const NEW: Color32 = Color32::from_rgb(120, 210, 130);

/// What was read, and what is usual in it.
struct Loaded {
    catalog: Catalog,
    history: History,
    usual: HashMap<u16, f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Recordings,
    Events,
    Needed,
    Record,
    Advanced,
    Help,
}

struct Window {
    home: Home,
    settings: Settings,
    knowledge: Knowledge,
    loaded: Option<Arc<Loaded>>,
    loading: Option<(Arc<Progress>, Receiver<Loaded>)>,
    page: Page,
    /// What to open on once the folders are read.
    first: Option<String>,
    problem: Option<String>,
    /// What was just added, to say what came of it.
    added: Vec<String>,
    /// The moment that is shown: a message with its neighbours.
    around: Option<(Place, Vec<Near>)>,
    asking_around: Option<(Place, Receiver<Vec<Near>>)>,
    hide_background: bool,
    same_agent: bool,
    recordings: recordings::State,
    events: events::State,
    record: record::State,
    advanced: advanced::State,
}

/// Open the window, on a page, a message's number or a part of a recording's name when one is given.
pub fn open(home: Home, settings: Settings, first: Option<String>, add: Vec<PathBuf>) -> Result<(), String> {
    let knowledge = Knowledge::load(&home)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kryta Recorder")
            .with_inner_size([1280.0, 820.0]),
        ..Default::default()
    };
    eframe::run_native(
        "kryta-recorder",
        options,
        Box::new(move |context| {
            context.egui_ctx.set_theme(egui::Theme::Dark);
            let mut window = Window {
                home,
                settings,
                knowledge,
                loaded: None,
                loading: None,
                page: Page::Recordings,
                first,
                problem: None,
                added: Vec::new(),
                around: None,
                asking_around: None,
                hide_background: true,
                same_agent: false,
                recordings: recordings::State::default(),
                events: events::State::default(),
                record: record::State::default(),
                advanced: advanced::State::default(),
            };
            window.add(add, &context.egui_ctx);
            Ok(Box::new(window))
        }),
    )
    .map_err(|error| error.to_string())
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        self.collect(&context);
        self.take_dropped(&context);
        egui::Panel::top("bar").show(ui, |ui| self.bar(ui, &context));
        // A recording can be made while the folders are read.
        if self.page == Page::Record {
            egui::CentralPanel::default().show(ui, |ui| self.record_page(ui, &context));
            return;
        }
        if self.page == Page::Help {
            egui::CentralPanel::default().show(ui, help_page);
            return;
        }
        let Some(loaded) = self.loaded.clone() else {
            egui::CentralPanel::default().show(ui, |ui| self.waiting(ui));
            return;
        };
        match self.page {
            Page::Recordings => self.recordings_page(ui, &loaded, &context),
            Page::Events => self.events_page(ui, &loaded, &context),
            Page::Needed => {
                egui::CentralPanel::default().show(ui, |ui| self.needed_page(ui, &loaded));
            }
            Page::Advanced => self.advanced_page(ui, &loaded, &context),
            Page::Record | Page::Help => {}
        }
    }
}

impl Window {
    fn read_folders(&mut self, context: &egui::Context) {
        match Knowledge::load(&self.home) {
            Ok(knowledge) => self.knowledge = knowledge,
            Err(why) => self.problem = Some(why),
        }
        let progress = Arc::new(Progress::default());
        let (send, receive) = channel();
        let (root, settings, knowledge) = (
            self.home.root.clone(),
            self.settings.clone(),
            self.knowledge.clone(),
        );
        let (shared, context) = (progress.clone(), context.clone());
        std::thread::spawn(move || {
            let catalog = Catalog::build(&root, &settings, &shared);
            let history = History::build(&catalog.recordings, &knowledge);
            let usual = catalog.usual(WINDOW);
            // A closed window has nobody listening.
            let _ = send.send(Loaded {
                catalog,
                history,
                usual,
            });
            context.request_repaint();
        });
        // Numbers of recordings and patterns change with what is read.
        let chosen = self.recordings.chosen.zip(self.loaded.as_ref());
        if self.first.is_none() {
            self.first =
                chosen.map(|(index, loaded)| loaded.catalog.recordings[index].name.clone());
        }
        self.recordings = recordings::State::default();
        self.events = events::State::default();
        self.advanced.forget_answers();
        (self.around, self.asking_around) = (None, None);
        self.loaded = None;
        self.loading = Some((progress, receive));
    }

    /// Take the answers that have arrived.
    fn collect(&mut self, context: &egui::Context) {
        if let Some((_, receive)) = &self.loading {
            match receive.try_recv() {
                Ok(loaded) => {
                    let loaded = Arc::new(loaded);
                    self.loaded = Some(loaded.clone());
                    self.loading = None;
                    self.open_first(&loaded, context);
                    self.open_added(&loaded);
                }
                Err(TryRecvError::Empty) => {
                    context.request_repaint_after(std::time::Duration::from_millis(100));
                }
                Err(TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.problem = Some(
                        "The recordings could not be read. Take the last ones out and try again."
                            .to_string(),
                    );
                }
            }
        }
        let near = self
            .asking_around
            .as_ref()
            .and_then(|(place, receive)| receive.try_recv().ok().map(|near| (*place, near)));
        if near.is_some() {
            self.around = near;
            self.asking_around = None;
        }
        self.recordings.collect();
        self.advanced.collect();
        self.collect_recording(context);
    }

    fn open_first(&mut self, loaded: &Arc<Loaded>, context: &egui::Context) {
        let Some(first) = self.first.take() else {
            return;
        };
        let page = match first.as_str() {
            "recordings" => Some(Page::Recordings),
            "events" => Some(Page::Events),
            "needed" => Some(Page::Needed),
            "record" => Some(Page::Record),
            "advanced" => Some(Page::Advanced),
            "help" => Some(Page::Help),
            _ => None,
        };
        if let Some(page) = page {
            self.page = page;
        } else if let Some(message) = header(&first) {
            self.page = Page::Advanced;
            self.choose_message(loaded, message, context);
        } else if let Some(index) = loaded
            .catalog
            .recordings
            .iter()
            .position(|recording| recording.name.contains(&first))
        {
            self.recordings.chosen = Some(index);
        } else {
            self.page = Page::Events;
            let found: Vec<usize> = (0..loaded.history.patterns().len())
                .filter(|pattern| event_matches(&loaded.history, &self.knowledge, *pattern, &first))
                .collect();
            if let [only] = found[..] {
                self.choose_pattern(loaded, only, None, context);
            }
            self.events.search = first;
        }
    }

    /// Open what was just added, and say so when it holds no recording.
    fn open_added(&mut self, loaded: &Loaded) {
        let mut empty = Vec::new();
        for path in std::mem::take(&mut self.added) {
            let under = |name: &String| {
                name.strip_prefix(path.trim_end_matches('/'))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            let found = loaded.catalog.recordings.iter().position(|recording| {
                under(&recording.name) || recording.copies.iter().any(under)
            });
            match found {
                Some(index) => {
                    self.page = Page::Recordings;
                    self.recordings.chosen = Some(index);
                }
                None => empty.push(path),
            }
        }
        if !empty.is_empty() {
            self.page = Page::Recordings;
            self.problem = Some(format!("No recording was found in {}", empty.join(", ")));
        }
    }

    /// Show a message with what is around it.
    fn show_place(&mut self, loaded: &Arc<Loaded>, place: Place, context: &egui::Context) {
        let (send, receive) = channel();
        let (shared, repaint) = (loaded.clone(), context.clone());
        std::thread::spawn(move || {
            let _ = send.send(shared.catalog.around(place, WINDOW, &shared.usual));
            repaint.request_repaint();
        });
        self.asking_around = Some((place, receive));
    }

    fn take_dropped(&mut self, context: &egui::Context) {
        let paths: Vec<PathBuf> = context.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !paths.is_empty() {
            self.add(paths, context);
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>, context: &egui::Context) {
        for path in paths {
            let path = shown_path(&self.home.root, &path);
            match self.settings.add_folder(&self.home, path.clone()) {
                Ok(()) => self.added.push(path),
                Err(why) => self.problem = Some(format!("The list could not be saved: {why}")),
            }
        }
        self.read_folders(context);
    }

    fn bar(&mut self, ui: &mut Ui, context: &egui::Context) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (page, name) in [
                (Page::Recordings, "Recordings"),
                (Page::Events, "Events"),
                (Page::Needed, "Still needed"),
                (Page::Record, "Record"),
                (Page::Advanced, "Advanced"),
                (Page::Help, "Help"),
            ] {
                ui.selectable_value(&mut self.page, page, RichText::new(name).size(15.0));
            }
            ui.separator();
            let busy = self.loading.is_some();
            self.add_buttons(ui, context);
            if ui
                .add_enabled(!busy, egui::Button::new("Read again"))
                .clicked()
            {
                self.read_folders(context);
            }
            if let Some(loaded) = &self.loaded {
                let (count, events) = (loaded.catalog.recordings.len(), loaded.history.total());
                ui.colored_label(QUIET, format!("{count} recordings, {events} events"));
            }
        });
        if let Some(problem) = self.problem.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(Color32::LIGHT_RED, problem);
                if ui.small_button("Close").clicked() {
                    self.problem = None;
                }
            });
        }
        ui.add_space(4.0);
    }

    /// Files and folders each need a button: a dialog that picks folders shows no files.
    fn add_buttons(&mut self, ui: &mut Ui, context: &egui::Context) {
        let ready = self.loading.is_none();
        let dialog = || rfd::FileDialog::new().set_directory(&self.home.root);
        let mut chosen = None;
        if ui.add_enabled(ready, egui::Button::new("Add files...")).clicked() {
            chosen = dialog().pick_files();
        }
        if ui
            .add_enabled(ready, egui::Button::new("Add a folder..."))
            .on_hover_text("Everything in it is read, and the folders inside it too.")
            .clicked()
        {
            chosen = dialog().pick_folder().map(|folder| vec![folder]);
        }
        if let Some(paths) = chosen {
            self.add(paths, context);
        }
    }

    fn waiting(&self, ui: &mut Ui) {
        ui.add_space(20.0);
        let Some((progress, _)) = &self.loading else {
            return;
        };
        let total = progress.total.load(Ordering::Relaxed);
        let done = progress.done.load(Ordering::Relaxed);
        if total == 0 {
            ui.label("Looking for recordings...");
        } else if done < total {
            ui.label(format!("Reading {done} of {total} files"));
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_width(400.0));
        } else {
            ui.label("Finding out what happens in them...");
            ui.spinner();
        }
    }

    fn needed_page(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>) {
        ui.add_space(8.0);
        ui.heading("What we still need");
        ui.label("If you do one of these while recording, you help. You do not have to do it on its own.");
        ui.add_space(8.0);
        let mut rows: Vec<(Coverage, &crate::knowledge::Wanted)> = self
            .knowledge
            .wanted
            .iter()
            .map(|wanted| {
                (
                    loaded
                        .history
                        .coverage(wanted, self.knowledge.known.as_ref()),
                    wanted,
                )
            })
            .collect();
        rows.sort_by_key(|(state, _)| match state {
            Coverage::Missing => 0,
            Coverage::Partly => 1,
            Coverage::Person => 2,
            Coverage::Recorded(_) => 3,
        });
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("needed")
                    .striped(true)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for (state, wanted) in rows {
                            let colour = match state {
                                Coverage::Missing => MARK,
                                Coverage::Partly => Color32::from_rgb(210, 200, 140),
                                Coverage::Person => QUIET,
                                Coverage::Recorded(_) => NEW,
                            };
                            ui.colored_label(colour, coverage(state));
                            ui.label(&wanted.title);
                            ui.colored_label(QUIET, &wanted.note);
                            ui.end_row();
                        }
                    });
                ui.add_space(8.0);
                ui.colored_label(
                QUIET,
                "Partly recorded: we have the server's side or the player's, never both together. \
                 A person has to look: the messages alone do not show whether it happened.",
            );
            });
    }

    /// The moment that is shown: the message, and what came with it.
    fn moment(&mut self, ui: &mut Ui, loaded: &Arc<Loaded>) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.hide_background, "Hide background");
            ui.checkbox(&mut self.same_agent, "Only the same character");
        });
        let Some((place, near)) = &self.around else {
            ui.label("Reading...");
            return;
        };
        let recording = &loaded.catalog.recordings[place.0 as usize];
        let at = loaded.catalog.message(*place);
        let visit = &recording.visits[at.visit as usize];
        ui.colored_label(
            QUIET,
            format!(
                "{}, at {}, {}, {}",
                recording.name,
                clock(at.time),
                loaded.catalog.map_name(visit.map),
                recording.origin.text()
            ),
        );
        let own = |near: &Near| near.index == place.1 as usize;
        let agent = near
            .iter()
            .find(|near| own(near))
            .and_then(|near| near.decoded.agent());
        if self.same_agent && agent.is_none() {
            ui.colored_label(
                MARK,
                "This message names no character, so nothing can be matched to it.",
            );
        }
        let mut hidden = 0;
        egui::Grid::new("around")
            .striped(true)
            .spacing([14.0, 3.0])
            .show(ui, |ui| {
                for near in near {
                    let other =
                        self.same_agent && agent.is_some_and(|agent| !near.decoded.mentions(agent));
                    let background = self.hide_background && near.usual >= BACKGROUND;
                    if !own(near) && (other || background) {
                        hidden += 1;
                        continue;
                    }
                    let name = RichText::new(shown(near.header));
                    ui.monospace(format!("{:+} ms", near.delta));
                    ui.label(if near.header & FROM_CLIENT != 0 {
                        "client"
                    } else {
                        "server"
                    });
                    ui.label(if own(near) {
                        name.strong().color(MARK)
                    } else {
                        name
                    });
                    ui.monospace(fields(&near.decoded));
                    ui.end_row();
                }
            });
        if hidden > 0 {
            ui.colored_label(QUIET, format!("{hidden} more are hidden."));
        }
    }
}

/// The manual, as it lies beside the program. A line in capitals is a heading.
fn help_page(ui: &mut Ui) {
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for line in include_str!("../MANUAL.txt").lines() {
            let heading = line.chars().any(char::is_alphabetic) && line == line.to_uppercase();
            if heading {
                ui.heading(line);
            } else {
                ui.label(line);
            }
        }
    });
}

/// The height of a row in a list whose rows are all one line.
fn row_height(ui: &mut Ui) -> f32 {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui.text_style_height(&egui::TextStyle::Body) + 4.0
}
