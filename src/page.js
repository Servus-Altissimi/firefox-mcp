// Runs inside the page. Every entry point is called as `fn(...args)` by script.callFunction.

const INTERACTIVE_ROLES = new Set([
  "button", "link", "checkbox", "radio", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option",
  "switch", "textbox", "searchbox", "combobox", "listbox", "slider", "spinbutton", "treeitem",
]);
const INPUT_ROLES = {
  checkbox: "checkbox", radio: "radio", range: "slider", number: "spinbutton", search: "searchbox",
  submit: "button", reset: "button", button: "button", image: "button", file: "button",
};
const TEXT_TAGS = new Set(["P", "LI", "TD", "TH", "DT", "DD", "LABEL", "CAPTION", "FIGCAPTION", "BLOCKQUOTE", "PRE"]);

function clip(text, n) {
  // Code points, not UTF-16 units, so an emoji is never cut in half.
  const chars = [...(text || "").replace(/\s+/g, " ").trim()];
  return chars.length > n ? chars.slice(0, n - 3).join("") + "..." : chars.join("");
}

function role(el) {
  const explicit = (el.getAttribute("role") || "").trim().split(/\s+/)[0];
  if (explicit) return explicit;
  const tag = el.tagName;
  if (tag === "A" && el.hasAttribute("href")) return "link";
  if (tag === "BUTTON" || tag === "SUMMARY") return "button";
  if (tag === "INPUT") return INPUT_ROLES[el.type] || "textbox";
  if (tag === "TEXTAREA") return "textbox";
  if (tag === "SELECT") return el.multiple || el.size > 1 ? "listbox" : "combobox";
  if (/^H[1-6]$/.test(tag)) return "heading";
  if (tag === "IMG") return "img";
  if (tag === "IFRAME") return "iframe";
  if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return "textbox";
  if (TEXT_TAGS.has(tag)) return "text";
  return "";
}

function interactive(el, r) {
  if (INTERACTIVE_ROLES.has(r)) return true;
  if (el.tagName === "INPUT" || el.tagName === "SELECT" || el.tagName === "TEXTAREA") return true;
  const tabindex = el.getAttribute("tabindex");
  return tabindex !== null && Number(tabindex) >= 0;
}

function name(el) {
  const labelledby = el.getAttribute("aria-labelledby");
  if (labelledby) {
    const text = labelledby.split(/\s+/).map((id) => document.getElementById(id)?.textContent || "").join(" ");
    if (text.trim()) return clip(text, 80);
  }
  for (const attr of ["aria-label", "alt"]) {
    const value = el.getAttribute(attr);
    if (value && value.trim()) return clip(value, 80);
  }
  if (el.labels && el.labels.length) return clip([...el.labels].map((l) => l.innerText).join(" "), 80);
  if (el.tagName === "INPUT" && ["submit", "reset", "button"].includes(el.type)) return clip(el.value, 80);
  if (el.tagName === "INPUT" || el.tagName === "TEXTAREA") {
    return clip(el.getAttribute("placeholder") || el.getAttribute("title") || "", 80);
  }
  if (el.tagName === "SELECT") return clip(el.getAttribute("title") || "", 80);
  const text = clip(el.innerText, 100);
  return text || clip(el.getAttribute("title") || "", 80);
}

function value(el) {
  if (el.tagName === "INPUT" && el.type === "password") return el.value ? `[${el.value.length} hidden chars]` : "";
  if (el.tagName === "SELECT") return [...el.selectedOptions].map((o) => o.label).join(", ");
  if ("value" in el && typeof el.value === "string") return el.value;
  if (el.isContentEditable) return el.innerText;
  return null;
}

function shown(el) {
  if (!el.checkVisibility({ checkOpacity: true, visibilityProperty: true })) return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}

