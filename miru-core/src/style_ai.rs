use crate::model::Adjustments;
use crate::pipeline::compute_auto_levels;
use image::RgbaImage;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

/// Read the user's existing JSON edit profile (`~/.image_editor_data/user_profiles/<user>.json`)
/// and average historical preferences as an AI auto-edit starting point (fallback: auto-levels).
pub fn predict_user_style(username: &str, preview: &RgbaImage) -> (Adjustments, String) {
    let mut adj = Adjustments::default();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let profile_dir = PathBuf::from(home)
        .join(".image_editor_data")
        .join("user_profiles");

    // Check active user profile first, then optional generic default profile
    let candidates = [
        profile_dir.join(format!("{username}.json")),
        profile_dir.join("default.json"),
    ];
    for p in candidates {
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(hist) = val.get("edit_history").and_then(|v| v.as_array()) {
                    let mut n = 0.0f32;
                    let (mut br, mut co, mut sa, mut sh, mut hi, mut te) =
                        (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                    for entry in hist {
                        let a = entry.get("adjustments").or_else(|| entry.get("end_state"));
                        let Some(obj) = a.and_then(|v| v.as_object()) else {
                            continue;
                        };
                        br += obj
                            .get("brightness")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(1.0) as f32;
                        co += obj.get("contrast").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        sa += obj
                            .get("saturation")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(1.0) as f32;
                        sh += obj.get("shadows").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        hi += obj
                            .get("highlights")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0) as f32;
                        te += obj
                            .get("temperature")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0) as f32;
                        n += 1.0;
                    }
                    if n >= 1.0 {
                        adj.brightness = (br / n).clamp(0.7, 1.4);
                        adj.contrast = (co / n).clamp(0.7, 1.5);
                        adj.saturation = (sa / n).clamp(0.6, 1.5);
                        adj.shadows = (sh / n).round().clamp(-60.0, 60.0) as i32;
                        adj.highlights = (hi / n).round().clamp(-60.0, 60.0) as i32;
                        adj.temperature = (te / n).round().clamp(-50.0, 50.0) as i32;
                        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("profile");
                        return (adj, format!("学習スタイル適用 ({name}, n={})", n as usize));
                    }
                }
            }
        }
    }

    let (br, co, sh, hi) = compute_auto_levels(preview);
    adj.brightness = br;
    adj.contrast = co;
    adj.shadows = sh;
    adj.highlights = hi;
    (adj, "学習履歴なし → 自動レベル解析で補正".into())
}
