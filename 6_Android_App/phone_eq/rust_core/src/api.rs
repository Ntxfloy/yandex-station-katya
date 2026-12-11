//! Единый JSON-диспетчер для Kotlin: `call(method, arg_json) -> {"ok":true,"data":...}` / `{"ok":false,"error":...}`.
//!
//! | method         | arg                                                        | data                                   |
//! |----------------|------------------------------------------------------------|----------------------------------------|
//! | `plan`         | `{settings, autoeq:[[f,db]..], dp_bands?, curve_points?}`  | [`curve::Plan`]                        |
//! | `presets`      | —                                                          | список [`presets::Preset`]             |
//! | `index_load`   | `{text}` (INDEX.md)                                        | `{count}`                              |
//! | `index_search` | `{query, limit?}`                                          | `[{name,path,source,rig,label,url}]`   |
//! | `index_size`   | —                                                          | `{count}`                              |
//! | `parse_profile`| `{text}` (GraphicEQ / ParametricEQ)                        | `{kind, points, preamp_db, filters}`   |
//! | `defaults`     | —                                                          | `EqSettings` по умолчанию + лимиты   |

use crate::autoeq::{self, IndexEntry};
use crate::curve::{self, EqSettings, PointCurve};
use crate::presets;
use serde_json::{json, Value};
use std::sync::Mutex;

static INDEX: Mutex<Vec<IndexEntry>> = Mutex::new(Vec::new());

fn ok(data: Value) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

fn err(msg: impl std::fmt::Display) -> String {
    json!({ "ok": false, "error": msg.to_string() }).to_string()
}

