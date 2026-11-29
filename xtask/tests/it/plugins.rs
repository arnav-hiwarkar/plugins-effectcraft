use std::path::{Path, PathBuf};
use std::process::Command;

use craft_plugin_host::Bundle;
use craft_plugin_host::testing::TestPlugin;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[test]
fn the_app_refuses_the_fixtures_bad_effect_id_and_reports_its_failing_render() {
    let fixture = root().join("xtask/tests/check-fixture");
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("check-fixture");
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--release", "--quiet", "--target", "wasm32-unknown-unknown", "--manifest-path"]);
    cargo.arg(fixture.join("Cargo.toml")).arg("--target-dir").arg(&target);
    assert!(cargo.status().expect("cargo runs").success(), "the fixture builds");
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture.join("plugin.json"), dir.path().join("plugin.json")).unwrap();
    std::fs::copy(target.join("wasm32-unknown-unknown/release/check_fixture.wasm"), dir.path().join("plugin.wasm")).unwrap();

    let bundle = Bundle::open(dir.path()).unwrap();
    let plugin = TestPlugin::load(&bundle).unwrap();
    let refused = craft_plugin_host::validate(&bundle.manifest, plugin.plugin().contributions()).unwrap_err().to_string();
    assert!(refused.contains("effect id `Bad` may only use lower case letters"), "{refused}");
    let failed = plugin.render("broken").run().unwrap_err();
    assert!(failed.contains("the lookup table is empty"), "{failed}");
    plugin.render("gain").run().expect("a parameter named in a comment is not a fault");
}

fn named_rust_blocks(markdown: &str) -> Vec<(&str, &str)> {
    markdown
        .split("```rust ")
        .skip(1)
        .filter_map(|rest| {
            let (name, body) = rest.split_once('\n')?;
            Some((name.trim(), body.split("\n```").next()?))
        })
        .collect()
}

fn region(text: &str, item: Option<&str>) -> Option<String> {
    let Some(item) = item else { return Some(text.trim_end().to_string()) };
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|line| line.contains(&format!("fn {item}(")))?;
    let indent = &lines[at][..lines[at].len() - lines[at].trim_start().len()];
    let start = (0..at).rev().take_while(|&n| lines[n].starts_with(&format!("{indent}#["))).last().unwrap_or(at);
    let end = (at..lines.len()).find(|&n| lines[n] == format!("{indent}}}"))?;
    Some(lines[start..=end].join("\n"))
}

#[test]
fn every_rust_block_of_the_cookbook_is_the_named_region_of_a_cookbook_file() {
    let root = root();
    let cookbook = std::fs::read_to_string(root.join("docs/plugin-cookbook.md")).unwrap();
    let blocks = named_rust_blocks(&cookbook);
    assert!(blocks.len() >= 15, "the cookbook has {} named rust blocks", blocks.len());
    for (name, block) in blocks {
        let (path, item) = name.split_once('#').map_or((name, None), |(path, item)| (path, Some(item)));
        assert!(path.starts_with("plugins/cookbook/"), "a rust block names `{name}`, which is not a cookbook file");
        let source = std::fs::read_to_string(root.join(path)).ok().and_then(|text| region(&text, item));
        assert_eq!(Some(block.to_string()), source, "the block named `{name}` differs from its source");
    }
}
