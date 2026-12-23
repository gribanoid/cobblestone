const controller = new AbortController();
document.addEventListener("click", event => {
  const link = event.target.closest?.("#reading-view a.cb-wikilink[data-slug]");
  if (!link) return;
  event.preventDefault();
  event.stopPropagation();
  dioxus.send({
    slug: link.dataset.slug,
    fragment: link.dataset.fragment ?? null,
    editor_revision: Number(link.closest("#reading-view").dataset.revision),
  });
}, { capture: true, signal: controller.signal });
try { await dioxus.recv(); } finally { controller.abort(); }