function line(el) {
  const r = role(el) || el.tagName.toLowerCase();
  const parts = [r];
  const n = name(el);
  if (n) parts.push(JSON.stringify(n));
  if (r === "heading") parts.push(`level=${el.tagName[1]}`);
  if (el.tagName === "INPUT" && !INPUT_ROLES[el.type] && el.type !== "text") parts.push(`type=${el.type}`);
  if (el.tagName === "INPUT" && el.type === "file") parts.push("type=file");
  const v = ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName) || r === "textbox" ? value(el) : null;
  if (v && !["checkbox", "radio"].includes(el.type) && v !== n) parts.push(`value=${JSON.stringify(clip(v, 80))}`);
  if (el.checked || el.getAttribute("aria-checked") === "true") parts.push("checked");
  if (el.disabled || el.getAttribute("aria-disabled") === "true") parts.push("disabled");
  const expanded = el.getAttribute("aria-expanded");
  if (expanded) parts.push(`expanded=${expanded}`);
  if (el.getAttribute("aria-selected") === "true") parts.push("selected");
  if (el.required) parts.push("required");
  if (el.tagName === "A" && el.hasAttribute("href")) parts.push(`-> ${clip(el.getAttribute("href"), 100)}`);
  if (el === deepActive()) parts.push("focused");
  const b = el.getBoundingClientRect();
  if (b.bottom < 0 || b.top > innerHeight || b.right < 0 || b.left > innerWidth) parts.push("offscreen");
  return parts.join(" ");
}

function deepActive() {
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  return el;
}

function children(el) {
  return el.shadowRoot ? [...el.shadowRoot.children, ...el.children] : [...el.children];
}

// Outline of shown elements under `root`. Returns { els, rows: [[depth, text]], total }.
function snapshot(root, max, interactiveOnly) {
  root = root || document.body || document.documentElement;
  const els = [], rows = [];
  let total = 0;
  // Collapse runs of identical non-interactive lines into one, e.g. a carousel's repeated decorative nodes.
  let run = null;
  const flush = () => { if (run && run.count > 1) rows[run.row][1] += ` (x${run.count})`; run = null; };
  const emit = (el, depth, text, collapsible) => {
    total++;
    if (collapsible && run && run.depth === depth && run.text === text) { run.count++; return; }
    flush();
    if (els.length >= max) return;
    els.push(el);
    rows.push([depth, text]);
    run = collapsible ? { depth, text, row: rows.length - 1, count: 1 } : null;
  };
  const walk = (el, depth) => {
    if (!shown(el) && getComputedStyle(el).display !== "contents") {
      if (!(el.tagName === "INPUT" && ["checkbox", "radio", "file"].includes(el.type) && el.labels?.length)) return;
    }
    const r = role(el);
    const act = interactive(el, r);
    // An image with no accessible name is decorative: neither actionable nor informative, so drop it.
    const keep = act || (!interactiveOnly && (r === "heading" || (r === "img" && name(el)) || r === "iframe" ||
      (r === "text" && clip(el.innerText, 1)) || (r && !["text", "generic", "presentation", "none", "img"].includes(r))));
    let next = depth;
    if (keep && el !== root) {
      emit(el, depth, line(el), !act);
      next = depth + 1;
      // A text block or a control describes itself; its children would only repeat it.
      if (r === "text" || r === "heading" || r === "link" || r === "button") {
        for (const c of el.querySelectorAll("a[href],button,input,select,textarea,[role],[tabindex]")) {
          if (c !== el && shown(c) && interactive(c, role(c))) emit(c, next, line(c), false);
        }
        return;
      }
    }
    for (const c of children(el)) walk(c, next);
  };
  walk(root, 0);
  flush();
  return { els, rows, total };
}

// One description line per element.
function describe(...els) {
  return els.map((el) => (!el || !el.isConnected ? "gone" : shown(el) ? line(el) : line(el) + " hidden"));
}

// The smallest shown elements whose text contains `text` (case-insensitive).
function findText(text, max) {
  const needle = text.toLowerCase();
  const hits = [];
  const walk = (el) => {
    if (hits.length >= max || !shown(el)) return;
    const own = (el.innerText || "").toLowerCase().includes(needle) ||
      (el.value && String(el.value).toLowerCase().includes(needle)) ||
      (el.getAttribute("aria-label") || "").toLowerCase().includes(needle);
    if (!own && !el.shadowRoot) return;
    const before = hits.length;
    for (const c of children(el)) walk(c);
    if (own && hits.length === before) hits.push(el);
  };
  walk(document.body || document.documentElement);
  return hits;
}

