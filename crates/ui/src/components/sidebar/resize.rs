// SPDX-License-Identifier: MIT

use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct SidebarWidth {
    viewport: i32,
    preferred: Option<i32>,
}

impl Default for SidebarWidth {
    fn default() -> Self {
        Self {
            viewport: 1024,
            preferred: None,
        }
    }
}

impl SidebarWidth {
    fn min(self) -> i32 {
        (self.viewport * 30 / 100).min(196)
    }

    fn max(self) -> i32 {
        (self.viewport * 42 / 100).min(480)
    }

    pub(super) fn pixels(self) -> i32 {
        self.preferred
            .unwrap_or_else(|| (self.viewport / 3).min(292))
            .clamp(self.min(), self.max())
    }

    fn dragged(self, pointer_x: f64, offset: i32) -> i32 {
        (pointer_x.round() as i32 - offset).clamp(self.min(), self.max())
    }

    fn save(self) {
        let eval = document::eval(
            r#"const width = await dioxus.recv();
            try {
                if (width === null) localStorage.removeItem("cb-sidebar-width");
                else localStorage.setItem("cb-sidebar-width", String(width));
            } catch (_) {}"#,
        );
        let _ = eval.send(self.preferred);
    }
}

#[component]
pub(super) fn SidebarDivider(mut size: Signal<SidebarWidth>) -> Element {
    let mut drag = use_signal(|| None::<(i32, i32)>);
    let listener = use_hook(move || {
        let mut eval = document::eval(
            r#"const controller = new AbortController();
            const { signal } = controller;
            let stored;
            try { stored = Number(localStorage.getItem("cb-sidebar-width")); } catch (_) {}
            dioxus.send(Number.isInteger(stored) && stored > 0 && stored <= 480 ? stored : null);
            const measure = () => dioxus.send(window.innerWidth);
            measure();
            window.addEventListener("resize", measure, {signal});
            document.addEventListener("pointerdown", event => {
                if (event.isPrimary && event.button === 0 && event.target.id === "sidebar-divider") {
                    event.target.setPointerCapture(event.pointerId);
                }
            }, {capture: true, signal});
            try { await dioxus.recv(); } finally { controller.abort(); }"#,
        );
        spawn(async move {
            if let Ok(preferred) = eval.recv::<Option<i32>>().await {
                size.write().preferred = preferred;
            }
            while let Ok(viewport) = eval.recv::<i32>().await {
                size.write().viewport = viewport;
            }
        });
        eval
    });
    use_drop(move || {
        let _ = listener.send(());
    });

    let current = *size.read();
    let mut resize = move |event: &PointerEvent| {
        if let Some((id, offset)) = *drag.peek()
            && id == event.pointer_id()
        {
            let size_now = *size.peek();
            let width = size_now.dragged(event.client_coordinates().x, offset);
            if width != size_now.pixels() {
                size.write().preferred = Some(width);
            }
        }
    };
    let mut finish = move |event: PointerEvent| {
        if drag.peek().is_some_and(|(id, _)| id == event.pointer_id()) {
            drag.set(None);
            size.peek().save();
        }
    };
    rsx! {
        div {
            id: "sidebar-divider", class: "sidebar-divider", role: "separator", tabindex: "0",
            aria_label: "Resize sidebar", aria_orientation: "vertical", aria_controls: "vault-sidebar",
            aria_valuemin: current.min(), aria_valuemax: current.max(), aria_valuenow: current.pixels(),
            aria_valuetext: "{current.pixels()} pixels",
            title: "Drag or use arrow keys to resize. Double-click to reset.",
            "data-resizing": "{drag.read().is_some()}",
            onpointerdown: move |event| {
                if event.is_primary() && event.trigger_button() == Some(MouseButton::Primary) {
                    let offset = event.client_coordinates().x.round() as i32 - size.peek().pixels();
                    drag.set(Some((event.pointer_id(), offset)));
                }
            },
            onpointermove: move |event| {
                if event.held_buttons().contains(MouseButton::Primary) {
                    resize(&event);
                } else {
                    finish(event);
                }
            },
            onpointerup: move |event| {
                resize(&event);
                finish(event);
            },
            onlostpointercapture: finish,
            onpointercancel: finish,
            ondoubleclick: move |_| {
                size.write().preferred = None;
                size.peek().save();
            },
            onkeydown: move |event| {
                let step = if event.modifiers().shift() { 32 } else { 8 };
                let width = match event.key() {
                    Key::ArrowLeft => Some((current.pixels() - step).max(current.min())),
                    Key::ArrowRight => Some((current.pixels() + step).min(current.max())),
                    Key::Home => Some(current.min()),
                    Key::End => Some(current.max()),
                    Key::Enter => None,
                    _ => return,
                };
                event.prevent_default();
                event.stop_propagation();
                size.write().preferred = width;
                size.peek().save();
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ending_a_fast_drag_uses_the_release_position_and_original_grip() {
        let mut size = SidebarWidth::default();
        let offset = 291 - size.pixels();
        size.preferred = Some(size.dragged(301.0, offset));
        assert_eq!(size.dragged(371.0, offset), 372);
        assert_eq!(size.dragged(-10.0, offset), size.min());
        assert_eq!(size.dragged(1024.0, offset), size.max());
    }

    #[test]
    fn sidebar_adapts_to_small_windows_without_losing_the_preferred_width() {
        let mut size = SidebarWidth::default();
        assert_eq!(size.pixels(), 292);
        size.preferred = Some(415);
        size.viewport = 640;
        assert_eq!(size.pixels(), 268);
        size.viewport = 1440;
        assert_eq!(size.pixels(), 415);
        size.preferred = Some(1);
        assert_eq!(size.pixels(), 196);
        size.viewport = 390;
        size.preferred = None;
        assert_eq!(size.pixels(), 130);
    }
}
