use tauri::{
    Manager, Runtime,
    plugin::{Builder, TauriPlugin},
};

pub use models::UpdatePayload;

#[cfg(target_os = "android")]
mod mobile;
#[cfg(not(target_os = "android"))]
mod desktop;

mod commands;
mod error;
mod models;

pub use error::{Error, Result};

#[cfg(target_os = "android")]
use mobile::PenniMedia;
#[cfg(not(target_os = "android"))]
use desktop::PenniMedia;

pub trait PenniMediaExt<R: Runtime> {
    fn penni_media(&self) -> &PenniMedia<R>;
}

impl<R: Runtime, T: Manager<R>> PenniMediaExt<R> for T {
    fn penni_media(&self) -> &PenniMedia<R> {
        self.state::<PenniMedia<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("penni-media")
        .invoke_handler(tauri::generate_handler![
            commands::update,
            commands::clear,
            commands::registerListener,
            commands::removeListener,
        ])
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let penni_media = mobile::init(app, api)?;
            #[cfg(not(target_os = "android"))]
            let penni_media = desktop::init(app, api)?;
            app.manage(penni_media);
            Ok(())
        })
        .build()
}
