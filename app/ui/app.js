// Giao diện PC Tool. JavaScript thuần, không thư viện ngoài, không npm.
// Quy tắc: chỉ gửi LỰA CHỌN của người dùng cho Rust (không gửi lệnh / script); chữ hiển thị
// luôn qua textContent (không dùng HTML từ dữ liệu).
"use strict";

const tauri = window.__TAURI__;
const invoke = (cmd, args) => tauri.core.invoke(cmd, args);
const listen = (name, fn) => tauri.event.listen(name, fn);

// ---------- Tiện ích dựng giao diện ----------

/** Tạo phần tử: el("button", { class: "primary", onClick: fn }, "Chữ", con...). */
function el(tag, props, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on") && typeof value === "function") {
      node.addEventListener(key.slice(2).toLowerCase(), value);
    } else if (key === "class") {
      node.className = value;
    } else if (value === true) {
      node.setAttribute(key, "");
    } else {
      node.setAttribute(key, String(value));
    }
  }
  for (const child of children.flat()) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

function errorText(e) {
  if (typeof e === "string") return e;
  if (e && e.message) return e.message;
  return String(e);
}

// ---------- Trạng thái chung ----------

const app = {
  settings: null,
  /** Ô "Chạy thử" của phiên này (mặc định theo Cài đặt). */
  dryRun: true,
  /** Mã việc → hàm nhận sự kiện. */
  jobListeners: new Map(),
  /** Trang đang mở (null: Trang chủ). */
  page: null,
  /** Lỗi của lần đổi cài đặt gần nhất, hiện ở đầu trang Cài đặt. */
  settingsError: null,
};

function applySettings(view) {
  app.settings = view;
  document.getElementById("safe-mode").checked = view.safeMode;
  document.getElementById("safe-banner").hidden = !view.safeMode;
  const status = [];
  if (view.readOnly) status.push("Cài đặt chỉ đọc");
  document.getElementById("top-status").textContent = status.join(" · ");
}

async function changeSetting(ten, giaTri) {
  const r = await invoke("doi_cai_dat", { thayDoi: { ten, giaTri } });
  applySettings(r.view);
  if (!r.saved) {
    await showMessage(
      "Chưa lưu được cài đặt",
      "Thay đổi có hiệu lực trong lần mở này nhưng không ghi được ra file. Xem Nhật ký thao tác để biết lý do."
    );
  }
  return r.view;
}

// ---------- Hộp thoại ----------

let modalBusy = false;

/** Hiện hộp thoại. Trả về true nếu bấm Đồng ý. `okText` null: chỉ có một nút "Đóng". */
function showModal(title, bodyNodes, okText = "Đồng ý", cancelText = "Thôi") {
  if (modalBusy) return Promise.resolve(false);
  modalBusy = true;
  const modal = document.getElementById("modal");
  const ok = document.getElementById("modal-ok");
  const cancel = document.getElementById("modal-cancel");
  document.getElementById("modal-title").textContent = title;
  document.getElementById("modal-body").replaceChildren(...bodyNodes);
  ok.hidden = okText === null;
  ok.textContent = okText || "";
  cancel.textContent = okText === null ? "Đóng" : cancelText;
  modal.hidden = false;
  cancel.focus();

  return new Promise((resolve) => {
    const finish = (answer) => {
      modal.hidden = true;
      ok.removeEventListener("click", onOk);
      cancel.removeEventListener("click", onCancel);
      document.removeEventListener("keydown", onKey);
      modalBusy = false;
      resolve(answer);
    };
    const onOk = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (e) => { if (e.key === "Escape") finish(false); };
    ok.addEventListener("click", onOk);
    cancel.addEventListener("click", onCancel);
    document.addEventListener("keydown", onKey);
  });
}

function showMessage(title, text) {
  return showModal(title, [el("p", {}, text)], null);
}

// ---------- Chạy một thao tác thay đổi máy ----------

/**
 * Hỏi xác nhận rồi chạy một thao tác đã được Rust dựng sẵn (`preview` từ lệnh xem trước của
 * từng màn hình). Hiện tiến độ + nút Dừng trong `container`. Trả về sự kiện "xong", hoặc null
 * nếu người dùng bấm Thôi.
 */
