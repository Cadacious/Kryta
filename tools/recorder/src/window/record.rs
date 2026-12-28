//! Making a recording.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, RichText, Ui};

use super::{MARK, NEW, Page, QUIET, Window};
use crate::catalog::shown_path;
use crate::recorder::{Client, Session, Tools, clients};
use crate::report::clock;

/// What this page remembers.
#[derive(Default)]
pub(super) struct State {
    games: Option<Vec<Client>>,
    looking: Option<Receiver<Vec<Client>>>,
    chosen: Option<Client>,
    session: Option<Session>,
    note: String,
    noted: Vec<String>,
}

impl Window {
    /// Take what the recorder says, and read the recording once it is saved.
    pub(super) fn collect_recording(&mut self, context: &egui::Context) {
        if let Some(games) = self
            .record
            .looking
            .as_ref()
            .and_then(|receive| receive.try_recv().ok())
        {
            self.record.chosen = self
                .record
                .chosen
                .take()
                .filter(|chosen| games.contains(chosen));
            if let ([only], None) = (&games[..], &self.record.chosen) {
                self.record.chosen = Some(only.clone());
            }
            self.record.games = Some(games);
            self.record.looking = None;
        }
        if !self.record.session.as_ref().is_some_and(Session::is_over) {
            return;
        }
        let Some(session) = self.record.session.take() else {
            return;
        };
        let status = session.status();
        if status.state != "saved" {
            self.problem = Some(format!("The recording did not work. {}", status.error));
            return;
        }
        let file = shown_path(&self.home.root, std::path::Path::new(&status.file));
        let folder = shown_path(&self.home.root, &self.home.recordings);
        let is_read = self
            .settings
            .folders
            .iter()
            .any(|read| file.starts_with(&format!("{read}/")));
        if !is_read && let Err(why) = self.settings.add_folder(&self.home, folder) {
            self.problem = Some(why);
        }
        self.page = Page::Recordings;
        self.first = Some(file);
        self.read_folders(context);
    }

    fn look_for_games(&mut self, context: &egui::Context) {
        let (send, receive) = channel();
        let context = context.clone();
        std::thread::spawn(move || {
            let _ = send.send(clients());
            context.request_repaint();
        });
        self.record.looking = Some(receive);
    }

    pub(super) fn record_page(&mut self, ui: &mut Ui, context: &egui::Context) {
        ui.add_space(8.0);
        ui.heading("Record the game");
        if self.record.session.is_some() {
            self.recording_now(ui);
            return;
        }
        let tools = match Tools::find(&self.home) {
            Ok(tools) => tools,
            Err(why) => {
                ui.colored_label(MARK, why);
                ui.label("The rest of the program works without it.");
                return;
            }
        };
        ui.label("Play as you like. You do not have to do anything special, or say what you did.");
        ui.label("Best start: with the character list on the screen. Then the recording knows which character is yours.");
        ui.add_space(8.0);
        if self.record.games.is_none() && self.record.looking.is_none() {
            self.look_for_games(context);
        }
        let games = self.record.games.clone().unwrap_or_default();
        if games.is_empty() && self.record.games.is_some() {
            ui.colored_label(
                MARK,
                "Guild Wars is not running. Start it, then look again.",
            );
        }
        for game in &games {
            let text = format!(
                "{} on {} (process {})",
                game.name,
                game.plays_on(),
                game.pid
            );
            let chosen = self.record.chosen.as_ref() == Some(game);
            if ui.radio(chosen, text).clicked() {
                self.record.chosen = Some(game.clone());
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Look again").clicked() {
                self.look_for_games(context);
            }
            let ready = self.record.chosen.is_some();
            if ui
                .add_enabled(ready, egui::Button::new(RichText::new("Record").strong()))
                .clicked()
                && let Some(game) = self.record.chosen.clone()
            {
                let repaint = context.clone();
                match Session::start(&self.home, &tools, &game, move || repaint.request_repaint()) {
                    Ok(session) => {
                        self.record.session = Some(session);
                        self.record.noted.clear();
                    }
                    Err(why) => self.problem = Some(why),
                }
            }
        });
        ui.add_space(8.0);
        ui.colored_label(QUIET, "Windows will ask for permission: the recorder reads the game's messages inside the game.");
        ui.colored_label(
            QUIET,
            "Your recording stays on this computer. Nothing is sent anywhere.",
        );
    }

    fn recording_now(&mut self, ui: &mut Ui) {
        let Some(session) = &self.record.session else {
            return;
        };
        let status = session.status();
        if status.state == "starting" {
            ui.label("Starting. Windows may be asking for your permission.");
            ui.spinner();
            return;
        }
        let elapsed = u32::try_from(session.since.elapsed().as_millis()).unwrap_or(u32::MAX);
        ui.label(
            RichText::new(format!("Recording  {}", clock(elapsed)))
                .size(22.0)
                .color(NEW),
        );
        ui.label(format!("{} messages", status.messages));
        ui.add_space(8.0);
        ui.label(
            "If something interesting just happened, you can write it down. You do not have to.",
        );
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.record.note)
                    .hint_text("I gained a level")
                    .desired_width(320.0),
            );
            let entered =
                field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui.button("Write down").clicked() || entered) && !self.record.note.trim().is_empty()
            {
                let note = std::mem::take(&mut self.record.note);
                match session.note(&note) {
                    Ok(()) => self
                        .record
                        .noted
                        .push(format!("{}  {note}", clock(elapsed))),
                    Err(why) => self.problem = Some(why),
                }
            }
        });
        for note in &self.record.noted {
            ui.colored_label(QUIET, note);
        }
        ui.add_space(8.0);
        if ui.button(RichText::new("Stop and save").strong()).clicked() {
            session.stop();
        }
    }
}
