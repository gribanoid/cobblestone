// SPDX-License-Identifier: MIT

use dioxus::prelude::*;

use crate::backend::SharedBackend;

#[component]
pub(crate) fn AttachmentView(path: String) -> Element {
    let backend = use_context::<SharedBackend>();
    let mut failed = use_signal(|| false);
    let resource = use_resource({
        let path = path.clone();
        move || {
            let backend = backend.clone();
            let path = path.clone();
            async move { backend.attachment_src(&path).await }
        }
    });
    let source = resource.read();
    let pdf = path.to_ascii_lowercase().ends_with(".pdf");
    rsx! {
        section { class: "attachment-view", aria_label: "{path}",
            match source.as_ref() {
                None => rsx! { p { role: "status", "Loading file…" } },
                Some(Err(error)) => rsx! { p { role: "alert", "{error}" } },
                Some(Ok(src)) if pdf => rsx! {
                    object { data: "{src}", r#type: "application/pdf", aria_label: "{path}",
                        a { href: "{src}", download: "{path.rsplit('/').next().unwrap_or(&path)}", "Download PDF" }
                    }
                },
                Some(Ok(_)) if failed() => rsx! { p { role: "alert", "Could not display {path}" } },
                Some(Ok(src)) => rsx! { img { src: "{src}", alt: "{path}", onerror: move |_| failed.set(true) } },
            }
        }
    }
}
