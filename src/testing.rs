//! Helpers for the unit tests.

use std::fs;
use std::path::{Path, PathBuf};

/// A new empty directory, different for each test.
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/unit-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Creates what `Layout::fake` takes for a subvolume.
pub fn subvolume(path: &Path) {
    write(&path.join(".subvolume"), "");
}

/// Writes a file and creates its parent directories.
pub fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A root with one kernel and the directories every system has.
pub fn system(root: &Path, kernel: &str) {
    write(&root.join(format!("usr/lib/modules/{kernel}/vmlinuz")), "");
    fs::create_dir_all(root.join("var/lib")).unwrap();
}
