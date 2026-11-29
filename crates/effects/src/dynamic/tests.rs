use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effectcraft_keyframe::Value;
use effectcraft_project::ParamUi;

use super::{DynamicEffect, DynamicParam, Effects};
use crate::contributed::{PresetValues, lut_reference};
use crate::{Buf, EffectCtx, EffectEnv, Image, Params};

const WHITE: [f32; 4] = [1.0; 4];

fn tint(id: &str, renders: Arc<AtomicUsize>) -> DynamicEffect {
    DynamicEffect {
        owner: "test.identity".into(),
        owner_name: "Test Plug-in".into(),
        version: "1.0.0".into(),
        id: id.into(),
        name: id.into(),
        category: "Test".into(),
        params: vec![DynamicParam { id: "amount".into(), name: "Amount".into(), default: Value::Scalar(0.0), ui: ParamUi::default() }],
        render: Box::new(move |_, mut buf: Buf| {
            renders.fetch_add(1, Ordering::SeqCst);
            buf.img.data.iter_mut().for_each(|px| *px = WHITE);
            buf
        }),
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
        margin: Some(Box::new(|_, _| Some(12.0))),
        state_version: 0,
        migrate: None,
        param_state: None,
        aux: Vec::new(),
        identity: Some(Box::new(|ctx: &EffectCtx| ctx.params.values.get("amount").is_some_and(|amount| amount.as_f64() == 0.0))),
    }
}

fn run(effects: &Effects, id: &str, amount: f64) -> (Vec<[f32; 4]>, Option<f64>) {
    let params = Params { values: [("amount".to_string(), Value::Scalar(amount))].into() };
    let env = EffectEnv { effects: Some(effects), ..Default::default() };
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [4.0, 4.0], seed: 0, adjustment: false, env };
    let spec = effects.find(id).expect("registered");
    let out = crate::apply(spec, &ctx, Buf { img: Image::new(4, 4), offset: [0.0; 2], scale: 1.0 });
    (out.img.data, crate::pixel_margin(id, &ctx, 1.0))
}

#[test]
fn an_identity_effect_passes_its_input_through_without_rendering() {
    let renders = Arc::new(AtomicUsize::new(0));
    let effects = Effects::default();
    effects.register(tint("test.identity.tint", renders.clone()));

    let (pixels, margin) = run(&effects, "test.identity.tint", 0.0);
    assert_eq!(renders.load(Ordering::SeqCst), 0);
    assert!(pixels.iter().all(|px| *px != WHITE));
    assert_eq!(margin, Some(0.0));

    let (pixels, margin) = run(&effects, "test.identity.tint", 0.5);
    assert_eq!(renders.load(Ordering::SeqCst), 1);
    assert!(pixels.iter().all(|px| *px == WHITE));
    assert_eq!(margin, Some(12.0));
}

#[test]
fn two_effect_registries_keep_their_own_plugins_and_generation() {
    let (one, other) = (Effects::default(), Effects::default());
    let id = "test.registry.tint";
    one.register(tint(id, Arc::default()));
    assert!(one.get(id).is_some() && other.get(id).is_none());
    assert_eq!((one.owners(), other.owners()), (vec!["test.identity".to_string()], Vec::new()));
    assert!(one.generation() > other.generation());

    let before = one.snapshot();
    other.register(tint(id, Arc::default()));
    assert!(one.changed_since(&before).is_empty(), "another registry's plug-in changes nothing here");
    one.unregister("test.identity");
    assert_eq!(one.changed_since(&before), [id.to_string()].into());
    assert!(one.get(id).is_none() && other.get(id).is_some());
}

#[test]
fn contributed_presets_and_luts_belong_to_their_registry() {
    let (one, other) = (Effects::default(), Effects::default());
    let values: PresetValues = vec![("amount".into(), Value::Scalar(1.0))];
    let preset = ("ec.blur.gaussian".to_string(), "Soft".to_string(), values.clone());
    let lut = ("Warm".to_string(), "warm.cube".to_string(), "/looks/warm.cube".to_string());
    one.replace("acme.looks", vec![preset], vec![lut]);
    let warm = lut_reference("acme.looks", "warm.cube");
    assert_eq!(one.presets("ec.blur.gaussian"), [("Soft".to_string(), values)]);
    assert_eq!(one.resolve_lut(&warm).as_deref(), Some("/looks/warm.cube"));
    assert!(other.presets("ec.blur.gaussian").is_empty() && other.luts().is_empty());
    assert_eq!(other.resolve_lut(&warm), None);
    one.remove("acme.looks");
    assert!(one.presets("ec.blur.gaussian").is_empty() && one.luts().is_empty());
}

#[test]
fn a_plugin_effect_in_one_registry_is_unknown_to_another() {
    let (one, other) = (Effects::default(), Effects::default());
    let id = "test.registry.known";
    one.register(tint(id, Arc::default()));
    let spec = one.find(id).expect("registered");
    assert!(other.find(id).is_none() && crate::builtin(id).is_none());
    assert!(one.all().iter().any(|spec| spec.id == id) && !other.all().iter().any(|spec| spec.id == id));
    assert!(one.categories().contains(&"Test") && !other.categories().contains(&"Test"));

    let params = Params { values: [("amount".to_string(), Value::Scalar(0.5))].into() };
    let seen_through = |effects: &Effects| {
        let env = EffectEnv { effects: Some(effects), ..Default::default() };
        let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [4.0, 4.0], seed: 0, adjustment: false, env };
        let out = crate::apply(spec, &ctx, Buf { img: Image::new(4, 4), offset: [0.0; 2], scale: 1.0 });
        (out.img.data.iter().all(|px| *px == WHITE), crate::pixel_margin(id, &ctx, 1.0))
    };
    assert_eq!(seen_through(&one), (true, Some(12.0)));
    assert_eq!(seen_through(&other), (false, None), "the other registry neither renders nor measures it");
}

#[test]
fn the_empty_registry_takes_no_plugins_presets_or_luts() {
    let id = "test.sealed.tint";
    let generation = Effects::none().generation();
    Effects::none().register(tint(id, Arc::default()));
    Effects::none().replace("test.sealed", vec![(id.into(), "Preset".into(), Vec::new())], vec![("Look".into(), "look.cube".into(), "/look.cube".into())]);
    let none = Effects::none();
    assert!(none.get(id).is_none() && none.owners().is_empty());
    assert!(none.presets(id).is_empty() && none.luts().is_empty());
    assert_eq!(none.generation(), generation);
}