fn points_from(v: Option<&Value>) -> Vec<(f64, f64)> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((p.first()?.as_f64()?, p.get(1)?.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn usize_arg(arg: &Value, key: &str, def: usize) -> usize {
    arg.get(key).and_then(Value::as_u64).map(|v| v as usize).unwrap_or(def)
}

pub fn call(method: &str, arg: &str) -> String {
    let arg: Value = if arg.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(arg) {
            Ok(v) => v,
            Err(e) => return err(format!("некорректный JSON: {e}")),
        }
    };
    match method {
        "plan" => {
            let settings: EqSettings = match arg.get("settings") {
                Some(v) => match serde_json::from_value(v.clone()) {
                    Ok(s) => s,
                    Err(e) => return err(format!("settings: {e}")),
                },
                None => EqSettings::default(),
            };
            let ae = PointCurve::new(&points_from(arg.get("autoeq")));
            let p = curve::plan(&settings, &ae, usize_arg(&arg, "dp_bands", curve::DEFAULT_DP_BANDS), usize_arg(&arg, "curve_points", curve::DEFAULT_CURVE_POINTS));
            ok(serde_json::to_value(p).unwrap_or(Value::Null))
        }
        "presets" => ok(serde_json::to_value(presets::builtin()).unwrap_or(Value::Null)),
        "defaults" => ok(json!({
            "settings": EqSettings::default(),
            "band_freqs": curve::BAND_FREQS,
            "band_limit_db": curve::BAND_LIMIT_DB,
            "preamp": [curve::PREAMP_MIN_DB, curve::PREAMP_MAX_DB],
            "bass_db_max": curve::BASS_MAX_DB,
            "bass_hz": [curve::BASS_MIN_HZ, curve::BASS_MAX_HZ],
            "treble_db": curve::TREBLE_LIMIT_DB,
            "treble_hz": [curve::TREBLE_MIN_HZ, curve::TREBLE_MAX_HZ],
            "index_url": autoeq::INDEX_URL,
        })),
        "index_load" => {
            let text = arg.get("text").and_then(Value::as_str).unwrap_or("");
            let entries = autoeq::parse_index(text);
            if entries.is_empty() {
                return err("Индекс AutoEq пустой или повреждён");
            }
            let n = entries.len();
            *INDEX.lock().unwrap_or_else(|p| p.into_inner()) = entries;
            ok(json!({ "count": n }))
        }
        "index_size" => ok(json!({ "count": INDEX.lock().unwrap_or_else(|p| p.into_inner()).len() })),
        "index_search" => {
            let q = arg.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = usize_arg(&arg, "limit", 30).clamp(1, 200);
            let idx = INDEX.lock().unwrap_or_else(|p| p.into_inner());
            let hits: Vec<Value> = autoeq::search(&idx, q, limit)
                .into_iter()
                .map(|e| json!({ "name": e.name, "path": e.path, "source": e.source, "rig": e.rig, "label": e.label(), "url": e.graphic_eq_url() }))
                .collect();
            ok(Value::Array(hits))
        }
        "parse_profile" => match autoeq::parse_profile(arg.get("text").and_then(Value::as_str).unwrap_or("")) {
            Ok(p) => ok(json!({
                "kind": p.kind,
                "points": p.points.iter().map(|(f, g)| json!([f, g])).collect::<Vec<_>>(),
                "preamp_db": p.preamp_db,
                "filters": p.filters,
            })),
            Err(e) => err(e),
        },
        other => err(format!("неизвестный метод: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: String) -> Value {
        serde_json::from_str(&s).expect("json")
    }

    #[test]
    fn plan_roundtrip_through_json() {
        let v = parse(call("plan", r#"{"settings":{"bass_db":6,"balance":0.5},"autoeq":[[20,3],[20000,-3]],"dp_bands":32,"curve_points":50}"#));
        assert_eq!(v["ok"], true);
        let d = &v["data"];
        assert_eq!(d["bands"].as_array().map(|a| a.len()), Some(32));
        assert_eq!(d["curve_db"].as_array().map(|a| a.len()), Some(50));
        assert_eq!(d["autoeq_db"].as_array().map(|a| a.len()), Some(50));
        assert!(d["headroom_db"].as_f64().unwrap_or(0.0) < -8.0);
        assert!(d["input_gain_l_db"].as_f64().unwrap_or(0.0) < d["input_gain_r_db"].as_f64().unwrap_or(0.0));
        assert_eq!(d["limiter"]["enabled"], true);
        assert_eq!(d["settings"]["balance"], 0.5);
        // пустой аргумент = дефолты
        assert_eq!(parse(call("plan", ""))["ok"], true);
        assert_eq!(parse(call("plan", r#"{"settings":{"bands":[1]}}"#))["ok"], false);
        assert_eq!(parse(call("plan", "{oops"))["ok"], false);
    }

    #[test]
    fn index_load_search_and_profile() {
        assert_eq!(parse(call("index_load", r#"{"text":"nothing here"}"#))["ok"], false);
        let text = "- [Sony WH-1000XM4](./oratory1990/over-ear/Sony%20WH-1000XM4) by oratory1990\n- [Sony WF-1000XM4](./crinacle/711%20in-ear/Sony%20WF-1000XM4) by crinacle on 711\n";
        let v = parse(call("index_load", &json!({ "text": text }).to_string()));
        assert_eq!(v["data"]["count"], 2);
        assert_eq!(parse(call("index_size", ""))["data"]["count"], 2);
        let r = parse(call("index_search", r#"{"query":"wh1000"}"#));
        let arr = r["data"].as_array().cloned().unwrap_or_default();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["name"], "Sony WH-1000XM4");
        assert!(arr[0]["url"].as_str().unwrap_or("").ends_with("Sony%20WH-1000XM4/Sony%20WH-1000XM4%20GraphicEQ.txt"));
        let p = parse(call("parse_profile", r#"{"text":"GraphicEQ: 20 1; 1000 0; 20000 -2"}"#));
        assert_eq!(p["data"]["kind"], "graphic");
        assert_eq!(p["data"]["points"][2][1], -2.0);
        assert_eq!(parse(call("parse_profile", r#"{"text":"?"}"#))["ok"], false);
    }

    #[test]
    fn presets_defaults_and_unknown() {
        let v = parse(call("presets", ""));
        assert!(v["data"].as_array().map(|a| a.len()).unwrap_or(0) >= 15);
        let d = parse(call("defaults", ""));
        assert_eq!(d["data"]["band_freqs"].as_array().map(|a| a.len()), Some(10));
        assert_eq!(parse(call("nope", ""))["ok"], false);
    }
}
