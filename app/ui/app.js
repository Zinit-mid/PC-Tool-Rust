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
  hardware: { name: "Thông số phần cứng", desc: "CPU, RAM, ổ đĩa, GPU, pin, sức khỏe máy.", step: "5.2" },
  defender: { name: "Windows Defender", desc: "Xem trạng thái, tắt tạm 15/30/60 phút có hẹn giờ bật lại.", step: "5.2" },
  cleanup: { name: "Dọn dẹp", desc: "Dọn rác, thư mục thông minh, file cứng đầu.", step: "5.3" },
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
