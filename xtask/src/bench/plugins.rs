//! `cargo xtask bench app|projects|start|retro`: timings of the app with the repository's plug-ins, built with the kit's
//! `craft-ext`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use craft_ext_store::{App, Registry};
use serde_json::{Value, json};

use super::{Metrics, TimeTool, loadavg, parse_bsd, parse_gnu};

const MARKER: &str = ".xtask-bench";
const APPLIED: [&str; 3] = ["org.craftkit.lumen-glow", "org.craftkit.retro", "org.craftkit.halo"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Task {
    App,
    Projects,
    Start,
    Retro,
}

impl Task {
    pub(super) fn named(name: &str) -> Option<Task> {
        match name {
            "app" => Some(Task::App),
            "projects" => Some(Task::Projects),
            "start" => Some(Task::Start),
            "retro" => Some(Task::Retro),
            _ => None,
        }
    }

    fn help(self) -> &'static str {
        match self {
            Task::App => {
                "usage: cargo xtask bench app [--out DIR] [--n 7] [--release] [--skip-build] [--cli PATH] [--plugin BUNDLE] [--craft-ext PATH]

Renders a 1920x1080 solid with no effect, built-in effects and Lumen Glow on the CPU, the GPU and from the cache,
and prints the median of N renders of each. Builds Lumen Glow into plugins/dist and effectcraft-cli first."
            }
            Task::Projects => {
                "usage: cargo xtask bench projects [--out DIR] [--n 30] [--release] [--skip-build] [--cli PATH] [--dist DIR] [--craft-ext PATH]

Renders three projects that use Lumen Glow, Retro and Halo and prints the wall time, peak memory and per-effect times
of each. Builds the three plug-ins into plugins/dist and effectcraft-cli first."
            }
            Task::Start => {
                "usage: cargo xtask bench start [--out DIR] [--rounds 6] [--count N]... [--cli PATH]... [--plugin BUNDLE] [--craft-ext PATH]

Times `effectcraft-cli info` with 0, 20 and 100 approved copies of a plug-in, sandboxed and native, with the compiled
plug-in cache removed (cold) and kept (warm). Without --plugin it makes one with `craft-ext new` and `pack --native`.
The default app is target/release/effectcraft-cli, built beforehand. Needs /usr/bin/time."
            }
            Task::Retro => {
                "usage: cargo xtask bench retro [--out DIR] [--rounds 10] [--jobs 4] [--plugin DIR] [--craft-ext PATH]

Renders Retro's two effects at 1920x1080 on a test card, sandboxed, native and on the GPU, and prints the best of each."
            }
        }
    }

    fn takes(self, flag: &str) -> bool {
        let own: &[&str] = match self {
            Task::App => &["--n", "--release", "--skip-build", "--cli", "--plugin"],
            Task::Projects => &["--n", "--release", "--skip-build", "--cli", "--dist"],
            Task::Start => &["--rounds", "--count", "--cli", "--plugin"],
            Task::Retro => &["--rounds", "--jobs", "--plugin"],
        };
        ["--out", "--craft-ext"].contains(&flag) || own.contains(&flag)
    }
}

#[derive(Debug, Default)]
struct Opts {
    out: Option<PathBuf>,
    clis: Vec<PathBuf>,
    craft_ext: Option<PathBuf>,
    plugin: Option<PathBuf>,
    dist: Option<PathBuf>,
    n: Option<u32>,
    rounds: Option<u32>,
    counts: Vec<u32>,
    jobs: Option<u32>,
    release: bool,
    skip_build: bool,
}

fn number(flag: &str, text: &str, least: u32) -> Result<u32, String> {
    text.parse().ok().filter(|n| *n >= least).ok_or_else(|| format!("{flag}: a number of at least {least} expected, not `{text}`"))
}

fn parse(task: Task, args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if !task.takes(flag) {
            return Err(format!("unknown option `{flag}`\n\n{}", task.help()));
        }
        match flag.as_str() {
            "--release" => o.release = true,
            "--skip-build" => o.skip_build = true,
            _ => {
                let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
                set(&mut o, flag, value)?;
            }
        }
    }
    if task != Task::Start && o.clis.len() > 1 {
        return Err("--cli goes once here".into());
    }
    Ok(o)
}

