//! The setting for the background route, as far as it goes in this version.

use super::*;
use crate::limit::LimitStore;

#[test]
fn the_setting_is_off_whatever_lies_in_its_folders() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join(format!("deskhawk-unit-background-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("background"), "on").unwrap();
    assert!(!Background::new(Vec::new()).on());
    let store = LimitStore::new(Some(dir.clone()), Some(dir.join("default")));
    assert!(!store.background.on());
    // It has the folders of `confirm`: the host's own and the default one.
    assert_eq!(store.background.folders, [dir.clone(), dir.join("default")]);
    let _ = std::fs::remove_dir_all(&dir);
}
