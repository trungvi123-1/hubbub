//! Photos on the full screen.

use hubbub_protocol::file::FileInfo;
use leptos::prelude::*;
use web_sys::KeyboardEvent;

use crate::{
    state::use_app,
    ui::{Dialog, Glyph, Icon},
};

#[component]
pub fn Photos(files: Vec<FileInfo>, at: usize) -> impl IntoView {
    let app = use_app();
    let count = files.len();
    let at = RwSignal::new(at.min(count.saturating_sub(1)));
    let files = StoredValue::new(files);
    let step = move |by: isize| at.update(|a| *a = (*a as isize + by).rem_euclid(count as isize) as usize);
    let keys =
        window_event_listener(leptos::ev::keydown, move |event: KeyboardEvent| match event.key().as_str() {
            "ArrowLeft" if count > 1 => step(-1),
            "ArrowRight" if count > 1 => step(1),
            _ => {}
        });
    on_cleanup(move || keys.remove());
    let file = move || files.with_value(|f| f.get(at.get()).cloned());
    view! {
        <Dialog title=t!("Photo") kind="photo" on_close=move |()| app.overlay.set(None)>
            {move || file().map(|file| {
                let url = format!("/api/files/{}", file.id);
                view! {
                    <figure>
                        <img src=url.clone() alt=file.name.clone() width=file.width.unwrap_or(800) height=file.height.unwrap_or(600)/>
                        <figcaption>
                            <span>{file.name.clone()}</span>
                            <a class="btn" href=url download=file.name.clone()><Glyph icon=Icon::Download/>{t!("Download")}</a>
                        </figcaption>
                    </figure>
                }
            })}
            <Show when=move || (count > 1)>
                <button type="button" class="icon-btn turn left" aria-label=t!("Previous photo") on:click=move |_| step(-1)>
                    <Glyph icon=Icon::Back/>
                </button>
                <button type="button" class="icon-btn turn right" aria-label=t!("Next photo") on:click=move |_| step(1)>
                    <Glyph icon=Icon::Right/>
                </button>
            </Show>
        </Dialog>
    }
}
