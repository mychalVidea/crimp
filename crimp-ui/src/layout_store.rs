use crimp_proto::graph::NodeSnapshot;
use egui::{Pos2, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

/// Jak má fungovat kolečko myši a 2-prstý scroll na touchpadu v Patchbayi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScrollMode {
    /// Touchpad (`Point`) posouvá plátno do všech stran, kolečko myši (`Line`) a `Ctrl+Scroll` zoomují.
    #[default]
    Auto,
    /// Jakýkoliv scroll bez `Ctrl` posouvá plátno do všech stran; `Ctrl+Scroll` zoomuje.
    Pan,
    /// Vertikální scroll zoomuje, horizontální nebo `Shift+Scroll` posouvá.
    Zoom,
}

impl ScrollMode {
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Pan,
            Self::Pan => Self::Zoom,
            Self::Zoom => Self::Auto,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Scroll: Auto",
            Self::Pan => "Scroll: Posun",
            Self::Zoom => "Scroll: Zoom",
        }
    }
}

/// Uložený stav uživatelského rozvržení Patchbay plátna (`~/.config/crimp/ui-layout.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedLayout {
    pub node_positions: BTreeMap<String, [f32; 2]>,
    pub pan: [f32; 2],
    pub zoom: f32,
    pub hide_internal_and_midi: bool,
    #[serde(default)]
    pub scroll_mode: ScrollMode,
    #[serde(default = "default_true")]
    pub persist_topology: bool,
    #[serde(default)]
    pub stereo_link_mode: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for SavedLayout {
    fn default() -> Self {
        Self {
            node_positions: BTreeMap::new(),
            pan: [40.0, 40.0],
            zoom: 1.0,
            hide_internal_and_midi: true,
            scroll_mode: ScrollMode::Auto,
            persist_topology: true,
            stereo_link_mode: false,
        }
    }
}

#[must_use]
pub fn layout_file_path() -> Option<PathBuf> {
    dirs::config_dir().map(|base| base.join("crimp").join("ui-layout.json"))
}

/// Rozpozná dočasné efemérní streamy (loopbacky, portály, sondy), jejichž pozice
/// nemá smysl doživotně hromadit v `ui-layout.json`.
#[must_use]
pub fn is_ephemeral_layout_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("venmic-loopback")
        || lower.contains("xdg-desktop-portal")
        || lower.contains("pipewire-pulse-loopback")
        || lower.contains("crimp-probe")
        || lower.contains("speech-dispatcher")
}

#[must_use]
pub fn load_saved_layout() -> SavedLayout {
    let Some(path) = layout_file_path() else {
        return SavedLayout::default();
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return SavedLayout::default();
    };
    let mut layout: SavedLayout = serde_json::from_str(&raw).unwrap_or_default();
    layout
        .node_positions
        .retain(|k, _| !is_ephemeral_layout_key(k));
    layout
}

pub fn save_layout(layout: &SavedLayout) {
    let Some(path) = layout_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(layout) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

/// Vytvoří stabilní mapu `node_id -> perzistentní klíč`, který vydrží i po restartu aplikací
/// (přestože PipeWire při každém restartu přidělí nové číselné ID).
#[must_use]
pub fn compute_stable_keys(nodes: &[&NodeSnapshot]) -> HashMap<u32, String> {
    let mut ordered: Vec<&NodeSnapshot> = nodes.to_vec();
    ordered.sort_by_key(|n| n.id);

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut result = HashMap::with_capacity(ordered.len());

    for node in ordered {
        let media_part = node
            .media_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let base = if media_part.is_empty() {
            format!(
                "{}|{}|{}",
                node.node_name.as_deref().unwrap_or(""),
                node.application_name.as_deref().unwrap_or(""),
                node.media_class.as_deref().unwrap_or("")
            )
        } else {
            format!(
                "{}|{}|{}|{}",
                node.node_name.as_deref().unwrap_or(""),
                node.application_name.as_deref().unwrap_or(""),
                media_part,
                node.media_class.as_deref().unwrap_or("")
            )
        };
        let idx = counts.entry(base.clone()).or_insert(0);
        let key = format!("{base}#{idx}");
        *idx += 1;
        result.insert(node.id, key);
    }

    result
}

#[must_use]
pub fn pos_to_arr(p: Pos2) -> [f32; 2] {
    [p.x, p.y]
}

#[must_use]
pub fn arr_to_pos(a: [f32; 2]) -> Pos2 {
    Pos2::new(a[0], a[1])
}

#[must_use]
pub fn vec_to_arr(v: Vec2) -> [f32; 2] {
    [v.x, v.y]
}

#[must_use]
pub fn arr_to_vec(a: [f32; 2]) -> Vec2 {
    Vec2::new(a[0], a[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_snap(id: u32, name: &str, media_name: Option<&str>) -> NodeSnapshot {
        NodeSnapshot {
            id,
            label: name.into(),
            node_name: Some(name.into()),
            node_description: None,
            node_nick: None,
            application_name: Some(name.into()),
            media_name: media_name.map(str::to_string),
            process_binary: None,
            target_object: None,
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
            is_virtual_crimp: false,
            has_custom_alias: false,
            output_ports: vec![],
            input_ports: vec![],
        }
    }

    #[test]
    fn filters_ephemeral_layout_keys() {
        assert!(is_ephemeral_layout_key("venmic-loopback-1234|vesktop|Stream/Output/Audio#0"));
        assert!(is_ephemeral_layout_key("xdg-desktop-portal-kde|KDE|Stream/Input/Audio#0"));
        assert!(is_ephemeral_layout_key("pipewire-pulse-loopback-9||Audio/Sink#0"));
        assert!(!is_ephemeral_layout_key("java|java|OpenAL Soft|Stream/Output/Audio#0"));
        assert!(!is_ephemeral_layout_key("crimp_stream_game||Audio/Sink#0"));
    }

    #[test]
    fn compute_stable_keys_distinguishes_media_name() {
        let a = make_snap(10, "java", Some("OpenAL Soft"));
        let b = make_snap(11, "java", Some("Simple Voice Chat"));
        let keys = compute_stable_keys(&[&a, &b]);
        assert_ne!(keys.get(&10), keys.get(&11));
        assert!(keys.get(&10).unwrap().contains("OpenAL Soft"));
        assert!(keys.get(&11).unwrap().contains("Simple Voice Chat"));
    }
}
