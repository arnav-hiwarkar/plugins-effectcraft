use std::collections::BTreeMap;

use super::*;

fn all_entries(nodes: &[MenuNode], path: &mut Vec<String>, out: &mut Vec<(Vec<String>, MenuEntry)>) {
    for n in nodes {
        match n {
            MenuNode::Item(e) => out.push((path.clone(), e.clone())),
            MenuNode::Separator | MenuNode::Dynamic { .. } => {}
            MenuNode::Submenu { label, children } => {
                path.push(label.clone());
                all_entries(children, path, out);
                path.pop();
            }
        }
    }
}

fn platform_entries(mac: bool) -> Vec<(Vec<String>, MenuEntry)> {
    let tree = parse(TREE, mac).unwrap();
    let mut out = vec![];
    all_entries(&tree, &mut vec![], &mut out);
    out
}

/// Guard the generated display tree, not command IDs, format tokens or dynamic user names.
#[test]
fn builtin_menu_labels_do_not_reintroduce_vendor_feature_names() {
    for mac in [true, false] {
        let entries = platform_entries(mac);
        for (path, entry) in &entries {
            for label in path.iter().chain(std::iter::once(&entry.label)) {
                let folded = label.to_lowercase();
                assert!(!folded.starts_with("cc "), "{label}");
                for mark in ["lumetri", "mercury", "mocha", "keylight"] {
                    assert!(!folded.contains(mark), "{label}");
                }
            }
        }
        let scopes = entries.iter().find(|(_, e)| e.command == "window.panel" && e.params["panel"] == "lumetriScopes").unwrap();
        assert_eq!(scopes.1.label, "Video Scopes");
    }
}

#[test]
fn top_level_order_matches_after_effects() {
    let mac: Vec<String> =
        parse(TREE, true).unwrap().iter().filter_map(|n| if let MenuNode::Submenu { label, .. } = n { Some(label.clone()) } else { None }).collect();
    assert_eq!(mac, ["EffectCraft", "File", "Edit", "Composition", "Layer", "Effect", "Animation", "View", "Window", "Help"]);
    let other: Vec<String> =
        parse(TREE, false).unwrap().iter().filter_map(|n| if let MenuNode::Submenu { label, .. } = n { Some(label.clone()) } else { None }).collect();
    assert_eq!(other, ["File", "Edit", "Composition", "Layer", "Effect", "Animation", "View", "Window", "Help"]);
    // The live bar is one of the two.
    assert!(top_level().len() == mac.len() || top_level().len() == other.len());
}

#[test]
fn every_menu_entry_resolves_to_a_registered_command() {
    for mac in [true, false] {
        for (path, e) in platform_entries(mac) {
            assert!(crate::commands::find(&e.command).is_some(), "{} ▸ {}: unknown command `{}`", path.join(" ▸ "), e.label, e.command);
            assert!(e.params.is_null() || e.params.is_object(), "{}: params must be an object", e.label);
        }
    }
}

#[test]
fn command_menu_paths_and_labels_agree_with_the_tree() {
    let entries = platform_entries(true);
    let mut by_cmd: BTreeMap<&str, Vec<&(Vec<String>, MenuEntry)>> = BTreeMap::new();
    for e in &entries {
        by_cmd.entry(e.1.command.as_str()).or_default().push(e);
    }
    for spec in crate::command_specs() {
        if spec.menu.is_empty() {
            continue;
        }
        let places = by_cmd.get(spec.id).unwrap_or_else(|| panic!("`{}` declares menu {:?} but is not in the menu tree", spec.id, spec.menu));
        assert!(
            places.iter().any(|(p, _)| p.iter().map(String::as_str).eq(spec.menu.iter().copied())),
            "`{}` declares menu {:?}; the tree has it at {:?}",
            spec.id,
            spec.menu,
            places.iter().map(|(p, _)| p.join(" ▸ ")).collect::<Vec<_>>()
        );
        for (p, e) in places {
            if e.params.is_null() && p.iter().map(String::as_str).eq(spec.menu.iter().copied()) {
                assert_eq!(e.label, spec.label, "label of `{}`", spec.id);
            }
        }
    }
}

