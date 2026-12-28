//! GTK3's Wayland IM caches the cursor until the next state commit. WebKitGTK
//! also reports subframe caret positions in frame-local coordinates.
use gtk::prelude::{ObjectExt, WidgetExt};
use std::{cell::Cell, rc::Rc};
use webkit2gtk::{InputMethodContextExt, UserContentManagerExt, WebViewExt};

pub fn attach(view: webkit2gtk::WebView) {
    if std::env::var_os("GTK_IM_MODULE").as_deref() != Some("wayland".as_ref()) {
        return;
    }
    let (Some(manager), Some(context)) = (view.user_content_manager(), view.input_method_context())
    else {
        return;
    };
    let composing = Rc::new(Cell::new(false));
    let started = composing.clone();
    context.connect_preedit_started(move |_| started.set(true));
    let finished = composing.clone();
    context.connect_preedit_finished(move |_| finished.set(false));
    let weak = view.downgrade();
    manager.connect_script_message_received(Some("margatroidCaret"), move |_, message| {
        let (Some(view), Some(value)) = (weak.upgrade(), message.js_value()) else {
            return;
        };
        if composing.get() || !view.has_focus() {
            return;
        }
        let Ok([x, y, h]) = serde_json::from_str::<[i32; 3]>(&value.to_string()) else {
            return;
        };
        let scale = |v: i32| (f64::from(v) * view.zoom_level()).round() as i32;
        let (x, y, h) = (scale(x), scale(y), scale(h));
        if (0..view.allocated_width()).contains(&x)
            && (0..view.allocated_height()).contains(&y)
            && (1..=view.allocated_height()).contains(&h)
        {
            context.notify_cursor_area(x, y, 1, h);
            // Publish GTK's cached rectangle before the first composing key.
            context.reset();
        }
    });
    manager.register_script_message_handler("margatroidCaret");
}
