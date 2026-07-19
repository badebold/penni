use serde::{Deserialize, de::DeserializeOwned};
use tauri::{
    AppHandle, Runtime,
    plugin::{PluginApi, PluginHandle},
};

use crate::DiscoveryEntry;

const PLUGIN_IDENTIFIER: &str = "dk.badebold.penni.session";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileSessions {
    sessions: Vec<DiscoveryEntry>,
}

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<PenniSession<R>, Box<dyn std::error::Error>> {
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "SessionPlugin")?;
    handle.run_mobile_plugin::<()>("startDiscovery", ())?;
    Ok(PenniSession(handle))
}

pub struct PenniSession<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> PenniSession<R> {
    pub fn list(&self) -> Vec<DiscoveryEntry> {
        self.0
            .run_mobile_plugin::<MobileSessions>("listSessions", ())
            .map(|result| result.sessions)
            .unwrap_or_default()
    }
}