fn set(o: &mut Opts, flag: &str, value: &str) -> Result<(), String> {
    let path = || std::path::absolute(value).map_err(|e| format!("{flag} {value}: {e}"));
    match flag {
        "--out" => o.out = Some(path()?),
        "--cli" => o.clis.push(path()?),
        "--plugin" => o.plugin = Some(path()?),
        "--dist" => o.dist = Some(path()?),
        "--craft-ext" => o.craft_ext = Some(if Path::new(value).components().count() > 1 { path()? } else { value.into() }),
        "--n" => o.n = Some(number(flag, value, 1)?),
        "--rounds" => o.rounds = Some(number(flag, value, 1)?),
        "--jobs" => o.jobs = Some(number(flag, value, 1)?),
        "--count" => o.counts.push(number(flag, value, 0)?),
        _ => return Err(format!("unknown option `{flag}`")),
    }
    Ok(())
}

pub(super) fn run(root: &Path, task: Task, args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| matches!(a.as_str(), "-h" | "--help" | "help")) {
        println!("{}", task.help());
        return Ok(());
    }
    let o = parse(task, args)?;
    match task {
        Task::App => app(root, &o),
        Task::Projects => projects(root, &o),
        Task::Start => start(root, &o),
        Task::Retro => retro(root, &o),
    }
}

fn need_program(path: &Path, what: &str) -> Result<(), String> {
    if path.is_file() { Ok(()) } else { Err(format!("{}: no {what} there", path.display())) }
}

fn need_bundle(dir: &Path) -> Result<(), String> {
    if dir.join("plugin.json").is_file() { Ok(()) } else { Err(format!("{}: no plug-in there (no plugin.json)", dir.display())) }
}

/// `craft-ext`, from `--craft-ext` or the search path; a path given with folders must exist.
fn craft_ext(o: &Opts) -> Result<PathBuf, String> {
    let tool = o.craft_ext.clone().unwrap_or_else(|| "craft-ext".into());
    if tool.components().count() > 1 {
        need_program(&tool, "craft-ext")?;
    }
    Ok(tool)
}

/// Empties `dir` for this run. A folder with files that no bench put there is left alone.
fn fresh(dir: &Path) -> Result<(), String> {
    let at = |e: std::io::Error| format!("{}: {e}", dir.display());
    if dir.exists() {
        if std::fs::read_dir(dir).map_err(at)?.next().is_some() && !dir.join(MARKER).is_file() {
            return Err(format!("{} is not empty and no bench made it; empty it or pick another --out", dir.display()));
        }
        std::fs::remove_dir_all(dir).map_err(at)?;
    }
    std::fs::create_dir_all(dir).map_err(at)?;
    std::fs::write(dir.join(MARKER), "").map_err(at)
}

fn output(command: &mut Command) -> Result<Output, String> {
    let done = command.output().map_err(|e| format!("{:?}: {e}", command.get_program()))?;
    if done.status.success() {
        return Ok(done);
    }
    let said = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    Err(format!("{command:?} failed ({}):\n{said}", done.status))
}

fn combined(done: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr))
}

/// The app under test: `--cli`, or the build of this checkout, made unless `--skip-build`.
struct Cli {
    path: PathBuf,
    build: bool,
}

fn cli(root: &Path, o: &Opts) -> Cli {
    let profile = if o.release { "release" } else { "debug" };
    let built = || root.join(crate::target_dir()).join(profile).join(format!("effectcraft-cli{}", std::env::consts::EXE_SUFFIX));
    match o.clis.first() {
        Some(given) => Cli { path: given.clone(), build: false },
        None => Cli { path: built(), build: !o.skip_build },
    }
}

