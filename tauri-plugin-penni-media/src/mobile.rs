use serde::{Serialize, de::DeserializeOwned};
use tauri::{
    AppHandle, Runtime,
    ipc::Channel,
    plugin::{PluginApi, PluginHandle},
};

use crate::Result;
use crate::models::UpdatePayload;

#[derive(Serialize)]
struct RegisterListenerPayload {
    event: String,
    handler: Channel,
}

#[derive(Serialize)]
struct RemoveListenerPayload {
    event: String,
    #[serde(rename = "channelId")]
    channel_id: u32,
}

const PLUGIN_IDENTIFIER: &str = "dk.badebold.penni.media";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<PenniMedia<R>> {
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "MediaPlugin")?;
    Ok(PenniMedia(handle))
}

pub struct PenniMedia<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> PenniMedia<R> {
    pub fn update(&self, payload: UpdatePayload) -> Result<()> {
        self.0.run_mobile_plugin("update", payload).map_err(Into::into)
    }

    pub fn clear(&self) -> Result<()> {
        self.0.run_mobile_plugin("clear", ()).map_err(Into::into)
    }

    pub fn register_listener(&self, event: String, handler: Channel) -> Result<()> {
        self.0
            .run_mobile_plugin("registerListener", RegisterListenerPayload { event, handler })
            .map_err(Into::into)
    }

    pub fn remove_listener(&self, event: String, channel_id: u32) -> Result<()> {
        self.0
            .run_mobile_plugin("removeListener", RemoveListenerPayload { event, channel_id })
            .map_err(Into::into)
    }
}
