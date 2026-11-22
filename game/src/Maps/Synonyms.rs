//! The other names a map goes by: what `/tp` takes besides a map's number and its own name.
//!
//! AzerothCore keeps named places in `game_tele`, held in memory and changed by `tele add` and `tele del`
//! (`ObjectMgr::AddGameTele`, `DeleteGameTele`, `ObjectMgr.cpp:9820-9879`), and this does the same with
//! `map add synonym` and `map del synonym`. It differs in where a name is kept: a name is part of a server's
//! setup, so it is in the map's own folder, `synonyms.json`, and not a database row
//! (`docs/decisions/0014-the-world-content-is-a-pack.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::chat::alias_key;
use crate::world::MapEntry;

/// The file in a map's folder that holds its synonyms.
pub const SYNONYMS_FILE: &str = "synonyms.json";

/// One map's folder, and the names its file states, as they were typed.
#[derive(Debug, Clone, Default)]
struct Names {
    folder: PathBuf,
    names: Vec<String>,
}

/// Every map's synonyms.
#[derive(Debug, Clone, Default)]
pub struct Synonyms {
    maps: BTreeMap<u32, Names>,
}

impl Synonyms {
    /// Take one map's folder and the names its file states.
    pub fn hold(&mut self, map_id: u32, folder: &Path, names: Vec<String>) {
        self.maps.insert(map_id, Names { folder: folder.to_path_buf(), names });
    }

    /// Check that every name leads to one map: what a program asks once every folder is read.
    pub fn check(&self, maps: &[MapEntry]) -> Result<(), String> {
        for (map_id, held) in &self.maps {
            for (index, name) in held.names.iter().enumerate() {
                let taken = self.refusal(name, maps, Some((*map_id, index)));
                if let Some(refusal) = taken {
                    return Err(format!("{}: {refusal}", held.folder.join(SYNONYMS_FILE).display()));
                }
            }
        }
        Ok(())
    }

    /// The map a synonym names.
    pub fn find(&self, name: &str) -> Option<u32> {
        let wanted = alias_key(name);
        self.maps
            .iter()
            .find(|(_, held)| held.names.iter().any(|name| alias_key(name) == wanted))
            .map(|(map_id, _)| *map_id)
    }

    /// The synonyms of one map.
    pub fn of(&self, map_id: u32) -> &[String] {
        self.maps.get(&map_id).map_or(&[], |held| &held.names)
    }

    /// Give a map another name, and keep it in the map's folder.
    pub fn add(&mut self, map_id: u32, name: &str, maps: &[MapEntry]) -> Result<(), String> {
        if let Some(refusal) = self.refusal(name, maps, None) {
            return Err(refusal);
        }
        let held = self
            .maps
            .get_mut(&map_id)
            .ok_or_else(|| format!("No map has the number {map_id}."))?;
        let mut names = held.names.clone();
        names.push(name.trim().to_string());
        save(&held.folder, &names)?;
        held.names = names;
        Ok(())
    }

    /// Take a synonym away. The answer is the map it named.
    pub fn remove(&mut self, name: &str) -> Result<u32, String> {
        let map_id = self.find(name).ok_or_else(|| format!("'{}' is not a synonym.", name.trim()))?;
        let wanted = alias_key(name);
        if let Some(held) = self.maps.get_mut(&map_id) {
            let mut names = held.names.clone();
            names.retain(|name| alias_key(name) != wanted);
            save(&held.folder, &names)?;
            held.names = names;
        }
        Ok(map_id)
    }

