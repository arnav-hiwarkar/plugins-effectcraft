use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

pub(crate) fn folders(folders: &[PathBuf]) -> u64 {
    let mut stamp = 0u64;
    let mut pending = folders.to_vec();
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let path = entry.path();
            let mut hasher = DefaultHasher::new();
            (&path, meta.len(), meta.modified().ok()).hash(&mut hasher);
            stamp = stamp.wrapping_add(hasher.finish());
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    stamp
}

#[cfg(test)]
mod tests {
    use super::folders;

    #[test]
    fn a_data_file_past_the_256th_changes_the_stamp() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("frames");
        std::fs::create_dir(&nested).unwrap();
        let files: Vec<_> = (0..300).map(|n| if n % 2 == 0 { root.path() } else { nested.as_path() }.join(format!("{n}.bin"))).collect();
        files.iter().for_each(|file| std::fs::write(file, b"a").unwrap());
        let watched = [root.path().to_path_buf()];
        let mut seen = std::collections::BTreeSet::from([folders(&watched)]);
        assert_eq!(folders(&watched), folders(&watched));
        for file in &files {
            std::fs::write(file, b"longer").unwrap();
            assert!(seen.insert(folders(&watched)), "{} changed and the stamp did not", file.display());
        }
        std::fs::remove_file(&files[299]).unwrap();
        assert!(seen.insert(folders(&watched)), "a removed file left the stamp as it was");
    }
}
