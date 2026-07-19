use serde::{Deserialize, Serialize};
use tauri::{
    Manager, Runtime,
    plugin::{Builder, TauriPlugin},
};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryEntry {
    pub service_id: String,
    pub display_name: String,
    pub hostname: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub ws_path: String,
    pub stream_path: String,
    pub cover_path: String,
    pub protocol_version: String,
}

#[cfg(not(target_os = "android"))]
use desktop::PenniSession;
#[cfg(target_os = "android")]
use mobile::PenniSession;

pub trait PenniSessionExt<R: Runtime> {
    fn penni_session(&self) -> &PenniSession<R>;
}

impl<R: Runtime, T: Manager<R>> PenniSessionExt<R> for T {
    fn penni_session(&self) -> &PenniSession<R> {
        self.state::<PenniSession<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("penni-session")
        .setup(|app, api| {
            #[cfg(not(target_os = "android"))]
            let session = desktop::init(app, api)?;
            #[cfg(target_os = "android")]
            let session = mobile::init(app, api)?;
            app.manage(session);
            Ok(())
        })
        .build()
}