#[test]
fn dialog_labels_use_ascii_ellipsis() {
    for (_, e) in platform_entries(true) {
        assert!(!e.label.contains('…'), "`{}` uses a Unicode ellipsis; AE's menus use \"...\"", e.label);
    }
}

#[test]
fn shortcuts_are_unambiguous() {
    // shortcut → (command, params) from command defaults and menu entries.
    let mut seen: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut add = |sc: &str, id: &str, params: String| {
        if sc == "Num*" {
            return;
        }
        if let Some(prev) = seen.get(sc) {
            assert_eq!(prev, &(id.to_string(), params.clone()), "shortcut {sc} is bound twice");
        } else {
            seen.insert(sc.to_string(), (id.to_string(), params));
        }
    };
    for (_, e) in platform_entries(true) {
        if let Some(sc) = &e.shortcut {
            add(sc, &e.command, e.params.to_string());
        }
    }
    for c in crate::command_specs() {
        // Defaults of commands whose menu entries bind params are carried by the entries.
        if let Some(sc) = c.shortcut
            && !platform_entries(true).iter().any(|(_, e)| e.command == c.id && !e.params.is_null())
        {
            add(sc, c.id, "null".into());
        }
    }
}

#[test]
fn menus_cover_after_effects_structure() {
    let entries = platform_entries(true);
    let count = |m: &str| entries.iter().filter(|(p, _)| p[0] == m).count();
    // Floors (AE 2026 minus Adobe-service, history and user-specific entries).
    assert!(count("File") >= 40, "File {}", count("File"));
    assert!(count("Edit") >= 54, "Edit {}", count("Edit"));
    assert!(count("Composition") >= 19, "Composition {}", count("Composition"));
    assert!(count("Layer") >= 197, "Layer {}", count("Layer"));
    assert!(count("Animation") >= 53, "Animation {}", count("Animation"));
    assert!(count("View") >= 59, "View {}", count("View"));
    assert!(count("Window") >= 43, "Window {}", count("Window"));
    // 38 blending modes + next/previous.
    let modes = entries.iter().filter(|(p, e)| p.last().map(String::as_str) == Some("Blending Mode") && e.command == "layer.setBlendMode").count();
    assert_eq!(modes, 38);
    // 16 label colours + None.
    let labels = entries.iter().filter(|(_, e)| e.command == "edit.label").count();
    assert_eq!(labels, 17);
}

#[test]
fn checked_reflects_layer_state() {
    let mut s = crate::Session::default();
    s.execute("comp.new", serde_json::json!({"width": 320, "height": 180})).unwrap();
    s.execute("layer.newSolid", serde_json::json!({})).unwrap();
    s.execute("layer.setBlendMode", serde_json::json!({"mode": "Screen"})).unwrap();
    assert_eq!(checked(&s, "layer.setBlendMode", &serde_json::json!({"mode": "Screen"})), Some(true));
    assert_eq!(checked(&s, "layer.setBlendMode", &serde_json::json!({"mode": "Normal"})), Some(false));
    assert_eq!(checked(&s, "layer.quality", &serde_json::json!({"quality": "best"})), Some(true));
    assert_eq!(checked(&s, "file.save", &serde_json::json!({})), None);
}