// querySelectorAll that also descends into open shadow roots, which querySelectorAll and
// browsingContext.locateNodes do not, so controls inside web components get refs. Capped at max.
function findCss(selector, max) {
  const out = [];
  const visit = (root) => {
    for (const el of root.querySelectorAll(selector)) {
      out.push(el);
      if (out.length >= max) return;
    }
    for (const host of root.querySelectorAll("*")) {
      if (host.shadowRoot) {
        visit(host.shadowRoot);
        if (out.length >= max) return;
      }
    }
  };
  visit(document);
  return out.slice(0, max);
}

function deepFromPoint(x, y) {
  let el = document.elementFromPoint(x, y);
  while (el && el.shadowRoot) {
    const inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }
  return el;
}

function covers(el, top) {
  if (!top) return false;
  if (el === top || el.contains(top)) return false;
  for (let n = top; n; n = n.parentNode || n.host) if (n === el) return false;
  if (el.labels && [...el.labels].some((l) => l === top || l.contains(top))) return false;
  return true;
}

// Scrolls `el` to the centre and returns the point to click, or why it cannot be clicked.
function aim(el) {
  if (!el.isConnected) return { error: "is no longer in the page" };
  el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
  let r = el.getBoundingClientRect();
  if (r.width === 0 || r.height === 0) {
    const label = el.labels && [...el.labels].find(shown);
    if (!label) return { error: "has no size (hidden)" };
    label.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    r = label.getBoundingClientRect();
  }
  const x = Math.min(Math.max(Math.floor(r.left + r.width / 2), 0), innerWidth - 1);
  const y = Math.min(Math.max(Math.floor(r.top + r.height / 2), 0), innerHeight - 1);
  const top = deepFromPoint(x, y);
  return covers(el, top) ? { x, y, covered: line(top) } : { x, y };
}

function readText(el, html) {
  el = el || document.body || document.documentElement;
  return html ? el.outerHTML : el.innerText;
}

function info(el) {
  if (!el.isConnected) return { kind: "gone" };
  const tag = el.tagName;
  if (tag === "SELECT") return { kind: "select" };
  if (tag === "INPUT" && (el.type === "checkbox" || el.type === "radio")) return { kind: "check", checked: el.checked };
  if (el.getAttribute("role") === "checkbox" || el.getAttribute("role") === "switch") {
    return { kind: "check", checked: el.getAttribute("aria-checked") === "true" };
  }
  if (tag === "INPUT" && el.type === "file") return { kind: "file" };
  if (tag === "INPUT" || tag === "TEXTAREA" || el.isContentEditable) {
    return { kind: el.disabled || el.readOnly ? "readonly" : "text" };
  }
  return { kind: "other", line: line(el) };
}

// Selects the option whose value or label equals `wanted` (exact first, then case-insensitive).
function choose(el, wanted) {
  const options = [...el.options];
  const lower = wanted.toLowerCase();
  const match = options.find((o) => o.value === wanted || o.label === wanted) ||
    options.find((o) => o.value.toLowerCase() === lower || o.label.trim().toLowerCase() === lower);
  if (!match) return { error: `no option ${JSON.stringify(wanted)}; options: ` + options.slice(0, 15).map((o) => JSON.stringify(o.label)).join(", ") };
  if (match.disabled) return { error: `option ${JSON.stringify(match.label)} is disabled` };
  el.value = match.value;
  match.selected = true;
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
  return { value: match.label };
}

// For `wait`: the first element matching `selector` in `state`, `true` when met, `false` when not.
function probe(selector, text, state) {
  if (selector !== null) {
    const el = findCss(selector, 1)[0] || null;
    if (state === "attached") return el || false;
    if (state === "detached") return !el;
    if (state === "visible") return el && shown(el) ? el : false;
    return !el || !shown(el);
  }
  const has = (document.body?.innerText || "").includes(text);
  return state === "absent" ? !has : has;
}

function metrics() {
  const d = document.documentElement;
  return {
    url: location.href, title: document.title, ready: document.readyState, visible: document.visibilityState === "visible",
    width: Math.max(d.scrollWidth, innerWidth), height: Math.max(d.scrollHeight, innerHeight),
    viewport: [innerWidth, innerHeight], dpr: devicePixelRatio,
  };
}

// Jumps to the bottom and reports the scroll height, so a caller can scroll
// again after a pause and tell from the growth whether more content loaded.
function scrollDown() {
  const height = Math.max(document.documentElement.scrollHeight, innerHeight);
  window.scrollTo({ top: height, behavior: "instant" });
  return height;
}
