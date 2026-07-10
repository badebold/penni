use std::marker::PhantomData;

use serde::de::DeserializeOwned;
use tauri::{AppHandle, Runtime, ipc::Channel, plugin::PluginApi};

use crate::Result;
use crate::models::UpdatePayload;

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> Result<PenniMedia<R>> {
    Ok(PenniMedia(PhantomData))
}

pub struct PenniMedia<R: Runtime>(PhantomData<fn() -> R>);

impl<R: Runtime> PenniMedia<R> {
    pub fn update(&self, _payload: UpdatePayload) -> Result<()> {
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        Ok(())
    }

    pub fn register_listener(&self, _event: String, _handler: Channel) -> Result<()> {
        Ok(())
    }

    pub fn remove_listener(&self, _event: String, _channel_id: u32) -> Result<()> {
        Ok(())
    }
}
