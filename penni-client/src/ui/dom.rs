use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub struct Dom {
    pub document: web_sys::Document,
    pub player: web_sys::HtmlAudioElement,
    pub player_menu: web_sys::HtmlElement,
    pub playlist_btn: web_sys::HtmlElement,
    pub playlist_menu: web_sys::HtmlElement,
    pub playlist_menu_list: web_sys::HtmlElement,
    pub track_title: web_sys::HtmlElement,
    pub track_artist: web_sys::HtmlElement,
    pub track_album: web_sys::HtmlElement,
    pub cover: web_sys::HtmlImageElement,
    pub progress: web_sys::HtmlInputElement,
    pub time_elapsed: web_sys::HtmlElement,
    pub time_total: web_sys::HtmlElement,
    pub prev_btn: web_sys::HtmlElement,
    pub play_btn: web_sys::HtmlElement,
    pub next_btn: web_sys::HtmlElement,
    pub settings_menu_btn: web_sys::HtmlElement,
    pub settings_menu: web_sys::HtmlElement,
    pub connection_status: web_sys::HtmlElement,
    pub shuffle_toggle: web_sys::HtmlInputElement,
    pub repeat_select: web_sys::HtmlSelectElement,
    pub play_here_toggle: web_sys::HtmlInputElement,
    pub volume_slider: web_sys::HtmlInputElement,
    pub config_menu: web_sys::HtmlElement,
    pub config_url: web_sys::HtmlInputElement,
    pub config_username: web_sys::HtmlInputElement,
    pub config_password: web_sys::HtmlInputElement,
    pub config_submit: web_sys::HtmlElement,
    pub config_status: web_sys::HtmlElement,
}

fn by_id<T: JsCast>(document: &web_sys::Document, id: &str) -> Result<T, JsValue> {
    document
        .get_element_by_id(id)
        .ok_or_else(|| JsValue::from_str(&format!("missing element with id {id}")))?
        .dyn_into::<T>()
        .map_err(|_| JsValue::from_str(&format!("element with id {id} has wrong type")))
}

impl Dom {
    pub fn new() -> Result<Self, JsValue> {
        let document = web_sys::window()
            .ok_or_else(|| JsValue::from_str("no window"))?
            .document()
            .ok_or_else(|| JsValue::from_str("no document"))?;

        Ok(Self {
            player: by_id(&document, "player")?,
            player_menu: by_id(&document, "player_menu")?,
            playlist_btn: by_id(&document, "playlist_btn")?,
            playlist_menu: by_id(&document, "playlist_menu")?,
            playlist_menu_list: by_id(&document, "playlist_menu_list")?,
            track_title: by_id(&document, "track_title")?,
            track_artist: by_id(&document, "track_artist")?,
            track_album: by_id(&document, "track_album")?,
            cover: by_id(&document, "cover")?,
            prev_btn: by_id(&document, "prev_btn")?,
            play_btn: by_id(&document, "play_btn")?,
            next_btn: by_id(&document, "next_btn")?,
            progress: by_id(&document, "progress")?,
            time_elapsed: by_id(&document, "time_elapsed")?,
            time_total: by_id(&document, "time_total")?,
            settings_menu_btn: by_id(&document, "settings_menu_btn")?,
            settings_menu: by_id(&document, "settings_menu")?,
            connection_status: by_id(&document, "connection_status")?,
            shuffle_toggle: by_id(&document, "shuffle_toggle")?,
            repeat_select: by_id(&document, "repeat_select")?,
            play_here_toggle: by_id(&document, "play_here_toggle")?,
            volume_slider: by_id(&document, "volume_slider")?,
            config_menu: by_id(&document, "config_menu")?,
            config_url: by_id(&document, "config_url")?,
            config_username: by_id(&document, "config_username")?,
            config_password: by_id(&document, "config_password")?,
            config_submit: by_id(&document, "config_submit")?,
            config_status: by_id(&document, "config_status")?,
            document,
        })
    }
}