async function runFix(preview, container) {
  const dryRun = app.dryRun;
  const body = [
    el("p", {}, "PC Tool sẽ làm những việc sau:"),
    el("ul", {}, preview.actions.map((a) => el("li", {}, a))),
  ];
  if (preview.safeMode) {
    body.push(el("div", { class: "note warn" },
      "Chế độ an toàn đang bật nên việc này sẽ bị khóa, máy không thay đổi gì."));
  }
  if (dryRun) {
    body.push(el("div", { class: "note ok" },
      "Đang bật Chạy thử: chỉ ghi vào nhật ký những việc sẽ làm, máy không thay đổi gì."));
  } else {
    if (preview.restorePoint) body.push(el("p", {}, "Trước khi làm sẽ tạo điểm khôi phục Windows."));
    if (!preview.undoable) body.push(el("p", { class: "hint" }, "Lưu ý: việc này không hoàn tác được."));
  }
  const agreed = await showModal(preview.title, body, dryRun ? "Chạy thử" : "Đồng ý");
  if (!agreed) {
    invoke("bo_sua", { ma: preview.token }).catch(() => {});
    return null;
  }

  let jobId;
  try {
    jobId = await invoke("xac_nhan_sua", { ma: preview.token, chayThu: dryRun });
  } catch (e) {
    await showMessage("Chưa chạy được", errorText(e));
    return null;
  }
  return watchJob(jobId, container, preview.title);
}

/** Vẽ khung tiến độ của một việc chạy nền; trả về Promise của sự kiện "xong". */
function watchJob(jobId, container, title) {
  const fill = el("div", { class: "job-bar-fill" });
  const bar = el("div", { class: "job-bar busy" }, fill);
  const text = el("div", { class: "job-text" }, "Đang bắt đầu...");
  const stop = el("button", {
    type: "button",
    onClick: async () => {
      stop.disabled = true;
      stop.textContent = "Đang dừng...";
      await invoke("dung_viec", { maViec: jobId }).catch(() => {});
    },
  }, "Dừng");
  const box = el("div", { class: "job card" }, el("h3", {}, title), bar, text, el("div", { class: "row" }, stop));
  container.append(box);

  return new Promise((resolve) => {
    app.jobListeners.set(jobId, (ev) => {
      if (ev.loai === "tienDo") {
        text.textContent = ev.text;
        if (typeof ev.percent === "number") {
          bar.classList.remove("busy");
          fill.style.width = ev.percent + "%";
        } else {
          bar.classList.add("busy");
        }
        return;
      }
      app.jobListeners.delete(jobId);
      bar.remove();
      stop.remove();
      const kind = { succeeded: "ok", simulated: "ok", blocked: "warn", cancelled: "warn",
        unverified: "warn", stillPresent: "warn", failed: "bad" }[ev.outcome] || "warn";
      text.replaceWith(el("div", { class: "note " + kind }, ev.message));
      resolve(ev);
    });
  });
}

// ---------- Các trang ----------

const GROUPS = [
  { title: "Kiểm tra & sửa lỗi", items: ["doctor", "hardware", "defender"] },
  { title: "Dọn dẹp & ứng dụng", items: ["cleanup", "installer", "uninstall"] },
  { title: "Tài liệu & video", items: ["video", "pdf"] },
  { title: "Khác", items: ["settings"] },
];

const PAGES = {
  doctor: { name: "Bác sĩ máy tính", desc: "Quét máy (chỉ đọc), giải thích lỗi, Sổ tay lỗi.", step: "5.7" },
  hardware: { name: "Thông số phần cứng", desc: "CPU, RAM, ổ đĩa, GPU, pin, sức khỏe máy.", render: renderHardware },
  defender: { name: "Windows Defender", desc: "Xem trạng thái, tắt tạm 15/30/60 phút có hẹn giờ bật lại.", render: renderDefender },
  cleanup: { name: "Dọn dẹp", desc: "Dọn rác, thư mục thông minh, file cứng đầu.", render: renderCleanup },
  installer: { name: "Cài nhanh ứng dụng", desc: "Cài app bằng winget, bộ chọn sẵn, lối tắt web.", step: "5.4" },
  uninstall: { name: "Gỡ ứng dụng", desc: "Chương trình, ứng dụng Store, tàn dư (chỉ cách ly).", step: "5.4" },
  video: { name: "Cắt / ghép video", desc: "Cắt, ghép bằng FFmpeg, có nút Dừng.", step: "5.5" },
  pdf: { name: "PDF: đọc chữ & Word", desc: "Đọc chữ (OCR) từ ảnh/PDF, chuyển Word ↔ PDF.", step: "5.6" },
  settings: { name: "Cài đặt", desc: "Chạy thử mặc định, Chế độ an toàn, Defender, nhật ký.", render: renderSettings },
};