/// Builds what `--skip-build` or a given path does not rule out, after checking what is not going to be built.
fn prepare(root: &Path, o: &Opts, app: &Cli, bundles: &[(PathBuf, Option<&'static str>)], jobs: &[&str]) -> Result<(), String> {
    let built = |source: Option<&'static str>| source.filter(|_| !o.skip_build);
    if !app.build {
        need_program(&app.path, "effectcraft-cli")?;
    }
    for (dir, source) in bundles {
        if built(*source).is_none() {
            need_bundle(dir)?;
        }
    }
    for (dir, source) in bundles {
        let (Some(name), Some(out)) = (built(*source), dir.parent()) else { continue };
        let tool = craft_ext(o)?;
        let plugin = root.join("plugins").join(name);
        crate::run(Command::new(&tool).arg("build").arg(&plugin))?;
        crate::run(Command::new(&tool).arg("pack").arg(&plugin).arg("--out").arg(out))?;
        need_bundle(dir)?;
    }
    if app.build {
        let mut cargo = Command::new(env!("CARGO"));
        cargo.current_dir(root).args(["build", "--quiet", "--package", "effectcraft-cli"]).args(jobs);
        if o.release {
            cargo.arg("--release");
        }
        crate::run(&mut cargo)?;
        need_program(&app.path, "effectcraft-cli")?;
    }
    Ok(())
}

/// One run of the app against the bench's own settings folder and plug-ins.
struct Bench {
    cli: PathBuf,
    out: PathBuf,
    env: Vec<(&'static str, std::ffi::OsString)>,
}

impl Bench {
    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.envs(self.env.iter().map(|(name, value)| (*name, value))).env_remove("CRAFT_EXT_DIR");
        command
    }

    fn project_path(&self, name: &str) -> PathBuf {
        self.out.join(format!("{name}.ecproj"))
    }

    /// Makes the project `name`: a comp, then each command with its parameters.
    fn project(&self, name: &str, size: [u32; 2], duration: u32, steps: &[(&str, Value)]) -> Result<(), String> {
        let comp = json!({"name": "Bench", "width": size[0], "height": size[1], "frameRate": 30, "duration": duration});
        let mut command = self.command(&self.cli);
        command.args(["run", "comp.new"]).arg(comp.to_string());
        for (id, params) in steps {
            command.arg(id).arg(params.to_string());
        }
        command.args(["--empty", "--save-as"]).arg(self.project_path(name)).stdout(Stdio::null());
        output(&mut command).map(drop)
    }

    fn render(&self, name: &str, args: &[&str]) -> Result<String, String> {
        let mut command = self.command(&self.cli);
        command.args(["bench", "--project"]).arg(self.project_path(name)).args(args);
        Ok(combined(&output(&mut command)?))
    }
}

fn solid(name: &str, color: &str) -> (&'static str, Value) {
    ("layer.newSolid", json!({"name": name, "color": color}))
}

fn apply(effect: &str) -> (&'static str, Value) {
    ("effect.apply", json!({"effect": effect}))
}

fn app_projects(bench: &Bench) -> Result<(), String> {
    let base = || solid("S", "#8a6a40");
    let blur = || ("prop.set", json!({"path": "effects/#1/blurriness", "value": 20}));
    let stack = ["ec.color.levels", "ec.color.curves", "ec.color.huesaturation", "ec.stylize.glow"];
    let mut five = vec![base(), apply("ec.blur.gaussian"), blur()];
    five.extend(stack.iter().map(|id| apply(id)));
    let ten: Vec<(&str, Value)> = (0..10)
        .flat_map(|i| {
            let opacity = ("prop.set", json!({"path": "transform/opacity", "value": 50}));
            [solid(&format!("S{i}"), &format!("#8a6a4{i}")), apply("ec.color.huesaturation"), opacity]
        })
        .collect();
    let projects = [
        ("solid", vec![base()]),
        ("blur", vec![base(), apply("ec.blur.gaussian"), blur()]),
        ("stack5", five),
        ("lumen", vec![base(), apply("org.craftkit.lumen-glow.glow")]),
        ("ten", ten),
    ];
    projects.iter().try_for_each(|(name, steps)| bench.project(name, [1920, 1080], 4, steps))
}

/// The number before ` ms` after the last `label` of the first line that has it.
fn milliseconds<'a>(log: &'a str, starts: &str, label: &str) -> &'a str {
    let found = log.lines().filter(|line| line.starts_with(starts)).find_map(|line| line.rsplit_once(label)?.1.split_once(" ms"));
    found.map_or("", |(number, _)| number)
}

