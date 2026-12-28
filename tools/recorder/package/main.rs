//! `kryta-recorder-package`: puts Kryta Recorder into a folder of its own, and into a zip.
//!
//! What comes out needs no installation, no repository and no Python on the machine: unpack it and
//! start the program. It is run from this repository:
//!
//! ```text
//! cd tools/recorder
//! cargo run --release --bin kryta-recorder-package -- <a new folder>
//! cargo run --release --bin kryta-recorder-package -- <a new folder> --recorder <Py4GW_Stealth>
//! ```
//!
//! With `--recorder` the folder can also record. It then holds the sniffer's script, Py4GW_Stealth's
//! package, and the 32-bit Python that python.org hands out for exactly this, which is downloaded and
//! checked against the sum below. Without it, the program says on its Record page what is missing.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Python for Windows, 32-bit, to be put inside another program.
const PYTHON: &str = "https://www.python.org/ftp/python/3.13.0/python-3.13.0-embed-win32.zip";
/// Its SHA-256.
const PYTHON_SUM: &str = "bc57b9c6b570ff667fbd7165a4068f3f7757935808c8fa1bd94b64bacdb9d90d";
/// The data files that are handed out.
const DATA: [&str; 3] = ["event-names.json", "known-events.json", "wanted.json"];
/// The parts of Py4GW_Stealth the sniffer needs.
const INJECTION: [&str; 2] = ["py4gw", "offsets"];
/// The licenses that go with them, and what each is called in the folder. Parts of `py4gw` and
/// `offsets` follow GwAu3, which asks that its notice goes along.
const LICENSES: [(&str, &str); 2] = [
    ("LICENSE", "LICENSE.txt"),
    ("external/GwAu3/LICENSE", "LICENSE-GwAu3.txt"),
];

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let (to, injection) = match &words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [to] => (PathBuf::from(to), None),
        [to, "--recorder", injection] => (PathBuf::from(to), Some(PathBuf::from(injection))),
        _ => {
            return Err(
                "name a new folder, and --recorder <Py4GW_Stealth> to include the recorder"
                    .to_string(),
            );
        }
    };
    if to.exists() {
        return Err(format!(
            "{} is there already; name a new folder",
            to.display()
        ));
    }
    // Without its licenses the recorder may not be handed out, so nothing is made.
    if let Some(injection) = &injection {
        for (license, _) in LICENSES {
            let path = injection.join(license);
            if !path.is_file() {
                return Err(format!("{} is missing", path.display()));
            }
        }
    }
    let tool = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = tool.join("../..");
    let program = build(tool)?;
    fs::create_dir_all(to.join("data")).map_err(said(&to))?;
    fs::create_dir_all(to.join("recordings")).map_err(said(&to))?;
    let name = program.file_name().ok_or("the program has no name")?;
    copy(&program, &to.join(name))?;
    for file in DATA {
        copy(&tool.join("data").join(file), &to.join("data").join(file))?;
    }
    let settings = "{\n  \"maps\": \"data/maps.json\",\n  \"folders\": [\n    {\n      \"path\": \"recordings\"\n    }\n  ],\n  \"origins\": []\n}\n";
    write(&to.join("data/catalog.json.dist"), settings)?;
    let maps = serde_json::to_string_pretty(&maps(&root.join("config/flavors/Vanilla/World/maps")));
    write(
        &to.join("data/maps.json"),
        &maps.map_err(|error| error.to_string())?,
    )?;
    // Notepad on an older Windows shows one long line without the carriage returns.
    let manual = include_str!("../MANUAL.txt")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n");
    write(&to.join("MANUAL.txt"), &manual)?;
    copy(&root.join("LICENSE"), &to.join("LICENSE.txt"))?;
    if let Some(injection) = injection {
        recorder(&root, &injection, &to.join("recorder"))?;
    }
    let zipped = zip(&to)?;
    println!("{}\n{}", to.display(), zipped.display());
    Ok(())
}

fn said(path: &Path) -> impl Fn(io::Error) -> String + use<> {
    let path = path.display().to_string();
    move |error| format!("{path}: {error}")
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to).map(|_| ()).map_err(said(from))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(said(path))
}

