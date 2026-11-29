use std::collections::BTreeSet;
use std::path::Path;

pub fn run(root: &Path) -> Result<(), String> {
    let plugins = root.join("plugins");
    let unreadable = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    let mut readmes = vec![plugins.join("README.md")];
    for entry in std::fs::read_dir(&plugins).map_err(|error| unreadable(&plugins, error))? {
        let readme = entry.map_err(|error| unreadable(&plugins, error))?.path().join("README.md");
        if readme.is_file() {
            readmes.push(readme);
        }
    }
    readmes.sort();
    let mut errors = Vec::new();
    for path in &readmes {
        let text = std::fs::read_to_string(path).map_err(|error| unreadable(path, error))?;
        let name = path.strip_prefix(root).unwrap_or(path).display();
        errors.extend(
            repeated_headings(&text)
                .into_iter()
                .map(|(line, heading)| format!("{name}:{line}: `## {heading}` repeats an earlier heading, so links reach only the first; rename one")),
        );
    }
    if errors.is_empty() {
        println!("plug-in READMEs: no `##` heading repeats in {} file(s)", readmes.len());
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn repeated_headings(text: &str) -> Vec<(usize, &str)> {
    let mut seen = BTreeSet::new();
    let mut fenced = false;
    let mut repeated = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if let Some(heading) = line.strip_prefix("## ").map(str::trim).filter(|_| !fenced)
            && !seen.insert(heading)
        {
            repeated.push((index + 1, heading));
        }
    }
    repeated
}

#[cfg(test)]
mod tests {
    use super::run;

    const REPEATS: &str = "# Plugins\n\n## Ember\n\nWhat it does.\n\n```sh\n## Curves\n## Curves\n```\n\n## Curves\n\n### Ember\n\n## Ember\n\nHow it works.\n";

    #[test]
    fn a_plugin_readme_whose_heading_repeats_fails_and_names_it() {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        std::fs::create_dir_all(plugins.join("ember")).unwrap();
        std::fs::write(plugins.join("README.md"), "# Plugins\n\n## Ember\n").unwrap();
        assert_eq!(run(root.path()), Ok(()));

        std::fs::write(plugins.join("README.md"), REPEATS).unwrap();
        let error = run(root.path()).unwrap_err();
        assert!(error.starts_with("plugins/README.md:16: `## Ember` repeats"), "{error}");
        assert_eq!(error.lines().count(), 1, "a fenced line and a deeper heading are not repeats: {error}");

        std::fs::write(plugins.join("README.md"), "# Plugins\n\n## Ember\n").unwrap();
        std::fs::write(plugins.join("ember/README.md"), REPEATS).unwrap();
        assert!(run(root.path()).unwrap_err().starts_with("plugins/ember/README.md:16:"));
    }

    #[test]
    fn the_repository_readmes_pass() {
        assert_eq!(run(&crate::root()), Ok(()));
    }
}
