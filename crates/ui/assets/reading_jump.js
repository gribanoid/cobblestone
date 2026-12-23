const [revision, target] = await dioxus.recv();
await new Promise(requestAnimationFrame);
const view = document.getElementById("reading-view");
if (!view || Number(view.dataset.revision) !== revision) return;

const normalize = text => text.normalize().trim().replace(/\s+/gu, " ").toLowerCase();
const find = (selector, matches) => Array.from(view.querySelectorAll(selector)).find(matches);
let element;
if (target.Heading) {
  const name = normalize(target.Heading);
  element = find("h1,h2,h3,h4,h5,h6", heading => normalize(heading.textContent) === name);
  if (!element && normalize(document.getElementById("note-title").value) === name) element = view;
} else if (target.Block) {
  const marker = find("[data-cb-block]", node => node.dataset.cbBlock === target.Block);
  element = marker?.closest("p,li,blockquote,h1,h2,h3,h4,h5,h6");
  if (element?.matches("p") && !element.textContent.trim() && element.children.length === 1) {
    element = element.previousElementSibling;
  }
} else if (target.Backlink) {
  const link = find("a.cb-wikilink", node => node.dataset.slug === target.Backlink);
  element = link?.closest("p,li,blockquote,tr") ?? link;
} else if (target === "Top") {
  element = view;
}

view.querySelector(".cb-link-target")?.classList.remove("cb-link-target");
if (!element || element === view) {
  view.scrollTop = 0;
} else {
  element.scrollIntoView({ block: "center", inline: "nearest" });
  element.classList.add("cb-link-target");
}
dioxus.send(Boolean(element));