function showPage(id) {
  app.page = id;
  const page = document.getElementById("page");
  const backBar = document.getElementById("back-bar");
  if (!id || !PAGES[id]) {
    backBar.hidden = true;
    page.replaceChildren(renderHome());
    return;
  }
  const info = PAGES[id];
  backBar.hidden = false;
  document.getElementById("page-title").textContent = info.name;
  const content = el("div", {});
  page.replaceChildren(content);
  if (info.render) {
    info.render(content);
  } else {
    content.append(el("div", { class: "card" },
      el("h3", {}, info.name),
      el("p", {}, "Màn hình này sẽ làm ở bước " + info.step + "."),
      el("p", { class: "hint" }, "Phần lõi đã viết và đã test tự động trên Windows (CI), nhưng chưa có giao diện.")));
  }
}

function renderHome() {
  const root = el("div", {});
  for (const group of GROUPS) {
    root.append(el("div", { class: "group-title" }, group.title));
    root.append(el("div", { class: "tiles" }, group.items.map((id) => {
      const p = PAGES[id];
      return el("button", { type: "button", class: "tile", onClick: () => showPage(id) },
        el("span", { class: "tile-name" }, p.name),
        el("span", { class: "tile-desc" }, p.desc),
        p.render ? null : el("span", { class: "tile-badge" }, "Sắp có (bước " + p.step + ")"));
    })));
  }
  return root;
}

function renderSettings(container) {
  const s = app.settings;
  // Mỗi thay đổi xong thì vẽ lại trang theo giá trị Rust trả về (kể cả khi bị từ chối).
  const guard = (fn) => async (e) => {
    app.settingsError = null;
    try {
      await fn(e);
    } catch (err) {
      app.settingsError = errorText(err);
    }
    showPage("settings");
  };
  if (app.settingsError) {
    container.append(el("div", { class: "note bad" }, app.settingsError));
    app.settingsError = null;
  }

  const dryDefault = el("input", { type: "checkbox", id: "set-dry", checked: s.dryRunDefault,
    onChange: guard(async (e) => {
      const v = await changeSetting("dryRunDefault", e.target.checked);
      app.dryRun = v.dryRunDefault;
      document.getElementById("dry-run").checked = app.dryRun;
    }) });
  const safe = el("input", { type: "checkbox", id: "set-safe", checked: s.safeMode,
    onChange: guard((e) => toggleSafeMode(e.target.checked)) });
  const minutes = el("select", { id: "set-minutes", onChange: guard((e) =>
    changeSetting("defenderOffMinutes", Number(e.target.value))) },
    [15, 30, 60].map((m) => el("option", { value: m, selected: m === s.defenderOffMinutes }, m + " phút")));
  const days = el("input", { type: "number", id: "set-days", min: 7, max: 365, step: 1,
    value: s.logRetentionDays,
    onChange: guard((e) => changeSetting("logRetentionDays", Number(e.target.value))) });

  container.append(
    s.warning ? el("div", { class: "note warn" }, s.warning) : null,
    el("div", { class: "card" },
      el("h3", {}, "An toàn"),
      el("div", { class: "row" }, el("label", { for: "set-dry" }, dryDefault, " Bật sẵn ô \"Chạy thử\" mỗi lần mở app")),
      el("div", { class: "row" }, el("label", { for: "set-safe" }, safe, " Chế độ an toàn (khóa mọi thao tác thay đổi máy)")),
      el("p", { class: "hint" }, "Hộp xác nhận trước khi sửa luôn bật, không tắt được.")),
    el("div", { class: "card" },
      el("h3", {}, "Windows Defender"),
      el("div", { class: "row" }, el("label", { for: "set-minutes" }, "Thời gian tắt tạm mặc định: "), minutes),
      el("p", { class: "hint" }, "Chỉ 15, 30 hoặc 60 phút. Luôn hẹn giờ bật lại trước khi tắt.")),
    el("div", { class: "card" },
      el("h3", {}, "Nhật ký"),
      el("div", { class: "row" }, el("label", { for: "set-days" }, "Giữ nhật ký (ngày, 7 đến 365): "), days),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Thư mục dữ liệu:"), el("span", { class: "mono" }, s.dataDir)),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Thư mục nhật ký:"), el("span", { class: "mono" }, s.logDir))),
  );
}

// ---------- Dùng chung cho các trang ----------

/** Bảng vấn đề: Mức / Vấn đề / Nguyên nhân, lời khuyên. */
function findingsTable(findings, emptyText) {
  if (!findings || findings.length === 0) return el("div", { class: "note ok" }, emptyText);
  return el("table", { class: "findings" },
    el("thead", {}, el("tr", {}, el("th", {}, "Mức"), el("th", {}, "Vấn đề"), el("th", {}, "Nguyên nhân / lời khuyên"))),
    el("tbody", {}, findings.map((f) => el("tr", { class: "sev-" + f.severity },
      el("td", {}, f.severityLabel), el("td", {}, f.title), el("td", {}, f.cause)))));
}

