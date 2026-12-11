#!/usr/bin/env node
// Static site builder for the rtl-visualize docs. Node >= 18, no dependencies.
//   node site/build.mjs            build into site/dist (warnings for missing media)
//   node site/build.mjs --strict   also fail on warnings
// Pages are HTML fragments in site/src/pages with a small front matter block, plus a few
// build-time macros (<x-code>, <x-include>, <x-clip>, <x-shot>, <x-gallery>, <x-tabs>).
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";

const SITE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(SITE, "..");
const SRC = path.join(SITE, "src");
const DIST = path.join(SITE, "dist");
const MEDIA = path.join(SITE, "media");
const REPO_URL = "https://github.com/mouettesylvain-spec/rtl-visualize";
const STRICT = process.argv.includes("--strict");

// Page order = navigation order. `group` puts pages under a sidebar heading.
const PAGES = [
  { slug: "index", nav: "Home" },
  { slug: "getting-started", nav: "Getting started", group: "Guide" },
  { slug: "features", nav: "Features", group: "Guide" },
  { slug: "live-editing", nav: "Live editing & editors", group: "Guide" },
  { slug: "uvm", nav: "UVM testbench view", group: "Guide" },
  { slug: "conventions", nav: "Conventions & groups", group: "Guide" },
  { slug: "cli", nav: "Command line", group: "Reference" },
  { slug: "platforms", nav: "Platforms", group: "Reference" },
  { slug: "faq", nav: "FAQ & limitations", group: "Reference" },
  { slug: "development", nav: "Development", group: "Reference" },
];

const warnings = [];
const errors = [];
const warn = (m) => warnings.push(m);
const fail = (m) => errors.push(m);

// ---------------------------------------------------------------- helpers
const esc = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const stripTags = (s) => s.replace(/<[^>]*>/g, "").replace(/\s+/g, " ").trim();
const decode = (s) =>
  s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
const slugify = (s) =>
  decode(stripTags(s))
    .toLowerCase()
    .replace(/[`'"’]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "") || "section";
const attrs = (s) => {
  const out = {};
  for (const m of s.matchAll(/([\w-]+)(?:\s*=\s*"([^"]*)")?/g)) out[m[1]] = m[2] ?? true;
  return out;
};
const hash = (buf) => crypto.createHash("sha256").update(buf).digest("hex").slice(0, 10);
function dedent(text) {
  const lines = text.replace(/^\n+|\s+$/g, "").split("\n");
  const ind = Math.min(...lines.filter((l) => l.trim()).map((l) => l.match(/^ */)[0].length));
  return lines.map((l) => l.slice(ind)).join("\n");
}

// ---------------------------------------------------------------- highlighter
const KW = {
  sv: "module endmodule input output inout logic wire reg bit int integer genvar generate endgenerate for if else begin end case endcase default assign always always_ff always_comb always_latch initial posedge negedge parameter localparam typedef struct packed enum union import package endpackage interface endinterface modport class endclass extends virtual function endfunction task endtask return new this super automatic static const type string void unique priority",
  bash: "export cd if then else fi for do done in case esac exec set source",
  lua: "local function end if then else return nil true false require",
  toml: "true false",
  json: "true false null",
};
const RULES = {
  sv: [
    ["c", /\/\/[^\n]*|\/\*[\s\S]*?\*\//y],
    ["s", /"(?:\\.|[^"\\])*"/y],
    ["d", /`\w+/y],
    ["f", /\$\w+/y],
    ["n", /\d*'[sS]?[bodhBODH][0-9a-fA-F_xzXZ?]+|\b\d[\d_]*\b/y],
  ],
  bash: [
    ["c", /(?<=^|\s)#[^\n]*/y],
    ["s", /"(?:\\.|[^"\\])*"|'[^']*'/y],
    ["v", /\$\{?\w+\}?/y],
    ["f", /(?<=\s)--?[A-Za-z][\w-]*/y],
  ],
  toml: [
    ["c", /#[^\n]*/y],
    ["s", /"(?:\\.|[^"\\])*"|'[^']*'/y],
    ["d", /^\s*\[\[?[^\]\n]+\]\]?/my],
    ["v", /^\s*[\w.-]+(?=\s*=)/my],
    ["n", /\b\d+\b/y],
  ],
  lua: [
    ["c", /--[^\n]*/y],
    ["s", /"(?:\\.|[^"\\])*"|'[^']*'/y],
  ],
  json: [
    ["v", /"(?:\\.|[^"\\])*"(?=\s*:)/y],
    ["s", /"(?:\\.|[^"\\])*"/y],
    ["n", /-?\b\d+(\.\d+)?\b/y],
  ],
  text: [],
};
function highlight(code, lang) {
  const rules = RULES[lang] ?? [];
  const kw = new Set((KW[lang] ?? "").split(" ").filter(Boolean));
  let out = "";
  let i = 0;
  let plain = "";
  const flush = () => {
    out += esc(plain).replace(/\b[A-Za-z_]\w*\b/g, (w) => (kw.has(w) ? `<span class="t-k">${w}</span>` : w));
    plain = "";
  };
  outer: while (i < code.length) {
    for (const [cls, re] of rules) {
      re.lastIndex = i;
      const m = re.exec(code);
      if (m && m.index === i && m[0].length) {
        flush();
        out += `<span class="t-${cls}">${esc(m[0])}</span>`;
        i += m[0].length;
        continue outer;
      }
    }
    plain += code[i++];
  }
  flush();
  return out;
}
const LANG_LABEL = { sv: "SystemVerilog", bash: "Shell", toml: "TOML", lua: "Lua", json: "JSON", text: "Text" };
function codeBlock(code, lang = "text", title) {
  const label = title ? esc(title) : LANG_LABEL[lang] ?? lang;
  return (
    `<div class="code" data-lang="${lang}"><div class="code-head"><span>${label}</span>` +
    `<button class="copy" type="button" aria-label="Copy code">Copy</button></div>` +
    `<pre><code>${highlight(code, lang)}</code></pre></div>`
  );
}