fn median(log: &str) -> &str {
    milliseconds(log, "bench (no cache)", "median ")
}

/// The GPU's cold time in the `Bench Full` line of `bench --gpu`.
fn gpu_cold(log: &str) -> &str {
    let line = log.lines().map(|line| line.split_whitespace().collect::<Vec<_>>()).find(|words| words.starts_with(&["Bench", "Full"]));
    line.and_then(|words| words.get(4).copied()).unwrap_or("")
}

fn row(case: &str, ms: &str) {
    println!("{case:<34} {ms:>10}");
}

fn app(root: &Path, o: &Opts) -> Result<(), String> {
    let app = cli(root, o);
    let dist = root.join("plugins/dist").join("org.craftkit.lumen-glow");
    let plugin = o.plugin.clone().map_or((dist, Some("lumen-glow")), |given| (given, None));
    prepare(root, o, &app, std::slice::from_ref(&plugin), &[])?;
    let out = o.out.clone().unwrap_or_else(|| root.join(crate::target_dir()).join("bench-app"));
    fresh(&out)?;
    let env = vec![("EFFECTCRAFT_CONFIG_DIR", out.join("config").into_os_string()), ("EFFECTCRAFT_PLUGIN_PATH", plugin.0.into_os_string())];
    app_rows(&Bench { cli: app.path, out, env }, &o.n.unwrap_or(7).to_string())
}

fn app_rows(bench: &Bench, n: &str) -> Result<(), String> {
    app_projects(bench)?;
    let cpu = |name: &str, more: &[&str]| bench.render(name, &[&["--time", "1", "--n", n], more].concat());
    let keep = |file: &str, log: &str| std::fs::write(bench.out.join(file), log).map_err(|e| format!("{file}: {e}"));
    row(&format!("case (1920x1080, median of {n})"), "ms");
    row("a solid, no effect", median(&cpu("solid", &[])?));
    row("b solid + gaussian blur 20", median(&cpu("blur", &[])?));
    row("c solid + 5 built-in effects", median(&cpu("stack5", &[])?));
    let lumen = cpu("lumen", &["--cached"])?;
    keep("lumen.txt", &lumen)?;
    row("d lumen-glow CPU", median(&lumen));
    let gpu = bench.render("lumen", &["--comp", "Bench", "--time", "1", "--n", n, "--gpu"])?;
    keep("lumen-gpu.txt", &gpu)?;
    row("e lumen-glow GPU (cold)", gpu_cold(&gpu));
    let ten = cpu("ten", &["--cached"])?;
    keep("ten.txt", &ten)?;
    row("f 10 layers, one effect each", median(&ten));
    row("g lumen-glow, same frame cached", milliseconds(&lumen, "", "same frame median "));
    row("h lumen-glow, next frame cached", milliseconds(&lumen, "", "next frame median "));
    row("i 10 layers, next frame cached", milliseconds(&ten, "", "next frame median "));
    Ok(())
}

fn timer() -> Result<(TimeTool, &'static str), String> {
    match TimeTool::detect() {
        TimeTool::Bsd => Ok((TimeTool::Bsd, "-l")),
        TimeTool::Gnu => Ok((TimeTool::Gnu, "-v")),
        TimeTool::None => Err("this timing needs /usr/bin/time on macOS or Linux".into()),
    }
}

/// Runs the app under `/usr/bin/time` and answers what it printed with what was measured.
fn timed(bench: &Bench, args: &[&OsStr]) -> Result<(String, Metrics), String> {
    let (tool, flag) = timer()?;
    let mut command = bench.command("/usr/bin/time");
    command.arg(flag).arg(&bench.cli).args(args);
    let done = output(&mut command)?;
    let said = String::from_utf8_lossy(&done.stderr);
    let measured = if tool == TimeTool::Bsd { parse_bsd(&said) } else { parse_gnu(&said) };
    Ok((combined(&done), measured.ok_or_else(|| format!("/usr/bin/time printed no measurement:\n{said}"))?))
}