/** Chạy một việc chỉ đọc (lệnh trả về mã việc) và đợi kết quả. Trả về sự kiện "xong". */
async function runRead(cmd, args, container, title) {
  let jobId;
  try {
    jobId = await invoke(cmd, args);
  } catch (e) {
    container.append(el("div", { class: "note bad" }, errorText(e)));
    return null;
  }
  return watchJob(jobId, container, title);
}

/** Sao chép chữ. Không được thì bôi đen sẵn trong `textarea` để người dùng bấm Ctrl+C. */
async function copyText(text, textarea, msgBox) {
  msgBox.replaceChildren();
  try {
    await navigator.clipboard.writeText(text);
    msgBox.append(el("div", { class: "note ok" }, "Đã sao chép báo cáo."));
  } catch (e) {
    textarea.focus();
    textarea.select();
    msgBox.append(el("div", { class: "note warn" },
      "Không tự sao chép được. Chữ đã được bôi đen, hãy bấm Ctrl+C."));
  }
}

// ---------- Trang Phần cứng (chỉ đọc) ----------

function renderHardware(container) {
  const jobs = el("div", {});
  const result = el("div", {});
  const readBtn = el("button", { type: "button", class: "primary" }, "Đọc thông số");
  const copyBtn = el("button", { type: "button", disabled: true }, "Sao chép báo cáo");
  const copyMsg = el("div", {});
  let text = "";
  const textBox = el("textarea", { class: "report mono", readonly: true, rows: 14, "aria-label": "Thông số máy" });

  readBtn.addEventListener("click", async () => {
    readBtn.disabled = true;
    copyBtn.disabled = true;
    jobs.replaceChildren();
    result.replaceChildren();
    copyMsg.replaceChildren();
    const done = await runRead("doc_phan_cung", {}, jobs, "Đọc thông số máy");
    readBtn.disabled = false;
    if (!done || !done.data) return;
    jobs.replaceChildren();
    text = done.data.text;
    textBox.value = text;
    copyBtn.disabled = false;
    result.append(
      el("div", { class: "card" }, el("h3", {}, "Thông số máy"), textBox),
      el("div", { class: "card" }, el("h3", {}, "Sức khỏe"),
        findingsTable(done.data.findings, "Không thấy vấn đề trong những gì đọc được.")));
  });
  copyBtn.addEventListener("click", () => copyText(text, textBox, copyMsg));

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Thông số và sức khỏe phần cứng"),
      el("p", {}, "Bấm Đọc thông số để xem CPU, RAM, ổ cứng, card đồ họa, pin và tình trạng sức khỏe. " +
        "Mục này chỉ đọc thông tin, không thay đổi gì trên máy (dùng được cả khi bật Chế độ an toàn)."),
      el("div", { class: "row" }, readBtn, copyBtn),
      copyMsg),
    jobs, result);
}

// ---------- Trang Windows Defender ----------

function onOff(v, on, off) {
  if (v === true) return on;
  if (v === false) return off;
  return "không đọc được";
}

function renderDefender(container) {
  const statusBox = el("div", {});
  const jobs = el("div", {});
  const minutes = el("select", { id: "def-minutes" },
    [15, 30, 60].map((m) => el("option", { value: m, selected: m === app.settings.defenderOffMinutes }, m + " phút")));
  const checkBtn = el("button", { type: "button" }, "Kiểm tra trạng thái");
  const offBtn = el("button", { type: "button", class: "primary" }, "Tắt tạm Defender");
  const onBtn = el("button", { type: "button" }, "Bật lại ngay");
  const buttons = [checkBtn, offBtn, onBtn];
  const busy = (b) => buttons.forEach((x) => { x.disabled = b; });

  async function checkStatus() {
    busy(true);
    statusBox.replaceChildren();
    const done = await runRead("kiem_tra_defender", {}, statusBox, "Kiểm tra trạng thái");
    busy(false);
    if (!done || !done.data) return;
    const d = done.data;
    statusBox.replaceChildren(
      el("div", { class: "row" }, el("span", { class: "hint" }, "Bảo vệ thời gian thực:"),
        el("strong", {}, onOff(d.realTime, "ĐANG BẬT", "ĐANG TẮT"))),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Tamper Protection:"),
        el("strong", {}, onOff(d.tamperProtected, "bật", "tắt"))),
      d.serviceEnabled === false
        ? el("div", { class: "row" }, el("span", { class: "hint" }, "Defender không hoạt động trên máy này."))
        : null,
      d.findings.length ? findingsTable(d.findings, "") : null);
  }

  async function change(cmd, args) {
    busy(true);
    jobs.replaceChildren();
    try {
      const preview = await invoke(cmd, args);
      const done = await runFix(preview, jobs);
      if (done) await checkStatus();
    } catch (e) {
      jobs.append(el("div", { class: "note bad" }, errorText(e)));
    } finally {
      busy(false);
    }
  }

  checkBtn.addEventListener("click", checkStatus);
  offBtn.addEventListener("click", () => change("xem_truoc_tat_defender", { phut: Number(minutes.value) }));
  onBtn.addEventListener("click", () => change("xem_truoc_bat_defender", {}));

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Windows Defender"),
      el("p", {}, "Tắt tạm Defender để cài phần mềm bị chặn nhầm. App luôn hẹn giờ để Windows tự bật lại, " +
        "kể cả khi bạn tắt app hoặc khởi động lại máy."),
      el("p", { class: "hint" }, "Nếu Tamper Protection đang bật, Windows không cho app nào tắt Defender. " +
        "PC Tool chỉ báo lại, không tìm cách vượt qua.")),
    el("div", { class: "card" }, el("h3", {}, "Trạng thái hiện tại"), statusBox),
    el("div", { class: "card" },
      el("div", { class: "row" }, el("label", { for: "def-minutes" }, "Tắt trong:"), minutes, offBtn, onBtn, checkBtn),
      el("p", { class: "hint" }, "Làm theo ô \"Chạy thử\" và \"Chế độ an toàn\" ở thanh trên.")),
    jobs);

  checkStatus();
}

