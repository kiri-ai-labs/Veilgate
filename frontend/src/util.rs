use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

pub fn window() -> web_sys::Window {
    web_sys::window().expect("window")
}

pub fn document() -> web_sys::Document {
    window().document().expect("document")
}

fn local() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

fn session() -> Option<web_sys::Storage> {
    window().session_storage().ok().flatten()
}

pub fn local_get(key: &str) -> Option<String> {
    local()?.get_item(key).ok().flatten()
}

pub fn local_set(key: &str, value: &str) {
    if let Some(s) = local() {
        let _ = s.set_item(key, value);
    }
}

pub fn local_remove(key: &str) {
    if let Some(s) = local() {
        let _ = s.remove_item(key);
    }
}

pub fn session_get(key: &str) -> Option<String> {
    session()?.get_item(key).ok().flatten()
}

pub fn session_set(key: &str, value: &str) {
    if let Some(s) = session() {
        let _ = s.set_item(key, value);
    }
}

pub fn session_remove(key: &str) {
    if let Some(s) = session() {
        let _ = s.remove_item(key);
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    if let Ok(crypto) = window().crypto() {
        let _ = crypto.get_random_values_with_u8_array(&mut buffer);
    }
    buffer.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

pub fn format_with(seconds: f64, date_style: &str, time_style: Option<&str>) -> String {
    let date = js_sys::Date::new(&JsValue::from_f64(seconds * 1000.0));
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &"dateStyle".into(), &date_style.into());
    if let Some(time) = time_style {
        let _ = js_sys::Reflect::set(&options, &"timeStyle".into(), &time.into());
    }
    let locale = js_sys::Array::of1(&"en-US".into());
    let format = js_sys::Intl::DateTimeFormat::new(&locale, &options);
    format
        .format()
        .call1(&JsValue::NULL, &date)
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

pub fn format_date(seconds: f64) -> String {
    format_with(seconds, "medium", Some("short"))
}

pub fn confirm(message: &str) -> bool {
    window().confirm_with_message(message).unwrap_or(false)
}

pub fn iso_minutes() -> String {
    let iso: String = js_sys::Date::new_0().to_iso_string().into();
    iso.chars().take(16).collect::<String>().replace('T', " ")
}

pub async fn sleep(ms: u32) {
    gloo_timers::future::TimeoutFuture::new(ms).await;
}

pub async fn copy_text(text: &str) -> bool {
    let navigator = window().navigator();
    if let Ok(clipboard) = js_sys::Reflect::get(&navigator, &"clipboard".into()) {
        if !clipboard.is_undefined() && window().is_secure_context() {
            if let Ok(write) = js_sys::Reflect::get(&clipboard, &"writeText".into())
                .and_then(|f| f.dyn_into::<js_sys::Function>())
            {
                if let Ok(promise) = write.call1(&clipboard, &JsValue::from_str(text)) {
                    if JsFuture::from(js_sys::Promise::from(promise)).await.is_ok() {
                        return true;
                    }
                }
            }
        }
    }
    let doc = document();
    let Ok(area) = doc.create_element("textarea") else {
        return false;
    };
    let _ = area.set_attribute("style", "position:fixed;top:-1000px;opacity:0");
    let _ = js_sys::Reflect::set(&area, &"value".into(), &text.into());
    let Some(body) = doc.body() else { return false };
    let _ = body.append_child(&area);
    if let Some(input) = area.dyn_ref::<web_sys::HtmlElement>() {
        let _ = js_sys::Reflect::get(input, &"select".into())
            .and_then(|f| f.dyn_into::<js_sys::Function>())
            .and_then(|f| f.call0(input));
    }
    let copied = js_sys::Reflect::get(&doc, &"execCommand".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
        .and_then(|f| f.call1(&doc, &"copy".into()))
        .map(|v| v.as_bool().unwrap_or(false))
        .unwrap_or(false);
    area.remove();
    copied
}

pub fn download(file_name: &str, content: &str, mime: &str) {
    let parts = js_sys::Array::of1(&JsValue::from_str(content));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(&format!("{mime};charset=utf-8"));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &options) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    if let Ok(link) = document().create_element("a") {
        let _ = link.set_attribute("href", &url);
        let _ = link.set_attribute("download", file_name);
        if let Some(link) = link.dyn_ref::<web_sys::HtmlElement>() {
            link.click();
        }
    }
    wasm_bindgen_futures::spawn_local(async move {
        sleep(1000).await;
        let _ = web_sys::Url::revoke_object_url(&url);
    });
}

pub fn element_by_id(id: &str) -> Option<web_sys::HtmlElement> {
    document().get_element_by_id(id)?.dyn_into().ok()
}

pub fn scroll_to_bottom(id: &str) {
    if let Some(el) = element_by_id(id) {
        el.set_scroll_top(el.scroll_height());
    }
}

pub fn set_theme_attr(theme: Option<&str>) {
    if let Some(root) = document().document_element() {
        match theme {
            Some(t) => {
                let _ = root.set_attribute("data-theme", t);
            }
            None => {
                let _ = root.remove_attribute("data-theme");
            }
        }
    }
}

pub fn day_back(offset: u32) -> (String, &'static str) {
    const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let date = js_sys::Date::new(&JsValue::from_f64(
        js_sys::Date::now() - f64::from(offset) * 86_400_000.0,
    ));
    let key = format!(
        "{:04}-{:02}-{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    );
    (key, NAMES[date.get_day() as usize % 7])
}

pub fn timezone_offset_minutes() -> i32 {
    -(js_sys::Date::new_0().get_timezone_offset() as i32)
}

pub fn clock(at_ms: f64) -> String {
    js_sys::Date::new(&JsValue::from_f64(at_ms))
        .to_locale_time_string("en-GB")
        .into()
}

pub fn object_url(bytes: &[u8], mime: &str) -> Option<String> {
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array);
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

pub fn revoke_object_url(url: &str) {
    let _ = web_sys::Url::revoke_object_url(url);
}

pub fn click_element(id: &str) {
    if let Some(el) = element_by_id(id) {
        el.click();
    }
}