#[test]
fn closed_menu_opens_and_recloses_a_manual_shape() {
    use serde_json::json;
    let mut s = crate::Session::default();
    s.execute("comp.new", json!({"width": 320, "height": 180})).unwrap();
    let r = s
        .execute(
            "shape.newPath",
            json!({"vertices": [[0, 0], [100, 0], [100, 100]], "closed": true,
                "inTangents": [[0, -12], [-8, 0], [0, -6]], "outTangents": [[12, 0], [0, 8], [-6, 0]]}),
        )
        .unwrap();
    let lid = effectcraft_project::LayerId(r["layer"].as_u64().unwrap());
    let uid = r["path"].as_u64().unwrap();
    let path =
        |s: &crate::Session| s.active_comp().unwrap().layer(lid).unwrap().props.find_group(uid).unwrap().get("path").unwrap().value.as_path().unwrap().clone();
    let original = path(&s);
    for mac in [true, false] {
        let (_, entry) =
            platform_entries(mac).into_iter().find(|(p, e)| p.iter().map(String::as_str).eq(["Layer", "Mask and Shape Path"]) && e.label == "Closed").unwrap();
        assert!(s.is_enabled(&entry.command));
        assert_eq!(checked(&s, &entry.command, &entry.params), Some(true));
        s.execute(&entry.command, entry.params.clone()).unwrap();
        let mut opened = original.clone();
        opened.closed = false;
        assert_eq!(path(&s), opened);
        assert!(!effectcraft_path::to_kurbo(&path(&s)).elements().contains(&effectcraft_path::PathEl::ClosePath));
        assert_eq!(checked(&s, &entry.command, &entry.params), Some(false));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(path(&s), original);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(path(&s), opened);
        s.execute(&entry.command, entry.params).unwrap();
        assert_eq!(path(&s), original);
        assert!(effectcraft_path::to_kurbo(&path(&s)).elements().contains(&effectcraft_path::PathEl::ClosePath));
    }
}

/// `cargo test -p effectcraft-engine dump_specs -- --ignored --nocapture`: every command as TSV.
#[test]
#[ignore]
fn dump_specs() {
    for c in crate::command_specs() {
        eprintln!("SPEC\t{}\t{}\t{}\t{}\t{}", c.id, c.label, c.menu.join(" > "), c.shortcut.unwrap_or(""), c.params);
    }
}

#[test]
fn parse_rejects_bad_trees() {
    assert!(parse("File\n  Empty\n", true).is_err());
    assert!(parse("File\n   Odd | file.save\n", true).is_err());
    assert!(parse("File\n  Bad | file.save {nope}\n", true).is_err());
}

#[test]
fn m3_13_entries_follow_after_effects() {
    let find = |mac: bool, path: &[&str], label: &str| platform_entries(mac).into_iter().find(|(p, e)| p == path && e.label == label).map(|(_, e)| e);
    // Group / Ungroup Shapes sit in the Layer menu itself.
    for mac in [true, false] {
        assert_eq!(find(mac, &["Layer"], "Group Shapes").unwrap().shortcut.as_deref(), Some("Cmd+G"));
        assert_eq!(find(mac, &["Layer"], "Ungroup Shapes").unwrap().shortcut.as_deref(), Some("Cmd+Shift+G"));
        assert!(find(mac, &["Layer", "Mask and Shape Path"], "Group Shapes").is_none());
        // Composition Flowchart Ctrl+Shift+F11, Window ▸ Flowchart Ctrl+F11; Window ▸ Learn.
        assert_eq!(find(mac, &["Composition"], "Composition Flowchart").unwrap().shortcut.as_deref(), Some("Cmd+Shift+F11"));
        assert_eq!(find(mac, &["Window"], "Flowchart").unwrap().shortcut.as_deref(), Some("Cmd+F11"));
        assert_eq!(find(mac, &["Window"], "Learn").unwrap().command, "help.inAppTutorials");
        assert_eq!(find(mac, &["Layer", "Transform"], "Center In View").unwrap().shortcut.as_deref(), Some("Cmd+Home"));
    }
    // "Reveal in Finder" names the platform's file browser.
    assert!(find(true, &["File"], "Reveal in Finder").is_some());
    let other = if cfg!(target_os = "windows") { "Reveal in Explorer" } else { "Reveal in File Manager" };
    for path in [&["File"][..], &["Layer"], &["Layer", "Reveal"]] {
        assert!(find(false, path, other).is_some(), "{path:?}");
        assert!(find(false, path, "Reveal in Finder").is_none(), "{path:?}");
    }
    assert_eq!(platform_label("Reveal Layer Source in Project", false), "Reveal Layer Source in Project");
}