// ---------- Trang Dọn dẹp ----------

/** Các thẻ con trong một trang. `tabs`: [{ name, render(container) }]. */
function tabbed(container, tabs) {
  const body = el("div", {});
  const buttons = tabs.map((t, i) => el("button", {
    type: "button", class: "tab", role: "tab",
    onClick: () => select(i),
  }, t.name));
  // Vẽ mỗi thẻ một lần, đổi thẻ chỉ ẩn / hiện nên kết quả quét không mất.
  const panes = tabs.map(() => el("div", { role: "tabpanel" }));
  const drawn = new Set();
  function select(i) {
    buttons.forEach((b, j) => b.classList.toggle("active", i === j));
    panes.forEach((p, j) => { p.hidden = i !== j; });
    if (!drawn.has(i)) { drawn.add(i); tabs[i].render(panes[i]); }
  }
  body.append(...panes);
  container.append(el("div", { class: "tabs", role: "tablist" }, buttons), body);
  select(0);
}

/** Bấm một nút thay đổi máy: hỏi Rust dựng cách sửa (lệnh xem trước), rồi xác nhận + chạy. */
async function previewAndRun(cmd, args, jobs, busy) {
  busy(true);
  jobs.replaceChildren();
  try {
    const preview = await invoke(cmd, args);
    return await runFix(preview, jobs);
  } catch (e) {
    jobs.append(el("div", { class: "note bad" }, errorText(e)));
    return null;
  } finally {
    busy(false);
  }
}

function dryRunHint() {
  return el("p", { class: "hint" }, "Làm theo ô \"Chạy thử\" và \"Chế độ an toàn\" ở thanh trên. " +
    "Lần đầu nên bật Chạy thử và thử với thư mục không quan trọng.");
}

/** Nút "Chọn thư mục..." / "Chọn file...": hộp chọn của Windows, đường dẫn hiện ở `label`. */
function pickButton(text, cmd, onPicked) {
  return el("button", {
    type: "button",
    onClick: async () => {
      try {
        const path = await invoke(cmd);
        if (path) onPicked(path);
      } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
      }
    },
  }, text);
}

function renderCleanup(container) {
  tabbed(container, [
    { name: "Dọn rác", render: renderJunk },
    { name: "Thư mục thông minh", render: renderSmartFolder },
    { name: "File cứng đầu / Quyền", render: renderStubborn },
  ]);
}

