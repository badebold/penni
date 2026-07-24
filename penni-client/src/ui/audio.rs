use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::prelude::*;

#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    Ready,
    Progress {
        track_id: String,
        generation: u64,
        position_secs: f64,
    },
    Finished {
        track_id: String,
        generation: u64,
    },
    Error(String),
}

pub struct AudioEngine {
    api: Option<JsValue>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let api = web_sys::window().and_then(|window| {
            Reflect::get(&window, &JsValue::from_str("penniAudio"))
                .ok()
                .filter(|value| !value.is_undefined() && !value.is_null())
        });
        Self { api }
    }

    pub fn available(&self) -> bool {
        self.api.is_some()
    }

    pub fn install(&self) -> Result<(), JsValue> {
        self.call("install", &[]).map(|_| ())
    }

    pub fn start(
        &self,
        track_id: &str,
        url: &str,
        next_track_id: Option<&str>,
        next_url: Option<&str>,
        generation: u64,
        offset: f64,
        playing: bool,
    ) -> Result<(), JsValue> {
        let message = Object::new();
        set(&message, "trackId", track_id)?;
        set(&message, "url", url)?;
        set(&message, "generation", generation as f64)?;
        set(&message, "offset", offset.max(0.0))?;
        set(&message, "playing", playing)?;
        if let Some(value) = next_track_id {
            set(&message, "nextTrackId", value)?;
        }
        if let Some(value) = next_url {
            set(&message, "nextUrl", value)?;
        }
        self.call("start", &[message.into()]).map(|_| ())
    }

    pub fn play(&self) -> Result<(), JsValue> {
        self.call("play", &[]).map(|_| ())
    }

    pub fn queue_next(&self, track_id: &str, url: &str, generation: u64) -> Result<(), JsValue> {
        let message = Object::new();
        set(&message, "trackId", track_id)?;
        set(&message, "url", url)?;
        set(&message, "generation", generation as f64)?;
        self.call("queueNext", &[message.into()]).map(|_| ())
    }

    pub fn retag_current(&self, track_id: &str, generation: u64) -> Result<(), JsValue> {
        let message = Object::new();
        set(&message, "type", "retag")?;
        set(&message, "trackId", track_id)?;
        set(&message, "generation", generation as f64)?;
        self.call("post", &[message.into()]).map(|_| ())
    }

    pub fn pause(&self) -> Result<(), JsValue> {
        self.call("pause", &[]).map(|_| ())
    }

    pub fn reset(&self) -> Result<(), JsValue> {
        self.call("reset", &[]).map(|_| ())
    }

    pub fn set_volume(&self, value: f64) -> Result<(), JsValue> {
        self.call("volume", &[JsValue::from_f64(value.clamp(0.0, 1.0))])
            .map(|_| ())
    }

    pub fn position(&self) -> f64 {
        self.api
            .as_ref()
            .and_then(|api| Reflect::get(api, &JsValue::from_str("position")).ok())
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0)
    }

    fn call(&self, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let api = self
            .api
            .as_ref()
            .ok_or_else(|| JsValue::from_str("WebCodecs audio engine unavailable"))?;
        let function = Reflect::get(api, &JsValue::from_str(name))?.dyn_into::<Function>()?;
        let arguments = Array::new();
        for argument in args {
            arguments.push(argument);
        }
        function.apply(api, &arguments)
    }
}

pub fn event_from_detail(detail: &JsValue) -> Option<AudioEvent> {
    let kind = string(detail, "type")?;
    match kind.as_str() {
        "ready" => Some(AudioEvent::Ready),
        "progress" => Some(AudioEvent::Progress {
            track_id: string(detail, "trackId")?,
            generation: number(detail, "generation")? as u64,
            position_secs: number(detail, "position")?,
        }),
        "finished" => Some(AudioEvent::Finished {
            track_id: string(detail, "trackId")?,
            generation: number(detail, "generation")? as u64,
        }),
        "error" => Some(AudioEvent::Error(
            string(detail, "message").unwrap_or_else(|| "audio engine error".to_string()),
        )),
        _ => None,
    }
}

fn set(object: &Object, key: &str, value: impl Into<JsValue>) -> Result<(), JsValue> {
    Reflect::set(object, &JsValue::from_str(key), &value.into()).map(|_| ())
}

fn string(value: &JsValue, key: &str) -> Option<String> {
    Reflect::get(value, &JsValue::from_str(key))
        .ok()?
        .as_string()
}

fn number(value: &JsValue, key: &str) -> Option<f64> {
    Reflect::get(value, &JsValue::from_str(key)).ok()?.as_f64()
}