fn shown(nodes: &[MenuNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|n| match n {
            MenuNode::Item(e) => format!("{} [{}]", e.label, e.params["command"].as_str().unwrap_or("")),
            MenuNode::Separator => "---".into(),
            MenuNode::Submenu { label, children } => format!("{label} > {}", shown(children).join(", ")),
            MenuNode::Dynamic { name } => format!("@{name}"),
        })
        .collect()
}

#[test]
fn plugin_commands_go_into_the_menu_their_path_names() {
    let mut s = Session::default();
    let item = |id: &str, menu: Option<&str>| crate::PluginItem {
        plugin: "test.probe".into(),
        plugin_name: "Probe".into(),
        id: id.into(),
        title: format!("Do {id}"),
        menu: menu.map(Into::into),
        ..Default::default()
    };
    s.set_plugin_items(vec![
        item("tidy", Some("Layer/Arrange")),
        item("sort", Some("Layer / Arrange /")),
        item("flat", Some("Layer")),
        item("own", Some("Tidy Kit/Extra")),
        item("plain", None),
        crate::PluginItem { panel: true, ..item("panel", Some("Layer")) },
    ]);
    let cx = DynCtx::default();
    assert_eq!(shown(&dynamic_nodes(&s, "pluginMenu:Layer", &cx).0), ["---", "Arrange > Do tidy [tidy], Do sort [sort]", "Do flat [flat]"]);
    assert_eq!(shown(&dynamic_nodes(&s, "pluginCommands", &cx).0), ["Tidy Kit > Extra > Do own [own]", "Probe: Do plain [plain]"]);
    let (file, empty) = dynamic_nodes(&s, "pluginMenu:File", &cx);
    assert_eq!((shown(&file), empty), (vec![], None));
    let layer = menu_bar().iter().find_map(|n| match n {
        MenuNode::Submenu { label, children } if label == "Layer" => children.last(),
        _ => None,
    });
    assert_eq!(layer.map(|n| shown(std::slice::from_ref(n))), Some(vec!["@pluginMenu:Layer".to_string()]));
    let params = |id: &str| crate::shortcuts::plugin_command_params("test.probe", id);
    assert_eq!([checked(&s, "plugin.run", &params("tidy")), checked(&s, "plugin.run", &params("panel"))], [None, None]);
    s.set_plugin_items(vec![crate::PluginItem { disabled: true, checked: Some(true), ..item("tidy", Some("Layer")) }]);
    assert_eq!(s.plugin_command(&params("tidy")).map(|found| (found.disabled, checked(&s, "plugin.run", &params("tidy")))), Some((true, Some(true))));
    s.set_plugin_items(vec![]);
    let (none, empty) = dynamic_nodes(&s, "pluginCommands", &cx);
    assert_eq!((shown(&none), empty), (vec![], Some("No Plug-in Commands")));
}

fn flattened(s: &Session, nodes: &[MenuNode], cx: &DynCtx) -> Vec<String> {
    nodes
        .iter()
        .flat_map(|n| match n {
            MenuNode::Dynamic { name } => flattened(s, &dynamic_nodes(s, name, cx).0, cx),
            MenuNode::Item(e) => vec![e.label.clone()],
            MenuNode::Separator => vec!["---".into()],
            MenuNode::Submenu { label, .. } => vec![format!("{label} >")],
        })
        .collect()
}