/// The wall times of the whole run and the lines of each effect.
fn project_report(name: &str, log: &str, peak: Option<u64>) -> String {
    let wall = log.lines().find_map(|line| {
        let from = line.get(line.find("wall min")?..)?;
        from.rfind("ms; CPU").and_then(|end| from.get(..end + 2))
    });
    let peak = peak.map_or(String::new(), |bytes| (bytes >> 20).to_string());
    let mut report = format!("{name:<18} {} | peak {peak} MB", wall.unwrap_or(""));
    for line in log.lines().filter(|line| line.contains(" fx ")) {
        report.push_str("\n    ");
        report.push_str(line);
    }
    report
}

fn projects(root: &Path, o: &Opts) -> Result<(), String> {
    let app = cli(root, o);
    let dist = o.dist.clone().unwrap_or_else(|| root.join("plugins/dist"));
    let bundles = APPLIED.map(|id| (dist.join(id), o.dist.is_none().then(|| id.trim_start_matches("org.craftkit."))));
    prepare(root, o, &app, &bundles, &["-j", "4"])?;
    let out = o.out.clone().unwrap_or_else(|| root.join(crate::target_dir()).join("bench-projects"));
    fresh(&out)?;
    let path = std::env::join_paths(bundles.iter().map(|(dir, _)| dir)).map_err(|e| e.to_string())?;
    let env =
        vec![("EFFECTCRAFT_CONFIG_DIR", out.join("config").into_os_string()), ("TMPDIR", out.clone().into_os_string()), ("EFFECTCRAFT_PLUGIN_PATH", path)];
    project_rows(&Bench { cli: app.path, out, env }, &o.n.unwrap_or(30).to_string())
}

fn project_rows(bench: &Bench, n: &str) -> Result<(), String> {
    let layer = |i: u32| solid(&format!("S{i}"), &format!("#8a6a4{i}"));
    bench.project("glow-levels", [1920, 1080], 10, &[layer(0), apply("org.craftkit.lumen-glow.glow"), apply("ec.color.levels")])?;
    let mut neon: Vec<(&str, Value)> = (1..=6).map(layer).collect();
    neon.push(apply("org.craftkit.retro.neon"));
    bench.project("neon-stack", [1920, 1080], 10, &neon)?;
    bench.project("halo-4k-region", [3840, 2160], 10, &[layer(7), apply("org.craftkit.halo.flare")])?;
    let region: &[&str] = &["--roi", "1280,720,1280,720"];
    for (name, more) in [("glow-levels", &[][..]), ("neon-stack", &[]), ("halo-4k-region", region)] {
        let project = bench.project_path(name);
        let mut args: Vec<&OsStr> = vec!["bench".as_ref(), "--project".as_ref(), project.as_os_str(), "--n".as_ref(), n.as_ref()];
        args.extend(more.iter().map(OsStr::new));
        let (log, measured) = timed(bench, &args)?;
        std::fs::write(bench.out.join(format!("{name}.log")), &log).map_err(|e| format!("{name}.log: {e}"))?;
        println!("{}", project_report(name, &log, measured.max_rss));
    }
    Ok(())
}

fn leb(mut n: usize, into: &mut Vec<u8>) {
    loop {
        let low = (n & 0x7f) as u8;
        n >>= 7;
        into.push(if n == 0 { low } else { low | 0x80 });
        if n == 0 {
            return;
        }
    }
}

