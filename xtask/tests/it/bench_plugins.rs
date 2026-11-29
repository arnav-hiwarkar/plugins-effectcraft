//! `xtask bench app|projects|start|retro` refuse what they cannot measure, before they build, empty or run anything.

use std::path::Path;
use std::process::Command;

fn refusal(task: &str, args: &[&str]) -> String {
    let binary = std::env::var_os("NEXTEST_BIN_EXE_xtask").unwrap_or_else(|| env!("CARGO_BIN_EXE_xtask").into());
    let output = Command::new(binary).args(["bench", task]).args(args).output().unwrap();
    assert!(!output.status.success(), "bench {task} {args:?} went ahead");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new() -> Scratch {
        Scratch(tempfile::tempdir().unwrap())
    }

    fn path(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().to_string()
    }

    fn file(&self, name: &str) -> String {
        let path = self.path(name);
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    }

    fn bundle(&self, name: &str) -> String {
        self.file(&format!("{name}/plugin.json"));
        self.path(name)
    }
}

#[test]
fn bench_app_parses_its_arguments_and_refuses_a_missing_app_or_plugin() {
    let t = Scratch::new();
    let (cli, plugin, gone, out) = (t.file("effectcraft-cli"), t.bundle("glow"), t.path("gone"), t.path("out"));
    let rest = ["--skip-build", "--release", "--n", "3", "--out", &out, "--craft-ext", "craft-ext"];
    let without_app = refusal("app", &[&rest[..], &["--cli", &gone, "--plugin", &plugin]].concat());
    assert!(without_app.contains(&format!("{gone}: no effectcraft-cli there")), "{without_app}");
    let without_plugin = refusal("app", &[&rest[..], &["--cli", &cli, "--plugin", &gone]].concat());
    assert!(without_plugin.contains(&format!("{gone}: no plug-in there")), "{without_plugin}");
    assert!(!Path::new(&out).exists());
    assert!(refusal("app", &["--n", "0"]).contains("--n: a number of at least 1"));
    assert!(refusal("app", &["--rounds", "2"]).contains("unknown option `--rounds`"));

    let theirs = t.bundle("theirs");
    let kept = refusal("app", &["--skip-build", "--cli", &cli, "--plugin", &plugin, "--out", &theirs]);
    assert!(kept.contains("is not empty and no bench made it"), "{kept}");
    assert!(Path::new(&theirs).join("plugin.json").is_file());
}

#[test]
fn bench_projects_parses_its_arguments_and_refuses_a_missing_app_or_plugin() {
    let t = Scratch::new();
    let (cli, gone, out) = (t.file("effectcraft-cli"), t.path("gone"), t.path("out"));
    let dist = t.path("dist");
    t.bundle("dist/org.craftkit.lumen-glow");
    t.bundle("dist/org.craftkit.retro");
    let rest = ["--skip-build", "--n", "2", "--out", &out, "--dist", &dist];
    let without_app = refusal("projects", &[&rest[..], &["--cli", &gone]].concat());
    assert!(without_app.contains(&format!("{gone}: no effectcraft-cli there")), "{without_app}");
    let without_plugin = refusal("projects", &[&rest[..], &["--cli", &cli]].concat());
    assert!(without_plugin.contains("org.craftkit.halo: no plug-in there"), "{without_plugin}");
    assert!(!Path::new(&out).exists());
    assert!(refusal("projects", &["--cli", &cli, "--cli", &cli]).contains("--cli goes once here"));
    assert!(refusal("projects", &["--n"]).contains("--n needs a value"));
}

#[test]
fn bench_start_parses_its_arguments_and_refuses_a_missing_app_or_plugin() {
    let t = Scratch::new();
    let (cli, gone, out) = (t.file("effectcraft-cli"), t.path("gone"), t.path("out"));
    let rest = ["--rounds", "2", "--count", "0", "--count", "5", "--out", &out];
    let without_app = refusal("start", &[&rest[..], &["--cli", &cli, "--cli", &gone]].concat());
    assert!(without_app.contains(&format!("{gone}: no effectcraft-cli there")), "{without_app}");
    let without_plugin = refusal("start", &[&rest[..], &["--cli", &cli, "--plugin", &gone]].concat());
    assert!(without_plugin.contains(&format!("{gone}: no plug-in there")), "{without_plugin}");
    assert!(!Path::new(&out).exists());
    assert!(refusal("start", &["--count", "many"]).contains("--count: a number of at least 0"));
    assert!(refusal("start", &["--jobs", "2"]).contains("unknown option `--jobs`"));
}

#[test]
fn bench_retro_parses_its_arguments_and_refuses_a_missing_plugin_or_tool() {
    let t = Scratch::new();
    let (gone, out) = (t.path("gone"), t.path("out"));
    let rest = ["--rounds", "3", "--jobs", "2", "--out", &out];
    let without_plugin = refusal("retro", &[&rest[..], &["--plugin", &gone]].concat());
    assert!(without_plugin.contains(&format!("{gone}: no plug-in there")), "{without_plugin}");
    let bare = t.bundle("bare");
    assert!(refusal("retro", &[&rest[..], &["--plugin", &bare]].concat()).contains("no plug-in check crate there"));
    let checked = t.bundle("checked");
    t.file("checked/check/Cargo.toml");
    let without_tool = refusal("retro", &[&rest[..], &["--plugin", &checked, "--craft-ext", &gone]].concat());
    assert!(without_tool.contains(&format!("{gone}: no craft-ext there")), "{without_tool}");
    assert!(!Path::new(&out).exists());
    assert!(refusal("retro", &["--cli", &gone]).contains("unknown option `--cli`"));
}