#[test]
fn a_plugin_entry_in_a_built_in_menu_follows_a_separator_after_the_last_built_in_entry() {
    let mut s = Session::default();
    let item = |id: &str, plugin: &str, menu: &str| crate::PluginItem {
        plugin: plugin.into(),
        plugin_name: plugin.to_uppercase(),
        id: id.into(),
        title: format!("Do {id}"),
        menu: Some(menu.into()),
        ..Default::default()
    };
    s.set_plugin_items(vec![item("a", "one", "File"), item("b", "two", "File"), item("c", "one", "Tidy Kit")]);
    let cx = DynCtx::default();
    for top in top_level() {
        let Some(MenuNode::Submenu { children, .. }) = menu_bar().iter().find(|n| matches!(n, MenuNode::Submenu { label, .. } if label == top)) else {
            continue;
        };
        let shown = flattened(&s, children, &cx);
        let plugin_at: Vec<usize> = shown.iter().enumerate().filter(|(_, label)| label.starts_with("Do ")).map(|(i, _)| i).collect();
        if top != "File" {
            assert_eq!(plugin_at, Vec::<usize>::new(), "{top}");
            continue;
        }
        assert_eq!(plugin_at.len(), 2, "{shown:?}");
        assert_eq!(plugin_at[1], shown.len() - 1, "plugin entries are last: {shown:?}");
        assert_eq!(&shown[plugin_at[0] - 1..], ["---", "Do a", "Do b"], "{shown:?}");
        assert!(shown[..plugin_at[0] - 1].iter().all(|label| !label.starts_with("Do ")));
    }
    let hover = |id: &str| {
        let params = crate::shortcuts::plugin_command_params(if id == "a" { "one" } else { "two" }, id);
        plugin_hover(&s, &dyn_entry("x".into(), "plugin.run", params))
    };
    assert_eq!([hover("a"), hover("b")], [Some("From plug-in ONE".to_string()), Some("From plug-in TWO".to_string())]);
    assert_eq!(plugin_hover(&s, &dyn_entry("x".into(), "file.save", serde_json::json!({}))), None);
}

const PROBE_OWNER: &str = "test.menu";
const PROBE_EFFECT: &str = "test.menu.probe";

fn probe_effect() -> effectcraft_effects::dynamic::DynamicEffect {
    effectcraft_effects::dynamic::DynamicEffect {
        owner: PROBE_OWNER.into(),
        owner_name: "Menu Kit".into(),
        version: "1.0.0".into(),
        id: PROBE_EFFECT.into(),
        name: "Menu Probe".into(),
        category: "Test Kit".into(),
        params: Vec::new(),
        render: Box::new(|ctx, buf| ctx.unchanged(buf)),
        shader: None,
        gpu: None,
        time_dependent: false,
        reads_other_frames: false,
        reads_comp_scene: false,
        reads_masks: false,
        reads_param_history: false,
        presets: Vec::new(),
        revision: 1,
        files: None,
        margin: None,
        state_version: 0,
        migrate: None,
        param_state: None,
        aux: Vec::new(),
        identity: None,
    }
}

/// A session with an effect registry of its own, as every session has once no registry is shared.
fn own_effects() -> Session {
    Session { effects: Arc::new(effectcraft_effects::Effects::default()), ..Default::default() }
}

fn applies(entry: &MenuEntry, effect: &str) -> bool {
    entry.command == "effect.apply" && entry.params["effect"] == effect
}

/// The Effect menu's category of `effect` in `nodes`, when it is listed.
fn category_of(nodes: &[MenuNode], effect: &str) -> Option<String> {
    nodes.iter().find_map(|node| match node {
        MenuNode::Submenu { label, children } => {
            children.iter().any(|child| matches!(child, MenuNode::Item(entry) if applies(entry, effect))).then(|| label.clone())
        }
        _ => None,
    })
}