/// `wasm` with a custom section holding `mark`, so each copy compiles and is cached on its own.
fn marked(mut wasm: Vec<u8>, mark: &str) -> Vec<u8> {
    let name = "unique";
    let mut payload = Vec::new();
    leb(name.len(), &mut payload);
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(mark.as_bytes());
    wasm.push(0);
    leb(payload.len(), &mut wasm);
    wasm.extend(payload);
    wasm
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Copy `i` of the plug-in at `template` in `dir`, with an id and a module of its own.
fn numbered(template: &Path, dir: &Path, i: u32) -> Result<(), String> {
    let at = |e: std::io::Error| format!("{}: {e}", dir.display());
    copy_folder(template, dir).map_err(at)?;
    let manifest = std::fs::read(template.join("plugin.json")).map_err(at)?;
    let mut manifest: Value = serde_json::from_slice(&manifest).map_err(|e| format!("{}/plugin.json: {e}", template.display()))?;
    let module = manifest["entry"]["wasm"].as_str().ok_or_else(|| format!("{}: the plug-in has no wasm build", template.display()))?.to_string();
    let fields = manifest.as_object_mut().ok_or_else(|| format!("{}/plugin.json is not an object", template.display()))?;
    fields.insert("id".into(), json!(format!("com.bench.p{i:03}")));
    fields.insert("name".into(), json!(format!("Bench {i:03}")));
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).map_err(at)?;
    let wasm = std::fs::read(dir.join(&module)).map_err(at)?;
    std::fs::write(dir.join(module), marked(wasm, &format!("{i:08}"))).map_err(at)
}

