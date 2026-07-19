use std::{collections::HashMap, net::IpAddr, path::PathBuf, sync::Mutex};

use serde::{Deserialize, Serialize};
use tauri_plugin_penni_session::DiscoveryEntry;

pub const THIS_DEVICE_ID: &str = "this-device";
const PROTOCOL_VERSION: &str = "1";

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReturnMode {
    #[default]
    #[serde(alias = "auto")]
    Reconnect,
    #[serde(alias = "stay_local")]
    StayHere,
    #[serde(alias = "prompt")]
    Ask,
}

impl ReturnMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reconnect => "reconnect",
            Self::StayHere => "stay_here",
            Self::Ask => "ask",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "reconnect" | "auto" => Some(Self::Reconnect),
            "stay_here" | "stay_local" => Some(Self::StayHere),
            "ask" | "prompt" => Some(Self::Ask),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct RememberedService {
    pub service_id: String,
    pub display_name: String,
    pub hostname: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
struct PrefsFile {
    #[serde(alias = "switch_back_mode")]
    return_mode: ReturnMode,
    selected_service: Option<RememberedService>,
    last_resolved_endpoint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEndpoints {
    pub websocket: String,
    pub stream: String,
    pub cover: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEntry {
    pub service_id: String,
    pub display_name: String,
    pub hostname: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub endpoints: SessionEndpoints,
    pub protocol_version: String,
    pub compatible: bool,
    pub available: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTarget {
    pub service_id: String,
    pub display_name: String,
    pub base_url: String,
    pub endpoints: SessionEndpoints,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub sessions: Vec<SessionEntry>,
    pub active_service_id: String,
    pub active_display_name: String,
    pub selected_service_id: Option<String>,
    pub connecting_service_id: Option<String>,
    pub return_mode: String,
    pub automatic_action: Option<String>,
    pub return_action: Option<SessionTarget>,
}

struct SessionData {
    prefs: PrefsFile,
    services: HashMap<String, SessionEntry>,
    active_service_id: String,
    active_display_name: String,
    active_endpoint: String,
    connecting_service_id: Option<String>,
}

pub struct SessionState {
    path: PathBuf,
    data: Mutex<SessionData>,
}

impl SessionState {
    pub fn load(path: PathBuf) -> Self {
        let prefs = std::fs::read_to_string(&path)
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Self {
            path,
            data: Mutex::new(SessionData {
                prefs,
                services: HashMap::new(),
                active_service_id: THIS_DEVICE_ID.to_string(),
                active_display_name: "this device".to_string(),
                active_endpoint: "http://127.0.0.1:3000".to_string(),
                connecting_service_id: None,
            }),
        }
    }

    pub fn refresh(&self, discovered: Vec<DiscoveryEntry>) {
        let Ok(mut data) = self.data.lock() else {
            return;
        };
        data.services = discovered
            .into_iter()
            .map(|entry| {
                let entry = SessionEntry::from(entry);
                (entry.service_id.clone(), entry)
            })
            .collect();
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        snapshot_from(&data)
    }

    pub fn select(&self, service_id: &str) -> Result<Option<SessionTarget>, String> {
        let mut data = self.data.lock().map_err(|_| "session state unavailable")?;
        if data.connecting_service_id.is_some() {
            return Ok(None);
        }
        if service_id == THIS_DEVICE_ID {
            data.prefs.selected_service = None;
            data.prefs.last_resolved_endpoint = None;
            self.save_locked(&data.prefs);
            return Ok(begin_connect(&mut data, local_target()));
        }
        let entry = data
            .services
            .get(service_id)
            .filter(|entry| entry.available && entry.compatible)
            .cloned()
            .ok_or_else(|| "session is unavailable or incompatible".to_string())?;
        let target = entry
            .target()
            .ok_or_else(|| "session has no usable address".to_string())?;
        data.prefs.selected_service = Some(RememberedService {
            service_id: entry.service_id,
            display_name: entry.display_name,
            hostname: entry.hostname,
        });
        self.save_locked(&data.prefs);
        Ok(begin_connect(&mut data, target))
    }

    pub fn fallback(&self) -> Option<SessionTarget> {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        if data.connecting_service_id.is_some() {
            return None;
        }
        begin_connect(&mut data, local_target())
    }

    pub fn reconnect_selected(&self) -> Option<SessionTarget> {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        if data.connecting_service_id.is_some() {
            return None;
        }
        let service_id = data.prefs.selected_service.as_ref()?.service_id.clone();
        let target = data.services.get(&service_id)?.target()?;
        begin_connect(&mut data, target)
    }

    pub fn confirm(&self, service_id: &str, endpoint: &str) {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        if data.connecting_service_id.as_deref() != Some(service_id)
            && data.active_service_id != service_id
        {
            return;
        }
        data.active_service_id = service_id.to_string();
        data.active_endpoint = endpoint.to_string();
        data.active_display_name = if service_id == THIS_DEVICE_ID {
            "this device".to_string()
        } else {
            data.services
                .get(service_id)
                .map(|entry| entry.display_name.clone())
                .or_else(|| {
                    data.prefs
                        .selected_service
                        .as_ref()
                        .map(|entry| entry.display_name.clone())
                })
                .unwrap_or_else(|| "shared session".to_string())
        };
        data.connecting_service_id = None;
        if service_id != THIS_DEVICE_ID
            && data
                .prefs
                .selected_service
                .as_ref()
                .map(|entry| entry.service_id.as_str())
                == Some(service_id)
        {
            data.prefs.last_resolved_endpoint = Some(endpoint.to_string());
            self.save_locked(&data.prefs);
        }
    }

    pub fn cancel(&self, service_id: &str) {
        let mut data = self.data.lock().unwrap_or_else(|error| error.into_inner());
        if data.connecting_service_id.as_deref() == Some(service_id) {
            data.connecting_service_id = None;
        }
    }

    pub fn return_mode(&self) -> ReturnMode {
        self.data
            .lock()
            .map(|data| data.prefs.return_mode)
            .unwrap_or_default()
    }

    pub fn set_return_mode(&self, mode: ReturnMode) {
        let Ok(mut data) = self.data.lock() else {
            return;
        };
        data.prefs.return_mode = mode;
        self.save_locked(&data.prefs);
    }

    fn save_locked(&self, prefs: &PrefsFile) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(prefs)
            && let Err(error) = std::fs::write(&self.path, json)
        {
            eprintln!("[penni] failed to persist prefs: {error}");
        }
    }
}

fn begin_connect(data: &mut SessionData, target: SessionTarget) -> Option<SessionTarget> {
    if data.active_service_id == target.service_id && data.active_endpoint == target.base_url {
        return None;
    }
    data.connecting_service_id = Some(target.service_id.clone());
    Some(target)
}

fn snapshot_from(data: &SessionData) -> SessionSnapshot {
    let mut sessions: Vec<SessionEntry> = data.services.values().cloned().collect();
    if let Some(selected) = data.prefs.selected_service.as_ref()
        && !data.services.contains_key(&selected.service_id)
    {
        sessions.push(SessionEntry {
            service_id: selected.service_id.clone(),
            display_name: selected.display_name.clone(),
            hostname: selected.hostname.clone(),
            port: 0,
            addresses: Vec::new(),
            endpoints: SessionEndpoints {
                websocket: "/ws".to_string(),
                stream: "/api/stream".to_string(),
                cover: "/api/cover".to_string(),
            },
            protocol_version: PROTOCOL_VERSION.to_string(),
            compatible: true,
            available: false,
        });
    }
    sessions.push(local_entry());
    sessions.sort_by(|left, right| {
        let left_active = left.service_id == data.active_service_id;
        let right_active = right.service_id == data.active_service_id;
        right_active
            .cmp(&left_active)
            .then_with(|| {
                (left.service_id == THIS_DEVICE_ID).cmp(&(right.service_id == THIS_DEVICE_ID))
            })
            .then_with(|| {
                left.display_name
                    .to_lowercase()
                    .cmp(&right.display_name.to_lowercase())
            })
            .then_with(|| left.hostname.cmp(&right.hostname))
    });

    let active_remote_missing = data.active_service_id != THIS_DEVICE_ID
        && !data.services.contains_key(&data.active_service_id);
    let selected_available = data
        .prefs
        .selected_service
        .as_ref()
        .and_then(|selected| data.services.get(&selected.service_id));
    let selected_target = selected_available.and_then(SessionEntry::target);
    let endpoint_changed = selected_target.as_ref().is_some_and(|target| {
        data.active_service_id == target.service_id && data.active_endpoint != target.base_url
    });
    let returned = data.active_service_id == THIS_DEVICE_ID && selected_target.is_some();
    let can_act = data.connecting_service_id.is_none();
    let automatic_action = if can_act && active_remote_missing {
        Some("fallback".to_string())
    } else if can_act
        && (endpoint_changed || (returned && data.prefs.return_mode == ReturnMode::Reconnect))
    {
        Some("reconnect".to_string())
    } else {
        None
    };
    let return_action = (can_act && returned && data.prefs.return_mode == ReturnMode::Ask)
        .then_some(selected_target)
        .flatten();

    SessionSnapshot {
        sessions,
        active_service_id: data.active_service_id.clone(),
        active_display_name: data.active_display_name.clone(),
        selected_service_id: data
            .prefs
            .selected_service
            .as_ref()
            .map(|entry| entry.service_id.clone()),
        connecting_service_id: data.connecting_service_id.clone(),
        return_mode: data.prefs.return_mode.as_str().to_string(),
        automatic_action,
        return_action,
    }
}

impl From<DiscoveryEntry> for SessionEntry {
    fn from(entry: DiscoveryEntry) -> Self {
        let compatible = entry.protocol_version == PROTOCOL_VERSION
            && entry.ws_path.starts_with('/')
            && entry.stream_path.starts_with('/')
            && entry.cover_path.starts_with('/');
        Self {
            service_id: entry.service_id,
            display_name: entry.display_name,
            hostname: entry.hostname,
            port: entry.port,
            addresses: entry.addresses,
            endpoints: SessionEndpoints {
                websocket: entry.ws_path,
                stream: entry.stream_path,
                cover: entry.cover_path,
            },
            protocol_version: entry.protocol_version,
            compatible,
            available: true,
        }
    }
}

impl SessionEntry {
    fn target(&self) -> Option<SessionTarget> {
        let address = self
            .addresses
            .iter()
            .find(|address| {
                address
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_ipv4() && !ip.is_loopback())
            })
            .or_else(|| self.addresses.first())?;
        let host = if address.contains(':') {
            format!("[{}]", address.replace('%', "%25"))
        } else {
            address.clone()
        };
        Some(SessionTarget {
            service_id: self.service_id.clone(),
            display_name: self.display_name.clone(),
            base_url: format!("http://{host}:{}", self.port),
            endpoints: self.endpoints.clone(),
        })
    }
}

fn local_target() -> SessionTarget {
    SessionTarget {
        service_id: THIS_DEVICE_ID.to_string(),
        display_name: "this device".to_string(),
        base_url: "http://127.0.0.1:3000".to_string(),
        endpoints: SessionEndpoints {
            websocket: "/ws".to_string(),
            stream: "/api/stream".to_string(),
            cover: "/api/cover".to_string(),
        },
    }
}

fn local_entry() -> SessionEntry {
    SessionEntry {
        service_id: THIS_DEVICE_ID.to_string(),
        display_name: "this device".to_string(),
        hostname: String::new(),
        port: 3000,
        addresses: vec!["127.0.0.1".to_string()],
        endpoints: SessionEndpoints {
            websocket: "/ws".to_string(),
            stream: "/api/stream".to_string(),
            cover: "/api/cover".to_string(),
        },
        protocol_version: PROTOCOL_VERSION.to_string(),
        compatible: true,
        available: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST: AtomicU64 = AtomicU64::new(1);

    fn discovery(id: &str, name: &str, host: &str, address: &str) -> DiscoveryEntry {
        DiscoveryEntry {
            service_id: id.to_string(),
            display_name: name.to_string(),
            hostname: host.to_string(),
            port: 3000,
            addresses: vec![address.to_string()],
            ws_path: "/ws".to_string(),
            stream_path: "/api/stream".to_string(),
            cover_path: "/api/cover".to_string(),
            protocol_version: PROTOCOL_VERSION.to_string(),
        }
    }

    fn state() -> SessionState {
        SessionState::load(std::env::temp_dir().join(format!(
            "penni-session-test-{}-{}.json",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::Relaxed)
        )))
    }

    #[test]
    fn sorts_active_first_and_local_last() {
        let state = state();
        state.refresh(vec![
            discovery("studio", "studio", "studio.local", "192.168.1.3"),
            discovery("kitchen", "kitchen", "kitchen.local", "192.168.1.2"),
        ]);
        let target = state.select("studio").unwrap().unwrap();
        state.confirm("studio", &target.base_url);
        let snapshot = state.snapshot();
        let ids: Vec<&str> = snapshot
            .sessions
            .iter()
            .map(|entry| entry.service_id.as_str())
            .collect();
        assert_eq!(ids, vec!["studio", "kitchen", THIS_DEVICE_ID]);
    }

    #[test]
    fn empty_discovery_only_lists_this_device() {
        let snapshot = state().snapshot();
        assert_eq!(snapshot.sessions.len(), 1);
        assert_eq!(snapshot.sessions[0].service_id, THIS_DEVICE_ID);
        assert_eq!(snapshot.active_service_id, THIS_DEVICE_ID);
    }

    #[test]
    fn preserves_duplicate_names_and_hostnames() {
        let state = state();
        state.refresh(vec![
            discovery("one", "kitchen", "one.local", "192.168.1.2"),
            discovery("two", "kitchen", "two.local", "192.168.1.3"),
        ]);
        let snapshot = state.snapshot();
        let kitchens: Vec<&SessionEntry> = snapshot
            .sessions
            .iter()
            .filter(|entry| entry.display_name == "kitchen")
            .collect();
        assert_eq!(kitchens.len(), 2);
        assert_ne!(kitchens[0].hostname, kitchens[1].hostname);
    }

    #[test]
    fn disables_repeated_selection_while_connecting() {
        let state = state();
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.2",
        )]);
        assert!(state.select("kitchen").unwrap().is_some());
        assert!(state.select("kitchen").unwrap().is_none());
        assert_eq!(
            state.snapshot().connecting_service_id.as_deref(),
            Some("kitchen")
        );
    }

    #[test]
    fn changed_address_requests_a_handoff_to_the_same_service() {
        let state = state();
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.2",
        )]);
        let target = state.select("kitchen").unwrap().unwrap();
        state.confirm("kitchen", &target.base_url);
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.9",
        )]);
        assert_eq!(
            state.snapshot().automatic_action.as_deref(),
            Some("reconnect")
        );
    }

    #[test]
    fn selecting_local_clears_the_remote_memory() {
        let state = state();
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.2",
        )]);
        state.select("kitchen").unwrap();
        state.cancel("kitchen");
        state.select(THIS_DEVICE_ID).unwrap();
        let snapshot = state.snapshot();
        assert!(snapshot.selected_service_id.is_none());
        assert!(snapshot.return_action.is_none());
        assert!(snapshot.automatic_action.is_none());
    }

    #[test]
    fn pins_missing_selection_and_requests_local_fallback() {
        let state = state();
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.2",
        )]);
        let target = state.select("kitchen").unwrap().unwrap();
        state.confirm("kitchen", &target.base_url);
        state.refresh(Vec::new());
        let snapshot = state.snapshot();
        let selected = snapshot
            .sessions
            .iter()
            .find(|entry| entry.service_id == "kitchen")
            .unwrap();
        assert!(!selected.available);
        assert_eq!(snapshot.automatic_action.as_deref(), Some("fallback"));
    }

    #[test]
    fn return_modes_only_rejoin_remembered_service() {
        let state = state();
        state.refresh(vec![discovery(
            "kitchen",
            "kitchen",
            "kitchen.local",
            "192.168.1.2",
        )]);
        let target = state.select("kitchen").unwrap().unwrap();
        state.cancel("kitchen");
        assert_eq!(
            state.snapshot().automatic_action.as_deref(),
            Some("reconnect")
        );
        state.set_return_mode(ReturnMode::StayHere);
        assert!(state.snapshot().automatic_action.is_none());
        state.set_return_mode(ReturnMode::Ask);
        assert_eq!(
            state.snapshot().return_action.unwrap().service_id,
            "kitchen"
        );
        assert_eq!(target.service_id, "kitchen");
    }
}
