//! Where the program keeps its things.
//!
//! It runs in two places. Handed to somebody, it is a folder of its own: the program, `data/` beside
//! it, and everything it writes stays in that folder. Inside this repository it uses the
//! repository's files.

use std::path::{Path, PathBuf};

/// The file that marks a data folder.
const MARK: &str = "event-names.json";
/// The tool's folder in the repository.
const TOOL: &str = "tools/recorder";

/// The places the program reads and writes.
#[derive(Debug, Clone)]
pub struct Home {
    /// What paths in the settings and on the screen are relative to.
    pub root: PathBuf,
    /// The names, the known events and the list of what is wanted.
    pub data: PathBuf,
    /// The settings file, and the one it starts from.
    pub settings: PathBuf,
    /// The settings a new machine starts from.
    pub first_settings: PathBuf,
    /// Where a new recording goes.
    pub recordings: PathBuf,
}

impl Home {
    /// Find it: beside the program, else in the repository above it or above the working folder.
    pub fn find() -> Result<Self, String> {
        let program = std::env::current_exe().ok();
        if let Some(folder) = program.as_deref().and_then(Path::parent)
            && folder.join("data").join(MARK).is_file()
        {
            return Ok(Self::portable(folder));
        }
        let working = std::env::current_dir().ok();
        [working, program]
            .iter()
            .flatten()
            .flat_map(|start| start.ancestors())
            .find(|folder| folder.join(TOOL).join("data").join(MARK).is_file())
            .map(Self::repository)
            .ok_or("the data folder is missing; unpack the whole folder again".to_string())
    }

    /// The program's own folder.
    fn portable(folder: &Path) -> Self {
        Self {
            root: folder.to_path_buf(),
            data: folder.join("data"),
            settings: folder.join("catalog.json"),
            first_settings: folder.join("data/catalog.json.dist"),
            recordings: folder.join("recordings"),
        }
    }

    /// The repository.
    fn repository(root: &Path) -> Self {
        let tool = root.join(TOOL);
        Self {
            root: root.to_path_buf(),
            data: tool.join("data"),
            settings: tool.join("catalog.json"),
            first_settings: tool.join("catalog.json.dist"),
            recordings: root.join("recordings/client/raw"),
        }
    }
}
