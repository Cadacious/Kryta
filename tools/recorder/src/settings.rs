//! `catalog.json`: which folders to read, and where recordings were made.

use common::configuration::json::Document;
use serde_json::{Value, json};

use crate::home::Home;
use crate::source::Origin;

/// What the program was told.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// Folders to read, first wins.
    pub folders: Vec<String>,
    /// A path and the origin of everything under it.
    pub origins: Vec<(String, Origin)>,
    /// The names of maps: a flavor's maps folder, or one file that lists them.
    pub maps: String,
}

impl Settings {
    /// Read the machine's file, or the one that is committed when there is none.
    pub fn load(home: &Home) -> Result<Self, String> {
        let document = Document::read(source_file(home)).map_err(|error| error.to_string())?;
        let mut settings = Settings {
            maps: document.settings().0.remove("maps").unwrap_or_default(),
            ..Settings::default()
        };
        for row in document.records("folders")? {
            let path = row
                .text("path")?
                .ok_or(format!("{} states no path", row.at()))?;
            settings.folders.push(path);
        }
        for row in document.records("origins")? {
            let path = row
                .text("path")?
                .ok_or(format!("{} states no path", row.at()))?;
            let word = row.text("origin")?.unwrap_or_default();
            let origin = Origin::parse(&word).ok_or(format!(
                "{}: '{word}' is no origin; it is live, own server or unknown",
                row.at()
            ))?;
            settings.origins.push((path, origin));
        }
        Ok(settings)
    }

    /// What is stated for a recording: the most exact path that holds it.
    pub fn origin(&self, name: &str) -> Option<Origin> {
        self.origins
            .iter()
            .filter(|(path, _)| {
                name.strip_prefix(path.trim_end_matches('/'))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .max_by_key(|(path, _)| path.len())
            .map(|(_, origin)| *origin)
    }

    /// Add a folder and write the file.
    pub fn add_folder(&mut self, home: &Home, folder: String) -> Result<(), String> {
        if self.folders.contains(&folder) {
            return Ok(());
        }
        self.folders.push(folder);
        self.save(home)
    }

    /// Stop reading a folder and write the file. What is in the folder is not touched.
    pub fn remove_folder(&mut self, home: &Home, folder: &str) -> Result<(), String> {
        self.folders.retain(|read| read != folder);
        self.save(home)
    }

    /// State where a recording was made and write the file.
    pub fn set_origin(&mut self, home: &Home, path: &str, origin: Origin) -> Result<(), String> {
        self.origins.retain(|(stated, _)| stated != path);
        self.origins.push((path.to_string(), origin));
        self.save(home)
    }

    /// Write the two lists, keeping whatever else the file says.
    fn save(&self, home: &Home) -> Result<(), String> {
        let from = source_file(home);
        let text = std::fs::read_to_string(from).map_err(|error| error.to_string())?;
        let mut file: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        file["folders"] = self
            .folders
            .iter()
            .map(|path| json!({"path": path}))
            .collect();
        file["origins"] = self
            .origins
            .iter()
            .map(|(path, origin)| json!({"path": path, "origin": origin.text()}))
            .collect();
        let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
        std::fs::write(&home.settings, text + "\n").map_err(|error| error.to_string())
    }
}

fn source_file(home: &Home) -> &std::path::Path {
    if home.settings.is_file() {
        &home.settings
    } else {
        &home.first_settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_exact_origin_wins_and_a_name_is_not_a_folder() {
        let settings = Settings {
            origins: vec![
                ("recordings/client".into(), Origin::Live),
                ("recordings/client/a.jsonl".into(), Origin::OwnServer),
            ],
            ..Settings::default()
        };
        assert_eq!(
            settings.origin("recordings/client/a.jsonl"),
            Some(Origin::OwnServer)
        );
        assert_eq!(
            settings.origin("recordings/client/b.jsonl"),
            Some(Origin::Live)
        );
        assert_eq!(settings.origin("recordings/client-old/b.jsonl"), None);
    }

    #[test]
    fn the_committed_settings_are_readable() {
        let home = Home::find().expect("the tests run inside the repository");
        let document = Document::read(&home.first_settings).expect("reads");
        assert_eq!(document.records("folders").expect("rows").len(), 1);
    }
}
