//! `open`: hand an address, a file or an app to the workspace.
//!
//! Not run on macOS.
//!
//! The workspace gets one URL and nothing else: no program with arguments
//! and no shell, so a target cannot run a command line.

use deskhawk_core::{Error, Result};
use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

use crate::open::{app_folders, bundle_file_name, clean_target, expand_home, OpenTarget};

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
