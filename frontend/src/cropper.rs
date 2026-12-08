use dioxus::prelude::*;
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, HtmlImageElement};

use crate::util::document;

const STAGE: f64 = 240.0;
const MAX_ZOOM: f64 = 4.0;
const KEY_STEP: f64 = 10.0;

fn cover(natural: (f64, f64), zoom: f64) -> (f64, f64) {
    let scale = STAGE / natural.0.min(natural.1) * zoom;
    (natural.0 * scale, natural.1 * scale)
}

fn clamp(position: (f64, f64), natural: (f64, f64), zoom: f64) -> (f64, f64) {
    let (width, height) = cover(natural, zoom);
    (
        position.0.clamp(STAGE - width, 0.0),
        position.1.clamp(STAGE - height, 0.0),
    )
}

#[component]
pub fn AvatarCropper(
    source: String,
    output_size: u32,
    saving: bool,
    save_error: String,
    on_cancel: EventHandler<()>,
    on_save: EventHandler<String>,
) -> Element {
    let mut image = use_signal(|| None::<HtmlImageElement>);
    let mut natural = use_signal(|| (1.0, 1.0));
    let mut error = use_signal(String::new);
    let mut zoom = use_signal(|| 1.0f64);
    let mut position = use_signal(|| (0.0f64, 0.0f64));
    let mut drag = use_signal(|| None::<((f64, f64), (f64, f64))>);

    let src = source.clone();
    use_hook(move || {
        let element = HtmlImageElement::new().expect("image");
        let loaded = element.clone();
        let onload = Closure::<dyn FnMut()>::new(move || {
            let size = (
                f64::from(loaded.natural_width()),
                f64::from(loaded.natural_height()),
            );
            let shown = cover(size, 1.0);
            natural.set(size);
            position.set(((STAGE - shown.0) / 2.0, (STAGE - shown.1) / 2.0));
            image.set(Some(loaded.clone()));
        });
        let onerror = Closure::<dyn FnMut()>::new(move || {
            error.set("That file is not an image this browser can read.".into())
        });
        element.set_onload(Some(onload.as_ref().unchecked_ref()));
        element.set_onerror(Some(onerror.as_ref().unchecked_ref()));
        onload.forget();
        onerror.forget();
        element.set_src(&src);
    });

    let change_zoom = move |next: f64| {
        if image.peek().is_none() {
            return;
        }
        let scale = next.clamp(1.0, MAX_ZOOM);
        let ratio = scale / *zoom.peek();
        let centre = STAGE / 2.0;
        let (x, y) = *position.peek();
        position.set(clamp(
            (centre - (centre - x) * ratio, centre - (centre - y) * ratio),
            *natural.peek(),
            scale,
        ));
        zoom.set(scale);
    };
    let mut change_zoom = change_zoom;

    let save = move |_| {
        let Some(img) = image.peek().clone() else {
            return;
        };
        let size = *natural.peek();
        let shown = cover(size, *zoom.peek());
        let factor = size.0 / shown.0;
        let (x, y) = *position.peek();
        let canvas: HtmlCanvasElement = document()
            .create_element("canvas")
            .expect("canvas")
            .unchecked_into();
        canvas.set_width(output_size);
        canvas.set_height(output_size);
        let Some(context) = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok())
        else {
            error.set("This browser cannot resize images.".into());
            return;
        };
        let _ = context
            .draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
                &img,
                -x * factor,
                -y * factor,
                STAGE * factor,
                STAGE * factor,
                0.0,
                0.0,
                f64::from(output_size),
                f64::from(output_size),
            );
        let quality = wasm_bindgen::JsValue::from_f64(0.86);
        let webp = canvas
            .to_data_url_with_type_and_encoder_options("image/webp", &quality)
            .unwrap_or_default();
        let data = if webp.starts_with("data:image/webp") {
            webp
        } else {
            canvas
                .to_data_url_with_type_and_encoder_options("image/jpeg", &quality)
                .unwrap_or_default()
        };
        on_save.call(data);
    };

    let (width, height) = cover(natural(), zoom());
    let (px, py) = position();
    let message = if error().is_empty() {
        save_error.clone()
    } else {
        error()
    };
    let ready = image().is_some();

    rsx! {
        div {
            class: "modal-backdrop cropper-backdrop",
            role: "presentation",
            onmousedown: move |_| if !saving { on_cancel.call(()) },
            onkeydown: move |e| if e.key() == Key::Escape { e.stop_propagation(); if !saving { on_cancel.call(()) } },
            onpointermove: move |e| {
                if let Some((start, from)) = drag() {
                    let p = e.client_coordinates();
                    position.set(clamp((from.0 + p.x - start.0, from.1 + p.y - start.1), natural(), zoom()));
                }
            },
            onpointerup: move |_| drag.set(None),
            div { style: "display:contents", onmousedown: move |e| e.stop_propagation(),
                section { class: "confirm-modal cropper-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "cropper-title",
                    span { class: "eyebrow", "PROFILE PICTURE" }
                    h2 { id: "cropper-title", "Adjust your picture" }
                    p { "Drag to move it, and zoom to choose how much fits in the circle." }
                    div {
                        class: if drag().is_some() { "crop-stage dragging" } else { "crop-stage" },
                        tabindex: "0",
                        "aria-label": "Picture position. Use the arrow keys to move it.",
                        onpointerdown: move |e| {
                            if ready {
                                let p = e.client_coordinates();
                                drag.set(Some(((p.x, p.y), position())));
                            }
                        },
                        onwheel: move |e| {
                            let dy = e.delta().strip_units().y;
                            change_zoom(zoom() * if dy < 0.0 { 1.08 } else { 1.0 / 1.08 });
                        },
                        onkeydown: move |e| {
                            let (x, y) = position();
                            let moved = match e.key() {
                                Key::ArrowLeft => Some((x + KEY_STEP, y)),
                                Key::ArrowRight => Some((x - KEY_STEP, y)),
                                Key::ArrowUp => Some((x, y + KEY_STEP)),
                                Key::ArrowDown => Some((x, y - KEY_STEP)),
                                _ => None,
                            };
                            if let Some(next) = moved {
                                e.prevent_default();
                                position.set(clamp(next, natural(), zoom()));
                            }
                            if let Key::Character(c) = e.key() {
                                if c == "+" || c == "=" { change_zoom(zoom() + 0.2); }
                                if c == "-" { change_zoom(zoom() - 0.2); }
                            }
                        },
                        if ready {
                            img { src: "{source}", alt: "", draggable: "false", style: "width:{width}px;height:{height}px;transform:translate({px}px,{py}px)" }
                        }
                        span { class: "crop-ring", "aria-hidden": "true" }
                    }
                    label { class: "crop-zoom",
                        svg { view_box: "0 0 24 24", "aria-hidden": "true", dangerous_inner_html: "<circle cx=\"12\" cy=\"12\" r=\"4\"/>" }
                        input { r#type: "range", min: "1", max: "{MAX_ZOOM}", step: "0.01", value: "{zoom()}", "aria-label": "Zoom", disabled: !ready, oninput: move |e| change_zoom(e.value().parse().unwrap_or(1.0)) }
                        svg { view_box: "0 0 24 24", "aria-hidden": "true", dangerous_inner_html: "<circle cx=\"12\" cy=\"12\" r=\"8\"/>" }
                    }
                    if !message.is_empty() { div { class: "error-box", role: "alert", span { "{message}" } } }
                    div { class: "modal-actions",
                        button { class: "cancel-button", r#type: "button", onclick: move |_| on_cancel.call(()), disabled: saving, "Cancel" }
                        button { class: "send-button", r#type: "button", onclick: save, disabled: !ready || saving, if saving { "Saving…" } else { "Save picture" } }
                    }
                }
            }
        }
    }
}