// ---------------------------------------------------------------- media
const mediaUsed = new Map(); // dist name -> source path
function media(name) {
  if (mediaUsed.has(name)) return `media/${name}`;
  const own = path.join(MEDIA, name);
  if (fs.existsSync(own)) {
    mediaUsed.set(name, own);
  } else {
    warn(`media/${name}: missing in site/media`);
    mediaUsed.set(name, null);
  }
  return `media/${name}`;
}
const mediaOk = (name) => mediaUsed.get(name) != null;

function clip(a) {
  const name = a.name;
  const src = media(`${name}.mp4`);
  const poster = media(`${name}.png`);
  const posterAttr = mediaOk(`${name}.png`) ? ` poster="${poster}"` : "";
  const cap = a.caption ? `<figcaption>${a.caption}</figcaption>` : "";
  const alt = esc(a.alt || stripTags(a.caption || name));
  return (
    `<figure class="clip${a.class ? " " + a.class : ""}">` +
    `<button class="clip-frame" type="button" data-video="${src}" aria-label="Enlarge clip: ${alt}">` +
    `<video muted loop playsinline preload="none"${posterAttr} src="${src}" aria-label="${alt}"></video>` +
    `<span class="clip-badge" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/></svg></span>` +
    `</button>${cap}</figure>`
  );
}
function shot(a) {
  const src = media(a.src);
  const cap = a.caption ? `<figcaption>${a.caption}</figcaption>` : "";
  return (
    `<figure class="shot"><button class="clip-frame" type="button" data-image="${src}" aria-label="Enlarge image">` +
    `<img src="${src}" alt="${esc(a.alt || stripTags(a.caption || ""))}" loading="lazy" decoding="async"></button>${cap}</figure>`
  );
}
function gallery(a, body) {
  const steps = [...body.matchAll(/<x-step\s+([^>]*)>([\s\S]*?)<\/x-step>/g)].map((m) => ({ ...attrs(m[1]), cap: m[2].trim() }));
  const n = steps.length;
  const slides = steps
    .map(
      (s, i) =>
        `<li class="g-slide"${i ? " hidden" : ""} data-i="${i}"><button class="clip-frame" type="button" data-image="${media(s.src)}" aria-label="Enlarge step ${i + 1}">` +
        `<img src="${media(s.src)}" alt="${esc(s.alt || stripTags(s.cap))}" loading="lazy" decoding="async"></button>` +
        `<p class="g-cap"><span class="g-num">${i + 1}/${n}</span> ${s.cap}</p></li>`,
    )
    .join("");
  const dots = steps.map((_, i) => `<button type="button" class="g-dot" aria-label="Step ${i + 1}"${i ? "" : ' aria-current="true"'}></button>`).join("");
  return (
    `<figure class="gallery" aria-roledescription="carousel" aria-label="${esc(a.title || "Steps")}">` +
    `<ol class="g-track">${slides}</ol><div class="g-nav">` +
    `<button type="button" class="g-prev" aria-label="Previous step">&larr;</button><div class="g-dots">${dots}</div>` +
    `<button type="button" class="g-next" aria-label="Next step">&rarr;</button></div></figure>`
  );
}
let tabsId = 0;
function tabs(body) {
  const items = [...body.matchAll(/<x-tab\s+([^>]*)>([\s\S]*?)<\/x-tab>/g)].map((m) => ({ ...attrs(m[1]), body: m[2] }));
  const id = `tabs${++tabsId}`;
  const list = items
    .map((t, i) => `<button type="button" role="tab" id="${id}-t${i}" aria-controls="${id}-p${i}" aria-selected="${i === 0}"${i ? ' tabindex="-1"' : ""}>${esc(t.label)}</button>`)
    .join("");
  const panels = items
    .map((t, i) => `<div role="tabpanel" id="${id}-p${i}" aria-labelledby="${id}-t${i}"${i ? " hidden" : ""}>${t.body}</div>`)
    .join("");
  return `<div class="tabs"><div role="tablist">${list}</div>${panels}</div>`;
}