    /// Why a name cannot be a synonym: it is empty, it is a number, or it already leads to a map. `own` is
    /// where the name is already held, when it is.
    fn refusal(&self, name: &str, maps: &[MapEntry], own: Option<(u32, usize)>) -> Option<String> {
        let wanted = alias_key(name);
        if wanted.is_empty() {
            return Some("A synonym needs a name.".to_string());
        }
        if wanted.chars().all(|letter| letter.is_ascii_digit()) {
            return Some(format!("'{wanted}' is a number, and a number is always a map's own."));
        }
        let named = maps.iter().find(|map| map.alias() == wanted).map(|map| map.id);
        let held = self.maps.iter().find_map(|(map_id, held)| {
            held.names
                .iter()
                .enumerate()
                .any(|(index, name)| Some((*map_id, index)) != own && alias_key(name) == wanted)
                .then_some(*map_id)
        });
        named.or(held).map(|map_id| format!("'{}' already leads to map {map_id}.", name.trim()))
    }
}

/// Write a map's file whole, beside the old one first, so a stop in the middle leaves the old one. A map with
/// no synonym has no file.
fn save(folder: &Path, names: &[String]) -> Result<(), String> {
    let path = folder.join(SYNONYMS_FILE);
    if names.is_empty() {
        return std::fs::remove_file(&path).map_err(|error| format!("{} cannot be removed: {error}", path.display()));
    }
    let text = serde_json::to_string_pretty(&serde_json::json!({ "synonyms": names }))
        .map_err(|error| error.to_string())?;
    let fresh = folder.join("synonyms.json.new");
    std::fs::write(&fresh, text + "\n")
        .and_then(|()| std::fs::rename(&fresh, &path))
        .map_err(|error| format!("{} cannot be written: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::pack::Pack;

    fn map(id: u32, name: &str) -> MapEntry {
        MapEntry { id, kind: Some(0), file_id: 1, name: name.to_string(), instance_value: None, name_id: None }
    }

    #[test]
    fn a_synonym_is_added_kept_and_removed() {
        let root = std::env::temp_dir().join("kryta-synonyms-test");
        std::fs::remove_dir_all(&root).ok();
        let folder = root.join("maps").join("019");
        std::fs::create_dir_all(&folder).expect("the folder");
        std::fs::write(folder.join("basic.json"), "{\"map_id\": 19, \"name\": \"Sanctum Cay outpost\"}").expect("the record");
        let read = || {
            let pack = Pack::load(&root, &common::logging::Log::new()).expect("the pack reads");
            (pack.synonyms().clone(), pack.load_maps().expect("the maps").0)
        };

        let (mut synonyms, maps) = read();
        assert_eq!(synonyms.find("sanctum cay"), None);
        synonyms.add(19, "Sanctum Cay", &maps).expect("it is added");
        assert_eq!(synonyms.find("  SANCTUM  cay "), Some(19));
        // It is in the map's folder, so a world that starts later has it.
        let (mut synonyms, maps) = read();
        assert_eq!(synonyms.of(19), ["Sanctum Cay"]);

        for (id, name) in [(19, "sanctum cay"), (19, "Sanctum Cay outpost"), (19, " "), (19, "20"), (7, "elsewhere")] {
            assert!(synonyms.add(id, name, &maps).is_err(), "{id} {name}");
        }
        assert_eq!(synonyms.remove("Sanctum cay"), Ok(19));
        assert!(synonyms.remove("Sanctum Cay").is_err());
        assert!(read().0.of(19).is_empty());
        assert!(!folder.join(SYNONYMS_FILE).exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_name_that_leads_to_two_maps_is_refused() {
        let maps = [map(81, "Ascalon City"), map(148, "Ascalon City (pre-Searing)")];
        let mut synonyms = Synonyms::default();
        synonyms.hold(148, Path::new("148"), vec!["ascalon city".to_string()]);
        assert!(synonyms.check(&maps).expect_err("map 81 has that name").contains("already leads to map 81"));
        synonyms.hold(148, Path::new("148"), vec!["ascalon".to_string(), "Ascalon".to_string()]);
        assert!(synonyms.check(&maps).is_err());
        synonyms.hold(148, Path::new("148"), vec!["ascalon".to_string()]);
        assert_eq!(synonyms.check(&maps), Ok(()));
    }
}
