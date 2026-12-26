// Search Card và Liquid Tabs của Pin UI, chuyển từ React sang DOM cho WebView2.
// Xem THIRD-PARTY-NOTICES.md. Không tải mã, ảnh hoặc phông chữ từ mạng.
"use strict";

const pinUI = (() => {
  const icons = {
    brand: "M2 7 12 2l10 5-10 5z M2 12l10 5 10-5 M2 17l10 5 10-5",
    search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6",
    arrow: "M6 18 18 6 M6 6h12v12",
    status: "M2 12h5l3-7 4 14 3-7h5",
    doctor: "M5 3H3v6a5 5 0 0 0 10 0V3h-2 M8 14v2a5 5 0 0 0 10 0v-4 M21 9a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
    notebook: "M6 3h13v18H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2 M4 18q0-2 2-2h13 M9 7h6 M9 11h3",
    printer: "M6 8V3h12v5 M6 17H2V8h20v9h-4 M6 14h12v7H6z M17 11h1",
    hardware: "M5 5h14v14H5z M9 9h6v6H9z M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3",
    devtest: "M2 5h20v14H2z M6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15h8",
    netspeed: "M4 19a10 10 0 1 1 16 0H4z M12 14l5-6 M12 14h.1 M6 12h1 M10 8l.4.8",
    defender: "M12 2 3 6v5q0 7 9 11 9-4 9-11V6z M8 12l3 3 5-6",
    security: "M3 8V3h5m8 0h5v5M3 16v5h5m8 0h5v-5M8 11h8v6H8zM10 11V9a2 2 0 1 1 4 0v2",
    cleanup: "M4 16 16 4l5 5-12 12H7l-4-4z M10 10l6 6 M9 21h12 M5 3v4 M3 5h4",
    startup: "M12 2v10 M6 6a9 9 0 1 0 12 0",
    inventory: "M3 12a9 9 0 1 1 3 6.7M3 6v6h6 M12 17V7m-4 4 4-4 4 4",
    installer: "M12 3v12m-5-5 5 5 5-5 M3 15v5h18v-5",
    uninstall: "M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7",
    video: "M2 5h14v14H2z M16 10l6-4v12l-6-4 M7 9l4 3-4 3z",
    pdf: "M5 2h9l5 5v15H5z M14 2v6h5 M9 12h6 M9 16h4",
    scanner: "M4 7l16-3 M4 12h16v6H4z M7 15h3 M14 15h3",
    connect: "M7 3h10v18H7z M11 17h2 M3 9l2-2m-2 6l2 2 M21 9l-2-2m2 6l-2 2",
    github: "M7 3v12 M19 9q0 7-9 8 M22 6a3 3 0 1 1-6 0 3 3 0 1 1 6 0 M10 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
    gdrive: "M6 18a4.5 4.5 0 0 1 0-9 6 6 0 0 1 12 0 4.5 4.5 0 0 1 0 9 M12 21V11m-4 4 4-4 4 4",
    tasks: "M3 6l2 2 3-4M3 15l2 2 3-4 M12 7h9M12 16h9",
    settings: "M3 7h3m6 0h9M3 17h9m6 0h3M12 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0 M18 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  };

  function icon(id) {
    const svg = document.getElementById("tool-icon").content.firstElementChild.cloneNode(true);
    svg.querySelector("path").setAttribute("d", icons[id] || icons.brand);
    return svg;
  }

  // Giữ nguyên chữ người dùng đang gõ (kể cả Telex và Unicode tổ hợp).
  function fold(text) {
    return text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "")
      .replace(/đ/g, "d").replace(/[^a-z0-9]+/g, " ").trim();
  }

  function keys(event, buttons) {
    const i = buttons.indexOf(event.target);
    if (i < 0) return;
    const next = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: buttons.length - 1 }[event.key];
    if (!Number.isInteger(next)) return;
    event.preventDefault();
    const button = buttons[(next + buttons.length) % buttons.length];
    button.focus();
    button.click();
  }

  // FLIP để nền trắng trượt sang nhãn mới, kể cả khi nhãn đổi chiều rộng.
  function slide(from, to) {
    if (!from || from === to || document.body.classList.contains("lightweight")
        || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const a = from.getBoundingClientRect();
    const b = to.getBoundingClientRect();
    if (!b.width || a.top !== b.top) return;
    to.animate([{ transform: "translateX(" + (a.left - b.left) + "px) scaleX(" + a.width / b.width + ")" },
      { transform: "none" }], { duration: 270, easing: "cubic-bezier(.2,.8,.25,1)", pseudoElement: "::before" });
  }

  let category = -1;
  let query = "";
  function home() {
    const root = el("div", { class: "dashboard" });
    const input = el("input", { type: "search", class: "psearch__input", placeholder: "Tìm công cụ…",
      "aria-label": "Tìm công cụ", "aria-keyshortcuts": "Control+k", autocomplete: "off", value: query });
    const counter = el("span", { class: "tool-count", role: "status" });
    const search = el("label", { class: "psearch__bar" }, icon("search"), input, el("kbd", {}, "Ctrl K"));
    root.append(el("div", { class: "dash-head" }, el("h1", {}, "Bộ công cụ", counter), search));
    const results = el("div", { class: "tool-results" });
    const labels = ["Tất cả", ...GROUPS.map(g => g.items.includes("gdrive") ? "Đám mây" : g.title)];
    const buttons = labels.map((text, i) => el("button", { type: "button", class: "tab",
      onClick: () => {
        const old = buttons[category + 1];
        category = i - 1;
        refresh();
        slide(old, buttons[i]);
      } }, text));
    root.append(el("div", { class: "tabs filters", role: "group", "aria-label": "Nhóm công cụ",
      onKeydown: e => keys(e, buttons) }, buttons), results);
    const aliases = {
      video: "dav dhav mp4 mkv mov avi webm ffmpeg",
      pdf: "tài liệu scan",
      scanner: "máy in máy scan hp canon epson brother 2701 ricoh xerox kyocera fujitsu adf duplex wia escl airscan quét giấy",
      connect: "điện thoại android camscan qr lan wifi gửi file",
      devtest: "bàn phím âm thanh",
    };
    const sections = GROUPS.map((group, i) => {
      const cards = group.items.map(id => {
        const p = PAGES[id];
        const node = el("button", { type: "button", class: "tile", "data-tool": id, onClick: () => showPage(id) },
          el("span", { class: "glyph" }, icon(id)),
          el("span", { class: "tile-info" }, el("span", { class: "tile-name" }, p.name),
            el("span", { class: "tile-desc" }, p.desc),
            p.render ? null : el("span", { class: "tile-badge" }, "Sắp có (bước " + p.step + ")")), icon("arrow"));
        return { node, text: fold([p.name, p.desc, aliases[id], id].join(" ")) };
      });
      const count = el("span", {});
      const section = el("section", {}, el("h2", { class: "group-title" }, group.title, count),
        el("div", { class: "tiles" }, cards.map(c => c.node)));
      results.append(section);
      return { section, cards, count, i };
    });
    const empty = el("div", { class: "empty-search" }, icon("search"), el("h2", {}, "Không tìm thấy công cụ"),
      el("button", { type: "button", onClick: () => { input.value = query = ""; category = -1; refresh(); input.focus(); } },
        "Xem tất cả công cụ"));
    results.append(empty);
    function refresh() {
      buttons.forEach((b, i) => b.setAttribute("aria-pressed", String(category === i - 1)));
      const term = fold(query);
      let total = 0;
      for (const { section, cards, count, i } of sections) {
        let n = 0;
        for (const c of cards) {
          c.node.hidden = (category !== -1 && category !== i) || !c.text.includes(term);
          if (!c.node.hidden) n++;
        }
        section.hidden = !n;
        count.textContent = n;
        total += n;
      }
      empty.hidden = total !== 0;
      counter.textContent = total;
    }
    input.addEventListener("input", () => { query = input.value; refresh(); });
    input.addEventListener("keydown", e => {
      if (e.key === "Enter" && !e.isComposing) results.querySelector(".tile:not([hidden])")?.click();
    });
    refresh();
    return root;
  }

  function init() {
    document.querySelector(".brand").prepend(icon("brand"));
    for (const id of ["tasks", "settings"]) {
      const name = PAGES[id].name;
      document.querySelector(".top").append(el("button", { class: "shortcut", type: "button",
        "aria-label": name, title: name, onClick: () => { if (app.page !== id) showPage(id); } }, icon(id)));
    }
    document.addEventListener("keydown", e => {
      if (!app.page && e.ctrlKey && e.key.toLowerCase() === "k" && document.getElementById("modal").hidden) {
        e.preventDefault();
        const input = document.querySelector(".psearch__input");
        input?.focus();
        input?.select();
      }
    });
  }
  return { init, home, keys, slide };
})();
