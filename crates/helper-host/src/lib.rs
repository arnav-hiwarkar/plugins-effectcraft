//! # effectcraft-helper-host (L3)
//!
//! [`video`] is EffectCraft's side of hardware video helpers (`docs/video-helper-protocol.md`).
//!
//! Native only: on wasm32 the crate is empty (there are no processes to start).
#![cfg(not(target_arch = "wasm32"))]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod blocklist;
pub mod frames;
pub mod protocol;
pub mod video;

use std::path::{Path, PathBuf};

/// Helper program names start with this (`effectcraft-helper-ofx`, plus `.exe` on Windows).
pub const PROGRAM_PREFIX: &str = "effectcraft-helper-";

/// Whether a file name is a helper program's.
pub fn is_helper_name(name: &str) -> bool {
    let stem = if cfg!(windows) {
        match name.len().checked_sub(4).and_then(|i| name.get(i..).map(|ext| (i, ext))) {
            Some((i, ext)) if ext.eq_ignore_ascii_case(".exe") => name.get(..i).unwrap_or(""),
            _ => return false,
        }
    } else {
        name
    };
    stem.len() > PROGRAM_PREFIX.len() && stem.starts_with(PROGRAM_PREFIX) && !stem.contains('.')
}

/// The helper programs in `paths`: files named `effectcraft-helper-*` in each folder and its
/// direct subfolders, and paths that are themselves such files (any name is accepted for an
/// explicit file). Sorted, without duplicates.
pub fn find_helpers(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn named(p: &Path) -> bool {
        p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(is_helper_name)
    }
    let mut out = vec![];
    for p in paths {
        if p.is_file() {
            out.push(p.clone());
            continue;
        }
        let Ok(rd) = std::fs::read_dir(p) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if named(&path) {
                out.push(path);
            } else if path.is_dir()
                && let Ok(sub) = std::fs::read_dir(&path)
            {
                out.extend(sub.flatten().map(|e| e.path()).filter(|p| named(p)));
            }
        }
    }
    // The video helper is started by hardware video only (`video::find_video_helper`), never as an
    // effect helper, even when a folder or an explicit path names it.
    out.retain(|p| !video::is_video_program(p));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_programs_are_recognised_by_name() {
        if cfg!(windows) {
            assert!(is_helper_name("effectcraft-helper-ofx.exe"));
            assert!(!is_helper_name("effectcraft-helper-ofx"));
        } else {
            assert!(is_helper_name("effectcraft-helper-ofx"));
            assert!(!is_helper_name("effectcraft-helper-ofx.pdb"));
        }
        assert!(!is_helper_name("effectcraft-helper-"));
        assert!(!is_helper_name("effectcraft"));
    }

    #[test]
    fn missing_folders_find_nothing() {
        assert!(find_helpers(&[PathBuf::from("/no/such/folder")]).is_empty());
    }
}