#[test]
fn the_effect_menu_lists_a_plugin_effect_registered_on_this_session_only() {
    let (with, without) = (own_effects(), own_effects());
    with.effects.register(probe_effect());
    let cx = DynCtx::default();
    let menu = |s: &Session| dynamic_nodes(s, "effects", &cx).0;
    assert_eq!(category_of(&menu(&with), PROBE_EFFECT).as_deref(), Some("Test Kit"));
    assert_eq!(category_of(&menu(&without), PROBE_EFFECT), None, "another session's plugin effect is not in this one's menu");
    for s in [&with, &without] {
        assert!(category_of(&menu(s), "ec.blur.gaussian").is_some(), "the app's own effects are in every session's menu");
    }

    let effect_menu = menu_bar().iter().find_map(|node| match node {
        MenuNode::Submenu { label, children } if label == "Effect" => Some(shown(children)),
        _ => None,
    });
    assert!(effect_menu.is_some_and(|shown| shown.contains(&"@effects".to_string())), "the bar holds a place for the effects, not the effects");
    assert!(!entries().iter().any(|(_, entry)| entry.command == "effect.apply" && !entry.params["effect"].is_null()));

    let placed = |s: &Session| entries_in(s).into_iter().find(|(_, entry)| applies(entry, PROBE_EFFECT)).map(|(path, _)| path);
    assert_eq!(placed(&with), Some(vec!["Effect".to_string(), "Test Kit".to_string()]));
    assert_eq!(placed(&without), None);
    assert!(entries_in(&without).len() > entries().len(), "the session's entries are the bar's and its effects");
    let bindable = |s: &Session| s.shortcuts().bindables.iter().any(|bound| bound.command == "effect.apply" && bound.params["effect"] == PROBE_EFFECT);
    assert!(bindable(&with) && !bindable(&without), "a session's own effects can be given a shortcut");
}

#[test]
fn the_effect_menu_is_rebuilt_only_when_the_registry_generation_changes() {
    let s = own_effects();
    let first = effect_menu(&s);
    assert!(Arc::ptr_eq(&first, &effect_menu(&s)), "asked again with the same effects, the menu is the one already built");
    assert_eq!(category_of(&first, PROBE_EFFECT), None);

    s.effects.register(probe_effect());
    let second = effect_menu(&s);
    assert!(!Arc::ptr_eq(&first, &second) && category_of(&second, PROBE_EFFECT).is_some(), "a registered effect gives a new menu with it");
    assert!(Arc::ptr_eq(&second, &effect_menu(&s)));

    s.effects.unregister(PROBE_OWNER);
    assert_eq!(category_of(&effect_menu(&s), PROBE_EFFECT), None, "and it leaves the menu with its plugin");
}

#[test]
fn the_effect_menu_follows_a_swapped_registry_at_the_same_generation() {
    let mut s = own_effects();
    s.effects.register(probe_effect());
    assert_eq!(category_of(&effect_menu(&s), PROBE_EFFECT).as_deref(), Some("Test Kit"));

    let other = Arc::new(effectcraft_effects::Effects::default());
    other.register(effectcraft_effects::dynamic::DynamicEffect { id: "test.menu.other".into(), ..probe_effect() });
    assert_eq!(other.generation(), s.effects.generation());
    s.effects = other;
    let menu = effect_menu(&s);
    assert_eq!(category_of(&menu, PROBE_EFFECT), None, "the menu of the registry the session no longer has");
    assert!(category_of(&menu, "test.menu.other").is_some());
}

#[test]
fn a_plugin_that_brings_only_effects_is_bindable_once_the_plugins_are_listed_again() {
    let mut s = own_effects();
    let bindable = |s: &Session| s.shortcuts().bindables.iter().any(|bound| bound.command == "effect.apply" && bound.params["effect"] == PROBE_EFFECT);
    assert!(!bindable(&s));
    s.effects.register(probe_effect());
    s.set_plugin_items(Vec::new());
    assert!(bindable(&s), "the table was built before the effect was registered");
}