// ---------------------------------------------------------------- page rendering
function readPage(slug) {
  const raw = fs.readFileSync(path.join(SRC, "pages", `${slug}.html`), "utf8");
  const m = raw.match(/^---\n([\s\S]*?)\n---\n/);
  const meta = {};
  if (m) for (const line of m[1].split("\n")) {
    const i = line.indexOf(":");
    if (i > 0) meta[line.slice(0, i).trim()] = line.slice(i + 1).trim();
  }
  return { meta, body: m ? raw.slice(m[0].length) : raw };
}

function expand(body) {
  // Code first, so nothing inside it is treated as a macro.
  const stash = [];
  const keep = (html) => `\u0000${stash.push(html) - 1}\u0000`;
  body = body.replace(/<x-code\s*([^>]*)>([\s\S]*?)<\/x-code>/g, (_, a, code) => {
    const at = attrs(a);
    return keep(codeBlock(dedent(code), at.lang, at.title));
  });
  body = body.replace(/<x-include\s+([^>]*?)\/?>/g, (_, a) => {
    const at = attrs(a);
    const file = path.join(REPO, at.src);
    if (!fs.existsSync(file)) {
      fail(`x-include: ${at.src} not found`);
      return "";
    }
    let lines = fs.readFileSync(file, "utf8").split("\n");
    if (at.lines) {
      const [s, e] = at.lines.split("-").map(Number);
      lines = lines.slice(s - 1, e);
    }
    const title = at.title || at.src.split("/").pop();
    return keep(codeBlock(dedent(lines.join("\n")), at.lang || "sv", title).replace('<div class="code-head"><span>', `<div class="code-head"><span><a href="${REPO_URL}/blob/main/${at.src}" title="View on GitHub">`).replace(/<\/span><button class="copy"/, "</a></span><button class=\"copy\""));
  });
  body = body.replace(/<x-gallery\s*([^>]*)>([\s\S]*?)<\/x-gallery>/g, (_, a, b) => gallery(attrs(a), b));
  body = body.replace(/<x-clip\s+([^>]*?)\/?>/g, (_, a) => clip(attrs(a)));
  body = body.replace(/<x-shot\s+([^>]*?)\/?>/g, (_, a) => shot(attrs(a)));
  body = body.replace(/<x-tabs>([\s\S]*?)<\/x-tabs>/g, (_, b) => tabs(b));
  body = body.replace(/\{\{repo\}\}/g, REPO_URL);
  body = body.replace(/<table>/g, '<div class="table-wrap"><table>').replace(/<\/table>/g, "</table></div>");
  // Headings: ids, anchors, TOC entries.
  const toc = [];
  const used = new Set();
  body = body.replace(/<(h[23])([^>]*)>([\s\S]*?)<\/\1>/g, (all, tag, a, inner) => {
    let id = (a.match(/id="([^"]+)"/) || [])[1];
    if (!id) {
      id = slugify(inner);
      for (let n = 2; used.has(id); n++) id = `${slugify(inner)}-${n}`;
      a += ` id="${id}"`;
    }
    used.add(id);
    toc.push({ level: tag === "h2" ? 2 : 3, id, text: stripTags(inner) });
    return `<${tag}${a}>${inner}<a class="anchor" href="#${id}" aria-label="Link to this section">#</a></${tag}>`;
  });
  body = body.replace(/\u0000(\d+)\u0000/g, (_, i) => stash[+i]);
  return { body, toc };
}

