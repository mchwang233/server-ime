// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const FUZZY: &[&str] = &[
    "c_ch", "s_sh", "z_zh", "f_h", "g_k", "l_n", "l_r", "an_ang", "en_eng", "in_ing",
];
const CORRECTION: &[&str] = &[
    "gn_ng",
    "mg_ng",
    "iou_iu",
    "uei_ui",
    "uen_un",
    "ue_ve",
    "v_u",
    "on_ong",
    "transpose",
    "delete",
    "insert",
    "substitute",
];
const LIMIT: u64 = 1024 * 1024;

pub fn defaults() -> Value {
    serde_json::from_str(include_str!("defaults.json")).expect("embedded defaults")
}

pub fn capabilities() -> Value {
    json!({
        "api_version":"1.0", "component_version":env!("CARGO_PKG_VERSION"), "employee_id":"engine",
        "backend":"libime","backend_version":"1.1.11", "full_pinyin_backend":"libime 1.1.11",
        "license":"GPL-3.0-or-later","schemas":["full_pinyin","double_pinyin"],
        "features":{"sentence":true, "candidates":true, "partial_selection":true, "editing":true,
            "session_isolation":true,"pagination":true,"double_pinyin":true,"fuzzy_pinyin":true,
            "correction":true,"dictionary_import":true,"learning":true,"privacy_context":true,
            "user_phrases":true,"mixed_input":true},
        "double_pinyin_schemes":{"ziranma":{"name":"自然码双拼","native_id":1}},
        "fuzzy_rules": FUZZY, "correction_rules": CORRECTION,
        "config_defaults": defaults()["input"], "max_input_length":128,
        "coordinate_unit":"unicode_codepoint", "network":false
    })
}

// Keep optional keys supplied by newer clients. Only supported shortcuts are
// accepted, because binding an ignored shortcut would mislead the user.
fn fill(value: &mut Value, base: &Value) -> Result<()> {
    if let Some(fields) = base.as_object() {
        let object = value.as_object_mut().ok_or("invalid_settings")?;
        for (key, default) in fields {
            if let Some(child) = object.get_mut(key) {
                fill(child, default)?;
            } else {
                object.insert(key.clone(), default.clone());
            }
        }
    } else if base.is_boolean() && !value.is_boolean() {
        return Err("invalid_settings".into());
    }
    Ok(())
}

pub(crate) fn validate(mut value: Value) -> Result<Value> {
    if value["version"] != 1 {
        return Err("invalid_version".into());
    }
    let base = defaults();
    for key in ["fuzzy", "correction"] {
        if value["input"].get(key).is_some_and(Value::is_null) {
            value["input"][key] = base["input"][key].clone();
        }
    }
    fill(&mut value, &base)?;
    let input = &value["input"];
    if !matches!(
        input["schema"].as_str(),
        Some("full_pinyin" | "double_pinyin")
    ) || !matches!(input["page_size"].as_u64(), Some(1..=9))
        || !(input["double_pinyin_scheme"].is_null() || input["double_pinyin_scheme"] == "ziranma")
    {
        return Err("invalid_input_settings".into());
    }
    for (key, catalog) in [("fuzzy", FUZZY), ("correction", CORRECTION)] {
        let mut seen = HashSet::new();
        for rule in input[key]["rules"].as_array().ok_or("invalid_rules")? {
            let name = rule.as_str().ok_or("invalid_rules")?;
            if !catalog.contains(&name) || !seen.insert(name) {
                return Err("invalid_rules".into());
            }
        }
    }
    let p = &value["panel"];
    if !matches!(p["layout"].as_str(), Some("vertical" | "horizontal"))
        || !p["font_scale"]
            .as_f64()
            .is_some_and(|x| (0.8..=3.0).contains(&x))
        || !matches!(p["max_visible"].as_u64(), Some(1..=9))
        || !matches!(p["edge_margin"].as_u64(), Some(0..=64))
        || value["ui"]["language"] != "zh_CN"
    {
        return Err("invalid_panel_settings".into());
    }
    for (key, binding) in value["shortcuts"].as_object_mut().unwrap() {
        let name = binding.as_str().ok_or("invalid_shortcut")?.trim();
        if base["shortcuts"][key] != name && !(key == "commit_raw" && name == "KP_Enter") {
            return Err("invalid_shortcut".into());
        }
        *binding = json!(name);
    }
    Ok(value)
}

pub fn load_settings(path: &Path) -> Result<Value> {
    match read(path, LIMIT)? {
        Some(bytes) => validate(serde_json::from_slice(&bytes).map_err(|_| "invalid_json")?),
        None => Ok(defaults()),
    }
}

pub fn save_settings(path: &Path, input: &Value) -> Result<Value> {
    let settings = validate(input.clone())?;
    let bytes = serde_json::to_vec_pretty(&settings).map_err(|_| "invalid_json")?;
    if bytes.len() as u64 > LIMIT {
        return Err("limit_exceeded".into());
    }
    load_settings(path)?; // Do not overwrite an unreadable or incompatible file.
    atomic(path, &bytes, true)?;
    Ok(settings)
}