/// A settings folder whose own plug-in suite holds `count` approved copies; answers its compiled plug-in cache.
fn settings_with(template: &Path, config: &Path, count: u32, native: bool) -> Result<PathBuf, String> {
    fresh(config)?;
    let app = App::new("effectcraft", "EffectCraft", env!("CARGO_PKG_VERSION"));
    let mut registry = Registry::for_app(&config.join("Extensions"), &app);
    for i in 0..count {
        let source = config.join("source").join(format!("p{i:03}"));
        numbered(template, &source, i)?;
        let installed = registry.install(&source).map_err(|e| e.to_string())?;
        let digest = installed.digest().map_err(|e| e.to_string())?;
        registry.approve_choosing(&installed, &digest, native).map_err(|e| e.to_string())?;
        std::fs::remove_dir_all(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    }
    let data = registry.data_dir("com.bench.p000");
    Ok(data.parent().unwrap_or(&data).join(".compiled"))
}

fn made_plugin(o: &Opts, out: &Path) -> Result<PathBuf, String> {
    let dist = out.join("dist").join("com.example.bench-plugin");
    if dist.join("plugin.json").is_file() {
        return Ok(dist);
    }
    let tool = craft_ext(o)?;
    let source = out.join("bench-plugin");
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    crate::run(Command::new(&tool).current_dir(out).args(["new", "bench-plugin"]).stdout(Stdio::null()))?;
    crate::run(Command::new(&tool).arg("pack").arg(&source).arg("--native").arg("--out").arg(out.join("dist")).stdout(Stdio::null()))?;
    std::fs::remove_dir_all(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    need_bundle(&dist)?;
    Ok(dist)
}

fn start(root: &Path, o: &Opts) -> Result<(), String> {
    let clis = if o.clis.is_empty() { vec![cli(root, &Opts { release: true, skip_build: true, ..Opts::default() }).path] } else { o.clis.clone() };
    clis.iter().try_for_each(|cli| need_program(cli, "effectcraft-cli"))?;
    if let Some(given) = &o.plugin {
        need_bundle(given)?;
    }
    timer()?;
    let out = o.out.clone().unwrap_or_else(|| std::env::temp_dir().join("bench-start"));
    let plugin = match &o.plugin {
        Some(given) => given.clone(),
        None => made_plugin(o, &out)?,
    };
    let counts = if o.counts.is_empty() { vec![0, 20, 100] } else { o.counts.clone() };
    let mut settings = Vec::new();
    for mode in ["wasm", "native"] {
        for &count in &counts {
            let config = out.join(format!("{mode}-{count}"));
            let compiled = settings_with(&plugin, &config, count, mode == "native")?;
            settings.push((format!("{mode}-{count}"), config, compiled));
        }
    }
    start_rows(&clis, &out, &settings, o.rounds.unwrap_or(6))
}

fn start_rows(clis: &[PathBuf], out: &Path, settings: &[(String, PathBuf, PathBuf)], rounds: u32) -> Result<(), String> {
    println!("round load cli config phase real_s user_s max_rss_bytes instructions");
    let shown = |value: Option<String>| value.unwrap_or_else(|| "-".into());
    for round in 1..=rounds {
        let load = shown(loadavg().map(|[one, ..]| format!("{one:.2}")));
        for cli in clis {
            let name = cli.file_name().unwrap_or_default().to_string_lossy();
            for (label, config, compiled) in settings {
                let bench = Bench { cli: cli.clone(), out: out.to_path_buf(), env: vec![("EFFECTCRAFT_CONFIG_DIR", config.into())] };
                for phase in ["cold", "warm"] {
                    if phase == "cold" && compiled.exists() {
                        std::fs::remove_dir_all(compiled).map_err(|e| format!("{}: {e}", compiled.display()))?;
                    }
                    let (_, m) = timed(&bench, &["info".as_ref(), "--empty".as_ref(), "--json".as_ref()])?;
                    let user = shown(m.user_s.map(|s| format!("{s:.2}")));
                    let (rss, instructions) = (shown(m.max_rss.map(|n| n.to_string())), shown(m.instructions.map(|n| n.to_string())));
                    println!("{round} {load} {name} {label} {phase} {:.2} {user} {rss} {instructions}", m.wall_s);
                }
            }
        }
    }
    Ok(())
}

fn retro(root: &Path, o: &Opts) -> Result<(), String> {
    let plugin = o.plugin.clone().unwrap_or_else(|| root.join("plugins/retro"));
    need_bundle(&plugin)?;
    let check = plugin.join("check/Cargo.toml");
    if !check.is_file() {
        return Err(format!("{}: no plug-in check crate there", check.display()));
    }
    let tool = craft_ext(o)?;
    let out = o.out.clone().unwrap_or_else(|| plugin.join("target/bench"));
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let (rounds, jobs) = (o.rounds.unwrap_or(10).to_string(), o.jobs.unwrap_or(4).to_string());
    let example = |name: &str| {
        let mut cargo = Command::new(env!("CARGO"));
        cargo.env("CARGO_TARGET_DIR", root.join("target")).args(["run", "-j", &jobs, "--release", "--quiet", "--manifest-path"]);
        cargo.arg(&check).args(["--example", name, "--"]);
        cargo
    };
    let card = out.join("card.png");
    crate::run(example("card").arg(&card).args(["1920", "1080"]))?;
    println!("1920x1080, minimum of {rounds} runs each; render times exclude the copy into the frame");
    for effect in ["crt", "neon"] {
        for (mode, label) in [("wasm", "cpu sandboxed"), ("native", "cpu native")] {
            let mut command = Command::new(&tool);
            command.env("CARGO_BUILD_JOBS", &jobs).arg("render").arg(&plugin).args(["--effect", effect, "--rounds", &rounds, "--time", "0.5"]);
            command.arg("--in").arg(&card).arg("--out").arg(out.join(format!("{effect}-{mode}.png")));
            if mode == "native" {
                command.arg("--native");
            }
            let said = String::from_utf8_lossy(&output(&mut command)?.stdout).into_owned();
            println!("{effect} {label}: {}", said.lines().last().unwrap_or(""));
        }
    }
    crate::run(example("gpu").arg(&rounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CPU: &str = "bench (no cache): 3 frames, min 4.10 ms, median 4.52 ms, max 5.00 ms\n\
                       cache: same frame median 0.31 ms, next frame median 2.75 ms\n";

    #[test]
    fn the_figures_are_read_out_of_the_app_s_bench_output() {
        assert_eq!(median(CPU), "4.52");
        assert_eq!(milliseconds(CPU, "", "same frame median "), "0.31");
        assert_eq!(milliseconds(CPU, "", "next frame median "), "2.75");
        assert_eq!(gpu_cold("comp scale cpu gpu\nBench Full 12.0 3.0 7.5 1.2\nBench Half 1 2 3 4\n"), "7.5");
        assert_eq!((median("nothing"), gpu_cold("nothing")), ("", ""));
        let log = "frames 30: wall min 1.0 ms, median 2.0 ms; CPU 3.0 ms\n  layer 1 fx glow 0.5 ms\nother\n";
        let report = project_report("neon-stack", log, Some(3 << 20));
        assert_eq!(report, format!("{:<18} wall min 1.0 ms, median 2.0 ms | peak 3 MB\n      layer 1 fx glow 0.5 ms", "neon-stack"));
    }
}