/// Build the program so that it needs no runtime of Microsoft's on the machine it goes to.
fn build(tool: &Path) -> Result<PathBuf, String> {
    let target = tool.join("target/package");
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()));
    cargo
        .current_dir(tool)
        .args([
            "build",
            "--release",
            "--locked",
            "--features",
            "portable",
            "--bin",
            "kryta-recorder",
            "--target-dir",
        ])
        .arg(&target);
    if cfg!(windows) {
        cargo.env("RUSTFLAGS", "-C target-feature=+crt-static");
    }
    let done = cargo.status().map_err(|error| format!("cargo: {error}"))?;
    if !done.success() {
        return Err("the program did not build".to_string());
    }
    Ok(target.join("release").join(format!(
        "kryta-recorder{}",
        std::env::consts::EXE_SUFFIX
    )))
}

/// Every map's id and name, from the flavor's `basic.json` files.
fn maps(folder: &Path) -> BTreeMap<u64, String> {
    let mut names = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if entry.file_name() == "basic.json"
                && let Ok(text) = fs::read_to_string(&path)
                && let Ok(map) = serde_json::from_str::<serde_json::Value>(&text)
                && let (Some(id), Some(name)) = (map["map_id"].as_u64(), map["name"].as_str())
            {
                names.insert(id, name.to_string());
            }
        }
    }
    names
}

/// The recorder: the script, the injection and Python.
fn recorder(root: &Path, injection: &Path, to: &Path) -> Result<(), String> {
    let python = to.join("python");
    fs::create_dir_all(&python).map_err(said(&python))?;
    copy(
        &root.join("tools/client/sniff-capture.py"),
        &to.join("sniff-capture.py"),
    )?;
    for part in INJECTION {
        copy_tree(&injection.join(part), &to.join("py4gw-stealth").join(part))?;
    }
    for (license, name) in LICENSES {
        copy(&injection.join(license), &to.join("py4gw-stealth").join(name))?;
    }
    let archive = to.join("python.zip");
    let done = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--output",
        ])
        .arg(&archive)
        .arg(PYTHON)
        .status()
        .map_err(|error| format!("curl: {error}"))?;
    if !done.success() {
        return Err("Python could not be downloaded".to_string());
    }
    let bytes = fs::read(&archive).map_err(said(&archive))?;
    let sum = sha256(&bytes);
    if sum != PYTHON_SUM {
        return Err(format!(
            "the downloaded Python is not the expected file: its sum is {sum}"
        ));
    }
    zip::ZipArchive::new(io::Cursor::new(bytes))
        .and_then(|mut archive| archive.extract(&python))
        .map_err(|error| error.to_string())?;
    fs::remove_file(&archive).map_err(said(&archive))
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Copy a folder, without what Python leaves behind.
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(said(to))?;
    for entry in fs::read_dir(from).map_err(said(from))? {
        let path = entry.map_err(said(from))?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        if name == "__pycache__" {
            continue;
        }
        if path.is_dir() {
            copy_tree(&path, &to.join(name))?
        } else {
            copy(&path, &to.join(name))?
        }
    }
    Ok(())
}

/// The folder as one file, with the folder's name inside it.
fn zip(folder: &Path) -> Result<PathBuf, String> {
    let name = folder
        .file_name()
        .ok_or("the folder has no name")?
        .to_string_lossy()
        .into_owned();
    let to = folder.with_file_name(format!("{name}.zip"));
    let mut writer = zip::ZipWriter::new(File::create_new(&to).map_err(said(&to))?);
    let options = zip::write::SimpleFileOptions::default();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(from) = folders.pop() {
        let inside = |path: &Path| {
            let rest = path
                .strip_prefix(folder)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            format!("{name}/{rest}")
        };
        writer
            .add_directory(inside(&from), options)
            .map_err(|error| error.to_string())?;
        for entry in fs::read_dir(&from).map_err(said(&from))? {
            let path = entry.map_err(said(&from))?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            writer
                .start_file(inside(&path), options)
                .map_err(|error| error.to_string())?;
            writer
                .write_all(&fs::read(&path).map_err(said(&path))?)
                .map_err(said(&path))?;
        }
    }
    writer.finish().map_err(|error| error.to_string())?;
    Ok(to)
}
