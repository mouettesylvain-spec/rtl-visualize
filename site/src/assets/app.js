// rtl-visualize docs: theme, navigation, search, media, galleries, tabs, copy buttons. No dependencies.
(() => {
  "use strict";
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];
  const root = document.documentElement;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const canHover = matchMedia("(hover: hover) and (pointer: fine)");

  // ------------------------------------------------------------ theme
  let stored = null;
  try { stored = localStorage.getItem("rtlv-theme"); } catch (e) { /* private mode */ }
  const sys = matchMedia("(prefers-color-scheme: dark)");
  sys.addEventListener("change", (e) => { if (!stored) root.dataset.theme = e.matches ? "dark" : "light"; });
  $(".theme-btn")?.addEventListener("click", () => {
    root.classList.add("theme-anim");
    stored = root.dataset.theme === "dark" ? "light" : "dark";
    root.dataset.theme = stored;
    try { localStorage.setItem("rtlv-theme", stored); } catch (e) { /* ignore */ }
    setTimeout(() => root.classList.remove("theme-anim"), 400);
  });

  // ------------------------------------------------------------ mobile navigation
  const menuBtn = $(".menu-btn");
  const scrim = $(".scrim");
  const setNav = (open) => {
    document.body.classList.toggle("nav-open", open);
    menuBtn?.setAttribute("aria-expanded", String(open));
    if (scrim) scrim.hidden = !open;
    if (open) $("#sidebar a")?.focus({ preventScroll: true });
  };
  menuBtn?.addEventListener("click", () => setNav(!document.body.classList.contains("nav-open")));
  scrim?.addEventListener("click", () => setNav(false));
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && document.body.classList.contains("nav-open")) setNav(false); });

  // ------------------------------------------------------------ table of contents: mobile copy + scroll-spy
  const toc = $(".toc-col .toc");
  const article = $(".prose");
  if (toc && article) {
    const d = document.createElement("details");
    d.className = "toc-mobile";
    d.innerHTML = "<summary>On this page</summary>";
    d.append(toc.cloneNode(true));
    const h1 = $("h1", article);
    (article.querySelector(".lead") || h1)?.after(d);
    d.addEventListener("click", (e) => { if (e.target.closest("a")) d.open = false; });
    const links = new Map($$("a", toc).map((a) => [a.hash.slice(1), a]));
    const heads = $$("h2[id], h3[id]", article).filter((h) => links.has(h.id));
    let current = null;
    const spy = () => {
      let id = heads[0]?.id;
      for (const h of heads) if (h.getBoundingClientRect().top < 120) id = h.id;
      if (innerHeight + scrollY >= document.body.scrollHeight - 4 && heads.length) id = heads[heads.length - 1].id;
      if (id === current) return;
      current = id;
      for (const [k, a] of links) a.classList.toggle("active", k === id);
      const a = links.get(id);
      if (a) {
        const col = $(".toc-col");
        const r = a.getBoundingClientRect(), c = col.getBoundingClientRect();
        if (r.top < c.top || r.bottom > c.bottom) col.scrollTop += r.top - c.top - c.height / 2;
      }
    };
    let ticking = false;
    addEventListener("scroll", () => { if (!ticking) { ticking = true; requestAnimationFrame(() => { ticking = false; spy(); }); } }, { passive: true });
    spy();
  }

  // ------------------------------------------------------------ copy buttons
  document.addEventListener("click", async (e) => {
    const b = e.target.closest(".copy");
    if (!b) return;
    const text = b.closest(".code").querySelector("code").innerText.replace(/\n$/, "");
    try {
      await navigator.clipboard.writeText(text);
    } catch (err) {
      const ta = Object.assign(document.createElement("textarea"), { value: text });
      document.body.append(ta); ta.select(); document.execCommand("copy"); ta.remove();
    }
    b.textContent = "Copied"; b.classList.add("done");
    setTimeout(() => { b.textContent = "Copy"; b.classList.remove("done"); }, 1600);
  });

  // ------------------------------------------------------------ clips: play in view (or on hover in grids)
  const videos = $$(".clip video");
  const play = (v) => { if (reduced.matches) return; const p = v.play(); if (p) p.catch(() => {}); };
  const markPaused = (v) => v.closest(".clip-frame")?.classList.toggle("paused", v.paused && reduced.matches);
  for (const v of videos) {
    const frame = v.closest(".clip-frame");
    v.addEventListener("error", () => frame.classList.add("missing-media"), { once: true });
    markPaused(v);
    if (v.closest(".card") && canHover.matches) {
      frame.closest(".card").addEventListener("mouseenter", () => play(v));
      frame.closest(".card").addEventListener("mouseleave", () => v.pause());
      v.dataset.hover = "1";
    }
  }
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver((entries) => {
      for (const en of entries) {
        const v = en.target;
        if (en.isIntersecting && en.intersectionRatio >= 0.5) { if (!v.dataset.hover) play(v); }
        else v.pause();
      }
    }, { threshold: [0, 0.5] });
    videos.forEach((v) => io.observe(v));

    const ro = new IntersectionObserver((entries) => {
      for (const en of entries) if (en.isIntersecting) { en.target.classList.add("in"); ro.unobserve(en.target); }
    }, { rootMargin: "0px 0px -8% 0px" });
    $$(".reveal").forEach((el) => ro.observe(el));
  } else {
    $$(".reveal").forEach((el) => el.classList.add("in"));
  }

  // ------------------------------------------------------------ lightbox
  const lb = $(".lightbox");
  const lbBody = $(".lb-body", lb);
  document.addEventListener("click", (e) => {
    const f = e.target.closest(".clip-frame");
    if (!f || !lb?.showModal) return;
    e.preventDefault();
    lbBody.textContent = "";
    if (f.dataset.video) {
      const v = Object.assign(document.createElement("video"), { src: f.dataset.video, controls: true, loop: true, muted: true, playsInline: true, autoplay: !reduced.matches });
      v.setAttribute("aria-label", f.getAttribute("aria-label") || "Clip");
      const poster = f.querySelector("video")?.getAttribute("poster");
      if (poster) v.poster = poster;
      lbBody.append(v);
    } else {
      const img = f.querySelector("img");
      lbBody.append(Object.assign(document.createElement("img"), { src: f.dataset.image, alt: img?.alt || "" }));
    }
    lb.showModal();
  });
  lb?.addEventListener("click", (e) => { if (e.target === lb || e.target.closest(".lb-close")) lb.close(); });
  lb?.addEventListener("close", () => { lbBody.textContent = ""; });

  // ------------------------------------------------------------ galleries
  for (const g of $$(".gallery")) {
    const slides = $$(".g-slide", g), dots = $$(".g-dot", g);
    const prev = $(".g-prev", g), next = $(".g-next", g);
    let i = 0;
    const go = (n) => {
      i = Math.max(0, Math.min(slides.length - 1, n));
      slides.forEach((s, k) => { s.hidden = k !== i; });
      dots.forEach((d, k) => d.setAttribute("aria-current", String(k === i)));
      prev.disabled = i === 0; next.disabled = i === slides.length - 1;
    };
    prev.addEventListener("click", () => go(i - 1));
    next.addEventListener("click", () => go(i + 1));
    dots.forEach((d, k) => d.addEventListener("click", () => go(k)));
    g.addEventListener("keydown", (e) => {
      if (e.key === "ArrowLeft") { go(i - 1); e.preventDefault(); }
      if (e.key === "ArrowRight") { go(i + 1); e.preventDefault(); }
    });
    let x0 = null;
    g.addEventListener("touchstart", (e) => { x0 = e.touches[0].clientX; }, { passive: true });
    g.addEventListener("touchend", (e) => {
      if (x0 === null) return;
      const dx = e.changedTouches[0].clientX - x0;
      if (Math.abs(dx) > 40) go(i + (dx < 0 ? 1 : -1));
      x0 = null;
    });
    go(0);
  }

  // ------------------------------------------------------------ tabs
  for (const t of $$(".tabs")) {
    const tabs = $$('[role="tab"]', t);
    const sel = (k, focus) => {
      tabs.forEach((b, j) => {
        b.setAttribute("aria-selected", String(j === k));
        b.tabIndex = j === k ? 0 : -1;
        $("#" + b.getAttribute("aria-controls")).hidden = j !== k;
      });
      if (focus) tabs[k].focus();
    };
    tabs.forEach((b, k) => {
      b.addEventListener("click", () => sel(k));
      b.addEventListener("keydown", (e) => {
        const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
        if (d) { sel((k + d + tabs.length) % tabs.length, true); e.preventDefault(); }
      });
    });
  }

  // ------------------------------------------------------------ search (index built at build time, loaded on first use)
  const dlg = $(".search-dlg");
  const input = $("input", dlg);
  const list = $(".search-results", dlg);
  let index = null, results = [], active = 0;
  const loadIndex = () => new Promise((res) => {
    if (window.RTLV_SEARCH) return res(window.RTLV_SEARCH);
    const s = document.createElement("script");
    s.src = "assets/search-index.js";
    s.onload = () => res(window.RTLV_SEARCH || []);
    s.onerror = () => res([]);
    document.head.append(s);
  });
  const escH = (s) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const mark = (s, terms) => {
    let h = escH(s);
    for (const t of terms) h = h.replace(new RegExp("(" + t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + ")", "ig"), "<mark>$1</mark>");
    return h;
  };
  const render = () => {
    const q = input.value.trim().toLowerCase();
    const terms = q.split(/\s+/).filter(Boolean);
    if (!index) return;
    if (!terms.length) {
      results = index.filter((r) => !r.u.includes("#"));
    } else {
      results = index
        .map((r) => {
          const t = r.t.toLowerCase(), x = (r.x + " " + r.p).toLowerCase();
          let s = 0;
          for (const term of terms) {
            if (t.includes(term)) s += t.startsWith(term) ? 12 : 8;
            else if (x.includes(term)) s += 2;
            else return null;
          }
          return { r, s: s - (r.u.includes("#") ? 0 : -3) };
        })
        .filter(Boolean)
        .sort((a, b) => b.s - a.s)
        .slice(0, 30)
        .map((o) => o.r);
    }
    active = 0;
    list.innerHTML = results.length
      ? results.map((r, k) => `<li role="option" id="sr${k}" aria-selected="${k === 0}"><a href="${r.u}"><span class="r-t">${mark(r.t, terms)}</span><span class="r-p">${escH(r.p)}</span><span class="r-x">${mark(r.x, terms)}</span></a></li>`).join("")
      : `<li class="empty">No results for “${escH(input.value)}”</li>`;
  };
  const move = (d) => {
    const items = $$('[role="option"]', list);
    if (!items.length) return;
    items[active].setAttribute("aria-selected", "false");
    active = (active + d + items.length) % items.length;
    items[active].setAttribute("aria-selected", "true");
    items[active].scrollIntoView({ block: "nearest" });
    input.setAttribute("aria-activedescendant", items[active].id);
  };
  const openSearch = async () => {
    if (!dlg.open) dlg.showModal();
    input.select();
    index = index || await loadIndex();
    render();
  };
  $(".search-btn")?.addEventListener("click", openSearch);
  input?.addEventListener("input", render);
  input?.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { move(1); e.preventDefault(); }
    else if (e.key === "ArrowUp") { move(-1); e.preventDefault(); }
    else if (e.key === "Enter") { const a = $$('[role="option"] a', list)[active]; if (a) { dlg.close(); location.href = a.href; } }
  });
  list?.addEventListener("click", (e) => { if (e.target.closest("a")) dlg.close(); });
  dlg?.addEventListener("click", (e) => { if (e.target === dlg) dlg.close(); });
  document.addEventListener("keydown", (e) => {
    const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName);
    if ((e.key === "k" && (e.ctrlKey || e.metaKey)) || (e.key === "/" && !typing)) {
      e.preventDefault();
      openSearch();
    }
  });
})();