function renderJunk(container) {
  const jobs = el("div", {});
  const result = el("div", {});
  const scanBtn = el("button", { type: "button", class: "primary" }, "Quét");
  const cleanBtn = el("button", { type: "button", disabled: true }, "Dọn");
  let token = null;
  let boxes = [];
  const busy = (b) => {
    scanBtn.disabled = b;
    cleanBtn.disabled = b || token === null;
  };

  async function scan() {
    busy(true);
    token = null;
    jobs.replaceChildren();
    result.replaceChildren();
    const done = await runRead("quet_rac", {}, jobs, "Quét rác");
    if (done && done.data) {
      jobs.replaceChildren();
      token = done.data.token;
      boxes = [];
      const rows = done.data.rows.map((r) => {
        const box = el("input", { type: "checkbox", checked: r.selected, disabled: r.bytes === 0,
          "aria-label": r.name });
        if (r.bytes > 0) boxes.push({ id: r.id, box });
        return el("tr", {},
          el("td", {}, box), el("td", {}, r.name),
          el("td", {}, r.error ? "Không quét được: " + r.error : r.description),
          el("td", { class: "num" }, r.files), el("td", { class: "num" }, r.sizeText));
      });
      result.append(el("div", { class: "card" },
        el("table", { class: "findings" },
          el("thead", {}, el("tr", {}, el("th", {}, "Dọn"), el("th", {}, "Mục"), el("th", {}, "Chi tiết"),
            el("th", {}, "Số file"), el("th", {}, "Dung lượng"))),
          el("tbody", {}, rows),
          el("tfoot", {}, el("tr", {}, el("td", {}), el("th", {}, "Tổng"), el("td", {}), el("td", {}),
            el("th", { class: "num" }, done.data.totalText))))));
    }
    busy(false);
  }

  async function clean() {
    const ids = boxes.filter((b) => b.box.checked).map((b) => b.id);
    if (ids.length === 0) {
      await showMessage("Chưa chọn mục nào", "Hãy tick ít nhất một mục có rác rồi bấm Dọn.");
      return;
    }
    const done = await previewAndRun("xem_truoc_don_rac", { maQuet: token, cacMuc: ids }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      result.replaceChildren(el("p", { class: "hint" }, "Bấm Quét lại để xem dung lượng sau khi dọn."));
      token = null;
      busy(false);
    }
  }

  scanBtn.addEventListener("click", scan);
  cleanBtn.addEventListener("click", clean);
  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Dọn dẹp rác"),
      el("p", {}, "Bấm Quét để xem dung lượng từng mục, tick mục cần dọn rồi bấm Dọn. " +
        "Chỉ xóa file tạm/cache, không đụng dữ liệu cá nhân."),
      el("div", { class: "row" }, scanBtn, cleanBtn),
      dryRunHint()),
    jobs, result);
}

function renderSmartFolder(container) {
  const jobs = el("div", {});
  const result = el("div", {});
  const pathText = el("span", { class: "mono" }, "Chưa chọn thư mục.");
  let path = null;
  let dupToken = null;
  let planToken = null;
  const scanBtn = el("button", { type: "button", class: "primary" }, "Quét file trùng");
  const moveBtn = el("button", { type: "button" }, "Chuyển file trùng");
  const planBtn = el("button", { type: "button" }, "Xem gợi ý sắp xếp");
  const sortBtn = el("button", { type: "button" }, "Sắp xếp theo loại");
  let running = false;
  const busy = (b) => {
    running = b;
    pick.disabled = b;
    scanBtn.disabled = b || !path;
    planBtn.disabled = b || !path;
    moveBtn.disabled = b || dupToken === null;
    sortBtn.disabled = b || planToken === null;
  };
  const pick = pickButton("Chọn thư mục...", "chon_thu_muc", (p) => {
    path = p;
    pathText.textContent = p;
    dupToken = null;
    planToken = null;
    jobs.replaceChildren();
    result.replaceChildren();
    busy(running);
  });

  async function read(cmd, title, show) {
    busy(true);
    dupToken = null;
    planToken = null;
    jobs.replaceChildren();
    result.replaceChildren();
    const done = await runRead(cmd, { duongDan: path }, jobs, title);
    if (done && done.data) {
      jobs.replaceChildren();
      show(done.data);
    }
    busy(false);
  }

  function showDuplicates(d) {
    if (d.totalGroups === 0) {
      result.append(el("div", { class: "note ok" }, "Không thấy file trùng nội dung trong thư mục này."));
      return;
    }
    dupToken = d.token;
    const shown = d.groups.length < d.totalGroups
      ? el("p", { class: "hint" }, "Chỉ hiện " + d.groups.length + " nhóm đầu, nhưng sẽ chuyển đủ " + d.totalGroups + " nhóm.")
      : null;
    result.append(el("div", { class: "card" },
      el("h3", {}, d.totalGroups + " nhóm trùng, " + d.totalExtras + " file thừa, phí " + d.wastedText),
      shown,
      el("table", { class: "findings" },
        el("thead", {}, el("tr", {}, el("th", {}, "Giữ lại (bản cũ nhất)"), el("th", {}, "File thừa sẽ chuyển đi"),
          el("th", {}, "Mỗi file"), el("th", {}, "Phí"))),
        el("tbody", {}, d.groups.map((g) => el("tr", {},
          el("td", { class: "mono" }, g.keep),
          el("td", { class: "mono" }, g.extras.map((x) => el("div", {}, x))),
          el("td", { class: "num" }, g.sizeText), el("td", { class: "num" }, g.wastedText)))))));
  }

  function showPlan(d) {
    if (d.total === 0) {
      result.append(el("div", { class: "note ok" }, "Không có file nào cần sắp xếp trong thư mục này."));
      return;
    }
    planToken = d.token;
    const shown = d.rows.length < d.total
      ? el("p", { class: "hint" }, "Chỉ hiện " + d.rows.length + " file đầu, nhưng sẽ sắp xếp đủ " + d.total + " file.")
      : null;
    result.append(el("div", { class: "card" },
      el("h3", {}, "Gợi ý: " + d.total + " file chuyển vào thư mục theo loại"),
      shown,
      el("table", { class: "findings" },
        el("thead", {}, el("tr", {}, el("th", {}, "File"), el("th", {}, "Chuyển vào"), el("th", {}, "Dung lượng"))),
        el("tbody", {}, d.rows.map((r) => el("tr", {},
          el("td", { class: "mono" }, r.file), el("td", {}, r.folder), el("td", { class: "num" }, r.sizeText)))))));
  }

  async function change(cmd, token) {
    const done = await previewAndRun(cmd, { maQuet: token }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      // Thư mục đã đổi: kết quả quét cũ không còn đúng.
      dupToken = null;
      planToken = null;
      result.replaceChildren();
      busy(false);
    }
  }

  scanBtn.addEventListener("click", () => read("quet_file_trung", "Tìm file trùng", showDuplicates));
  planBtn.addEventListener("click", () => read("goi_y_sap_xep", "Xem gợi ý sắp xếp", showPlan));
  moveBtn.addEventListener("click", () => change("xem_truoc_chuyen_trung", dupToken));
  sortBtn.addEventListener("click", () => change("xem_truoc_sap_xep", planToken));
  busy(false);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Dọn thư mục thông minh"),
      el("p", {}, "Chọn một thư mục (ví dụ Downloads hoặc Desktop). PC Tool tìm file trùng nội dung và gợi ý " +
        "sắp xếp theo loại. App KHÔNG xóa file nào: file trùng được chuyển sang một thư mục riêng bắt đầu " +
        "bằng _PCTool_ và có file vi-tri-cu.csv để bạn kéo lại."),
      el("div", { class: "row" }, pick, pathText),
      el("div", { class: "row" }, scanBtn, moveBtn),
      el("div", { class: "row" }, planBtn, sortBtn),
      dryRunHint()),
    jobs, result);
}

