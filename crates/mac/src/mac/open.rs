//! `open`: hand an address, a file or an app to the workspace.
//!
//! Run on macOS only in CI, as far as the desktop job goes (`TESTING.md`).
//!
//! The workspace gets one URL and nothing else: no program with arguments
//! and no shell, so a target cannot run a command line.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Program, Result};
use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSFileManager, NSString, NSURL};

use crate::open::{
    app_folders, bundle_file_name, clean_target, expand_home, is_bundle, program, OpenTarget,
};

/// How long the folders get to be read.
const LIST_WAIT: Duration = Duration::from_secs(7);

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// The bundle of an app by name, from the folders apps are installed in.
fn find_app(name: &str) -> Option<String> {
    let wanted = bundle_file_name(name);
    for folder in app_folders(&home()) {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().to_lowercase() == wanted {
                return Some(entry.path().to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// The app bundles in a folder, and its other folders.
fn bundles_in(folder: &Path, bundles: &mut BTreeSet<String>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        match path.to_str() {
            Some(text) if is_bundle(text) => {
                bundles.insert(text.to_string());
            }
            // A link is not followed: it can lead anywhere.
            _ if entry.file_type().is_ok_and(|kind| kind.is_dir()) => folders.push(path),
            _ => {}
        }
    }
    folders
}

/// The apps in the folders that apps are installed in, and one folder deeper,
/// where some of them keep theirs.
pub(crate) fn programs() -> Result<Vec<Program>> {
    let begun = Instant::now();
    let mut bundles = BTreeSet::new();
    for folder in app_folders(&home()) {
        for deeper in bundles_in(Path::new(&folder), &mut bundles) {
            bundles_in(&deeper, &mut bundles);
        }
    }
    let files = NSFileManager::defaultManager();
    let mut programs = Vec::new();
    for path in bundles {
        if begun.elapsed() >= LIST_WAIT {
            return Err(Error::timeout(format!(
                "the installed programs could not be listed in {} s; try again",
                LIST_WAIT.as_secs()
            )));
        }
        let shown = files.displayNameAtPath(&NSString::from_str(&path));
        programs.extend(program(&path, &shown.to_string(), called(&path)));
    }
    Ok(programs)
}

/// What an app calls itself. The window list is expected to name its windows
/// by it too.
fn called(path: &str) -> Option<String> {
    let bundle = NSBundle::bundleWithPath(&NSString::from_str(path))?;
    ["CFBundleDisplayName", "CFBundleName"]
        .iter()
        .find_map(|key| {
            let name = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))?;
            let name = name.downcast::<NSString>().ok()?.to_string();
            (!name.trim().is_empty()).then_some(name)
        })
}

fn file_url(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

/// Open a classified target. Its text goes through the shared check again
/// here, so a target made some other way than by `classify` is held to the
/// same rules.
pub(crate) fn open(target: &OpenTarget) -> Result<()> {
    let (OpenTarget::Url(text)
    | OpenTarget::Path(text)
    | OpenTarget::BundleId(text)
    | OpenTarget::AppName(text)) = target;
    clean_target(text)?;
    let workspace = NSWorkspace::sharedWorkspace();
    let url = match target {
        OpenTarget::Url(address) => NSURL::URLWithString(&NSString::from_str(address))
            .ok_or_else(|| Error::invalid("open: the address is not a valid URL"))?,
        OpenTarget::Path(path) => {
            let full = expand_home(path, &home());
            if !std::path::Path::new(&full).exists() {
                return Err(Error::not_found("open: no file or folder at that path"));
            }
            file_url(&full)
        }
        OpenTarget::BundleId(id) => workspace
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
            .ok_or_else(|| {
                Error::not_found("open: no app with that bundle identifier is installed")
            })?,
        OpenTarget::AppName(name) => {
            let bundle = find_app(name).ok_or_else(|| {
                Error::not_found("open: no app with that name in the Applications folders")
            })?;
            file_url(&bundle)
        }
    };
    if workspace.openURL(&url) {
        Ok(())
    } else {
        Err(Error::os("open: the system did not open the target"))
    }
}