const layout = fs.readFileSync(path.join(SRC, "layout.html"), "utf8");

function navHtml(current) {
  const groups = [];
  for (const p of PAGES) {
    const name = p.group || "";
    if (groups.at(-1)?.name !== name) groups.push({ name, pages: [] });
    groups.at(-1).pages.push(p);
  }
  const li = (p) =>
    `<li><a href="${p.slug === "index" ? "./" : p.slug + ".html"}"${p.slug === current ? ' aria-current="page"' : ""}>${p.nav}</a></li>`;
  return groups
    .map((g) => (g.name ? `<p class="nav-group">${g.name}</p>` : "") + `<ul>${g.pages.map(li).join("")}</ul>`)
    .join("");
}
function tocHtml(toc) {
  if (toc.length < 2) return "";
  const items = toc.map((t) => `<li class="l${t.level}"><a href="#${t.id}">${esc(t.text)}</a></li>`).join("");
  return `<nav class="toc" aria-label="On this page"><p>On this page</p><ul>${items}</ul></nav>`;
}
function pagerHtml(i) {
  const prev = PAGES[i - 1];
  const next = PAGES[i + 1];
  const link = (p, cls, label) =>
    p ? `<a class="${cls}" href="${p.slug === "index" ? "./" : p.slug + ".html"}"><span>${label}</span>${p.nav}</a>` : "<span></span>";
  return i === 0 ? "" : `<nav class="pager" aria-label="Previous and next page">${link(prev, "prev", "Previous")}${link(next, "next", "Next")}</nav>`;
}

// ---------------------------------------------------------------- build
fs.rmSync(DIST, { recursive: true, force: true });
fs.mkdirSync(path.join(DIST, "assets"), { recursive: true });

const assetVer = {};
for (const f of fs.readdirSync(path.join(SRC, "assets"))) {
  const buf = fs.readFileSync(path.join(SRC, "assets", f));
  fs.writeFileSync(path.join(DIST, "assets", f), buf);
  assetVer[f] = hash(buf);
}

const searchIndex = [];
const pageIds = new Map(); // file -> Set(ids)
const outputs = [];
PAGES.forEach((p, i) => {
  const { meta, body: raw } = readPage(p.slug);
  const { body, toc } = expand(raw);
  const file = `${p.slug}.html`;
  const url = p.slug === "index" ? "./" : file;
  const title = meta.title || p.nav;
  searchIndex.push({ t: title, p: p.nav, u: url, x: meta.description || "" });
  // Section excerpts for the search index: the text right after each heading.
  for (const h of toc) {
    const at = body.indexOf(`id="${h.id}"`);
    const after = body.slice(at).replace(/^[^>]*>[\s\S]*?<\/h[23]>/, "");
    const text = decode(stripTags(after.split(/<h[23]/)[0])).slice(0, 160);
    searchIndex.push({ t: h.text, p: title, u: `${url}#${h.id}`, x: text });
  }
  const isHome = p.slug === "index";
  const html = layout
    .replace(/\{\{title\}\}/g, () => esc(isHome ? "rtl-visualize: fast SystemVerilog RTL visualizer" : `${title} · rtl-visualize`))
    .replace(/\{\{description\}\}/g, () => esc(meta.description || ""))
    .replace(/\{\{bodyclass\}\}/g, () => isHome ? "home" : "doc")
    .replace(/\{\{nav\}\}/g, () => navHtml(p.slug))
    .replace(/\{\{toc\}\}/g, () => isHome ? "" : tocHtml(toc))
    .replace(/\{\{pager\}\}/g, () => pagerHtml(i))
    .replace(/\{\{content\}\}/g, () => isHome ? body : `<article class="prose"><h1>${esc(title)}</h1>${meta.lead ? `<p class="lead">${meta.lead}</p>` : ""}${body}</article>`)
    .replace(/\{\{repo\}\}/g, () => REPO_URL)
    .replace(/\{\{v:([\w.-]+)\}\}/g, (_, f) => assetVer[f] ?? (fail(`layout: unknown asset ${f}`), ""));
  outputs.push({ file, html });
  pageIds.set(file, new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])));
});