function renderStubborn(container) {
  const jobs = el("div", {});
  const pathText = el("span", { class: "mono" }, "Chưa chọn đường dẫn.");
  const moveCodeText = el("strong", {}, "(chọn đường dẫn trước)");
  let path = null;
  const grantCode = el("input", { type: "text", id: "code-grant", autocomplete: "off", spellcheck: "false" });
  const moveCode = el("input", { type: "text", id: "code-move", autocomplete: "off", spellcheck: "false" });
  const emptyCode = el("input", { type: "text", id: "code-empty", autocomplete: "off", spellcheck: "false" });
  const grantBtn = el("button", { type: "button" }, "Cấp quyền");
  const moveBtn = el("button", { type: "button" }, "Chuyển vào thùng");
  const emptyBtn = el("button", { type: "button", class: "danger" }, "Dọn thùng");
  let running = false;
  const busy = (b) => {
    running = b;
    pickDir.disabled = b;
    pickFile.disabled = b;
    grantBtn.disabled = b || !path;
    moveBtn.disabled = b || !path;
    emptyBtn.disabled = b;
  };
  async function picked(p) {
    jobs.replaceChildren();
    try {
      const code = await invoke("ma_chuyen_vao_thung", { duongDan: p });
      path = p;
      pathText.textContent = p;
      moveCodeText.textContent = code;
    } catch (e) {
      path = null;
      pathText.textContent = "Chưa chọn đường dẫn.";
      moveCodeText.textContent = "(chọn đường dẫn trước)";
      jobs.append(el("div", { class: "note bad" }, errorText(e)));
    }
    grantCode.value = "";
    moveCode.value = "";
    busy(running);
  }
  const pickDir = pickButton("Chọn thư mục...", "chon_thu_muc", picked);
  const pickFile = pickButton("Chọn file...", "chon_file", picked);

  grantBtn.addEventListener("click", () =>
    previewAndRun("xem_truoc_cap_quyen", { duongDan: path, ma: grantCode.value }, jobs, busy));
  moveBtn.addEventListener("click", () =>
    previewAndRun("xem_truoc_chuyen_vao_thung", { duongDan: path, ma: moveCode.value }, jobs, busy));
  emptyBtn.addEventListener("click", () =>
    previewAndRun("xem_truoc_don_thung", { ma: emptyCode.value }, jobs, busy));
  busy(false);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "File cứng đầu / Cấp lại quyền"),
      el("p", {}, "Dùng khi một thư mục/file không mở, không xóa được vì thiếu quyền (thường là dữ liệu từ ổ " +
        "Windows cũ). PC Tool KHÔNG xóa thẳng: file được CHUYỂN vào thùng riêng của PC Tool, bạn xem lại rồi " +
        "mới dọn thùng. Không đụng thư mục hệ thống."),
      el("div", { class: "note warn" }, "Chưa thử trên máy thật; hãy thử với thư mục không quan trọng."),
      el("div", { class: "row" }, pickDir, pickFile, pathText),
      dryRunHint()),
    el("div", { class: "card" },
      el("h3", {}, "1. Cấp lại toàn quyền (lưu quyền cũ trước)"),
      el("div", { class: "row" }, el("label", { for: "code-grant" }, "Gõ mã CAP QUYEN:"), grantCode, grantBtn)),
    el("div", { class: "card" },
      el("h3", {}, "2. Chuyển vào thùng PC Tool (thay cho xóa)"),
      el("p", { class: "hint" }, "Mã xác nhận: CHUYEN + khoảng trắng + tên file/thư mục."),
      el("div", { class: "row" }, el("label", { for: "code-move" }, "Gõ mã "), moveCodeText, moveCode, moveBtn)),
    el("div", { class: "card" },
      el("h3", {}, "3. Dọn thùng PC Tool (XÓA THẬT, không hoàn tác)"),
      el("div", { class: "row" }, el("label", { for: "code-empty" }, "Gõ mã XOA THUNG:"), emptyCode, emptyBtn)),
    jobs);
}

