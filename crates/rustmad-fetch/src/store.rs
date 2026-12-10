//! Storage sections: a requester writes only under `<root>/<requester>/`.

use std::path::{Path, PathBuf};

/// Final path of `dest` for `requester`. Creates the parent directories and checks that
/// the parent, after resolving links, stays inside the section; refuses a link at the name.
pub fn target(root: &Path, requester: &str, dest: &str) -> Result<PathBuf, String> {
    target_in(&root.join(requester), dest)
}

/// As [`target`], in the section folder `section`.
pub fn target_in(section: &Path, dest: &str) -> Result<PathBuf, String> {
    if !crate::task::valid_dest(dest) {
        return Err(format!("bad dest {dest:?}"));
    }
    let section = section.to_path_buf();
    std::fs::create_dir_all(&section).map_err(|e| format!("{}: {e}", section.display()))?;
    let section = section
        .canonicalize()
        .map_err(|e| format!("{}: {e}", section.display()))?;
    let path = section.join(dest);
    let parent = path.parent().ok_or("bad dest")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let real = parent
        .canonicalize()
        .map_err(|e| format!("{}: {e}", parent.display()))?;
    if !real.starts_with(&section) {
        return Err(format!("dest {dest:?} leaves the storage section"));
    }
    let name = path.file_name().ok_or("bad dest")?;
    let path = real.join(name);
    for p in [path.clone(), part(&path)] {
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("dest {dest:?} is a link"));
        }
    }
    Ok(path)
}

/// The file being written: `<path>.part`.
pub fn part(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}
