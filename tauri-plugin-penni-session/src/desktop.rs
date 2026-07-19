use std::{
    collections::HashMap,
    marker::PhantomData,
    sync::{Arc, Mutex},
};

use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::de::DeserializeOwned;
use tauri::{AppHandle, Runtime, plugin::PluginApi};

use crate::DiscoveryEntry;

const SERVICE_TYPE: &str = "_penni._tcp.local.";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> Result<PenniSession<R>, Box<dyn std::error::Error>> {
    let daemon = ServiceDaemon::new()?;
    let receiver = daemon.browse(SERVICE_TYPE)?;
    let entries = Arc::new(Mutex::new(HashMap::new()));
    let thread_entries = entries.clone();
    std::thread::spawn(move || {
        let mut service_ids = HashMap::new();
        while let Ok(event) = receiver.recv() {
            match event {
                ServiceEvent::ServiceResolved(info) => {
                    let property = |name: &str, fallback: &str| {
                        info.get_property_val_str(name)
                            .filter(|value| !value.is_empty())
                            .unwrap_or(fallback)
                            .to_string()
                    };
                    let hostname = info.get_hostname().trim_end_matches('.').to_string();
                    let discovered_name = info
                        .get_fullname()
                        .strip_suffix(SERVICE_TYPE)
                        .unwrap_or(info.get_fullname())
                        .trim_end_matches('.')
                        .to_string();
                    let service_id = property("id", &hostname);
                    let display_name = property("name", &discovered_name);
                    let mut addresses: Vec<String> = info
                        .get_addresses()
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    addresses.sort();
                    let entry = DiscoveryEntry {
                        service_id: service_id.clone(),
                        display_name,
                        hostname,
                        port: info.get_port(),
                        addresses,
                        ws_path: property("ws", "/ws"),
                        stream_path: property("stream", "/api/stream"),
                        cover_path: property("cover", "/api/cover"),
                        protocol_version: property("protocol", ""),
                    };
                    if let Ok(mut current) = thread_entries.lock() {
                        current.insert(service_id.clone(), entry);
                    }
                    service_ids.insert(info.get_fullname().to_string(), service_id);
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    if let Some(service_id) = service_ids.remove(&fullname)
                        && let Ok(mut current) = thread_entries.lock()
                    {
                        current.remove(&service_id);
                    }
                }
                _ => {}
            }
        }
    });
    Ok(PenniSession {
        entries,
        _daemon: daemon,
        runtime: PhantomData,
    })
}

pub struct PenniSession<R: Runtime> {
    entries: Arc<Mutex<HashMap<String, DiscoveryEntry>>>,
    _daemon: ServiceDaemon,
    runtime: PhantomData<fn() -> R>,
}

impl<R: Runtime> PenniSession<R> {
    pub fn list(&self) -> Vec<DiscoveryEntry> {
        self.entries
            .lock()
            .map(|entries| entries.values().cloned().collect())
            .unwrap_or_default()
    }
}