async function toggleSafeMode(on) {
  if (!on) {
    const sure = await showModal("Tắt Chế độ an toàn?", [
      el("p", {}, "Khi tắt, các nút sửa / dọn / cài / gỡ sẽ được phép thay đổi máy (vẫn hỏi xác nhận từng lần)."),
    ], "Tắt Chế độ an toàn");
    if (!sure) {
      document.getElementById("safe-mode").checked = true;
      return;
    }
  }
  await changeSetting("safeMode", on);
}

// ---------- Nhật ký ----------

const MAX_LOG_LINES = 500;

function appendLog(line) {
  const box = document.getElementById("log-box");
  const atBottom = box.scrollTop + box.clientHeight >= box.scrollHeight - 4;
  box.append(document.createTextNode(line + "\n"));
  while (box.childNodes.length > MAX_LOG_LINES) box.firstChild.remove();
  if (atBottom) box.scrollTop = box.scrollHeight;
}

// ---------- Khởi động ----------

async function start() {
  const pong = await invoke("ping");
  if (pong !== "pong") throw new Error("Lệnh ping trả về sai: " + pong);

  await listen("viec", (e) => {
    const fn = app.jobListeners.get(e.payload.jobId);
    if (fn) fn(e.payload);
  });
  await listen("nhat-ky", (e) => appendLog(e.payload));
  for (const line of await invoke("lay_nhat_ky")) appendLog(line);

  const view = await invoke("lay_cai_dat");
  applySettings(view);
  app.dryRun = view.dryRunDefault;

  const dry = document.getElementById("dry-run");
  dry.checked = app.dryRun;
  dry.addEventListener("change", () => { app.dryRun = dry.checked; });

  const safe = document.getElementById("safe-mode");
  safe.addEventListener("change", () => {
    toggleSafeMode(safe.checked)
      .catch((e) => showMessage("Lỗi", errorText(e)))
      .finally(() => { if (app.page === "settings") showPage("settings"); });
  });

  document.getElementById("home-button").addEventListener("click", () => showPage(null));
  document.getElementById("open-log-dir").addEventListener("click", () => {
    invoke("mo_thu_muc_nhat_ky").catch((e) => showMessage("Không mở được", errorText(e)));
  });

  showPage(null);
}

// Dùng cho các màn hình ở bước sau.
window.PCTool = { el, invoke, runFix, watchJob, showModal, showMessage, errorText };

document.addEventListener("DOMContentLoaded", () => {
  start()
    .then(() => invoke("bao_san_sang", { ok: true, loi: null }))
    .catch((e) => {
      const text = errorText(e);
      document.getElementById("page").replaceChildren(
        el("div", { class: "note bad" }, "Giao diện không khởi động được: " + text));
      invoke("bao_san_sang", { ok: false, loi: text }).catch(() => {});
    });
});
