use tauri::{AppHandle, Runtime, command, ipc::Channel};

use crate::PenniMediaExt;
use crate::Result;
use crate::models::UpdatePayload;

#[command]
pub(crate) async fn update<R: Runtime>(app: AppHandle<R>, payload: UpdatePayload) -> Result<()> {
    app.penni_media().update(payload)
}

#[command]
pub(crate) async fn clear<R: Runtime>(app: AppHandle<R>) -> Result<()> {
    app.penni_media().clear()
}

// Tauri's mobile plugin base class provides `registerListener`/`removeListener`
// natively, but the Rust side must explicitly re-expose them (mismatched
// invoke command otherwise fails with "Command not found") for
// `addPluginListener` on the JS side to reach it.
#[command]
#[allow(non_snake_case)]
pub(crate) async fn registerListener<R: Runtime>(
    app: AppHandle<R>,
    event: String,
    handler: Channel,
) -> Result<()> {
    app.penni_media().register_listener(event, handler)
}

#[command]
#[allow(non_snake_case)]
pub(crate) async fn removeListener<R: Runtime>(
    app: AppHandle<R>,
    event: String,
    channel_id: u32,
) -> Result<()> {
    app.penni_media().remove_listener(event, channel_id)
}
