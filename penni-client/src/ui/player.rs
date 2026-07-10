use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

pub struct PlayerController {
    player: web_sys::HtmlAudioElement,
    pending_loadeddata: Option<Closure<dyn FnMut(web_sys::Event)>>,
}

impl PlayerController {
    pub fn new(player: web_sys::HtmlAudioElement) -> Self {
        Self {
            player,
            pending_loadeddata: None,
        }
    }

    pub fn element(&self) -> &web_sys::HtmlAudioElement {
        &self.player
    }

    pub fn attr_src(&self) -> String {
        self.player.get_attribute("src").unwrap_or_default()
    }

    fn clear_pending_loadeddata(&mut self) {
        if let Some(prev) = self.pending_loadeddata.take() {
            let _ = self
                .player
                .remove_event_listener_with_callback("loadeddata", prev.as_ref().unchecked_ref());
        }
    }

    pub fn set_src_deferred(
        &mut self,
        expected_src: String,
        target_time: f64,
        should_play: bool,
    ) -> Result<(), JsValue> {
        self.clear_pending_loadeddata();

        self.player.set_src(&expected_src);
        self.player.load();

        let player = self.player.clone();
        let expected_src_clone = expected_src.clone();

        let cb = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            let current_attr_src = player.get_attribute("src").unwrap_or_default();
            if current_attr_src != expected_src_clone {
                return;
            }

            player.set_current_time(target_time.max(0.0));
            if should_play {
                let _ = player.play();
            }
        }) as Box<dyn FnMut(web_sys::Event)>);

        self.player
            .add_event_listener_with_callback("loadeddata", cb.as_ref().unchecked_ref())?;

        self.pending_loadeddata = Some(cb);
        Ok(())
    }



    pub fn set_volume(&self, volume: f64) {
        self.player.set_volume(volume.clamp(0.0, 1.0));
    }

    pub fn play(&self) {
        let _ = self.player.play();
    }

    pub fn pause(&self) {
        let _ = self.player.pause();
    }

    pub fn set_current_time(&self, secs: f64) {
        self.player.set_current_time(secs.max(0.0));
    }

    pub fn current_time(&self) -> f64 {
        self.player.current_time().max(0.0)
    }

    pub fn ready_state(&self) -> u16 {
        self.player.ready_state()
    }
}

impl Drop for PlayerController {
    fn drop(&mut self) {
        self.clear_pending_loadeddata();
    }
}
