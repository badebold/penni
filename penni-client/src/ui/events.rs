use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub struct EventHandle {
    target: web_sys::EventTarget,
    event_type: &'static str,
    closure: Closure<dyn FnMut(web_sys::Event)>,
}

impl EventHandle {
    pub fn new<F>(
        target: &web_sys::EventTarget,
        event_type: &'static str,
        mut handler: F,
    ) -> Result<Self, JsValue>
    where
        F: 'static + FnMut(web_sys::Event),
    {
        let closure = Closure::wrap(
            Box::new(move |e: web_sys::Event| handler(e)) as Box<dyn FnMut(web_sys::Event)>
        );

        target.add_event_listener_with_callback(event_type, closure.as_ref().unchecked_ref())?;

        Ok(Self {
            target: target.clone(),
            event_type,
            closure,
        })
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback(
            self.event_type,
            self.closure.as_ref().unchecked_ref(),
        );
    }
}