fs.writeFileSync(path.join(DIST, "assets", "search-index.js"), `window.RTLV_SEARCH=${JSON.stringify(searchIndex)};\n`);
for (const o of outputs) fs.writeFileSync(path.join(DIST, o.file), o.html);

// Media: everything referenced (and anything else T56 produced, except notes).
fs.mkdirSync(path.join(DIST, "media"), { recursive: true });
let mediaBytes = 0;
const copyMedia = (name, from) => {
  fs.copyFileSync(from, path.join(DIST, "media", name));
  mediaBytes += fs.statSync(from).size;
};
for (const [name, from] of mediaUsed) if (from) copyMedia(name, from);
if (fs.existsSync(MEDIA))
  for (const f of fs.readdirSync(MEDIA))
    if (!mediaUsed.has(f) && /\.(mp4|webm|png|jpe?g|webp|svg)$/i.test(f)) {
      warn(`media/${f}: not referenced by any page (copied anyway)`);
      copyMedia(f, path.join(MEDIA, f));
    }
fs.writeFileSync(path.join(DIST, ".nojekyll"), "");

// ---------------------------------------------------------------- checks
for (const o of outputs) {
  for (const m of o.html.matchAll(/\s(?:href|src|poster|data-video|data-image)="([^"]+)"/g)) {
    const ref = decode(m[1]);
    if (/^(https?:|mailto:|data:)/.test(ref)) continue;
    const [p, anchor] = ref.split("#");
    const target = p === "" ? o.file : p === "./" ? "index.html" : p.split("?")[0];
    if (target.startsWith("media/") && mediaUsed.has(target.slice(6)) && !mediaOk(target.slice(6))) continue; // warned
    if (target.startsWith("/") || target.startsWith("..")) fail(`${o.file}: non-relative link ${ref}`);
    else if (!fs.existsSync(path.join(DIST, target))) fail(`${o.file}: broken link ${ref}`);
    else if (anchor && pageIds.has(target) && !pageIds.get(target).has(anchor)) fail(`${o.file}: broken anchor ${ref}`);
  }
  if ((o.html.match(/<\/html>/g) || []).length !== 1) fail(`${o.file}: malformed page (expected one </html>)`);
  // No private information in the published pages.
  const text = o.html;
  for (const [re, what] of [
    [/\/home\/[a-z]/, "home directory path"],
    [/\/mnt\/[a-z]\//, "Windows drive path"],
    [/[A-Z]:\\Users\\/i, "Windows user path"],
    [/[\w.+-]+@[\w-]+\.[\w.]+/, "e-mail address"],
  ])
    if (re.test(text)) fail(`${o.file}: contains a ${what}: ${text.match(re)[0]}`);
}

// ---------------------------------------------------------------- report
const size = (dir) =>
  fs.readdirSync(dir, { withFileTypes: true }).reduce((s, e) => s + (e.isDirectory() ? size(path.join(dir, e.name)) : fs.statSync(path.join(dir, e.name)).size), 0);
const mb = (b) => (b / 1048576).toFixed(1) + " MB";
for (const w of warnings) console.warn(`warning: ${w}`);
for (const e of errors) console.error(`error: ${e}`);
console.log(`site/dist: ${outputs.length} pages, media ${mb(mediaBytes)}, total ${mb(size(DIST))}; ${warnings.length} warning(s), ${errors.length} error(s)`);
if (errors.length || (STRICT && warnings.length)) process.exit(1);
