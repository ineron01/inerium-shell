use serde::{Deserialize, Serialize};
use std::fmt;
use inerium_i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraSource {
    Builtin,
    ExternalBack,
    ExternalFront,
}

impl CameraSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Builtin => tr("Built-in (laptop)", "Встроенная (ноутбук)"),
            Self::ExternalBack => tr("External (Main)", "Внешняя (Основная)"),
            Self::ExternalFront => tr("External (Front)", "Внешняя (Фронтальная)"),
        }
    }
}

impl fmt::Display for CameraSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    Landscape,
    Portrait,
}

impl Orientation {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Landscape => tr("16:9 (Landscape)", "16:9 (Альбомная)"),
            Self::Portrait => tr("9:16 (Portrait)", "9:16 (Портретная)"),
        }
    }

    /// Returns scrcpy capture orientation angle (0, 90, 180, 270)
    pub fn scrcpy_angle(&self, source: CameraSource) -> &'static str {
        match (self, source) {
            // Front camera sensor is mounted at 270 deg relative to back camera on typical Android devices
            (Self::Landscape, CameraSource::ExternalFront) => "0",
            (Self::Portrait, CameraSource::ExternalFront) => "270",
            (Self::Landscape, _) => "0",
            (Self::Portrait, _) => "90",
        }
    }

    pub fn resolution(&self) -> &'static str {
        // Android camera sensor capture resolution is landscape (1920x1080).
        // Scrcpy rotates the stream to 1080x1920 via --capture-orientation=90.
        "1920x1080"
    }
}

impl fmt::Display for Orientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraSessionInfo {
    pub is_streaming: bool,
    pub source: CameraSource,
    pub orientation: Orientation,
    pub torch: bool,
    pub audio: bool,
    pub conn_type: Option<String>,
    pub v4l2_device: Option<String>,
    #[serde(default)]
    pub bridge_pid: Option<u32>,
    pub pid: Option<u32>,
    #[serde(default)]
    pub audio_pid: Option<u32>,
    #[serde(default)]
    pub aux_pids: Vec<u32>,
}

impl Default for CameraSessionInfo {
    fn default() -> Self {
        Self {
            is_streaming: false,
            source: CameraSource::ExternalBack,
            orientation: Orientation::Landscape,
            torch: false,
            audio: false,
            conn_type: None,
            v4l2_device: None,
            bridge_pid: None,
            pid: None,
            audio_pid: None,
            aux_pids: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrcpy_angle_matches_source_and_orientation() {
        assert_eq!(Orientation::Landscape.scrcpy_angle(CameraSource::Builtin), "0");
        assert_eq!(Orientation::Portrait.scrcpy_angle(CameraSource::Builtin), "90");
        assert_eq!(Orientation::Landscape.scrcpy_angle(CameraSource::ExternalBack), "0");
        assert_eq!(Orientation::Portrait.scrcpy_angle(CameraSource::ExternalBack), "90");
        assert_eq!(Orientation::Landscape.scrcpy_angle(CameraSource::ExternalFront), "0");
        assert_eq!(Orientation::Portrait.scrcpy_angle(CameraSource::ExternalFront), "270");
    }

    #[test]
    fn camera_session_info_deserializes_without_audio_pid() {
        let legacy_json = r#"{
            "is_streaming": true,
            "source": "ExternalBack",
            "orientation": "Landscape",
            "torch": false,
            "audio": true,
            "conn_type": "USB",
            "v4l2_device": "/dev/video0",
            "bridge_pid": 100,
            "pid": 200,
            "aux_pids": [201]
        }"#;
        let info: CameraSessionInfo = serde_json::from_str(legacy_json).expect("legacy json should deserialize");
        assert!(info.is_streaming);
        assert_eq!(info.audio_pid, None);
        assert_eq!(info.aux_pids, vec![201]);
    }
}
