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

// append / replaceChildren gốc của trình duyệt in chữ "null" khi gặp null: bỏ qua null, undefined, false.
for (const name of ["append", "prepend", "replaceChildren"]) {
  const native = Element.prototype[name];
  Element.prototype[name] = function (...nodes) {
    return native.apply(this, nodes.filter((n) => n !== null && n !== undefined && n !== false));
  };
}

/** Như replaceChildren nhưng bỏ qua null / false (phần tử không hiện). */
function fill(node, ...children) {
  node.replaceChildren(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
}

function errorText(e) {
  if (typeof e === "string") return e;
  if (e && e.message) return e.message;
  return String(e);
}

// ---------- Trạng thái chung ----------

const app = {
  settings: null,
  /** Mã việc → hàm nhận sự kiện. */
  jobListeners: new Map(),
  /** Trang đang mở (null: Trang chủ). */
  page: null,
  /** Kết quả ô Tình trạng nhanh (đọc lại khi bấm "Đọc lại"). */
  overview: null,
  /** Tên model AI người dùng gõ (chỉ nhớ trong lần mở app). */
  doctorModel: "",
  /** Lỗi của lần đổi cài đặt gần nhất, hiện ở đầu trang Cài đặt. */
  settingsError: null,
};

function applySettings(view) {
  app.settings = view;
  document.getElementById("safe-banner").hidden = !view.safeMode;
  const status = [];
  if (view.readOnly) status.push("Cài đặt chỉ đọc");
  document.getElementById("top-status").textContent = status.join(" · ");
}

/** Công tắc "Máy yếu" ở thanh trên. */
function applyLowEnd(v) {
  document.getElementById("low-end").value = v.mode;
  document.getElementById("low-end-state").textContent =
    (v.active ? "đang BẬT" : "đang tắt") + (v.tier ? " · máy " + v.tier : "");
  document.getElementById("low-end-label").title = v.detail +
    "\nKhi bật: FFmpeg, Tesseract, PowerShell chạy ưu tiên thấp, quét ổ ở chế độ nền, ít luồng hơn để máy không đơ.";
}

async function setupLowEnd() {
  const box = document.getElementById("low-end");
  box.addEventListener("change", async () => {
    try {
      applyLowEnd(await invoke("doi_may_yeu", { cheDo: box.value }));
    } catch (e) {
      await showMessage("Không đổi được", errorText(e));
    }
  });
  const refresh = async () => {
    try {
      const v = await invoke("may_yeu");
      applyLowEnd(v);
      return v.tier !== "";
    } catch (e) {
      return true;
    }
  };
  // Cấu hình máy đọc ở nền lúc mở app (vài giây): hỏi lại vài lần cho tới khi có.
  if (!(await refresh())) {
    let tries = 0;
    const timer = setInterval(async () => {
      tries++;
      if ((await refresh()) || tries >= 20) clearInterval(timer);
    }, 3000);
  }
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
  const body = [
    el("p", {}, "Tool PC sẽ làm những việc sau:"),
    el("ul", {}, preview.actions.map((a) => el("li", {}, a))),
  ];
  if (preview.safeMode) {
    body.push(el("div", { class: "note warn" },
      "Chế độ an toàn đang bật nên việc này sẽ bị khóa, máy không thay đổi gì."));
  }
  if (!preview.safeMode) {
    if (preview.restorePoint) body.push(el("p", {}, "Trước khi làm sẽ tạo điểm khôi phục Windows."));
    if (!preview.undoable) body.push(el("p", { class: "hint" }, "Lưu ý: việc này không hoàn tác được."));
    body.push(el("p", { class: "strong" }, "Bấm Đồng ý là làm thật, máy sẽ thay đổi ngay."));
  }
  const agreed = await showModal(preview.title, body, "Đồng ý");
  if (!agreed) {
    invoke("bo_sua", { ma: preview.token }).catch(() => {});
    return null;
  }

  let jobId;
  try {
    jobId = await invoke("xac_nhan_sua", { ma: preview.token, chayThu: false });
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

/** Icon của app: ảnh PNG nhúng (chỉ nhận data:image/png), không có thì ô tròn chữ cái đầu. */
function appBadge(name, icon) {
  if (typeof icon === "string" && icon.startsWith("data:image/png;base64,")) {
    return el("img", { class: "app-icon", src: icon, alt: "", width: 24, height: 24 });
  }
  const letter = (name || "?").trim().charAt(0).toUpperCase() || "?";
  let h = 0;
  for (const c of name || "") h = (h * 31 + c.charCodeAt(0)) % 360;
  const badge = el("span", { class: "app-letter", "aria-hidden": "true" }, letter);
  badge.style.background = "hsl(" + h + ", 55%, 45%)";
  return badge;
}

const GROUPS = [
  { title: "Kiểm tra & sửa lỗi", items: ["status", "doctor", "notebook", "printer", "hardware", "devtest", "netspeed", "defender"] },
  { title: "Dọn dẹp & ứng dụng", items: ["cleanup", "startup", "installer", "uninstall"] },
  { title: "Tài liệu & video", items: ["video", "pdf"] },
  { title: "Khác", items: ["github", "settings"] },
];

const PAGES = {
  status: { name: "Tình trạng máy", desc: "Xem nhanh Defender, ổ đĩa, cập nhật... (chỉ đọc, mở khi cần).", render: (c) => c.append(renderOverview()) },
  doctor: { name: "Bác sĩ máy tính", desc: "Quét máy (chỉ đọc), AI giải thích lỗi, xuất báo cáo.", render: renderDoctor },
  notebook: { name: "Sổ tay lỗi", desc: "Lỗi đã biết và cách sửa (chữ để đọc), AI dùng khi giải thích.", render: renderNotebook },
  printer: { name: "Máy in", desc: "Quét lỗi máy in, gợi ý và hướng dẫn sửa, dọn lệnh in kẹt.", render: renderPrinter },
  hardware: { name: "Thông số phần cứng", desc: "CPU, RAM, ổ đĩa, GPU, pin, sức khỏe máy.", render: renderHardware },
  devtest: { name: "Test phím, chuột, loa", desc: "Bấm thử từng phím, nút chuột, con lăn; nghe loa trái / phải.", render: renderDeviceTest },
  startup: { name: "Khởi động cùng Windows", desc: "App tự chạy khi bật máy: tắt bớt cho máy lên nhanh (bật lại được).", render: renderStartup },
  netspeed: { name: "Tốc độ mạng", desc: "Đo tốc độ tải về, tải lên và ping (máy chủ Cloudflare).", render: renderNetSpeed },
  defender: { name: "Windows Defender", desc: "Xem trạng thái, tắt tạm 15/30/60 phút có hẹn giờ bật lại.", render: renderDefender },
  cleanup: { name: "Dọn dẹp", desc: "Dọn rác, thư mục thông minh, file cứng đầu.", render: renderCleanup },
  installer: { name: "Cài nhanh ứng dụng", desc: "Cài app bằng winget, bộ chọn sẵn, lối tắt web.", render: renderInstaller },
  uninstall: { name: "Gỡ ứng dụng", desc: "Chương trình, ứng dụng Store, tàn dư (chỉ cách ly).", render: renderUninstall },
  video: { name: "Cắt / ghép video", desc: "Cắt, ghép bằng FFmpeg, có nút Dừng.", render: renderVideo },
  pdf: { name: "PDF & tài liệu", desc: "Đọc chữ (OCR), chuyển Word ↔ PDF, tách / ghép / xoay trang PDF.", render: renderPdf },
  github: { name: "Quản lý GitHub", desc: "Kết nối tài khoản và kiểm tra dữ liệu kho mã.", render: renderGithub },
  settings: { name: "Cài đặt", desc: "Chế độ an toàn, Defender, nhật ký, cập nhật.", render: renderSettings },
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
      el("div", { class: "row" }, el("label", { for: "set-safe" }, safe, " Chế độ an toàn (khóa mọi thao tác thay đổi máy)")),
      el("p", { class: "hint" }, "Hộp xác nhận trước khi sửa luôn bật, không tắt được. Muốn chỉ xem, không sửa gì: bật Chế độ an toàn.")),
    el("div", { class: "card" },
      el("h3", {}, "Windows Defender"),
      el("div", { class: "row" }, el("label", { for: "set-minutes" }, "Thời gian tắt tạm mặc định: "), minutes),
      el("p", { class: "hint" }, "Chỉ 15, 30 hoặc 60 phút. Luôn hẹn giờ bật lại trước khi tắt.")),
    el("div", { class: "card" },
      el("h3", {}, "Nhật ký"),
      el("div", { class: "row" }, el("label", { for: "set-days" }, "Giữ nhật ký (ngày, 7 đến 365): "), days),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Thư mục dữ liệu:"), el("span", { class: "mono" }, s.dataDir)),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Thư mục nhật ký:"), el("span", { class: "mono" }, s.logDir))),
    renderUpdateCard(),
  );
}

// ---------- Tự cập nhật ----------

/** Thẻ "Phiên bản & cập nhật" ở trang Cài đặt. */
function renderUpdateCard() {
  const box = el("div", {});
  const btn = el("button", { type: "button" }, "Kiểm tra cập nhật");
  btn.addEventListener("click", async () => {
    btn.disabled = true;
    fill(box);
    const done = await runRead("kiem_tra_cap_nhat", {}, box, "Kiểm tra cập nhật");
    if (done && done.data && done.data.available) showUpdate(done.data);
    btn.disabled = false;
  });
  return el("div", { class: "card" },
    el("h3", {}, "Phiên bản & cập nhật"),
    el("div", { class: "row" }, el("span", {}, "Đang dùng Tool PC " + (app.settings.version || "?") + "."), btn),
    el("p", { class: "hint" }, "Chỉ tải bản mới từ GitHub của Tool PC, bắt buộc khớp mã SHA256. " +
      "Cập nhật đi qua hộp xác nhận như mọi thao tác khác; bản cũ được giữ tới lần mở app sau."),
    box);
}

/** Dải báo có bản mới ở đầu app. */
function showUpdate(v) {
  const banner = document.getElementById("update-banner");
  const jobs = el("div", {});
  const later = el("button", { type: "button", onClick: () => { banner.hidden = true; } }, "Để sau");
  const go = el("button", { type: "button", class: "primary" }, "Cập nhật");
  const busy = (b) => { go.disabled = later.disabled = b; };
  go.addEventListener("click", async () => {
    const done = await previewAndRun("xem_truoc_cap_nhat", {}, jobs, busy);
    if (done && done.outcome === "succeeded") {
      go.hidden = true;
      later.hidden = true;
      const now = await showModal("Đã cập nhật", [el("p", {}, "Đã cập nhật lên bản " + v.version + ". Bấm Mở lại để chạy bản mới.")],
        "Mở lại ngay", "Để sau");
      if (!now) {
        jobs.append(el("div", { class: "note ok" }, "Bản mới sẽ chạy khi bạn tắt rồi mở lại Tool PC."));
        return;
      }
      try {
        await invoke("mo_lai_sau_cap_nhat");
      } catch (e) {
        jobs.append(el("div", { class: "note bad" }, errorText(e)));
      }
    }
  });
  fill(banner,
    el("div", { class: "row" },
      el("strong", {}, "Có bản Tool PC mới " + v.version),
      el("span", {}, "(đang dùng " + v.current + ", tải về khoảng " + v.sizeMb + " MB)"),
      v.blocked ? null : go, later),
    v.blocked ? el("div", { class: "hint" }, "Chưa tự cập nhật được: " + v.blocked) : null,
    v.notes ? el("details", {}, el("summary", {}, "Có gì mới"), el("pre", { class: "sample" }, v.notes)) : null,
    jobs);
  banner.hidden = false;
}

/** Lúc mở app: hỏi GitHub im lặng (không có mạng thì thôi), có bản mới thì hiện dải báo. */
async function checkUpdateQuietly() {
  if (!app.settings || app.settings.version === "0.1.0") return;
  try {
    const jobId = await invoke("kiem_tra_cap_nhat");
    app.jobListeners.set(jobId, (ev) => {
      if (ev.loai === "tienDo") return;
      app.jobListeners.delete(jobId);
      if (ev.outcome === "succeeded" && ev.data && ev.data.available) showUpdate(ev.data);
    });
  } catch (e) {
    // Không kiểm tra được thì thôi, không làm phiền.
  }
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
    msgBox.append(el("div", { class: "note ok" }, "Đã sao chép."));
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

// ---------- Trang Tốc độ mạng (chỉ đọc) ----------

/** Số kiểu Việt Nam: 95,3. */
function vnNumber(v) {
  return typeof v === "number" && isFinite(v) ? v.toFixed(1).replace(".", ",") : "?";
}

function speedBox(label, value, unit, sub) {
  return el("div", { class: "speed-box" },
    el("div", { class: "speed-label" }, label),
    el("div", { class: "speed-value" }, value, el("span", { class: "speed-unit" }, " " + unit)),
    sub ? el("div", { class: "hint" }, sub) : null);
}

function speedHistoryTable(list) {
  if (!list || list.length === 0) return el("p", { class: "hint" }, "Chưa có lần đo nào.");
  return el("table", { class: "findings" },
    el("thead", {}, el("tr", {},
      el("th", {}, "Lúc đo"), el("th", { class: "num" }, "Ping (ms)"),
      el("th", { class: "num" }, "Tải về (Mbps)"), el("th", { class: "num" }, "Tải lên (Mbps)"),
      el("th", {}, "Máy chủ"))),
    el("tbody", {}, list.map((h) => el("tr", {},
      el("td", {}, h.when), el("td", { class: "num" }, vnNumber(h.pingMs)),
      el("td", { class: "num" }, vnNumber(h.downloadMbps)), el("td", { class: "num" }, vnNumber(h.uploadMbps)),
      el("td", {}, h.server)))));
}

function renderNetSpeed(container) {
  const jobs = el("div", {});
  const result = el("div", {});
  const historyBox = el("div", {});
  const startBtn = el("button", { type: "button", class: "primary" }, "Bắt đầu đo");

  invoke("lich_su_toc_do_mang")
    .then((list) => fill(historyBox, speedHistoryTable(list)))
    .catch((e) => fill(historyBox, el("div", { class: "note bad" }, errorText(e))));

  startBtn.addEventListener("click", async () => {
    startBtn.disabled = true;
    jobs.replaceChildren();
    result.replaceChildren();
    const done = await runRead("do_toc_do_mang", {}, jobs, "Đang đo tốc độ mạng");
    startBtn.disabled = false;
    if (!done || !done.data) return;
    jobs.replaceChildren();
    const r = done.data.result;
    result.append(el("div", { class: "card" },
      el("h3", {}, "Kết quả"),
      el("div", { class: "speed-row" },
        speedBox("Tải về", vnNumber(r.downloadMbps), "Mbps", "≈ " + vnNumber(r.downloadMbps / 8) + " MB/giây"),
        speedBox("Tải lên", vnNumber(r.uploadMbps), "Mbps", "≈ " + vnNumber(r.uploadMbps / 8) + " MB/giây"),
        speedBox("Ping", vnNumber(r.pingMs), "ms", "dao động " + vnNumber(r.jitterMs) + " ms")),
      el("div", { class: "note ok" }, r.rating),
      el("p", { class: "hint" }, "Máy chủ đo: " + r.server + ". Lần đo này dùng khoảng " +
        Math.round((r.downloadBytes + r.uploadBytes) / 1e6) + " MB dữ liệu."),
      done.data.historyError ? el("div", { class: "note warn" }, done.data.historyError) : null));
    fill(historyBox, speedHistoryTable(done.data.history));
  });

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Đo tốc độ mạng Internet"),
      el("p", {}, "Đo tốc độ tải về, tải lên và ping tới máy chủ Cloudflare gần nhất (thường ở Hà Nội hoặc TP.HCM). " +
        "Mục này chỉ đọc, không thay đổi gì trên máy."),
      el("div", { class: "note warn" },
        "Đo mất khoảng 30 giây và tốn dung lượng mạng (khoảng 150 MB với mạng 100 Mbps, mạng càng nhanh càng tốn). " +
        "Nếu đang dùng 4G / 5G phát Wi-Fi, hãy cân nhắc."),
      el("div", { class: "row" }, startBtn),
      el("p", { class: "hint" }, "Kết quả chỉ là ước lượng: phụ thuộc Wi-Fi, giờ cao điểm, máy khác đang dùng mạng. " +
        "Mbps = megabit mỗi giây; chia 8 ra MB mỗi giây (100 Mbps ≈ 12,5 MB/giây).")),
    jobs, result,
    el("div", { class: "card" }, el("h3", {}, "10 lần đo gần nhất"), historyBox));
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
  const tamperBtn = el("button", { type: "button" }, "Mở cài đặt Tamper Protection");
  const buttons = [checkBtn, offBtn, onBtn, tamperBtn];
  const busy = (b) => buttons.forEach((x) => { x.disabled = b; });

  async function checkStatus() {
    busy(true);
    statusBox.replaceChildren();
    const done = await runRead("kiem_tra_defender", {}, statusBox, "Kiểm tra trạng thái");
    busy(false);
    if (!done || !done.data) return;
    const d = done.data;
    fill(statusBox,
      el("div", { class: "row" }, el("span", { class: "hint" }, "Bảo vệ thời gian thực:"),
        el("strong", {}, onOff(d.realTime, "ĐANG BẬT", "ĐANG TẮT"))),
      el("div", { class: "row" }, el("span", { class: "hint" }, "Tamper Protection:"),
        el("strong", {}, onOff(d.tamperProtected, "bật", "tắt"))),
      d.serviceEnabled === false
        ? el("div", { class: "row" }, el("span", { class: "hint" }, "Defender không hoạt động trên máy này."))
        : null,
      d.tamperProtected === true
        ? el("div", { class: "note warn" },
          el("strong", {}, "Tamper Protection đang BẬT nên Windows không cho Tool PC tắt Defender. "),
          "Cách làm: bấm \"Mở cài đặt Tamper Protection\" bên dưới, gạt công tắc Tamper Protection sang Tắt, " +
          "rồi quay lại đây bấm \"Tắt tạm Defender\". Xong việc, nhớ vào lại và gạt Tamper Protection sang Bật " +
          "(Tamper Protection KHÔNG tự bật lại; Defender thì tự bật lại khi hết giờ).")
        : null,
      d.timerActive
        ? el("div", { class: "note ok" }, "Đang có hẹn giờ: Windows sẽ tự bật lại Defender khi hết giờ.")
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
  tamperBtn.addEventListener("click", async () => {
    try {
      await invoke("mo_cai_dat_tamper");
    } catch (e) {
      await showMessage("Không mở được Windows Security", errorText(e));
    }
  });

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Windows Defender"),
      el("p", {}, "Tắt tạm Defender để cài phần mềm bị chặn nhầm. App luôn hẹn giờ để Windows tự bật lại, " +
        "kể cả khi bạn tắt app hoặc khởi động lại máy."),
      el("p", { class: "hint" }, "Nếu Tamper Protection đang bật, Windows không cho app nào tắt Defender. " +
        "Tool PC chỉ báo lại, không tìm cách vượt qua.")),
    el("div", { class: "card" }, el("h3", {}, "Trạng thái hiện tại"), statusBox),
    el("div", { class: "card" },
      el("div", { class: "row" }, el("label", { for: "def-minutes" }, "Tắt trong:"), minutes, offBtn, onBtn, checkBtn),
      el("div", { class: "row" }, tamperBtn),
      el("p", { class: "hint" }, "Chế độ an toàn (bật ở trang Cài đặt) khóa việc này. " +
        "Tamper Protection là khóa của Windows: Tool PC không bật/tắt được, chỉ mở giúp trang để bạn tự gạt.")),
    jobs);

  checkStatus();
}

// ---------- Trang Máy in ----------

const PRINTER_SEV = { error: "critical", warn: "warning", info: "info", ok: "info" };

function renderPrinter(container) {
  const jobs = el("div", {});
  const result = el("div", {});
  const commonBox = el("div", {});
  const copyMsg = el("div", {});
  const textBox = el("textarea", { class: "report mono", readonly: true, rows: 10, "aria-label": "Báo cáo máy in" });
  const scanBtn = el("button", { type: "button", class: "primary" }, "Quét máy in");
  const spoolerBtn = el("button", { type: "button" }, "Khởi động lại dịch vụ in");
  const queueBtn = el("button", { type: "button" }, "Dọn hàng đợi in kẹt");
  const copyBtn = el("button", { type: "button", disabled: true }, "Sao chép báo cáo");
  const fixed = [scanBtn, spoolerBtn, queueBtn];
  let extra = [];
  const busy = (b) => fixed.concat(extra).forEach((x) => { x.disabled = b; });

  async function openWin(loai) {
    try {
      await invoke("mo_cua_so_may_in", { loai });
    } catch (e) {
      await showMessage("Không mở được", errorText(e));
    }
  }

  async function fix(loai, so) {
    const done = await previewAndRun("xem_truoc_sua_may_in", { loai, so: so ?? null }, jobs, busy);
    if (done) await scan(true);
  }

  function suggestionButton(f) {
    if (!f.suggestion) return null;
    const label = {
      restartSpooler: "Khởi động lại dịch vụ in",
      clearQueue: "Dọn hàng đợi in kẹt",
      setOnline: "Bỏ chế độ Offline",
      openPrinters: "Mở trang Máy in của Windows",
      openDeviceManager: "Mở Trình quản lý thiết bị",
    }[f.suggestion];
    if (!label) return null;
    const b = el("button", { type: "button", class: "small" }, label);
    b.addEventListener("click", () => {
      if (f.suggestion === "openPrinters") openWin("printers");
      else if (f.suggestion === "openDeviceManager") openWin("deviceManager");
      else fix(f.suggestion, f.printerIndex);
    });
    extra.push(b);
    return b;
  }

  function findingBlock(f) {
    const who = f.printer ? f.printer + ": " : "";
    const levelText = { error: "Lỗi", warn: "Cảnh báo", info: "Thông tin", ok: "Ổn" }[f.level] || "";
    return el("div", { class: "diagnosis sev-" + (PRINTER_SEV[f.level] || "info") },
      el("h4", {}, "[" + levelText + "] " + who + f.problem),
      f.advice ? el("p", {}, "Gợi ý: " + f.advice) : null,
      suggestionButton(f),
      f.steps && f.steps.length
        ? el("details", { class: "evidence" }, el("summary", {}, "Hướng dẫn từng bước"),
          el("ol", {}, f.steps.map((s) => el("li", {}, s))))
        : null);
  }

  function printerTable(printers) {
    if (!printers.length) return el("p", { class: "hint" }, "Không có máy in nào.");
    return el("table", { class: "findings" },
      el("thead", {}, el("tr", {}, el("th", {}, "Máy in"), el("th", {}, "Driver"), el("th", {}, "Cổng"),
        el("th", {}, "Trạng thái"), el("th", {}, "Kết nối"), el("th", {}, "Lệnh chờ"), el("th", {}, ""))),
      el("tbody", {}, printers.map((p, i) => {
        const btns = [];
        if (p.workOffline) {
          const b = el("button", { type: "button", class: "small" }, "Bỏ Offline");
          b.addEventListener("click", () => fix("setOnline", i));
          btns.push(b);
        }
        if (!p.isDefault) {
          const b = el("button", { type: "button", class: "small" }, "Đặt mặc định");
          b.addEventListener("click", () => fix("setDefault", i));
          btns.push(b);
        }
        if (!p.isVirtual) {
          const b = el("button", { type: "button", class: "small" }, "Gỡ máy in + driver");
          b.addEventListener("click", async () => {
            const done = await previewAndRun("xem_truoc_go_may_in", { so: i }, jobs, busy);
            if (done) { await loadBackups(); await scan(true); }
          });
          btns.push(b);
        }
        extra.push(...btns);
        return el("tr", {},
          el("td", {}, p.name + (p.isDefault ? " (mặc định)" : "")),
          el("td", {}, p.driver || "(không có)"),
          el("td", {}, p.port),
          el("td", {}, p.status),
          el("td", {}, p.connection),
          el("td", {}, String(p.jobs)),
          el("td", {}, btns));
      })));
  }

  async function scan(keepJobs) {
    busy(true);
    if (!keepJobs) jobs.replaceChildren();
    result.replaceChildren();
    copyMsg.replaceChildren();
    copyBtn.disabled = true;
    const status = el("div", {});
    result.append(status);
    const done = await runRead("quet_may_in", {}, status, "Quét máy in");
    busy(false);
    if (!done || !done.data) return;
    const r = done.data.report;
    extra = [];
    textBox.value = done.data.text;
    copyBtn.disabled = false;
    fillChangeDriver(r);
    fill(result,
      el("div", { class: "card" }, el("h3", {}, "Kết quả và cách sửa"),
        el("p", { class: "hint" }, "Dịch vụ in (Print Spooler): " + r.spoolerText),
        r.findings.map(findingBlock)),
      el("div", { class: "card" }, el("h3", {}, "Máy in trên máy này"), printerTable(r.printers)),
      el("div", { class: "card" }, el("h3", {}, "Báo cáo chữ (gửi người hỗ trợ)"), textBox));
  }

  async function loadCommon() {
    try {
      const list = await invoke("loi_may_in_hay_gap");
      fill(commonBox, list.map((e) => el("details", { class: "nb-entry" },
        el("summary", {}, e.title),
        el("p", { class: "hint" }, "Nguyên nhân: " + e.cause),
        el("ol", {}, e.steps.map((s) => el("li", {}, s))))));
    } catch (e) {
      fill(commonBox, el("div", { class: "note bad" }, errorText(e)));
    }
  }

  // ----- Driver: cài / cài lại / đổi -----
  const backupBox = el("div", {});
  const changeBox = el("div", {}, el("p", { class: "hint" }, "Bấm Quét máy in trước để chọn máy in và driver."));
  const vendorBox = el("div", { class: "row" });

  async function loadBackups() {
    try {
      const list = await invoke("ds_sao_luu_driver");
      if (!list.length) {
        fill(backupBox, el("p", { class: "hint" }, "Chưa có bản sao lưu nào (bản sao lưu được tạo khi bạn bấm Gỡ máy in + driver)."));
        return;
      }
      fill(backupBox, list.map((b) => {
        const btn = el("button", { type: "button", class: "small" }, "Cài lại");
        btn.addEventListener("click", async () => {
          const done = await previewAndRun("xem_truoc_cai_lai_driver", { ma: b.id }, jobs, busy);
          if (done) await scan(true);
        });
        extra.push(btn);
        const when = b.id.length >= 12
          ? b.id.slice(6, 8) + "/" + b.id.slice(4, 6) + "/" + b.id.slice(0, 4) + " " + b.id.slice(8, 10) + ":" + b.id.slice(10, 12)
          : b.id;
        return el("div", { class: "row" }, btn,
          el("span", {}, b.printer + (b.shared ? " (máy in chia sẻ)" : " - driver " + b.driver) + " - gỡ lúc " + when));
      }));
    } catch (e) {
      fill(backupBox, el("div", { class: "note bad" }, errorText(e)));
    }
  }

  function fillChangeDriver(r) {
    const real = r.printers.map((p, i) => ({ p, i })).filter((x) => !x.p.isVirtual);
    if (!real.length || !r.drivers.length) {
      fill(changeBox, el("p", { class: "hint" }, "Không có máy in thật hoặc chưa đọc được danh sách driver."));
      return;
    }
    const pSel = el("select", { "aria-label": "Máy in" }, real.map((x) => el("option", { value: x.i }, x.p.name + " (đang dùng: " + (x.p.driver || "không có") + ")")));
    const dSel = el("select", { "aria-label": "Driver" }, r.drivers.map((d, i) => el("option", { value: i }, d)));
    const btn = el("button", { type: "button" }, "Đổi driver");
    btn.addEventListener("click", () => fix2("xem_truoc_doi_driver", { so: Number(pSel.value), soDriver: Number(dSel.value) }));
    extra.push(btn);
    fill(changeBox, el("div", { class: "row" }, el("span", {}, "Máy in:"), pSel), el("div", { class: "row" }, el("span", {}, "Driver mới:"), dSel, btn));
  }

  async function fix2(cmd, args) {
    const done = await previewAndRun(cmd, args, jobs, busy);
    if (done) await scan(true);
  }

  const infBtn = el("button", { type: "button" }, "Chọn file .inf và cài...");
  infBtn.addEventListener("click", async () => {
    let path;
    try {
      path = await invoke("chon_file_driver");
    } catch (e) {
      await showMessage("Không mở được hộp chọn", errorText(e));
      return;
    }
    if (path) await fix2("xem_truoc_cai_driver", { duongDan: path });
  });
  fixed.push(infBtn);

  async function loadVendors() {
    try {
      const list = await invoke("ds_hang_may_in");
      fill(vendorBox, list.map((v, i) => el("button", {
        type: "button", class: "small",
        onClick: async () => {
          try { await invoke("mo_trang_hang", { so: i }); } catch (e) { await showMessage("Không mở được trang", errorText(e)); }
        },
      }, v.name)));
    } catch (e) {
      fill(vendorBox, el("div", { class: "note bad" }, errorText(e)));
    }
  }

  const driverCard = el("div", { class: "card" },
    el("h3", {}, "Driver máy in: cài, cài lại, đổi"),
    el("h4", {}, "1. Cài driver (theo thứ tự an toàn)"),
    el("ol", {},
      el("li", {}, "Khuyên dùng: ",
        el("button", { type: "button", class: "small", onClick: () => openWin("printers") }, "Mở trang Máy in"),
        " rồi bấm \"Thêm thiết bị\". Windows tự lấy driver có chữ ký từ Windows Update."),
      el("li", {}, "Đã tải driver của hãng và giải nén (có file .inf): ", infBtn,
        el("div", { class: "hint" }, "Windows tự từ chối driver không có chữ ký số; Tool PC không tắt kiểm tra này. File .exe của hãng thì bạn tự chạy.")),
      el("li", {}, "Chưa có driver: mở trang tải chính hãng (Tool PC chỉ mở trang, không tự tải file):", vendorBox)),
    el("h4", {}, "2. Đổi driver cho máy in"),
    changeBox,
    el("h4", {}, "3. Cài lại từ bản sao lưu"),
    el("p", { class: "hint" }, "Nút \"Gỡ máy in + driver\" (trong bảng máy in) luôn sao lưu driver trước, không sao lưu được thì không gỡ. Driver có sẵn của Microsoft và driver còn máy in khác dùng thì không gỡ."),
    backupBox);

  scanBtn.addEventListener("click", () => scan(false));
  spoolerBtn.addEventListener("click", () => fix("restartSpooler"));
  queueBtn.addEventListener("click", () => fix("clearQueue"));
  copyBtn.addEventListener("click", () => copyText(textBox.value, textBox, copyMsg));

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Máy in"),
      el("p", {}, "Bấm Quét máy in để kiểm tra dịch vụ in, driver, kết nối mạng / USB, lệnh in bị kẹt và lỗi trong nhật ký Windows. " +
        "Quét chỉ đọc, không thay đổi gì. Mỗi lỗi có gợi ý nút bấm và hướng dẫn từng bước."),
      el("div", { class: "row" }, scanBtn, spoolerBtn, queueBtn, copyBtn),
      el("div", { class: "row" },
        el("button", { type: "button", onClick: () => openWin("printers") }, "Mở trang Máy in của Windows"),
        el("button", { type: "button", onClick: () => openWin("deviceManager") }, "Mở Trình quản lý thiết bị")),
      copyMsg,
      confirmHint(),
      el("p", { class: "hint" }, "Dọn hàng đợi: các lệnh in kẹt được chuyển vào thùng Tool PC (không xóa thẳng), tài liệu cần in lại. " +
        "Tool PC không sửa registry và không tắt bản vá bảo mật của Windows.")),
    jobs, result, driverCard,
    el("div", { class: "card" }, el("h3", {}, "Lỗi hay gặp (Windows báo mã lỗi khi in)"), commonBox));

  loadCommon();
  loadBackups();
  loadVendors();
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

function confirmHint() {
  return el("p", { class: "hint" }, "Mọi việc đều hỏi xác nhận trước; bấm Đồng ý là làm thật. " +
    "Chế độ an toàn (bật ở trang Cài đặt) khóa mọi thao tác thay đổi máy.");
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
      confirmHint()),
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
  const moveBtn = el("button", { type: "button" }, "Chuyển vào thư mục riêng");
  const trashBtn = el("button", { type: "button", class: "danger" }, "Xóa file trùng (vào Thùng rác)");
  const keepSel = el("select", { id: "dup-keep", "aria-label": "Giữ bản nào" },
    el("option", { value: "old" }, "Giữ bản cũ nhất"),
    el("option", { value: "new" }, "Giữ bản mới nhất (sửa gần nhất)"));
  let lastDup = null;
  const planBtn = el("button", { type: "button" }, "Xem gợi ý sắp xếp");
  const sortBtn = el("button", { type: "button" }, "Sắp xếp theo loại");
  let running = false;
  const busy = (b) => {
    running = b;
    pick.disabled = b;
    scanBtn.disabled = b || !path;
    planBtn.disabled = b || !path;
    moveBtn.disabled = b || dupToken === null;
    trashBtn.disabled = b || dupToken === null;
    keepSel.disabled = b;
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
    lastDup = d;
    drawDuplicates();
  }

  function drawDuplicates() {
    const d = lastDup;
    if (!d) return;
    result.replaceChildren();
    const newest = keepSel.value === "new";
    const shown = d.groups.length < d.totalGroups
      ? el("p", { class: "hint" }, "Chỉ hiện " + d.groups.length + " nhóm đầu, nhưng sẽ chuyển đủ " + d.totalGroups + " nhóm.")
      : null;
    result.append(el("div", { class: "card" },
      el("h3", {}, d.totalGroups + " nhóm trùng, " + d.totalExtras + " file thừa, phí " + d.wastedText),
      shown,
      el("table", { class: "findings" },
        el("thead", {}, el("tr", {}, el("th", {}, newest ? "Giữ lại (bản mới nhất)" : "Giữ lại (bản cũ nhất)"),
          el("th", {}, "File thừa (chuyển đi / vào Thùng rác)"),
          el("th", {}, "Mỗi file"), el("th", {}, "Phí"))),
        el("tbody", {}, d.groups.map((g) => {
          const k = newest ? g.newest : 0;
          return el("tr", {},
            el("td", { class: "mono" }, g.files[k]),
            el("td", { class: "mono" }, g.files.filter((_, i) => i !== k).map((x) => el("div", {}, x))),
            el("td", { class: "num" }, g.sizeText), el("td", { class: "num" }, g.wastedText));
        })))));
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

  async function change(cmd, token, extra) {
    const done = await previewAndRun(cmd, { maQuet: token, ...(extra || {}) }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      // Thư mục đã đổi: kết quả quét cũ không còn đúng.
      dupToken = null;
      planToken = null;
      lastDup = null;
      result.replaceChildren();
      busy(false);
    }
  }

  scanBtn.addEventListener("click", () => read("quet_file_trung", "Tìm file trùng", showDuplicates));
  planBtn.addEventListener("click", () => read("goi_y_sap_xep", "Xem gợi ý sắp xếp", showPlan));
  const keepArg = () => ({ giuMoiNhat: keepSel.value === "new" });
  moveBtn.addEventListener("click", () => change("xem_truoc_chuyen_trung", dupToken, keepArg()));
  trashBtn.addEventListener("click", () => change("xem_truoc_xoa_trung", dupToken, keepArg()));
  keepSel.addEventListener("change", drawDuplicates);
  sortBtn.addEventListener("click", () => change("xem_truoc_sap_xep", planToken));
  busy(false);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Dọn thư mục thông minh"),
      el("p", {}, "Chọn một thư mục (ví dụ Downloads hoặc Desktop). Tool PC tìm file trùng nội dung và gợi ý " +
        "sắp xếp theo loại. Mỗi nhóm giữ lại một bản (cũ nhất hoặc mới nhất, bạn chọn), các bản thừa thì:"),
      el("ul", {},
        el("li", {}, "Chuyển vào thư mục riêng: sang thư mục bắt đầu bằng _PCTool_, có file vi-tri-cu.csv để bạn kéo lại."),
        el("li", {}, "Xóa file trùng: vào Thùng rác của Windows, lấy lại được bằng Khôi phục. " +
          "Chỉ dùng được cho ổ cứng trong máy (ổ USB / ổ mạng không có Thùng rác).")),
      el("div", { class: "row" }, pick, pathText),
      el("div", { class: "row" }, scanBtn, keepSel),
      el("div", { class: "row" }, moveBtn, trashBtn),
      el("div", { class: "row" }, planBtn, sortBtn),
      confirmHint()),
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
        "Windows cũ). Tool PC KHÔNG xóa thẳng: file được CHUYỂN vào thùng riêng của Tool PC, bạn xem lại rồi " +
        "mới dọn thùng. Không đụng thư mục hệ thống."),
      el("div", { class: "note warn" }, "Chưa thử trên máy thật; hãy thử với thư mục không quan trọng."),
      el("div", { class: "row" }, pickDir, pickFile, pathText),
      confirmHint()),
    el("div", { class: "card" },
      el("h3", {}, "1. Cấp lại toàn quyền (lưu quyền cũ trước)"),
      el("div", { class: "row" }, el("label", { for: "code-grant" }, "Gõ mã CAP QUYEN:"), grantCode, grantBtn)),
    el("div", { class: "card" },
      el("h3", {}, "2. Chuyển vào thùng Tool PC (thay cho xóa)"),
      el("p", { class: "hint" }, "Mã xác nhận: CHUYEN + khoảng trắng + tên file/thư mục."),
      el("div", { class: "row" }, el("label", { for: "code-move" }, "Gõ mã "), moveCodeText, moveCode, moveBtn)),
    el("div", { class: "card" },
      el("h3", {}, "3. Dọn thùng Tool PC (XÓA THẬT, không hoàn tác)"),
      el("div", { class: "row" }, el("label", { for: "code-empty" }, "Gõ mã XOA THUNG:"), emptyCode, emptyBtn)),
    jobs);
}

// ---------- Trang Cài nhanh ứng dụng ----------

function renderInstaller(container) {
  const notes = el("div", {});
  const jobs = el("div", {});
  const listBox = el("div", {});
  const msg = el("div", {});
  /** Mã các mục đang tick (giữ qua các lần vẽ lại). */
  const checked = new Set();
  let view = null;
  let first = true;
  /** Icon gốc của app đã cài: mã mục → { icon, installedAs } (đọc nền một lần khi mở trang). */
  const icons = new Map();
  let iconsAsked = false;

  const installBtn = el("button", { type: "button", class: "primary" }, "Cài các mục đã chọn");
  const allBtn = el("button", { type: "button" }, "Chọn tất cả");
  const addBtn = el("button", { type: "button" }, "Thêm ứng dụng...");
  const exportBtn = el("button", { type: "button" }, "Xuất danh sách");
  const importBtn = el("button", { type: "button" }, "Nhập danh sách");
  const restoreBtn = el("button", { type: "button" }, "Hiện lại mục mặc định");
  const desktopBtn = el("button", { type: "button" }, "Mở thư mục Desktop");
  const profile = el("select", { id: "inst-profile", "aria-label": "Bộ app" });
  const applyBtn = el("button", { type: "button" }, "Áp dụng bộ app");
  const all = [installBtn, allBtn, addBtn, exportBtn, importBtn, restoreBtn, applyBtn];
  const busy = (b) => {
    all.forEach((x) => { x.disabled = b; });
    if (!b && view) {
      restoreBtn.disabled = view.hiddenCount === 0 || view.readOnly;
      addBtn.disabled = importBtn.disabled = view.readOnly;
    }
  };

  function updateInstallText() {
    installBtn.textContent = checked.size ? "Cài các mục đã chọn (" + checked.size + ")" : "Cài các mục đã chọn";
  }

  function show(v) {
    view = v;
    const ids = new Set(v.items.map((i) => i.id));
    if (first) {
      v.items.filter((i) => i.selected).forEach((i) => checked.add(i.id));
      first = false;
    }
    for (const id of [...checked]) if (!ids.has(id)) checked.delete(id);

    fill(notes,
      v.readOnly ? el("div", { class: "note warn" }, "Danh sách đang ở chế độ chỉ đọc nên không thêm / xóa được.") : null,
      ...v.warnings.map((w) => el("div", { class: "note warn" }, w)));
    if (profile.options.length === 0) {
      profile.append(el("option", { value: "" }, "Chọn bộ app..."),
        ...v.profiles.map((p, i) => el("option", { value: i }, p.name)));
    }
    restoreBtn.textContent = v.hiddenCount ? "Hiện lại mục mặc định (" + v.hiddenCount + ")" : "Hiện lại mục mặc định";

    const groups = new Map();
    for (const item of v.items) {
      if (!groups.has(item.group)) groups.set(item.group, []);
      groups.get(item.group).push(item);
    }
    listBox.replaceChildren(...[...groups].map(([name, items]) => el("div", { class: "card" },
      el("h3", {}, name),
      ...items.map((item) => {
        const box = el("input", { type: "checkbox", id: "app-" + item.id, checked: checked.has(item.id),
          onChange: (e) => { if (e.target.checked) checked.add(item.id); else checked.delete(item.id); updateInstallText(); } });
        const found = icons.get(item.id);
        return el("div", { class: "app-row" },
          el("label", { for: "app-" + item.id }, box, " ", appBadge(item.name, found && found.icon), " ",
            el("strong", {}, item.name),
            found ? el("span", { class: "app-tag ok", title: "Trên máy: " + found.installedAs }, "Đã cài") : null),
          el("span", { class: "hint" }, item.kindLabel + ": "),
          el("span", { class: "mono" }, item.detail),
          el("button", { type: "button", class: "small", disabled: v.readOnly,
            onClick: () => removeItem(item) }, item.builtIn ? "Ẩn" : "Xóa"));
      }))));
    updateInstallText();
    busy(false);
    if (!iconsAsked) loadIcons();
  }

  /** Đọc nền icon app đã cài; lỗi thì thôi (giữ ô chữ cái), không làm phiền người dùng. */
  async function loadIcons() {
    iconsAsked = true;
    let jobId;
    try {
      jobId = await invoke("doc_icon_cai_nhanh");
    } catch (e) {
      return;
    }
    app.jobListeners.set(jobId, (ev) => {
      if (ev.loai === "tienDo") return;
      app.jobListeners.delete(jobId);
      if (ev.outcome !== "succeeded" || !Array.isArray(ev.data)) return;
      for (const a of ev.data) icons.set(a.id, { icon: a.icon, installedAs: a.installedAs });
      if (view && !listBox.querySelector("input:focus")) show(view);
    });
  }

  function say(kind, text) {
    msg.replaceChildren(el("div", { class: "note " + kind }, text));
  }

  async function change(fn) {
    busy(true);
    msg.replaceChildren();
    try {
      const r = await fn();
      if (r) {
        show(r.view);
        say("ok", r.message);
      }
    } catch (e) {
      say("bad", errorText(e));
    } finally {
      busy(false);
    }
  }

  async function removeItem(item) {
    const what = item.builtIn ? "ẩn" : "xóa";
    const sure = await showModal("Xác nhận", [el("p", {}, "Bạn muốn " + what + " \"" + item.name + "\" khỏi danh sách?")],
      item.builtIn ? "Ẩn" : "Xóa");
    if (sure) await change(() => invoke("xoa_ung_dung", { ma: item.id }));
  }

  async function addItem() {
    const name = el("input", { type: "text", id: "new-name", maxlength: 80, autocomplete: "off" });
    const kind = el("select", { id: "new-kind" },
      el("option", { value: "winget" }, "Cài bằng winget"),
      el("option", { value: "webShortcut" }, "Lối tắt web ra Desktop"),
      el("option", { value: "downloadPage" }, "Mở trang tải"));
    const valueLabel = el("label", { for: "new-value" }, "ID winget:");
    const value = el("input", { type: "text", id: "new-value", maxlength: 2048, autocomplete: "off", spellcheck: "false" });
    const group = el("input", { type: "text", id: "new-group", maxlength: 40, autocomplete: "off" });
    kind.addEventListener("change", () => {
      valueLabel.textContent = kind.value === "winget" ? "ID winget:" : "Link (bắt đầu bằng https):";
    });
    const ok = await showModal("Thêm ứng dụng", [
      el("div", { class: "row" }, el("label", { for: "new-name" }, "Tên:"), name),
      el("div", { class: "row" }, el("label", { for: "new-kind" }, "Cách cài:"), kind),
      el("div", { class: "row" }, valueLabel, value),
      el("div", { class: "row" }, el("label", { for: "new-group" }, "Nhóm (không bắt buộc):"), group),
      el("p", { class: "hint" }, "ID winget ví dụ: Google.Chrome (tìm tại winget.run hoặc bằng lệnh winget search)."),
    ], "Lưu");
    if (!ok) return;
    await change(async () => {
      const r = await invoke("them_ung_dung", { muc: { name: name.value, kind: kind.value, value: value.value,
        group: group.value || null } });
      for (const i of r.view.items) if (i.name === name.value.trim() && i.selected) checked.add(i.id);
      return r;
    });
  }

  async function exportList() {
    busy(true);
    msg.replaceChildren();
    try {
      const text = await invoke("xuat_danh_sach");
      if (text) say("ok", text);
    } catch (e) {
      say("bad", errorText(e));
    } finally {
      busy(false);
    }
  }

  async function importList() {
    // Hỏi MỘT lần cho mọi mục trùng mã (bấm Esc = giữ mục đang có).
    const replace = await showModal("Nhập danh sách app", [
      el("p", {}, "Nếu trong file có app trùng mã với app đang có trong danh sách, bạn muốn làm gì?"),
    ], "Thay bằng bản trong file", "Giữ mục đang có");
    await change(() => invoke("nhap_danh_sach", { thay: replace }));
  }

  installBtn.addEventListener("click", async () => {
    if (checked.size === 0) {
      await showMessage("Chưa chọn ứng dụng", "Hãy tick ít nhất một ứng dụng rồi bấm Cài.");
      return;
    }
    await previewAndRun("xem_truoc_cai", { cacMuc: [...checked] }, jobs, busy);
  });
  allBtn.addEventListener("click", () => {
    const every = view && view.items.every((i) => checked.has(i.id));
    if (every) checked.clear(); else view.items.forEach((i) => checked.add(i.id));
    show(view);
  });
  applyBtn.addEventListener("click", () => {
    if (profile.value === "" || !view) return;
    const p = view.profiles[Number(profile.value)];
    checked.clear();
    for (const id of p.ids) if (view.items.some((i) => i.id === id)) checked.add(id);
    show(view);
    say("ok", "Đã tick sẵn bộ \"" + p.name + "\". Bấm Cài các mục đã chọn để cài.");
  });
  addBtn.addEventListener("click", addItem);
  exportBtn.addEventListener("click", exportList);
  importBtn.addEventListener("click", importList);
  restoreBtn.addEventListener("click", () => change(() => invoke("hien_lai_mac_dinh")));
  desktopBtn.addEventListener("click", () => {
    invoke("mo_thu_muc_desktop").catch((e) => say("bad", errorText(e)));
  });

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Cài nhanh ứng dụng"),
      el("p", {}, "Tick các ứng dụng cần cài rồi bấm Cài. App dùng winget để cài im lặng. Bạn có thể tự thêm " +
        "ứng dụng khác và mang danh sách sang máy khác bằng Xuất/Nhập."),
      el("div", { class: "row" }, installBtn, allBtn,
        el("label", { for: "inst-profile" }, "Bộ app:"), profile, applyBtn),
      el("div", { class: "row" }, addBtn, exportBtn, importBtn, restoreBtn, desktopBtn),
      confirmHint()),
    notes, msg, jobs, listBox);

  busy(true);
  invoke("danh_sach_cai_nhanh").then(show).catch((e) => say("bad", errorText(e)));
}

// ---------- Trang Gỡ ứng dụng ----------

function renderUninstall(container) {
  const jobs = el("div", {});
  const info = el("div", {});
  const tableBox = el("div", {}, el("p", { class: "hint" }, "Bấm \"Tải danh sách\" để bắt đầu."));
  const extra = el("div", {});
  let list = null;
  /** Số dòng → icon gốc (data:image/png), điền sau khi danh sách đã hiện. */
  const icons = new Map();
  const ticked = new Set();
  let selected = null;
  let activityToken = null;
  let leftoverToken = null;

  const loadBtn = el("button", { type: "button", class: "primary" }, "Tải danh sách");
  const search = el("input", { type: "text", id: "un-search", placeholder: "Gõ tên để lọc", autocomplete: "off" });
  const showAll = el("input", { type: "checkbox", id: "un-all" });
  const tickAll = el("input", { type: "checkbox", id: "un-tick-all" });
  const uninstallBtn = el("button", { type: "button" }, "Gỡ các mục đã tick");
  const bloatBtn = el("button", { type: "button",
    title: "Tick sẵn app quảng cáo / cài sẵn ít dùng (theo danh sách Win11Debloat). Xem lại trước khi gỡ." },
  "Tick app rác gợi ý");
  const activityBtn = el("button", { type: "button" }, "Xem đang chạy");
  const stopBtn = el("button", { type: "button" }, "Dừng chương trình");
  const leftoverBtn = el("button", { type: "button" }, "Quét tàn dư");
  const moveBtn = el("button", { type: "button" }, "Chuyển tàn dư");
  const selText = el("span", { class: "hint" }, "Chưa chọn dòng nào (bấm vào một dòng).");
  let running = false;

  const busy = (b) => {
    running = b;
    const row = selected !== null && list ? list.rows[selected] : null;
    const program = row && !row.isStore;
    loadBtn.disabled = b;
    bloatBtn.disabled = b || !list;
    uninstallBtn.disabled = b || ticked.size === 0;
    activityBtn.disabled = b || !program;
    leftoverBtn.disabled = b || !program;
    stopBtn.disabled = b || activityToken === null;
    moveBtn.disabled = b || leftoverToken === null;
  };

  function shownRows() {
    const q = search.value.trim().toLocaleLowerCase();
    return list.rows.filter((r) => (showAll.checked || r.allowed) &&
      (q === "" || r.name.toLocaleLowerCase().includes(q)));
  }

  function draw() {
    if (!list) return;
    uninstallBtn.textContent = ticked.size ? "Gỡ các mục đã tick (" + ticked.size + ")" : "Gỡ các mục đã tick";
    const rows = shownRows();
    tableBox.replaceChildren(el("table", { class: "findings programs" },
      el("thead", {}, el("tr", {}, el("th", {}, ""), el("th", {}, "Tên"), el("th", {}, "Nhà phát hành"),
        el("th", {}, "Ngày cài"), el("th", {}, "Dung lượng"), el("th", {}, "Phiên bản"), el("th", {}, "Loại"))),
      el("tbody", {}, rows.map((r) => {
        const box = el("input", { type: "checkbox", checked: ticked.has(r.index), disabled: !r.allowed,
          "aria-label": r.name,
          onChange: (e) => { if (e.target.checked) ticked.add(r.index); else ticked.delete(r.index); draw(); busy(running); },
          onClick: (e) => e.stopPropagation() });
        const cls = [r.allowed ? "" : "blocked", r.index === selected ? "selected" : ""].join(" ").trim();
        return el("tr", { class: cls || null, title: r.allowed ? (r.warning || null) : r.reason,
          onClick: () => select(r.index) },
          el("td", {}, box),
          el("td", {}, el("div", { class: "un-name" }, appBadge(r.name, icons.get(r.index)),
            el("div", {}, r.name, r.allowed ? null : el("div", { class: "hint" }, r.reason)))),
          el("td", {}, r.publisher), el("td", {}, r.date), el("td", { class: "num" }, r.size),
          el("td", {}, r.version), el("td", {}, r.kind));
      }))));
  }

  function select(index) {
    selected = index;
    activityToken = null;
    leftoverToken = null;
    extra.replaceChildren();
    const r = list.rows[index];
    selText.textContent = "Đang chọn: " + r.name + (r.isStore ? " (ứng dụng Store: chỉ gỡ được)" : "");
    draw();
    busy(running);
  }

  async function load() {
    busy(true);
    list = null;
    icons.clear();
    ticked.clear();
    selected = null;
    activityToken = leftoverToken = null;
    info.replaceChildren();
    extra.replaceChildren();
    jobs.replaceChildren();
    selText.textContent = "Chưa chọn dòng nào (bấm vào một dòng).";
    tableBox.replaceChildren();
    const done = await runRead("tai_ds_go", {}, jobs, "Tải danh sách");
    if (done && done.data) {
      jobs.replaceChildren();
      list = done.data;
      fill(info,
        el("p", { class: "hint" }, list.allowedCount + " mục gỡ được, " +
          (list.rows.length - list.allowedCount) + " mục đã ẩn (hệ thống, thư viện, bản cập nhật...)."),
        list.warning ? el("div", { class: "note warn" }, list.warning) : null);
      draw();
      loadIcons(list);
    }
    busy(false);
  }

  /** Lấy icon gốc ở nền; danh sách đã hiện trước, icon điền vào sau. Lỗi thì giữ ô chữ cái. */
  async function loadIcons(forList) {
    try {
      const id = await invoke("doc_icon_ds_go", { maDs: forList.token });
      app.jobListeners.set(id, (ev) => {
        if (ev.loai === "tienDo") return;
        app.jobListeners.delete(id);
        if (list !== forList || !Array.isArray(ev.data)) return;
        for (const it of ev.data) icons.set(it.index, it.icon);
        draw();
      });
    } catch (e) {
      // Không lấy được icon: bỏ qua.
    }
  }

  async function readSelected(cmd, title, show) {
    busy(true);
    extra.replaceChildren();
    const done = await runRead(cmd, { maDs: list.token, dong: selected }, extra, title);
    if (done && done.data) {
      extra.replaceChildren();
      show(done.data);
    }
    busy(false);
  }

  function showActivity(a) {
    if (a.processes.length === 0 && a.services.length === 0) {
      extra.append(el("div", { class: "note ok" }, a.name + " không có tiến trình hay dịch vụ nào đang chạy."));
      return;
    }
    activityToken = a.token;
    extra.append(el("div", { class: "card" }, el("h3", {}, a.name + " đang chạy"),
      a.processes.length ? el("p", {}, "Tiến trình: " + a.processes.join(", ")) : null,
      a.services.length ? el("p", {}, "Dịch vụ: " + a.services.join(", ")) : null,
      el("p", { class: "hint" }, "Bấm \"Dừng chương trình\" để đóng trước khi gỡ.")));
  }

  function showLeftovers(v) {
    if (v.folders.length === 0) {
      extra.append(el("div", { class: "note ok" }, "Không thấy thư mục nào còn sót của " + v.name + "."));
      return;
    }
    leftoverToken = v.token;
    extra.append(el("div", { class: "card" }, el("h3", {}, "Thư mục còn sót của " + v.name),
      el("table", { class: "findings" },
        el("thead", {}, el("tr", {}, el("th", {}, "Thư mục"), el("th", {}, "Số file"), el("th", {}, "Dung lượng"))),
        el("tbody", {}, v.folders.map((f) => el("tr", {},
          el("td", { class: "mono" }, f.path), el("td", { class: "num" }, f.files), el("td", { class: "num" }, f.size))))),
      el("p", { class: "hint" }, "\"Chuyển tàn dư\" chỉ chuyển vào nơi cách ly, không xóa, có file vi-tri-cu.csv để chuyển lại.")));
  }

  async function act(cmd, args, after) {
    const done = await previewAndRun(cmd, args, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") after();
  }

  loadBtn.addEventListener("click", load);
  search.addEventListener("input", draw);
  showAll.addEventListener("change", draw);
  tickAll.addEventListener("change", () => {
    if (!list) return;
    for (const r of shownRows()) {
      if (tickAll.checked && r.allowed) ticked.add(r.index); else ticked.delete(r.index);
    }
    draw();
    busy(running);
  });
  bloatBtn.addEventListener("click", () => {
    if (!list) return;
    const found = list.rows.filter((r) => r.bloat && r.allowed);
    for (const r of found) ticked.add(r.index);
    search.value = "";
    draw();
    busy(running);
    jobs.replaceChildren(el("div", { class: found.length ? "note warn" : "note ok" }, found.length
      ? "Đã tick " + found.length + " app gợi ý. Xem lại danh sách, bỏ tick app bạn còn dùng rồi mới bấm \"Gỡ các mục đã tick\"."
      : "Không thấy app rác nào trong danh sách gợi ý."));
  });
  uninstallBtn.addEventListener("click", async () => {
    const done = await previewAndRun("xem_truoc_go", { maDs: list.token, cacDong: [...ticked] }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      jobs.append(el("p", { class: "hint" }, "Bấm \"Tải danh sách\" để xem lại. Muốn dọn thư mục còn sót: chọn dòng rồi bấm \"Quét tàn dư\"."));
    }
  });
  activityBtn.addEventListener("click", () => readSelected("xem_dang_chay", "Xem đang chạy", showActivity));
  leftoverBtn.addEventListener("click", () => readSelected("quet_tan_du", "Quét tàn dư", showLeftovers));
  stopBtn.addEventListener("click", () => act("xem_truoc_dung_chuong_trinh", { maQuet: activityToken },
    () => { activityToken = null; busy(running); }));
  moveBtn.addEventListener("click", () => act("xem_truoc_chuyen_tan_du", { maQuet: leftoverToken },
    () => { leftoverToken = null; busy(running); }));
  busy(false);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Gỡ ứng dụng"),
      el("p", {}, "Tick ô vuông bên cạnh tên rồi bấm \"Gỡ các mục đã tick\". Mỗi chương trình sẽ mở trình gỡ riêng " +
        "của nó, bạn xác nhận trong cửa sổ đó. Danh sách chỉ hiện chương trình gỡ được (đã ẩn thành phần hệ thống, " +
        "VC++, .NET, bản cập nhật...). Gỡ xong có thể quét và chuyển thư mục còn sót (không xóa hẳn)."),
      el("div", { class: "row" }, loadBtn, search,
        el("label", { for: "un-all" }, showAll, " Hiện cả mục không gỡ được"),
        el("label", { for: "un-tick-all" }, tickAll, " Chọn hết")),
      el("div", { class: "row" }, uninstallBtn, bloatBtn),
      el("div", { class: "row" }, selText),
      el("div", { class: "row" }, activityBtn, stopBtn, leftoverBtn, moveBtn),
      confirmHint()),
    jobs, info, extra, tableBox);
}

// ---------- Trang Khởi động cùng Windows ----------

function renderGithub(container) {
  const status = el("p", { role: "status", class: "hint" });
  const accounts = el("select", { "aria-label": "Tài khoản GitHub" });
  const token = el("input", { type: "password", "aria-label": "Token GitHub", maxlength: 255,
    placeholder: "Token truy cập cá nhân", autocomplete: "off", spellcheck: "false" });
  const search = el("input", { type: "search", "aria-label": "Lọc kho mã trên trang",
    placeholder: "Lọc kho mã trên trang" });
  const repositoryView = el("div", {});
  const overviewView = el("div", {});
  const scheduleView = el("div", {});
  const selectedRepos = new Set();
  const inventoryView = el("div", {});
  const packageView = el("div", {});
  const verificationView = el("div", {});
  const auditView = el("div", {});
  const groups = [
    ["artifacts", "Artifacts"], ["runs", "Lượt chạy Actions"], ["caches", "Cache"],
    ["releases", "Bản phát hành"], ["branches", "Nhánh"], ["tags", "Thẻ"],
  ];
  let selectedGroup = groups[0][0];
  const groupButtons = groups.map(([value, label]) => el("button", {
    type: "button",
    "aria-pressed": String(value === selectedGroup),
    onClick: () => run(async () => {
      if (value === selectedGroup) return;
      selectedGroup = value;
      groupButtons.forEach((control, index) => {
        control.setAttribute("aria-pressed", String(groups[index][0] === value));
      });
      inventoryPage = 1;
      cleanupPreviewControls();
      inventoryView.querySelector(".github-backup-result")?.replaceChildren();
      inventoryView.querySelector(".github-inventory-result")?.replaceChildren();
      return loadInventory(1);
    }),
  }, label));
  const groupPicker = el("div", { class: "row github-data-groups", role: "group",
    "aria-label": "Nhóm dữ liệu" }, groupButtons);
  let repoPage = 1;
  let inventoryPage = 1;
  let repository = null;
  let busy = false;

  const button = (label, action) => el("button", { type: "button", onClick: () => run(action) }, label);
  async function run(action) {
    if (busy) return;
    busy = true;
    accounts.disabled = true;
    groupButtons.forEach((control) => { control.disabled = true; });
    container.setAttribute("aria-busy", "true");
    status.className = "hint";
    status.textContent = "Đang xử lý…";
    try {
      status.textContent = await action() || "";
    } catch (error) {
      status.className = "note bad";
      status.textContent = errorText(error);
    } finally {
      busy = false;
      accounts.disabled = false;
      groupButtons.forEach((control) => { control.disabled = false; });
      container.setAttribute("aria-busy", "false");
    }
  }

  async function refreshAccounts(selected = "") {
    const profiles = await invoke("github_accounts");
    accounts.replaceChildren(el("option", { value: "" }, "Chọn tài khoản"),
      ...profiles.map(({ id, login }) => el("option", { value: id }, login)));
    accounts.value = String(selected || (profiles.length === 1 ? profiles[0].id : ""));
  }

  function account() {
    if (!accounts.value) throw "Hãy chọn tài khoản GitHub.";
    return Number(accounts.value);
  }

  function resetViews() {
    repository = null;
    repoPage = 1;
    inventoryPage = 1;
    repositoryView.replaceChildren();
    overviewView.replaceChildren();
    scheduleView.replaceChildren();
    selectedRepos.clear();
    inventoryView.replaceChildren();
    packageView.replaceChildren();
  }

  function table(headings, rows) {
    if (!rows.length) return el("p", { class: "hint" }, "Không có mục phù hợp.");
    return el("table", { class: "findings" },
      el("thead", {}, el("tr", {}, headings.map((title) => el("th", { scope: "col" }, title)))),
      el("tbody", {}, rows.map((row) => el("tr", {}, row.map((cell) => el("td", {}, cell))))));
  }

  const date = (value) => value ? new Date(value).toLocaleString("vi-VN") : "Chưa xác định";
  const number = new Intl.NumberFormat("vi-VN");

  function navigation(page, next, load) {
    return el("div", { class: "row" },
      page > 1 ? button("Trang trước", () => load(page - 1)) : null,
      el("span", {}, "Trang " + page),
      next ? button("Trang sau", () => load(next)) : null);
  }

  async function loadRepos(page) {
    const data = await invoke("github_repositories", { account: account(), page });
    repoPage = page;
    repository = null;
    inventoryView.replaceChildren();
    const list = el("div", {});
    const management = el("div", {});
    const selected = el("p", { class: "hint" });
    const selectionLabel = () => { selected.textContent = "Đã chọn " + number.format(selectedRepos.size) + " kho."; };
    const visibleRows = () => {
      const filter = search.value.trim().toLocaleLowerCase();
      return data.repositories.filter(({ full_name }) => full_name.toLocaleLowerCase().includes(filter));
    };
    function draw() {
      const rows = visibleRows();
      selectionLabel();
      list.replaceChildren(table(["Chọn", "Kho mã", "Trạng thái", "Nhánh mặc định", "Dung lượng Git (KB)", "Cập nhật", "Quản trị"],
        rows.map((repo) => [
          el("input", { type: "checkbox", checked: selectedRepos.has(repo.full_name),
            "aria-label": "Chọn " + repo.full_name, onChange: (event) => {
              if (event.target.checked) selectedRepos.add(repo.full_name);
              else selectedRepos.delete(repo.full_name);
              selectionLabel();
            } }),
          button(repo.full_name, () => openRepository(repo.full_name)),
          [repo.private ? "Riêng tư" : "Công khai", repo.archived ? "Đã lưu trữ" : null].filter(Boolean).join(" · "),
          repo.default_branch, repo.size == null ? "Chưa xác định" : number.format(repo.size), date(repo.updated_at),
          button(repo.archived ? "Bỏ lưu trữ" : "Lưu trữ", () => archiveRepository(repo, management, page)),
        ])));
    }
    search.oninput = draw;
    draw();
    repositoryView.replaceChildren(el("div", { class: "card" }, search,
      el("div", { class: "row" },
        button("Chọn các kho đang hiện", () => { for (const repo of visibleRows()) selectedRepos.add(repo.full_name); draw(); }),
        button("Bỏ chọn tất cả", () => { selectedRepos.clear(); draw(); }),
        button("Đọc tổng quan kho đã chọn", readOverview),
        button("Lịch tổng quan", openOverviewSchedule)),
      selected, management, list, navigation(page, data.next, loadRepos)));
    const quota = data.remaining == null ? "Chưa xác định" : number.format(data.remaining);
    return "Lượt gọi API còn lại: " + quota +
      (data.reset ? " · Đặt lại: " + date(data.reset * 1000) : "");
  }

  async function readOverview() {
    if (!selectedRepos.size) throw "Hãy chọn ít nhất một kho.";
    if (selectedRepos.size > 100) throw "Mỗi lượt tổng quan đọc tối đa 100 kho đã chọn.";
    overviewView.replaceChildren();
    const done = await runRead("github_repositories_overview", {
      account: account(), repositories: [...selectedRepos],
    }, overviewView, "Đọc tổng quan các kho GitHub");
    if (!done?.data) return;
    drawOverview(done.data, overviewView);
  }

  function drawOverview(data, destination, reportAccount = account()) {
    const view = el("div", { class: "card" }, el("h3", {}, "Tổng quan kho đã chọn"));
    const display = (value) => value == null ? "Chưa xác định" : number.format(value);
    view.append(el("p", { class: "hint" }, "Quét lúc " + date(data.scanned_at * 1000) +
      " · API còn lại " + display(data.remaining) +
      (data.reset ? " · Đặt lại " + date(data.reset * 1000) : "")));
    const result = el("div", {});
    const canScan = reportAccount === Number(accounts.value);
    view.append(result);
    destination.replaceChildren(view);
    draw(1);

    function draw(page) {
      const last = Math.max(1, Math.ceil(data.repositories.length / 25));
      result.replaceChildren(
        table(["Kho", "Git (KB)", "Artifacts", "Lượt chạy", "Cache", "Cache (byte)", "Releases", "Nhánh", "Tag", "Ghi chú", ...(canScan ? ["Dọn dẹp"] : [])],
          data.repositories.slice((page - 1) * 25, page * 25).map((item) =>
            [item.repository, display(item.git_kb), display(item.artifacts), display(item.runs), display(item.caches),
              display(item.cache_bytes), display(item.releases), display(item.branches), display(item.tags),
              [item.archived ? "Đã lưu trữ" : "", item.message].filter(Boolean).join(" · "),
              ...(canScan ? [button("Gợi ý xóa bớt", () => openRepository(item.repository, true))] : [])])),
        navigation(page, page < last ? page + 1 : null, draw));
    }
  }

  async function openOverviewSchedule() {
    const saved = await invoke("github_schedule_status");
    const days = el("input", { type: "number", value: saved?.every_days || 7, min: 1, max: 365, required: true });
    const state = { waiting: "Đang chờ lịch", running: "Đã bắt đầu lượt gần nhất", succeeded: "Đã có báo cáo",
      failed: "Lượt quét gần nhất gặp lỗi", cancelled: "Lượt quét gần nhất đã dừng" };
    const result = el("div", {});
    const form = el("form", { class: "row", onSubmit: (event) => {
      event.preventDefault();
      run(async () => {
        if (!selectedRepos.size || selectedRepos.size > 100) throw "Chọn từ 1 đến 100 kho cho lịch.";
        if (saved && saved.account !== account()) {
          const agreed = await showModal("Thay lịch của tài khoản khác", [
            el("p", {}, "Lịch hiện tại thuộc tài khoản " + saved.account + ". Thay lịch bằng các kho vừa chọn?"),
          ], "Thay lịch");
          if (!agreed) return;
        }
        await invoke("github_schedule_set", { account: account(), repositories: [...selectedRepos], everyDays: days.valueAsNumber });
        await openOverviewSchedule();
        return "Đã lưu lịch tổng quan.";
      });
    } }, el("label", {}, "Chạy mỗi số ngày ", days),
    el("button", { type: "submit" }, "Lưu lịch cho kho đã chọn"));
    scheduleView.replaceChildren(el("div", { class: "card" }, el("h3", {}, "Lịch tổng quan GitHub"),
      el("p", { class: "hint" }, "Lịch đọc số liệu khi PC Tool đang mở."),
      saved ? el("p", {}, state[saved.status] + " · tài khoản " + saved.account + " · " +
        number.format(saved.repositories.length) + " kho · lần tới " + date(saved.next_at * 1000)) :
        el("p", {}, "Chưa bật lịch."),
      form, el("div", { class: "row" }, button("Đọc lại trạng thái lịch", openOverviewSchedule),
        saved ? button("Tắt lịch", async () => {
          await invoke("github_schedule_stop");
          await openOverviewSchedule();
          return "Đã tắt lịch tổng quan.";
        }) : null), result));
    if (saved?.last_report) drawOverview(saved.last_report, result, saved.account);
  }

  async function archiveRepository(repo, management, page) {
    management.replaceChildren();
    const accountId = account();
    const prepared = await runRead("github_prepare_repo_archive", {
      account: accountId, repository: repo.full_name, archived: !repo.archived,
    }, management, "Xác minh kho và quyền quản trị");
    if (!prepared?.data) return;
    const plan = prepared.data;
    const label = plan.archived ? "Lưu trữ kho" : "Bỏ lưu trữ kho";
    const input = el("input", { type: "text", autocomplete: "off", "aria-label": "Nội dung xác nhận lưu trữ" });
    const confirmed = await showModal(label, [
      el("p", {}, plan.repository),
      el("p", {}, plan.archived ? "GitHub sẽ chuyển kho sang chỉ đọc." : "GitHub sẽ cho phép ghi trở lại theo quyền hiện có."),
      el("label", {}, "Gõ chính xác " + plan.confirmation + " để xác nhận ", input),
    ], label);
    if (!confirmed || input.value !== plan.confirmation) {
      await invoke("github_discard_cache_delete");
      management.replaceChildren(el("p", { class: "hint" }, confirmed ? "Nội dung xác nhận không khớp." : "Đã bỏ kế hoạch."));
      return;
    }
    management.replaceChildren();
    const updated = await runRead("github_apply_repo_archive", {
      account: accountId, planId: plan.plan, confirmation: input.value,
    }, management, label);
    if (updated?.data) {
      await loadRepos(page);
      return (updated.data.archived ? "Đã lưu trữ " : "Đã bỏ lưu trữ ") + updated.data.repository + ".";
    }
  }

  async function openRepository(name, scanSuggestions = false) {
    repository = name;
    inventoryPage = 1;
    const suggestions = cleanupSuggestions();
    inventoryView.replaceChildren(el("div", { class: "card" },
      el("h3", {}, name),
      suggestions.section,
      groupPicker,
      el("div", { class: "row" }, button("Đọc dữ liệu", () => loadInventory(inventoryPage))),
      el("div", { class: "github-cleanup-preview" }),
      el("div", { class: "github-backup-result" }),
      el("div", { class: "github-inventory-result" })));
    cleanupPreviewControls();
    if (scanSuggestions) {
      suggestions.section.scrollIntoView({ block: "start" });
      await suggestions.scan();
    }
    return loadInventory(1);
  }

  async function loadInventory(page) {
    const result = inventoryView.querySelector(".github-inventory-result");
    const group = selectedGroup;
    const data = await invoke("github_inventory", { account: account(), repository, kind: group, page });
    inventoryPage = page;
    const canBackup = ["releases", "artifacts", "runs"].includes(group);
    const canReview = group === "branches" || group === "tags";
    result.replaceChildren(
      table(["Tên", "ID / SHA", "Dung lượng", group === "caches" ? "Truy cập gần nhất" : "Thời điểm", "Chi tiết",
        ...(canBackup ? ["Sao lưu"] : []), ...(canReview ? ["Kiểm tra"] : [])],
        data.rows.map((row) => [row.assets.length ? el("details", {},
          el("summary", {}, row.name),
          el("ul", {}, row.assets.map((asset) => el("li", {},
            asset.name + " · " + (asset.size == null ? "Chưa xác định" : number.format(asset.size) + " byte") +
            (asset.download_count == null ? "" : " · " + number.format(asset.download_count) + " lượt tải")))))
          : row.name, row.id || "Chưa xác định",
          row.bytes == null ? "Chưa xác định" : number.format(row.bytes) + " byte",
          date(row.date), row.detail || "Chưa xác định",
          ...(canBackup ? [row.id ? button((group === "runs" ? "Sao lưu log " : "Sao lưu ") + row.name, () => backupItem(group, row.id)) : null] : []),
          ...(canReview ? [row.id ? button("Kiểm tra " + row.name, () => reviewRef(group, row.name)) : null] : [])])),
      navigation(page, data.next, loadInventory));
    return data.remaining == null ? "" : "Lượt gọi API còn lại: " + number.format(data.remaining);
  }

  async function reviewRef(group, name) {
    const box = inventoryView.querySelector(".github-backup-result");
    box.replaceChildren();
    const done = await runRead("github_review_ref", {
      account: account(), repository, kind: group === "branches" ? "branch" : "tag", name,
    }, box, "Kiểm tra " + name);
    if (done?.data) {
      const item = done.data;
      box.append(el("h4", {}, item.repository + " · " + item.name),
        el("p", { class: "mono" }, item.sha),
        el("p", {}, item.decision + ". " + item.reason),
        group === "branches" && item.merged
          ? button("Sao lưu ref và kiểm tra để xóa", () => removeBranch(name, box)) : null);
    }
  }

  async function removeBranch(name, box) {
    const accountId = account();
    box.replaceChildren();
    const prepared = await runRead("github_prepare_branch_delete", { account: accountId, repository, name },
      box, "Xác minh kế hoạch xóa nhánh");
    if (!prepared?.data) return;
    const plan = prepared.data;
    const value = el("input", { type: "text", autocomplete: "off", "aria-label": "Nội dung xác nhận xóa nhánh" });
    const confirmed = await showModal("Xóa nhánh đã merge", [
      el("p", {}, plan.repository + " · " + plan.branch),
      el("p", { class: "mono" }, plan.sha),
      el("p", {}, "PC Tool sẽ ghi ref và SHA vào tệp cục bộ trước khi xóa nhánh."),
      el("label", {}, "Gõ chính xác " + plan.confirmation + " để xác nhận ", value),
    ], "Chọn thư mục và xóa");
    if (!confirmed || value.value !== plan.confirmation) {
      await invoke("github_discard_cache_delete");
      box.replaceChildren(el("p", { class: "hint" }, confirmed ? "Nội dung xác nhận không khớp." : "Đã bỏ kế hoạch."));
      return;
    }
    box.replaceChildren();
    const job = await invoke("github_execute_branch_delete", { account: accountId, planId: plan.plan, confirmation: value.value });
    if (job == null) return;
    const done = await watchJob(job, box, "Sao lưu ref và xóa nhánh");
    if (done.data) {
      box.append(el("p", { class: "mono" }, done.data.path));
      return loadInventory(1);
    }
  }

  async function backupItem(group, id) {
    const box = inventoryView.querySelector(".github-backup-result");
    const scope = { account: account(), repository };
    const source = {
      artifacts: ["github_backup_artifact", "artifactId", "Sao lưu Artifact GitHub"],
      releases: ["github_backup_release", "releaseId", "Sao lưu bản phát hành GitHub"],
      runs: ["github_backup_workflow_run", "runId", "Sao lưu log Actions"],
    }[group];
    const [command, field, label] = source;
    const job = await invoke(command, { ...scope, [field]: id });
    if (job == null) return;
    box.replaceChildren();
    const done = await watchJob(job, box, label);
    const result = done.data;
    if (result) box.append(
      el("p", {}, number.format(result.assets) + " tệp · " + number.format(result.bytes) + " byte"),
      el("p", { class: "mono" }, result.path),
      el("p", { class: "hint" }, "Manifest lưu tên tệp gốc và SHA-256 để đối chiếu."));
  }

  async function verifyReleaseBackup() {
    const job = await invoke("github_verify_release_backup");
    if (job == null) return;
    verificationView.replaceChildren();
    const done = await watchJob(job, verificationView, "Kiểm tra bản sao GitHub");
    if (!done.data) return;
    const data = done.data;
    const output = el("div", {});
    verificationView.append(el("p", { class: "note " + (data.verified === data.rows.length ? "ok" : "warn") },
      data.repository + " · " + data.tag + " · " + number.format(data.verified) + "/" +
      number.format(data.rows.length) + " tệp khớp manifest."), output);
    draw(1);

    function draw(page) {
      const last = Math.max(1, Math.ceil(data.rows.length / 50));
      output.replaceChildren(
        table(["Tên gốc", "Tệp lưu", "Kết quả"],
          data.rows.slice((page - 1) * 50, page * 50).map((entry) => [entry.name, entry.path, entry.state])),
        navigation(page, page < last ? page + 1 : null, draw));
    }
  }

  async function recoverReleaseBackup() {
    const job = await invoke("github_recover_release_backup");
    if (job == null) return;
    verificationView.replaceChildren();
    const done = await watchJob(job, verificationView, "Phục hồi tệp GitHub ra thư mục");
    if (!done.data) return;
    const data = done.data;
    verificationView.append(
      el("p", {}, number.format(data.files) + " tệp đã phục hồi và đối chiếu SHA-256."),
      el("p", { class: "mono" }, data.path),
      data.renamed ? el("p", { class: "hint" }, number.format(data.renamed) +
        " tệp giữ tên theo ID do tên gốc trùng hoặc không an toàn.") : null);
  }

  async function openGithubAudit() {
    const actions = { cache_delete: "Xóa Cache", artifact_backup: "Sao lưu Artifact", artifact_delete: "Xóa Artifact", workflow_delete: "Xóa lượt chạy Actions", workflow_backup: "Sao lưu log Actions", release_backup: "Sao lưu Release", release_delete: "Xóa Release", release_asset_delete: "Xóa tệp Release", repo_archive: "Lưu trữ kho", repo_unarchive: "Bỏ lưu trữ kho", branch_delete: "Xóa nhánh" };
    const results = { started: "Đang gửi yêu cầu", succeeded: "Thành công", failed: "Lỗi hoặc chưa xác minh", cancelled: "Đã dừng" };
    const choices = (label, dictionary) => el("select", { "aria-label": label },
      el("option", { value: "" }, "Tất cả"),
      Object.entries(dictionary).map(([value, text]) => el("option", { value }, text)));
    const repo = el("input", { type: "search", maxlength: 256, placeholder: "Tên kho mã" });
    const from = el("input", { type: "date" });
    const until = el("input", { type: "date" });
    const action = choices("Thao tác nhật ký", actions);
    const result = choices("Kết quả nhật ký", results);
    const format = choices("Định dạng xuất", { csv: "CSV", json: "JSON", html: "HTML" });
    format.firstChild.remove();
    const output = el("div", {});
    const exported = el("p", { class: "mono" });
    let entries = [];

    function cutoff(value, end) {
      if (!value) return null;
      const date = new Date(value + "T00:00:00");
      if (end) date.setDate(date.getDate() + 1);
      return Math.floor(date.getTime() / 1000);
    }
    function filter() {
      return { repository: repo.value.trim(), action: action.value || null, result: result.value || null,
        from: cutoff(from.value, false), until: cutoff(until.value, true) };
    }
    async function refresh() {
      entries = await invoke("github_audit", { filter: filter() });
      draw(1);
    }
    function draw(page) {
      const last = Math.max(1, Math.ceil(entries.length / 50));
      output.replaceChildren(
        table(["Thời điểm", "Tài khoản", "Kho mã", "Thao tác", "ID", "Kế hoạch", "Kết quả", "Dung lượng"],
          entries.slice((page - 1) * 50, page * 50).map((row) => [
            date(row.time * 1000), row.account, row.repository, actions[row.action], row.id, row.plan ?? "", results[row.result],
            row.bytes == null ? "Chưa xác định" : number.format(row.bytes) + " byte",
          ])),
        navigation(page, page < last ? page + 1 : null, draw));
    }
    auditView.replaceChildren(el("div", { class: "card" },
      el("h3", {}, "Nhật ký GitHub"),
      el("div", { class: "row" }, el("label", {}, "Kho mã ", repo), el("label", {}, "Từ ngày ", from),
        el("label", {}, "Đến ngày ", until), action, result, button("Lọc nhật ký", refresh)),
      el("div", { class: "row" }, format, button("Xuất nhật ký", async () => {
        const path = await invoke("github_export_audit", { filter: filter(), format: format.value });
        if (path) exported.textContent = path;
      })),
      el("p", { class: "hint" }, "Tối đa 1.000 mục khớp bộ lọc trong 30 tệp nhật ký gần nhất."),
      exported, output));
    await refresh();
  }

  function cleanupSuggestions() {
    const results = el("div", {});
    const section = el("section", { class: "github-cleanup-suggestions" },
      el("div", { class: "row" }, el("button", { type: "button", class: "primary",
        onClick: () => run(scan) }, "Gợi ý xóa bớt")),
      results);
    return { section, scan };

    async function scan() {
      const artifactDetails = el("details", {}, el("summary", {}, "Artifact · đang chờ quét"));
      const releaseDetails = el("details", {}, el("summary", {}, "Bản phát hành · đang chờ quét"));
      results.replaceChildren(
        el("p", { class: "hint" }, "Mở từng nhóm để xem lý do và nút xóa. App sẽ kiểm tra lại từng mục trước khi yêu cầu xác nhận."),
        artifactDetails, releaseDetails);

      function showCount(details, label, count) {
        details.firstElementChild.textContent = count == null ? label + " · chưa có kết quả" : label + " · " + count;
      }
      const artifacts = actionPreviewControls(artifactDetails, "artifacts", (data) => {
        showCount(artifactDetails, "Artifact", data ? number.format(data.review_count) + " đề xuất kiểm tra để xóa" : null);
      });
      const releases = releasePreviewControls(releaseDetails, (data) => {
        const removable = data?.entries.filter((entry) => entry.review && entry.assets?.length === 0).length;
        showCount(releaseDetails, "Bản phát hành", data ? number.format(data.review_count) + " cần xem xét, " +
          number.format(removable) + " bản có thể kiểm tra để xóa cả bản" : null);
      });
      artifactDetails.open = true;
      const finish = await artifacts();
      artifactDetails.open = false;
      if (finish?.outcome === "cancelled") {
        artifactDetails.open = true;
        showCount(releaseDetails, "Bản phát hành", null);
        return;
      }
      releaseDetails.open = true;
      const releaseResult = await releases();
      const canReviewReleases = releaseResult?.data?.review_count > 0;
      artifactDetails.open = finish?.data?.review_count > 0 || !canReviewReleases;
      releaseDetails.open = !artifactDetails.open;
    }
  }

  function cleanupPreviewControls() {
    const box = inventoryView.querySelector(".github-cleanup-preview");
    box.replaceChildren();
    if (selectedGroup === "releases") {
      releasePreviewControls(box);
    } else if (["caches", "runs", "artifacts"].includes(selectedGroup)) {
      actionPreviewControls(box, selectedGroup);
    }
  }

  function retentionSelect(label, initial) {
    const select = el("select", { "aria-label": label }, [3, 5, 10].map((count) =>
      el("option", { value: count, selected: count === initial }, String(count))));
    return select;
  }

  function unavailableBatch(message) {
    return el("div", { class: "row" },
      el("button", { type: "button", class: "danger", disabled: true }, "Xóa các mục đã chọn"),
      el("span", { class: "hint", role: "status" }, message));
  }

  function cleanupBatch(report, kind, options, eligible, selection, onResult, matchesPreview) {
    const label = kind === "artifact" ? "Artifact" : "bản phát hành";
    const count = el("span", { class: "hint", role: "status" });
    const remove = button("Xóa các mục đã chọn", submit);
    remove.classList.add("danger");
    const pick = el("button", { type: "button", onClick: () => {
      selection.clear();
      eligible.slice(0, 100).forEach((item) => selection.add(item.id));
      sync();
    } }, eligible.length > 100 ? "Chọn 100 mục đề xuất" : "Chọn tất cả mục đề xuất");
    const clear = el("button", { type: "button", onClick: () => {
      selection.clear();
      sync();
    } }, "Bỏ chọn");
    const controls = new Map();
    function sync() {
      count.textContent = selection.size > 0 ? selection.size + " mục đã chọn"
        : eligible.length + " mục có thể chọn. Tích dòng hoặc bấm Chọn tất cả mục đề xuất.";
      remove.disabled = selection.size === 0;
      clear.disabled = selection.size === 0;
      for (const [id, input] of controls) {
        input.checked = selection.has(id);
        input.disabled = selection.size >= 100 && !input.checked;
      }
    }
    sync();

    function checkbox(item) {
      const input = el("input", { type: "checkbox", "aria-label": "Chọn " + item.name + " · ID " + item.id,
        checked: selection.has(item.id), disabled: selection.size >= 100 && !selection.has(item.id),
        onChange: () => {
          if (input.checked) selection.add(item.id);
          else selection.delete(item.id);
          sync();
        } });
      controls.set(item.id, input);
      return input;
    }

    async function submit() {
      if (!matchesPreview()) throw "Tùy chọn giữ lại đã đổi. Hãy xem trước lại.";
      const targets = eligible.filter((item) => selection.has(item.id));
      if (!targets.length) return;
      const expected = repository + " " + kind + " " + targets.length;
      const input = el("input", { type: "text", autocomplete: "off", "aria-label": "Xác nhận xóa nhiều mục" });
      const agreed = await showModal("Xóa " + targets.length + " " + label, [
        el("p", {}, repository + " · App kiểm tra và sao lưu từng mục vào thư mục bạn chọn trước khi xóa."),
        el("ul", { class: "github-batch-targets" }, targets.map((item) => el("li", {}, item.name + " · ID " + item.id))),
        el("label", {}, "Gõ chính xác " + expected + " để xác nhận ", input),
      ], "Chọn thư mục và xóa các mục đã chọn");
      if (!agreed) return;
      if (input.value !== expected) {
        report.prepend(el("p", { class: "note warn" }, "Nội dung xác nhận không khớp."));
        return;
      }
      const job = await invoke("github_execute_cleanup_batch", {
        account: account(), repository, ids: targets.map((item) => item.id),
        policy: { kind, options }, confirmation: input.value,
      });
      if (job == null) return;
      const task = el("div", {});
      report.replaceChildren(task);
      onResult?.();
      const done = await watchJob(job, task, "Sao lưu và xóa các mục đã chọn");
      if (!done?.data) return;
      const { entries, total, directory } = done.data;
      const deleted = entries.filter((entry) => entry.status === "deleted").length;
      const skipped = entries.filter((entry) => entry.status === "skipped").length;
      const labels = { deleted: "Đã xóa", skipped: "Bỏ qua", unverified: "Chưa xác minh" };
      task.append(
        el("p", {}, "Đã xóa " + deleted + "/" + total + " mục. Bỏ qua " + skipped +
          " · Chưa xác minh " + (entries.length - deleted - skipped) +
          " · Chưa xử lý " + (total - entries.length) + "."),
        el("p", { class: "mono" }, directory),
        table(["ID", "Kết quả", "Chi tiết"], entries.map((entry) =>
          [entry.id, labels[entry.status], entry.detail])),
      );
      return loadInventory(1);
    }

    return { checkbox, toolbar: el("div", { class: "row" }, pick, clear, remove, count) };
  }

  function actionPreviewControls(box, group, onResult) {
    const scanningCache = group === "caches";
    const scanningRuns = group === "runs";
    const label = scanningCache ? "cache" : scanningRuns ? "lượt chạy Actions" : "artifacts";
    const days = el("input", { type: "number", value: scanningCache || !scanningRuns ? 30 : 7,
      min: 1, max: 3650, required: true });
    const scanningArtifacts = group === "artifacts";
    const keep = scanningArtifacts ? retentionSelect("Giữ mới nhất theo workflow và tên Artifact", 3)
      : el("input", { type: "number", value: scanningCache ? 5 : 10, min: 1, max: 10000, required: true });
    const pinned = el("input", { type: "text", maxlength: 4096, autocomplete: "off",
      placeholder: "Ví dụ 123, 456" });
    const report = el("div", {});
    const readOptions = () => ({ days: days.valueAsNumber, keep: Number(keep.value), pinned: pinned.value });
    async function scan() {
      report.replaceChildren();
      const policy = readOptions();
      const args = { account: account(), repository };
      const command = scanningCache ? "github_preview_caches" : "github_preview_actions";
      const input = scanningCache
        ? { ...args, ...policy }
        : { ...args, options: { ...policy, kind: group } };
      const done = await runRead(command, input, report, "Xem trước " + label);
      if (done?.data) draw(done.data, 1, policy);
      else if (scanningArtifacts) report.append(unavailableBatch("Chưa có kết quả. Bấm Xem trước artifacts để thử lại."));
      onResult?.(done?.data);
      return done;
    }
    const form = el("form", { class: "row", onSubmit: (event) => {
      event.preventDefault();
      run(scan);
    } }, el("label", {}, scanningCache ? "Số ngày kể từ lần truy cập cuối " : "Số ngày kể từ ngày tạo ", days),
    el("label", {}, scanningCache ? "Giữ cache mới nhất " :
      scanningRuns ? "Giữ lượt thành công mỗi workflow " : "Giữ mỗi workflow và tên artifact ", keep),
    el("label", {}, "ID ghim cho lần xem trước này ", pinned),
    el("button", { type: "submit" }, "Xem trước " + label));
    form.addEventListener("input", () => {
      if (!busy && scanningArtifacts) {
        report.replaceChildren(unavailableBatch("Tùy chọn đã đổi. Bấm Xem trước artifacts để cập nhật danh sách."));
        onResult?.();
      }
    });
    box.append(form);
    if (scanningCache) {
      box.append(el("p", { class: "hint" },
        "Sau khi xem trước, tìm nút Xóa cache ở cột Dọn dẹp. Chỉ các dòng đủ điều kiện mới có nút này."));
    }
    if (scanningArtifacts) report.append(unavailableBatch("Bấm Xem trước artifacts để tìm mục có thể chọn."));
    box.append(report);

    function draw(data, page, policy, selection = new Set()) {
      const eligible = scanningArtifacts ? data.entries.filter((entry) => entry.review) : [];
      const batch = eligible.length ? cleanupBatch(report, "artifact", policy, eligible, selection, onResult,
        () => JSON.stringify(readOptions()) === JSON.stringify(policy)) : null;
      const totalPages = Math.max(1, Math.ceil(data.entries.length / 50));
      const visible = data.entries.slice((page - 1) * 50, page * 50);
      const bytes = (value) => value == null ? "Chưa xác định" : number.format(value) + " byte";
      const summary = number.format(data.review_count) + " mục cần xem xét trong " + data.repository + "." +
        (scanningRuns ? "" : " Dung lượng các mục này: " + bytes(data.review_bytes) + ".");
      const headings = scanningCache
        ? ["Khóa cache", "ID", "Nhánh", "Truy cập gần nhất", "Kết quả xem trước", "Dọn dẹp"]
        : ["Tên", "ID", "Ngày tạo", ...(scanningRuns ? [] : ["Dung lượng"]), "Kết quả xem trước", "Dọn dẹp"];
      report.replaceChildren(
        el("p", { class: "hint" }, summary),
        ...(scanningCache && data.review_count === 0
          ? [el("p", { class: "hint" }, "Không có cache đủ điều kiện để xóa theo tùy chọn hiện tại.")]
          : []),
        ...(scanningArtifacts ? [batch?.toolbar ?? unavailableBatch(
          "Không có Artifact có thể chọn với tùy chọn hiện tại. Xem lý do của từng dòng ở cột Kết quả xem trước."
        )] : []),
        table(batch ? ["Chọn", ...headings] : headings, visible.map((entry) => scanningCache
          ? [entry.key, entry.id, entry.reference || "Chưa xác định", date(entry.last_accessed_at), entry.reason,
            entry.review ? el("button", { type: "button", class: "danger",
              onClick: () => run(() => confirmRemoval(entry.id, policy)) }, "Xóa cache") : null]
          : [...(batch ? [entry.review ? batch.checkbox(entry) : null] : []), entry.name, entry.id, date(entry.created_at), ...(scanningRuns ? [] : [bytes(entry.bytes)]), entry.reason,
            entry.review ? el("button", { type: "button", class: "danger",
              onClick: () => run(() => confirmRemoval(entry.id, policy)) },
            scanningRuns ? "Xóa lượt chạy" : "Xóa Artifact") : null])),
        navigation(page, page < totalPages ? page + 1 : null, (next) => draw(data, next, policy, selection)));
    }

    async function confirmRemoval(id, options) {
      const task = el("div", {});
      report.prepend(task);
      const accountId = account();
      const actions = !scanningCache;
      const kind = scanningRuns ? "workflow" : "artifact";
      const itemLabel = scanningCache ? "cache" : scanningRuns ? "lượt chạy Actions" : "Artifact";
      const prepared = await runRead(actions ? "github_prepare_actions_delete" : "github_prepare_cache_delete", {
        account: accountId, repository, ...(actions ? { itemId: id, kind } : { cacheId: id }), options,
      }, task, "Kiểm tra " + itemLabel + " trước khi xóa");
      if (!prepared?.data) return;
      const plan = prepared.data;
      const confirmation = el("input", { type: "text", autocomplete: "off", "aria-label": "Nội dung xác nhận xóa " + itemLabel });
      const agreed = await showModal("Xóa một " + itemLabel + " GitHub", [
        el("p", {}, plan.repository + " · ID " + plan.id + " · " + (actions ? "PR #" + plan.pull : plan.reference)),
        actions ? null : el("p", {}, "Khóa cache: " + plan.key),
        el("p", {}, "Dung lượng: " + (plan.bytes == null ? "Chưa xác định" : number.format(plan.bytes) + " byte")),
        el("p", {}, scanningRuns ? "PC Tool sao lưu ZIP log trước khi xóa. Lượt chạy còn Artifact sẽ được giữ."
          : actions ? "Chọn thư mục để sao lưu ZIP. PC Tool chỉ xóa khi ZIP khớp SHA-256 của GitHub."
          : "Cache đã xóa không thể phục hồi. Bản build sau có thể chậm hơn."),
        el("label", {}, "Gõ chính xác " + plan.confirmation + " để xác nhận ", confirmation),
       ].filter(Boolean), actions ? "Chọn thư mục và xóa" : "Xác nhận xóa");
      if (!agreed || confirmation.value !== plan.confirmation) {
        await invoke("github_discard_cache_delete");
        task.replaceChildren(el("p", { class: "hint" }, agreed ? "Nội dung xác nhận không khớp." : "Đã bỏ kế hoạch xóa."));
        return;
      }
      task.replaceChildren();
      const args = { account: accountId, planId: plan.plan, confirmation: confirmation.value };
      let result;
      if (actions) {
        const job = await invoke("github_execute_actions_delete", { ...args, kind });
        if (job == null) return;
        result = await watchJob(job, task, "Sao lưu và xóa " + itemLabel);
      } else {
        result = await runRead("github_execute_cache_delete", args, task, "Xóa cache GitHub");
      }
      if (result?.data) {
        if (result.data.path) task.append(el("p", { class: "mono" }, result.data.path));
        report.replaceChildren(task);
        onResult?.();
        return loadInventory(1);
      }
    }
    return scan;
  }

  function releasePreviewControls(box, onResult) {
    const numericInput = (value, max) => el("input", { type: "number", value, min: 1, max, required: true });
    const days = numericInput(90, 3650);
    const stable = retentionSelect("Giữ bản ổn định mới nhất", 5);
    const prerelease = numericInput(2, 10000);
    const pinned = el("input", { type: "text", maxlength: 4096, autocomplete: "off",
      placeholder: "Ví dụ 123, 456" });
    const report = el("div", {});
    const readOptions = () => ({ days: days.valueAsNumber, keep_stable: Number(stable.value),
      keep_prerelease: prerelease.valueAsNumber, pinned: pinned.value });
    async function scan() {
      report.replaceChildren();
      const options = readOptions();
      const done = await runRead("github_preview_releases",
        { account: account(), repository, options }, report, "Xem trước bản phát hành");
      if (done?.data) draw(done.data, 1, options);
      else report.append(unavailableBatch("Chưa có kết quả. Bấm Xem trước bản phát hành để thử lại."));
      onResult?.(done?.data);
      return done;
    }
    const form = el("form", { class: "row", onSubmit: (event) => {
      event.preventDefault();
      run(scan);
    } }, el("label", {}, "Số ngày kể từ khi công bố ", days),
    el("label", {}, "Giữ bản ổn định mới nhất ", stable),
    el("label", {}, "Giữ bản thử nghiệm mới nhất ", prerelease),
    el("label", {}, "ID ghim cho lần xem trước này ", pinned),
    el("button", { type: "submit" }, "Xem trước bản phát hành"));
    form.addEventListener("input", () => {
      if (!busy) {
        report.replaceChildren(unavailableBatch("Tùy chọn đã đổi. Bấm Xem trước bản phát hành để cập nhật danh sách."));
        onResult?.();
      }
    });
    report.append(unavailableBatch("Bấm Xem trước bản phát hành để tìm bản có thể chọn."));
    box.append(form, report);

    const bytes = (value) => value == null ? "Chưa xác định" : number.format(value) + " byte";
    function draw(data, page, options, selection = new Set()) {
      const eligible = data.entries.filter((entry) => entry.review && entry.assets?.length === 0)
        .map((entry) => ({ id: entry.id, name: entry.tag }));
      const batch = eligible.length ? cleanupBatch(report, "release", options, eligible, selection, onResult,
        () => JSON.stringify(readOptions()) === JSON.stringify(options)) : null;
      const totalPages = Math.max(1, Math.ceil(data.entries.length / 50));
      const rows = data.entries.slice((page - 1) * 50, page * 50);
      report.replaceChildren(
        el("p", { class: "hint" }, number.format(data.review_count) + " bản cần xem xét trong " +
          data.repository + ". Dung lượng tệp của các bản này: " + bytes(data.review_bytes) + "."),
        batch?.toolbar ?? unavailableBatch(data.review_count > 0
          ? "Không có bản phát hành nào để xóa cả bản. App chỉ cho chọn bản đủ điều kiện và không có tệp đính kèm."
          : "Không có bản phát hành có thể chọn với tùy chọn hiện tại. Xem lý do trong bảng."),
        table([...(batch ? ["Chọn"] : []), "Thẻ và tệp đính kèm", "ID", "Kênh", "Ngày công bố", "Dung lượng tệp", "Kết quả xem trước", "Dọn dẹp"],
          rows.map((entry) => {
            const title = entry.name && entry.name !== entry.tag ? entry.tag + " · " + entry.name : entry.tag;
            const release = entry.assets?.length ? el("details", {}, el("summary", {}, title),
              el("ul", {}, entry.assets.map((asset) => el("li", {}, asset.name + " · " + bytes(asset.size),
                entry.review && asset.download_count === 0 && /\.(txt|log)$/i.test(asset.name)
                  ? button("Kiểm tra để xóa tệp", () => remove(entry.id, String(asset.id), options)) : null)))) : title;
            const selectable = entry.review && entry.assets?.length === 0;
            return [...(batch ? [selectable ? batch.checkbox({ id: entry.id, name: entry.tag }) : null] : []),
              release, entry.id, entry.channel, date(entry.published_at), bytes(entry.bytes), entry.reason,
              entry.review && entry.assets?.length === 0
                ? el("button", { type: "button", class: "danger",
                  onClick: () => run(() => remove(entry.id, null, options)) }, "Xóa bản phát hành") : null];
          })),
        navigation(page, page < totalPages ? page + 1 : null, (next) => draw(data, next, options, selection)));
    }

    async function remove(releaseId, assetId, options) {
      const task = el("div", {});
      report.prepend(task);
      const accountId = account();
      const prepared = await runRead("github_prepare_release_delete", {
        account: accountId, repository, releaseId, assetId, options,
      }, task, "Kiểm tra Release trước khi xóa");
      if (!prepared?.data) return;
      const plan = prepared.data;
      const value = el("input", { type: "text", autocomplete: "off", "aria-label": "Nội dung xác nhận xóa Release" });
      const agreed = await showModal(assetId ? "Xóa tệp Release" : "Xóa Release", [
        el("p", {}, repository + " · " + plan.tag + (plan.title ? " · " + plan.title : "")),
        el("p", {}, "PC Tool sao lưu trước khi xóa. Tag Git được giữ."),
        el("label", {}, "Gõ chính xác " + plan.confirmation + " để xác nhận ", value),
      ], "Chọn thư mục và xóa");
      if (!agreed || value.value !== plan.confirmation) {
        await invoke("github_discard_cache_delete");
        task.replaceChildren(el("p", { class: "hint" }, agreed ? "Nội dung xác nhận không khớp." : "Đã bỏ kế hoạch xóa."));
        return;
      }
      task.replaceChildren();
      const job = await invoke("github_execute_release_delete", { account: accountId, planId: plan.plan, confirmation: value.value });
      if (job == null) return;
      const done = await watchJob(job, task, "Sao lưu và xóa dữ liệu Release");
      if (done?.data) {
        task.append(el("p", { class: "mono" }, done.data.path));
        report.replaceChildren(task);
        onResult?.();
        return loadInventory(1);
      }
    }
    return scan;
  }

  function openPackages() {
    const organization = el("input", { type: "text", maxlength: 100, autocomplete: "off",
      "aria-label": "Tên tổ chức", placeholder: "Tổ chức (để trống nếu là cá nhân)" });
    const type = el("select", { "aria-label": "Loại package" },
      [["container", "Container"], ["npm", "npm"], ["nuget", "NuGet"],
        ["maven", "Maven"], ["rubygems", "RubyGems"], ["docker", "Docker"]]
        .map(([value, label]) => el("option", { value }, label)));
    const results = el("div", {});
    packageView.replaceChildren(el("div", { class: "card" }, el("h3", {}, "Packages"),
      el("div", { class: "row" }, organization, type, button("Đọc danh sách", () => {
        const scope = { account: account(), organization: organization.value.trim() || null, kind: type.value };
        return read(scope, null, 1);
      })), results));

    function previewControls(scope, packageName) {
      const keep = el("input", { type: "number", value: 5, min: 1, max: 10000, required: true });
      const pinned = el("input", { type: "text", maxlength: 4096, autocomplete: "off",
        placeholder: "Ví dụ 123, 456" });
      const report = el("div", {});
      const form = el("form", { class: "row", onSubmit: (event) => {
        event.preventDefault();
        run(async () => {
          report.replaceChildren();
          const done = await runRead("github_preview_packages", {
            account: scope.account,
            options: { organization: scope.organization, kind: scope.kind, package: packageName,
              keep: keep.valueAsNumber, pinned: pinned.value },
          }, report, "Xem trước phiên bản package");
          if (done?.data) draw(done.data, 1);
        });
      } }, el("label", {}, "Giữ số phiên bản mới nhất ", keep),
      el("label", {}, "ID ghim cho lần xem trước này ", pinned),
      el("button", { type: "submit" }, "Xem trước phiên bản package"));

      function draw(data, page) {
        const totalPages = Math.max(1, Math.ceil(data.entries.length / 50));
        const rows = data.entries.slice((page - 1) * 50, page * 50);
        report.replaceChildren(
          el("p", { class: "hint" }, number.format(data.review_count) + " phiên bản cần xem xét của " + data.package + "."),
          table(["Phiên bản", "ID", "Ngày tạo", "Tag container", "Kết quả xem trước"],
            rows.map((entry) => [entry.name, entry.id, date(entry.created_at),
              entry.tags == null ? "Chưa xác định" : entry.tags.join(", ") || "Không có tag", entry.reason])),
          navigation(page, page < totalPages ? page + 1 : null, (next) => draw(data, next)));
      }
      return el("div", {}, form, report);
    }

    async function read(scope, packageName, page) {
      const data = await invoke("github_packages", { ...scope, package: packageName, page });
      results.replaceChildren(
        el("h4", {}, (scope.organization || "Tài khoản cá nhân") + " · " + scope.kind +
          (packageName ? " · " + packageName : "")),
        packageName ? button("Về danh sách package", () => read(scope, null, 1)) : null,
        packageName ? previewControls(scope, packageName) : null,
        table([packageName ? "Phiên bản" : "Package", "ID", "Ngày tạo", "Chi tiết", "Kho liên kết"],
          data.entries.map((entry) => [
            packageName ? entry.name : button(entry.name, () => read(scope, entry.name, 1)),
            entry.id, date(entry.created_at), entry.detail || "Chưa xác định", entry.repository || "Chưa xác định",
          ])),
        navigation(page, data.next, (next) => read(scope, packageName, next)));
      return data.remaining == null ? "" : "Lượt gọi API còn lại: " + number.format(data.remaining);
    }
  }

  accounts.addEventListener("change", () => {
    resetViews();
    invoke("github_discard_cache_delete").catch(() => {});
  });
  const form = el("form", { class: "row", onSubmit: (event) => {
    event.preventDefault();
    run(async () => {
      const pending = invoke("github_connect", { token: token.value.trim() });
      token.value = "";
      const profile = await pending;
      resetViews();
      await refreshAccounts(profile.id);
      return "Đã kết nối " + profile.login + ".";
    });
  } }, token, el("button", { class: "primary", type: "submit" }, "Kết nối"));

  container.append(el("div", { class: "card" }, el("h3", {}, "Kết nối tài khoản"),
    form,
    el("div", { class: "row" }, button("Mở trang tạo token GitHub", () => invoke("github_token_settings")),
      button("Kiểm tra bản sao GitHub", verifyReleaseBackup),
      button("Phục hồi tệp GitHub ra thư mục", recoverReleaseBackup),
      button("Nhật ký GitHub", openGithubAudit)),
    el("p", { class: "hint" }, "Dùng PAT fine-grained hoặc Classic. Token được lưu trong Windows Credential Manager."),
    el("div", { class: "row" }, accounts, button("Đọc kho mã", () => loadRepos(repoPage)),
      button("Packages", () => { account(); openPackages(); }),
      button("Kiểm tra kết nối", async () => {
        const profile = await invoke("github_check_account", { account: account() });
        return [
          "Đã kết nối " + profile.login,
          "Hết hạn: " + (profile.expires_at || "Chưa xác định"),
          profile.scopes ? "Quyền Classic: " + profile.scopes : null,
          profile.remaining == null ? null : "API còn lại: " + number.format(profile.remaining),
          profile.reset ? "Đặt lại: " + date(profile.reset * 1000) : null,
        ].filter(Boolean).join(" · ");
      }),
      button("Gỡ kết nối", async () => {
        const id = account();
        const label = accounts.selectedOptions[0].textContent;
        if (!await showModal("Gỡ kết nối GitHub", [
          el("p", {}, "Xóa token đã lưu trên máy cho " + label + "?"),
        ], "Gỡ kết nối")) return "";
        await invoke("github_disconnect", { account: id });
        resetViews();
        await refreshAccounts();
        return "Đã xóa token đã lưu.";
      }))), status, repositoryView, overviewView, scheduleView, inventoryView, packageView, verificationView, auditView);
  run(() => refreshAccounts());
}

function renderStartup(container) {
  const jobs = el("div", {});
  const info = el("div", {});
  const tableBox = el("div", {}, el("p", { class: "hint" }, "Bấm \"Đọc danh sách\" để bắt đầu (chỉ đọc, mất vài giây)."));
  let list = null;
  let running = false;

  const loadBtn = el("button", { type: "button", class: "primary" }, "Đọc danh sách");
  const search = el("input", { type: "text", id: "st-search", placeholder: "Gõ tên để lọc", autocomplete: "off" });
  const busy = (b) => { running = b; loadBtn.disabled = b; draw(); };

  function draw() {
    if (!list) return;
    const q = search.value.trim().toLocaleLowerCase();
    const rows = list.rows.filter((r) => q === "" || r.name.toLocaleLowerCase().includes(q) ||
      r.command.toLocaleLowerCase().includes(q));
    tableBox.replaceChildren(el("table", { class: "findings" },
      el("thead", {}, el("tr", {}, el("th", {}, "Tên"), el("th", {}, "Nơi đặt"), el("th", {}, "Trạng thái"),
        el("th", {}, "Lệnh chạy"), el("th", {}, ""))),
      el("tbody", {}, rows.map((r) => el("tr", { class: r.enabled ? null : "blocked" },
        el("td", {}, r.name),
        el("td", {}, r.place),
        el("td", {}, r.enabled ? "Đang bật" : "Đã tắt"),
        el("td", { class: "mono" }, r.command),
        el("td", {}, el("button", { type: "button", disabled: running,
          onClick: () => toggle(r) }, r.enabled ? "Tắt" : "Bật lại")))))));
  }

  async function load() {
    busy(true);
    list = null;
    info.replaceChildren();
    jobs.replaceChildren();
    tableBox.replaceChildren();
    const done = await runRead("quet_khoi_dong", {}, jobs, "Đọc danh sách khởi động");
    if (done && done.data) {
      jobs.replaceChildren();
      list = done.data;
      info.replaceChildren(el("p", { class: "hint" }, list.rows.length + " mục, " + list.enabledCount +
        " mục đang tự chạy khi bật máy. Tắt bớt app không cần giúp máy khởi động nhanh hơn."));
    }
    busy(false);
  }

  async function toggle(r) {
    const done = await previewAndRun("xem_truoc_doi_khoi_dong", { maDs: list.token, dong: r.index, bat: !r.enabled },
      jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      jobs.append(el("p", { class: "hint" }, "Bấm \"Đọc danh sách\" để xem lại trạng thái mới."));
    }
  }

  loadBtn.addEventListener("click", load);
  search.addEventListener("input", draw);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Khởi động cùng Windows"),
      el("p", {}, "Danh sách app tự chạy khi bật máy: khóa Run trong Registry, thư mục Startup và tác vụ hẹn giờ " +
        "chạy khi đăng nhập (không hiện tác vụ của chính Windows). \"Tắt\" chỉ đổi cờ bật/tắt giống Task Manager, " +
        "không xóa gì; bấm \"Bật lại\" để hoàn tác. Có hiệu lực từ lần bật máy sau."),
      el("div", { class: "row" }, loadBtn, search),
      confirmHint()),
    jobs, info, tableBox);
}

// ---------- Trang Test phím, chuột, loa ----------

/** Bố cục bàn phím (khu chính). Mỗi phím: [chữ trên phím, mã KeyboardEvent.code, độ rộng]. */
const KEY_ROWS = [
  [["Esc", "Escape"], ["F1", "F1"], ["F2", "F2"], ["F3", "F3"], ["F4", "F4"], ["F5", "F5"], ["F6", "F6"],
    ["F7", "F7"], ["F8", "F8"], ["F9", "F9"], ["F10", "F10"], ["F11", "F11"], ["F12", "F12"],
    ["PrtSc", "PrintScreen"], ["ScrLk", "ScrollLock"], ["Pause", "Pause"]],
  [["`", "Backquote"], ["1", "Digit1"], ["2", "Digit2"], ["3", "Digit3"], ["4", "Digit4"], ["5", "Digit5"],
    ["6", "Digit6"], ["7", "Digit7"], ["8", "Digit8"], ["9", "Digit9"], ["0", "Digit0"], ["-", "Minus"],
    ["=", "Equal"], ["Backspace", "Backspace", 2], ["Ins", "Insert"], ["Home", "Home"], ["PgUp", "PageUp"]],
  [["Tab", "Tab", 1.5], ["Q", "KeyQ"], ["W", "KeyW"], ["E", "KeyE"], ["R", "KeyR"], ["T", "KeyT"], ["Y", "KeyY"],
    ["U", "KeyU"], ["I", "KeyI"], ["O", "KeyO"], ["P", "KeyP"], ["[", "BracketLeft"], ["]", "BracketRight"],
    ["\\", "Backslash", 1.5], ["Del", "Delete"], ["End", "End"], ["PgDn", "PageDown"]],
  [["Caps", "CapsLock", 1.75], ["A", "KeyA"], ["S", "KeyS"], ["D", "KeyD"], ["F", "KeyF"], ["G", "KeyG"],
    ["H", "KeyH"], ["J", "KeyJ"], ["K", "KeyK"], ["L", "KeyL"], [";", "Semicolon"], ["'", "Quote"],
    ["Enter", "Enter", 2.25]],
  [["Shift", "ShiftLeft", 2.25], ["Z", "KeyZ"], ["X", "KeyX"], ["C", "KeyC"], ["V", "KeyV"], ["B", "KeyB"],
    ["N", "KeyN"], ["M", "KeyM"], [",", "Comma"], [".", "Period"], ["/", "Slash"], ["Shift", "ShiftRight", 2.75],
    ["↑", "ArrowUp"]],
  [["Ctrl", "ControlLeft", 1.25], ["Win", "MetaLeft", 1.25], ["Alt", "AltLeft", 1.25], ["Space", "Space", 6.25],
    ["Alt", "AltRight", 1.25], ["Menu", "ContextMenu", 1.25], ["Ctrl", "ControlRight", 1.25],
    ["←", "ArrowLeft"], ["↓", "ArrowDown"], ["→", "ArrowRight"]],
];

const MOUSE_BUTTONS = [["Chuột trái", 0], ["Nút giữa (bấm con lăn)", 1], ["Chuột phải", 2],
  ["Nút bên (lùi)", 3], ["Nút bên (tiến)", 4]];

function renderDeviceTest(container) {
  // --- Bàn phím ---
  const caps = new Map();
  const pressed = new Set();
  const others = new Set();
  const keyStatus = el("p", {});
  const otherText = el("p", { class: "hint" });
  const kb = el("div", { class: "kb" }, KEY_ROWS.map((row) => el("div", { class: "kb-row" }, row.map(([label, code, w]) => {
    const cap = el("span", { class: "kb-key", title: code }, label);
    cap.style.flexGrow = String(w || 1);
    caps.set(code, cap);
    return cap;
  }))));
  const total = caps.size;
  function keySummary() {
    keyStatus.textContent = pressed.size === total
      ? "Đã bấm đủ " + total + "/" + total + " phím. Bàn phím ổn."
      : "Đã bấm " + pressed.size + "/" + total + " phím. Phím nào bấm mà không đổi màu là có thể bị liệt.";
    otherText.textContent = others.size ? "Phím khác đã nhận: " + [...others].join(", ") : "";
  }
  const onKey = (e) => {
    if (app.page !== "devtest") return;
    // Trong ô nhập chữ thì để gõ bình thường.
    if (e.target && (e.target.tagName === "INPUT" || e.target.tagName === "TEXTAREA" || e.target.tagName === "SELECT")) return;
    e.preventDefault();
    const code = e.code || e.key;
    const cap = caps.get(code);
    if (cap) {
      pressed.add(code);
      cap.classList.add("on");
    } else if (code) {
      others.add(code);
    }
    keySummary();
  };
  // PrtSc thường chỉ báo khi nhả phím.
  const onKeyUp = (e) => { if (e.code === "PrintScreen") onKey(e); };
  document.addEventListener("keydown", onKey);
  document.addEventListener("keyup", onKeyUp);
  const stopKeys = () => {
    document.removeEventListener("keydown", onKey);
    document.removeEventListener("keyup", onKeyUp);
  };
  // Rời trang thì gỡ bộ nghe phím (trang mới thay nội dung #page).
  const observer = new MutationObserver(() => {
    if (!container.isConnected) { stopKeys(); observer.disconnect(); }
  });
  observer.observe(document.getElementById("page"), { childList: true });
  const keyReset = el("button", { type: "button", onClick: () => {
    pressed.clear(); others.clear();
    for (const c of caps.values()) c.classList.remove("on");
    keySummary();
  } }, "Làm lại");
  keySummary();

  // --- Chuột ---
  const clicks = new Map(MOUSE_BUTTONS.map(([, b]) => [b, 0]));
  let dbl = 0, wheelUp = 0, wheelDown = 0;
  const mouseStatus = el("p", {});
  const counts = el("div", { class: "row" });
  function mouseSummary() {
    counts.replaceChildren(...MOUSE_BUTTONS.map(([label, b]) =>
      el("span", { class: "mouse-count" + (clicks.get(b) ? " on" : "") }, label + ": " + clicks.get(b))),
    el("span", { class: "mouse-count" + (dbl ? " on" : "") }, "Bấm đúp: " + dbl),
    el("span", { class: "mouse-count" + (wheelUp ? " on" : "") }, "Lăn lên: " + wheelUp),
    el("span", { class: "mouse-count" + (wheelDown ? " on" : "") }, "Lăn xuống: " + wheelDown));
    const missing = [];
    if (!clicks.get(0)) missing.push("chuột trái");
    if (!clicks.get(2)) missing.push("chuột phải");
    if (wheelUp + wheelDown === 0) missing.push("con lăn");
    mouseStatus.textContent = missing.length === 0
      ? "Chuột trái, phải và con lăn đều nhận. Nút giữa và nút bên chỉ cần nếu chuột có."
      : "Chưa thấy: " + missing.join(", ") + ".";
  }
  const pad = el("div", { class: "mouse-pad", tabindex: "0" }, "Bấm các nút chuột và lăn con lăn trong ô này");
  pad.addEventListener("mousedown", (e) => {
    e.preventDefault();
    if (clicks.has(e.button)) clicks.set(e.button, clicks.get(e.button) + 1);
    mouseSummary();
  });
  // Nút bên (lùi/tiến) không được làm trình duyệt lùi trang.
  pad.addEventListener("mouseup", (e) => e.preventDefault());
  pad.addEventListener("auxclick", (e) => e.preventDefault());
  pad.addEventListener("contextmenu", (e) => e.preventDefault());
  pad.addEventListener("dblclick", (e) => { e.preventDefault(); dbl++; mouseSummary(); });
  pad.addEventListener("wheel", (e) => {
    e.preventDefault();
    if (e.deltaY < 0) wheelUp++; else if (e.deltaY > 0) wheelDown++;
    mouseSummary();
  }, { passive: false });
  const mouseReset = el("button", { type: "button", onClick: () => {
    for (const k of clicks.keys()) clicks.set(k, 0);
    dbl = wheelUp = wheelDown = 0;
    mouseSummary();
  } }, "Làm lại");
  mouseSummary();

  // --- Loa ---
  let audio = null;
  const speakerNote = el("p", { class: "hint" });
  function beep(pan, label) {
    try {
      audio = audio || new AudioContext();
      const osc = audio.createOscillator();
      const gain = audio.createGain();
      const panner = audio.createStereoPanner();
      osc.frequency.value = 440;
      panner.pan.value = pan;
      const t = audio.currentTime;
      // Tăng / giảm nhỏ dần 20 ms cho khỏi tiếng "bụp".
      gain.gain.setValueAtTime(0, t);
      gain.gain.linearRampToValueAtTime(0.4, t + 0.02);
      gain.gain.setValueAtTime(0.4, t + 0.98);
      gain.gain.linearRampToValueAtTime(0, t + 1);
      osc.connect(gain).connect(panner).connect(audio.destination);
      osc.start(t);
      osc.stop(t + 1.05);
      speakerNote.textContent = "Đang phát: " + label + ". Nghe thấy đúng bên là loa ổn.";
    } catch (e) {
      speakerNote.textContent = "Không phát được tiếng: " + errorText(e);
    }
  }

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Bàn phím"),
      el("p", {}, "Bấm lần lượt từng phím. Phím nhận được sẽ đổi màu. Phím Fn, phím đa phương tiện và một số phím " +
        "laptop không báo cho app nên có thể không đổi màu dù vẫn tốt."),
      kb, keyStatus, otherText, el("div", { class: "row" }, keyReset)),
    el("div", { class: "card" },
      el("h3", {}, "Chuột / touchpad"),
      pad, counts, mouseStatus, el("div", { class: "row" }, mouseReset)),
    el("div", { class: "card" },
      el("h3", {}, "Loa / tai nghe"),
      el("p", {}, "Bấm từng nút và nghe: tiếng \"bíp\" 1 giây phải phát ra đúng bên. Không nghe thấy gì: kiểm tra âm lượng, " +
        "dây cắm và thiết bị phát trong Cài đặt âm thanh của Windows."),
      el("div", { class: "row" },
        el("button", { type: "button", onClick: () => beep(-1, "loa TRÁI") }, "Loa trái"),
        el("button", { type: "button", onClick: () => beep(1, "loa PHẢI") }, "Loa phải"),
        el("button", { type: "button", onClick: () => beep(0, "cả hai loa") }, "Cả hai")),
      speakerNote));
}

// ---------- Trang Cắt / ghép video ----------

function renderVideo(container) {
  const statusBox = el("div", {});
  const jobs = el("div", {});
  let installed = false;
  /** Các thẻ đăng ký để bật/tắt nút khi FFmpeg đổi trạng thái. */
  const onStatus = [];

  async function refreshStatus() {
    let s;
    try {
      s = await invoke("trang_thai_video");
    } catch (e) {
      fill(statusBox, el("div", { class: "note bad" }, errorText(e)));
      return null;
    }
    installed = s.installed;
    const installBtn = el("button", { type: "button", class: "primary" }, "Cài FFmpeg");
    installBtn.addEventListener("click", async () => {
      const done = await previewAndRun("xem_truoc_cai_ffmpeg", {}, jobs, (b) => { installBtn.disabled = b; });
      if (done && done.outcome === "succeeded") {
        const again = await refreshStatus();
        if (again && !again.installed) {
          jobs.append(el("div", { class: "note warn" },
            "Đã cài nhưng app chưa thấy FFmpeg. Hãy đóng và mở lại Tool PC."));
        }
      }
    });
    fill(statusBox, installed
      ? el("div", { class: "note ok" }, "FFmpeg: đã cài (" + s.ffmpeg + ").")
      : el("div", { class: "note warn" }, "FFmpeg: CHƯA cài. Cần FFmpeg để cắt / ghép video. ", installBtn));
    onStatus.forEach((fn) => fn());
    return s;
  }

  tabbed(container, [
    { name: "Cắt video", render: (c) => renderCut(c) },
    { name: "Ghép video", render: (c) => renderMerge(c) },
    { name: "Trang web công cụ", render: (c) => renderVideoPages(c) },
  ]);
  container.prepend(statusBox);
  container.append(jobs);

  // Nút "Chọn nơi lưu..." dùng chung cho Cắt và Ghép. Không chọn = lưu cạnh file gốc như cũ.
  // Rust kiểm tra lại lúc xem trước: đuôi đúng, không ghi đè, không lưu vào thư mục hệ thống.
  function savePlace(suggest) {
    let place = null;
    const text = el("span", { class: "mono" }, "Mặc định: lưu cạnh file gốc.");
    const pickBtn = el("button", { type: "button" }, "Chọn nơi lưu...");
    const resetBtn = el("button", { type: "button", hidden: true }, "Lưu cạnh file gốc");
    pickBtn.addEventListener("click", async () => {
      let p;
      try {
        p = await invoke("chon_noi_luu_video", { tenGoiY: suggest() });
      } catch (e) {
        await showMessage("Không mở được hộp lưu", errorText(e));
        return;
      }
      if (!p) return;
      place = p;
      text.textContent = "Lưu vào: " + p;
      resetBtn.hidden = false;
    });
    resetBtn.addEventListener("click", () => {
      place = null;
      text.textContent = "Mặc định: lưu cạnh file gốc.";
      resetBtn.hidden = true;
    });
    return {
      row: el("div", {},
        el("div", { class: "row" }, pickBtn, resetBtn, text),
        el("p", { class: "hint" }, "Đuôi file tự theo kiểu xuất (.mp4 khi mã hóa lại, giữ đuôi gốc khi làm nhanh). " +
          "Tên đã có thì thêm (2), không ghi đè. Không lưu được vào thư mục Windows / Program Files.")),
      value: () => place,
      disable: (b) => { pickBtn.disabled = b; resetBtn.disabled = b; },
    };
  }

  const baseName = (p) => (p || "").split(/[\\/]/).pop().replace(/\.[^.]*$/, "");

  function renderCut(c) {
    const local = el("div", {});
    const pathText = el("span", { class: "mono" }, "Chưa chọn file.");
    const infoBox = el("div", {});
    const start = el("input", { type: "text", id: "cut-start", value: "0", autocomplete: "off" });
    const end = el("input", { type: "text", id: "cut-end", autocomplete: "off" });
    const fast = el("input", { type: "checkbox", id: "cut-fast" });
    const cutBtn = el("button", { type: "button", class: "primary" }, "Cắt");
    const openBtn = el("button", { type: "button", hidden: true }, "Mở thư mục chứa file kết quả");
    let path = null;
    let running = false;
    const save = savePlace(() => baseName(path) + "-cat.mp4");
    const busy = (b) => {
      running = b;
      pick.disabled = b;
      save.disable(b);
      cutBtn.disabled = b || !path || !installed;
    };
    const pick = el("button", { type: "button" }, "Chọn file...");
    pick.addEventListener("click", async () => {
      let p;
      try {
        p = await invoke("chon_video");
      } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      if (!p) return;
      path = p;
      pathText.textContent = p;
      fill(infoBox);
      fill(local);
      busy(running);
      if (!installed) return;
      busy(true);
      const done = await runRead("doc_thong_so_video", { duongDan: p }, local, "Đọc thông số video");
      if (done && done.data) {
        fill(local);
        const d = done.data;
        fill(infoBox, el("p", {}, d.name + ": " + d.duration + ". " + d.summary));
        end.value = d.endText;
      }
      busy(false);
    });
    cutBtn.addEventListener("click", async () => {
      openBtn.hidden = true;
      const done = await previewAndRun("xem_truoc_cat",
        { duongDan: path, batDau: start.value, ketThuc: end.value, catNhanh: fast.checked, noiLuu: save.value() },
        local, busy);
      if (done && done.outcome === "succeeded") openBtn.hidden = false;
    });
    openBtn.addEventListener("click", () => {
      invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
    });
    onStatus.push(() => busy(running));
    busy(false);

    c.append(el("div", { class: "card" },
      el("h3", {}, "Cắt một đoạn video"),
      el("div", { class: "row" }, pick, pathText),
      infoBox,
      el("div", { class: "row" },
        el("label", { for: "cut-start" }, "Bắt đầu:"), start,
        el("label", { for: "cut-end" }, "Kết thúc:"), end),
      el("p", { class: "hint" }, "Gõ số giây (90) hoặc phút:giây (1:30) hoặc giờ:phút:giây (01:02:03, 00:01:30.5)."),
      el("div", { class: "row" }, el("label", { for: "cut-fast" }, fast, " Cắt nhanh (không mã hóa lại)")),
      el("p", { class: "hint" }, "Cắt nhanh: rất nhanh, giữ nguyên chất lượng, nhưng điểm cắt có thể lệch vài giây. " +
        "Không chọn: cắt đúng điểm nhưng lâu hơn. File gốc luôn giữ nguyên."),
      save.row,
      el("div", { class: "row" }, cutBtn, openBtn),
      confirmHint()), local);
  }

  function renderMerge(c) {
    const local = el("div", {});
    const listBox = el("ol", { class: "file-list" });
    const checkBox = el("div", {});
    let files = [];
    let selected = -1;
    let token = null;
    let running = false;
    const fast = el("input", { type: "checkbox", id: "merge-fast" });
    const res = el("select", { id: "merge-res" },
      [["same", "Như file đầu"], ["720", "720p"], ["1080", "1080p"], ["1440", "1440p"], ["2160", "4K"]]
        .map(([v, t]) => el("option", { value: v, selected: v === "1080" }, t)));
    const orient = el("select", { id: "merge-orient" },
      [["auto", "Theo file đầu"], ["landscape", "Ngang"], ["portrait", "Dọc"]]
        .map(([v, t]) => el("option", { value: v }, t)));
    const fps = el("select", { id: "merge-fps" },
      [["same", "Như file đầu"], ["24", "24"], ["25", "25"], ["30", "30"], ["50", "50"], ["60", "60"]]
        .map(([v, t]) => el("option", { value: v, selected: v === "30" }, t)));
    const encodeRow = el("div", { class: "row" },
      el("label", { for: "merge-res" }, "Độ phân giải:"), res,
      el("label", { for: "merge-orient" }, "Khung:"), orient,
      el("label", { for: "merge-fps" }, "Hình/giây:"), fps);

    const addBtn = el("button", { type: "button" }, "Thêm...");
    const removeBtn = el("button", { type: "button" }, "Bỏ mục chọn");
    const upBtn = el("button", { type: "button" }, "Lên");
    const downBtn = el("button", { type: "button" }, "Xuống");
    const byName = el("button", { type: "button" }, "Xếp theo tên");
    const byDate = el("button", { type: "button" }, "Xếp theo ngày");
    const checkBtn = el("button", { type: "button" }, "Kiểm tra");
    const mergeBtn = el("button", { type: "button", class: "primary" }, "Ghép");
    const openBtn = el("button", { type: "button", hidden: true }, "Mở thư mục chứa file kết quả");

    const mergeSave = savePlace(() => (files.length ? baseName(files[0]).replace(/\.[^.]*$/, "") : "video") + "-ghep.mp4");
    const busy = (b) => {
      running = b;
      mergeSave.disable(b);
      [addBtn, byName, byDate].forEach((x) => { x.disabled = b; });
      removeBtn.disabled = upBtn.disabled = downBtn.disabled = b || selected < 0;
      checkBtn.disabled = b || files.length < 2 || !installed;
      mergeBtn.disabled = b || token === null || !installed;
    };
    /** Đổi danh sách / cài đặt thì phải Kiểm tra lại. */
    const changed = () => {
      token = null;
      fill(checkBox);
      draw();
    };
    const baseName = (p) => p.split(/[\\/]/).pop();

    function draw() {
      fill(listBox, files.map((f, i) => el("li", {
        class: i === selected ? "selected" : null, title: f,
        onClick: () => { selected = i; draw(); },
      }, baseName(f))));
      encodeRow.hidden = fast.checked;
      busy(running);
    }

    async function sortBy(byDateFlag) {
      try {
        files = await invoke("xep_video", { cacFile: files, theoNgay: byDateFlag });
        selected = -1;
        changed();
      } catch (e) {
        fill(local, el("div", { class: "note bad" }, errorText(e)));
      }
    }

    addBtn.addEventListener("click", async () => {
      let picked;
      try {
        picked = await invoke("chon_nhieu_video");
      } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      // File mới: xếp theo tên rồi nối vào cuối, bỏ file đã có.
      const have = new Set(files.map((f) => f.toLowerCase()));
      let fresh = picked.filter((p) => !have.has(p.toLowerCase()));
      if (fresh.length > 1) {
        try { fresh = await invoke("xep_video", { cacFile: fresh, theoNgay: false }); } catch (e) { /* giữ thứ tự chọn */ }
      }
      const room = 50 - files.length;
      if (fresh.length > room) {
        await showMessage("Quá nhiều file", "Mỗi lần ghép tối đa 50 file. Chỉ thêm " + Math.max(room, 0) + " file đầu.");
        fresh = fresh.slice(0, Math.max(room, 0));
      }
      files = files.concat(fresh);
      changed();
    });
    removeBtn.addEventListener("click", () => {
      files.splice(selected, 1);
      selected = Math.min(selected, files.length - 1);
      changed();
    });
    upBtn.addEventListener("click", () => {
      if (selected > 0) {
        [files[selected - 1], files[selected]] = [files[selected], files[selected - 1]];
        selected -= 1;
        changed();
      }
    });
    downBtn.addEventListener("click", () => {
      if (selected >= 0 && selected < files.length - 1) {
        [files[selected + 1], files[selected]] = [files[selected], files[selected + 1]];
        selected += 1;
        changed();
      }
    });
    byName.addEventListener("click", () => sortBy(false));
    byDate.addEventListener("click", () => sortBy(true));
    [fast, res, orient, fps].forEach((x) => x.addEventListener("change", changed));

    checkBtn.addEventListener("click", async () => {
      busy(true);
      token = null;
      fill(checkBox);
      fill(local);
      const done = await runRead("kiem_tra_ghep", { cacFile: files, ghepNhanh: fast.checked,
        maHoa: { resolution: res.value, orientation: orient.value, frameRate: fps.value } }, local, "Kiểm tra trước khi ghép");
      if (done && done.data) {
        fill(local);
        const d = done.data;
        token = d.token;
        fill(checkBox, el("div", { class: "card" },
          el("h3", {}, "Thông số (" + d.files.length + " file, tổng " + d.total + ")"),
          el("ol", {}, d.files.map((f) => el("li", {}, f.name + ": " + f.duration + ". " + f.summary))),
          d.target ? el("p", {}, "File ghép: " + d.target) : null,
          ...d.notes.map((n) => el("div", { class: "note ok" }, n)),
          d.problems.length ? el("div", { class: "note bad" }, d.problems.map((p) => el("div", {}, p))) : null,
          d.problems.length ? null : el("p", { class: "hint" }, "Ghép được. Bấm Ghép để bắt đầu.")));
      }
      busy(false);
    });
    mergeBtn.addEventListener("click", async () => {
      openBtn.hidden = true;
      const done = await previewAndRun("xem_truoc_ghep", { maQuet: token, noiLuu: mergeSave.value() }, local, busy);
      if (done && done.outcome === "succeeded") openBtn.hidden = false;
    });
    openBtn.addEventListener("click", () => {
      invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
    });
    onStatus.push(() => busy(running));
    draw();

    c.append(el("div", { class: "card" },
      el("h3", {}, "Ghép nhiều video thành một"),
      el("p", {}, "Thêm video theo đúng thứ tự muốn ghép (bấm vào một dòng để chọn, rồi Lên / Xuống). " +
        "Bấm Kiểm tra trước, rồi mới Ghép. Mặc định file mới nằm cạnh file đầu tiên."),
      el("div", { class: "row" }, addBtn, removeBtn, upBtn, downBtn, byName, byDate),
      listBox,
      el("div", { class: "row" }, el("label", { for: "merge-fast" }, fast, " Ghép nhanh (không mã hóa lại)")),
      el("p", { class: "hint" }, "Ghép nhanh chỉ dùng được khi mọi file cùng thông số (cùng máy quay, cùng cài đặt). " +
        "Không chọn: mã hóa lại theo 3 ô dưới, lâu hơn nhưng ghép được mọi loại file."),
      encodeRow,
      mergeSave.row,
      el("div", { class: "row" }, checkBtn, mergeBtn, openBtn),
      confirmHint()), checkBox, local);
  }

  function renderVideoPages(c) {
    const msg = el("div", {});
    const box = el("div", { class: "row" });
    c.append(el("div", { class: "card" },
      el("h3", {}, "Trang web công cụ cắt / ghép video"),
      el("p", {}, "Nếu cần làm nhiều hơn, bạn có thể dùng các phần mềm miễn phí này. Tool PC chỉ mở trang web, " +
        "không tự tải hay cài gì."),
      box, msg));
    invoke("trang_thai_video").then((s) => {
      fill(box, s.pages.map((title, i) => el("button", { type: "button",
        onClick: () => invoke("mo_trang_video", { so: i }).catch((e) => fill(msg, el("div", { class: "note bad" }, errorText(e)))),
      }, title)));
    }).catch((e) => fill(msg, el("div", { class: "note bad" }, errorText(e))));
  }

  refreshStatus();
}

// ---------- Dòng cấu hình chạy ở thanh trên ----------

/** Đọc cấu hình máy (chỉ đọc) rồi cho chạy ngang ở thanh trên. Lỗi thì để trống, không báo gì. */
async function loadSpecTicker() {
  const track = document.getElementById("spec-track");
  try {
    const id = await invoke("doc_phan_cung");
    app.jobListeners.set(id, (ev) => {
      if (ev.loai === "tienDo") return;
      app.jobListeners.delete(id);
      const specs = ev.data && Array.isArray(ev.data.specs) ? ev.data.specs : [];
      if (!specs.length) return;
      const line = specs.join("   •   ") + "   •   ";
      // Hai bản nối nhau để chạy vòng liền mạch.
      fill(track, el("span", {}, line), el("span", { "aria-hidden": "true" }, line));
      track.style.animationDuration = Math.max(20, Math.round(line.length / 6)) + "s";
      track.classList.add("running");
    });
  } catch (e) {
    // Không đọc được cấu hình: bỏ qua.
  }
}

// ---------- Tổng quan (trang Tình trạng máy) ----------

/** Ô "Tình trạng nhanh": đọc lần đầu mở Trang chủ, sau đó giữ kết quả cho tới khi bấm Đọc lại. */
function renderOverview() {
  const box = el("div", { class: "card overview" });
  const body = el("div", {});
  const jobs = el("div", {});
  const again = el("button", { type: "button", class: "small" }, "Đọc lại");
  const levelClass = { ok: "ok", warn: "warn", info: "info", unknown: "unknown" };

  function draw(items) {
    fill(body, el("ul", { class: "overview-list" }, items.map((it) => el("li", {},
      el("button", {
        type: "button", class: "overview-row lv-" + (levelClass[it.level] || "unknown"),
        title: "Mở màn hình liên quan",
        onClick: () => showPage(it.page),
      }, el("span", { class: "overview-label" }, it.label), el("span", {}, it.text))))));
  }

  async function load() {
    again.disabled = true;
    fill(jobs);
    fill(body, el("p", { class: "hint" }, "Đang đọc... (Defender và ổ đĩa mất vài giây)"));
    const done = await runRead("tong_quan", {}, jobs, "Đọc tình trạng nhanh");
    if (done && done.data) {
      fill(jobs);
      app.overview = done.data;
      draw(done.data);
    } else {
      fill(body);
    }
    again.disabled = false;
  }
  again.addEventListener("click", load);

  box.append(el("div", { class: "row" }, el("h3", {}, "Tình trạng nhanh"), again),
    el("p", { class: "hint" }, "Chỉ đọc, không thay đổi gì. Bấm một dòng để mở màn hình liên quan."),
    body, jobs);
  if (app.overview) draw(app.overview); else load();
  return box;
}

// ---------- Trang Bác sĩ máy tính ----------

function fmtTime(secs) {
  if (secs === null || secs === undefined) return "không rõ";
  return new Date(secs * 1000).toLocaleString("vi-VN");
}

function renderDoctor(container) {
  const jobs = el("div", {});
  const scanBox = el("div", {});
  const aiBox = el("div", {});
  const reportMsg = el("div", {});
  const scanBtn = el("button", { type: "button", class: "primary" }, "Quét máy");
  const model = el("input", { type: "text", id: "doctor-model", autocomplete: "off", spellcheck: "false" });
  const checkBtn = el("button", { type: "button" }, "Kiểm tra Ollama");
  const aiBtn = el("button", { type: "button" }, "Nhờ AI giải thích");
  const vramBtn = el("button", { type: "button" }, "Xả VRAM");
  const copyBtn = el("button", { type: "button" }, "Sao chép báo cáo");
  const saveBtn = el("button", { type: "button" }, "Xuất báo cáo");
  const openBtn = el("button", { type: "button", hidden: true }, "Mở thư mục");
  /** Trạng thái Ollama / AI: ngay dưới các nút của thẻ AI để thấy liền khi bấm. */
  const aiStatus = el("div", { "aria-live": "polite" });
  const reportText = el("textarea", { class: "report", rows: 10, readonly: true });
  const reportBox = el("details", {}, el("summary", {}, "Xem báo cáo"), reportText);
  const adminNote = el("div", {});
  let token = null;
  let running = false;

  const busy = (b) => {
    running = b;
    scanBtn.disabled = b;
    checkBtn.disabled = vramBtn.disabled = b;
    aiBtn.disabled = copyBtn.disabled = saveBtn.disabled = b || token === null;
    scanBox.querySelectorAll(".draft-btn").forEach((x) => { x.disabled = b; });
  };

  invoke("thong_tin_bac_si").then((info) => {
    if (!model.value) model.value = app.doctorModel || info.defaultModel;
    fill(adminNote, el("p", { class: "hint" }, "Cần quyền Administrator để đọc: " + info.needsAdmin.join("; ") +
      ". Tool PC luôn chạy với quyền này; nếu thiếu, kết quả sẽ ghi rõ."));
  }).catch((e) => fill(adminNote, el("div", { class: "note bad" }, errorText(e))));
  // Tên model chỉ nhớ trong lần mở app này.
  model.addEventListener("change", () => { app.doctorModel = model.value.trim(); });

  function drawScan(d) {
    const rows = d.evidence.map((e) => el("details", { class: "evidence sev-" + e.severity },
      el("summary", {}, el("strong", {}, e.id), " [" + e.severityLabel + "] " + e.summary +
        (e.count > 1 ? " (" + e.count + " lần)" : "")),
      el("div", { class: "hint" }, "Phần: " + e.area + ". Nguồn: " + e.source + ", mã " + e.code +
        ". Lần đầu: " + fmtTime(e.firstSeen) + ". Gần nhất: " + fmtTime(e.lastSeen) + "."),
      e.sample ? el("pre", { class: "sample" }, e.sample) : null,
      el("div", { class: "row" }, el("button", { type: "button", class: "small draft-btn", disabled: running,
        onClick: () => draftEntry(e) }, "AI soạn nháp mục sổ tay"))));
    fill(scanBox,
      d.cancelled ? el("div", { class: "note warn" }, "Đã bấm Dừng giữa chừng: kết quả chưa đầy đủ.") : null,
      d.isAdmin === false ? el("div", { class: "note warn" }, "App không có quyền Administrator: một số mục sẽ thiếu.") : null,
      el("div", { class: "card" }, el("h3", {}, "Các phần đã quét"),
        el("ul", {}, d.sections.map((s) => el("li", { class: "section-" + s.state },
          el("strong", {}, s.label + ": "), s.text,
          s.notes.length ? el("div", { class: "hint" }, s.notes.join(" ")) : null)))),
      el("div", { class: "card" }, el("h3", {}, "Vấn đề (app tự quét, không cần AI)"),
        findingsTable(d.findings, "Không thấy dấu hiệu lỗi trong các phần đọc được.")),
      el("div", { class: "card" }, el("h3", {}, "Bằng chứng (" + d.evidence.length + ")"),
        d.evidence.length ? el("p", { class: "hint" }, "Bấm một dòng để xem chi tiết. Tên người dùng, tên máy, IP... đã được che.") : null,
        rows,
        d.dropped ? el("p", { class: "hint" }, "Bỏ bớt " + d.dropped + " bằng chứng ít quan trọng vì quá nhiều.") : null));
  }

  function drawAi(a) {
    const head = {
      done: el("div", { class: "note ok" }, "AI đã trả lời. App đã kiểm tra lại câu trả lời (AI vẫn có thể sai)."),
      partial: el("div", { class: "note warn" }, "Chỉ có giải thích cho một phần. Lý do: " + a.reason),
      unavailable: el("div", { class: "note warn" }, "Chưa có giải thích AI vì: " + a.reason),
    }[a.status];
    fill(aiBox, el("div", { class: "card" }, el("h3", {}, "Giải thích của AI"), head,
      a.diagnoses.map((g) => el("div", { class: "diagnosis sev-" + g.severity },
        el("h4", {}, "[" + g.severityLabel + "] " + g.title),
        el("p", { class: "tag" }, g.label + ". Độ chắc chắn: " + g.confidence +
          (g.evidence.length ? ". Bằng chứng: " + g.evidence.join(", ") : "")),
        el("p", {}, el("strong", {}, "Nguyên nhân có thể: "), g.cause),
        el("p", {}, el("strong", {}, "Cách xử lý: "), g.remedy),
        g.moreChecks ? el("p", {}, el("strong", {}, "Cần kiểm tra thêm: "), g.moreChecks) : null,
        g.notebook.length ? el("p", { class: "hint" }, "Sổ tay: " +
          g.notebook.map((n) => n.title + " (" + n.status + ", " + n.kind + ")").join("; ")) : null,
        g.actions.length ? el("div", { class: "hint" }, "Gợi ý (chưa có nút sửa, bạn tự làm nếu muốn): ",
          el("ul", {}, g.actions.map((x) => el("li", {}, x.title + ": " + x.what + " Rủi ro: " + x.risk)))) : null,
        g.appNotes.length ? el("div", { class: "hint" }, "App đã sửa câu trả lời: " + g.appNotes.join(" ")) : null)),
      a.warnings.length ? el("div", { class: "hint" }, el("strong", {}, "Ghi chú của app: "),
        el("ul", {}, a.warnings.map((w) => el("li", {}, w)))) : null));
  }

  /** AI soạn nháp cho một bằng chứng; bản nháp hiện trong form, bấm Lưu mới ghi vào sổ. */
  async function draftEntry(e) {
    busy(true);
    fill(jobs);
    const done = await runRead("ai_soan_nhap", { maQuet: token, maBangChung: e.id, model: model.value }, jobs,
      "AI soạn nháp cho " + e.id);
    busy(false);
    if (done && done.data) {
      fill(jobs);
      const r = await editEntry(done.data, true, "Bản nháp do AI soạn (" + e.id + ")");
      if (r) fill(jobs, el("div", { class: "note ok" }, r.message + " Xem ở trang Sổ tay lỗi."));
    }
  }

  scanBtn.addEventListener("click", async () => {
    busy(true);
    token = null;
    fill(jobs); fill(scanBox); fill(aiBox); fill(reportMsg);
    openBtn.hidden = true;
    reportText.value = "";
    const done = await runRead("quet_bac_si", {}, jobs, "Quét máy");
    if (done && done.data) {
      token = done.data.token;
      drawScan(done.data);
    }
    busy(false);
  });

  const OLLAMA_HINT = "Cách sửa: mở ứng dụng Ollama (biểu tượng con lạc đà ở góc phải thanh tác vụ) " +
    "hoặc chạy lệnh \"ollama serve\", rồi bấm Kiểm tra Ollama lại. Chưa cài thì tải ở trang ollama.com.";

  checkBtn.addEventListener("click", async () => {
    busy(true);
    fill(aiStatus);
    const done = await runRead("kiem_tra_ollama", { model: model.value }, aiStatus, "Đang kiểm tra kết nối Ollama...");
    if (done && done.outcome === "succeeded" && done.data) {
      const d = done.data;
      fill(aiStatus, el("div", { class: "note " + (d.hasModel ? "ok" : "warn") },
        el("strong", {}, "Kết nối Ollama thành công"), " (phiên bản " + d.version + "). ",
        d.hasModel
          ? "Đã có model " + d.model + ", bấm Nhờ AI giải thích được."
          : "Nhưng CHƯA có model " + d.model + ": hãy tải bằng lệnh \"ollama pull " + d.model + "\" rồi kiểm tra lại."));
    } else if (done && done.outcome === "failed") {
      fill(aiStatus, el("div", { class: "note bad" },
        el("strong", {}, "Lỗi: chưa kết nối được Ollama. "), done.message,
        el("div", { class: "hint" }, OLLAMA_HINT)));
    } else if (done) {
      fill(aiStatus, el("div", { class: "note warn" }, done.message));
    }
    busy(false);
  });

  aiBtn.addEventListener("click", async () => {
    busy(true);
    fill(aiStatus); fill(aiBox);
    const done = await runRead("giai_thich_ai", { maQuet: token, model: model.value }, aiStatus, "AI giải thích");
    if (done && done.data) {
      fill(aiStatus);
      drawAi(done.data);
    }
    busy(false);
  });

  vramBtn.addEventListener("click", async () => {
    busy(true);
    fill(aiStatus);
    await runRead("xa_vram", { model: model.value }, aiStatus, "Xả VRAM");
    busy(false);
  });

  copyBtn.addEventListener("click", async () => {
    try {
      reportText.value = await invoke("van_ban_bao_cao", { maQuet: token });
      reportBox.open = true;
      await copyText(reportText.value, reportText, reportMsg);
    } catch (e) {
      fill(reportMsg, el("div", { class: "note bad" }, errorText(e)));
    }
  });
  saveBtn.addEventListener("click", async () => {
    openBtn.hidden = true;
    const done = await previewAndRun("xem_truoc_luu_bao_cao", { maQuet: token }, jobs, busy);
    if (done && done.outcome === "succeeded") openBtn.hidden = false;
  });
  openBtn.addEventListener("click", () => {
    invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
  });
  busy(false);

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Bác sĩ máy tính"),
      el("p", {}, "App QUÉT máy (chỉ đọc, không thay đổi gì): lỗi trong Event Viewer, app bị sập, màn hình xanh, " +
        "tắt máy bất thường, ổ đĩa, CPU/RAM, driver, app khởi động, dịch vụ. Dữ liệu riêng tư được che trước khi hiện."),
      el("p", { class: "hint" }, "Phần nào không đọc được sẽ ghi rõ lý do, KHÔNG có nghĩa là bình thường. Chưa có nút sửa."),
      adminNote,
      el("div", { class: "row" }, scanBtn,
        el("button", { type: "button", onClick: () => showPage("printer") }, "Máy in lỗi? Mở màn Máy in")),
      jobs),
    el("div", { class: "card" },
      el("h3", {}, "AI giải thích (không bắt buộc)"),
      el("p", {}, "Dùng Ollama chạy ngay trên máy này (127.0.0.1), không gửi dữ liệu ra mạng. " +
        "Chưa có Ollama thì kết quả quét vẫn đầy đủ."),
      el("div", { class: "row" }, el("label", { for: "doctor-model" }, "Model:"), model, checkBtn, aiBtn, vramBtn),
      aiStatus,
      el("p", { class: "hint" }, "Tên model chỉ nhớ trong lần mở app này. Xả VRAM: bảo Ollama nhả bộ nhớ card màn hình.")),
    el("div", { class: "card" },
      el("h3", {}, "Báo cáo"),
      el("p", { class: "hint" }, "Báo cáo đã che tên người dùng, tên máy, IP, mã máy, mật khẩu; nên đọc lại trước khi gửi người khác."),
      el("div", { class: "row" }, copyBtn, saveBtn, openBtn),
      reportMsg, reportBox),
    scanBox, aiBox);
}

// ---------- Trang Sổ tay lỗi ----------

const NB_FIELDS = [
  ["id", "Mã mục (chữ thường không dấu, số, . _ -)", "text", 64],
  ["title", "Tên lỗi", "text", 200],
  ["source", "Nguồn lỗi (ví dụ Microsoft-Windows-Kernel-Power)", "text", 4000],
  ["codes", "Mã lỗi (mỗi dòng một mã)", "list"],
  ["keywords", "Từ khóa để tìm (mỗi dòng một từ)", "list"],
  ["appliesTo", "Áp dụng cho (Windows / phần cứng)", "text", 4000],
  ["symptoms", "Triệu chứng", "area"],
  ["causes", "Nguyên nhân (mỗi dòng một ý)", "list"],
  ["checks", "Cách kiểm tra (mỗi dòng một bước)", "list"],
  ["fixSteps", "Các bước sửa (mỗi dòng một bước)", "list"],
  ["risks", "Rủi ro", "area"],
  ["undo", "Cách hoàn tác", "area"],
  ["references", "Link tham khảo (chỉ https, mỗi dòng một link)", "list"],
];

/**
 * Form Thêm / Sửa mục sổ tay (cũng dùng cho bản nháp AI). Bấm Lưu mới ghi; lõi kiểm tra lại.
 * Lưu lỗi thì mở lại form với chữ đang gõ. Trả kết quả lưu, hoặc null nếu bấm Thôi.
 */
async function editEntry(form, isNew, title) {
  let current = Object.assign({}, form);
  let error = null;
  for (;;) {
    const inputs = {};
    const rows = NB_FIELDS.map(([key, label, kind, max]) => {
      const id = "nb-f-" + key;
      const value = current[key];
      const input = kind === "text"
        ? el("input", { type: "text", id, maxlength: max, autocomplete: "off", spellcheck: "false" })
        : el("textarea", { id, rows: kind === "list" ? 3 : 2, class: "report" });
      input.value = Array.isArray(value) ? value.join("\n") : (value || "");
      if (key === "id" && !isNew) input.readOnly = true;
      inputs[key] = input;
      return el("div", { class: "nb-field" }, el("label", { for: id }, label), input);
    });
    const status = el("select", { id: "nb-f-status" },
      el("option", { value: "draft" }, "Nháp"),
      el("option", { value: "sourced" }, "Có nguồn tham khảo (cần ít nhất một link)"));
    status.value = current.status === "sourced" ? "sourced" : "draft";
    const ok = await showModal(title, [
      error ? el("div", { class: "note bad" }, error) : null,
      el("p", { class: "hint" }, "Sổ tay chỉ là chữ để đọc, app không chạy lệnh nào trong sổ. " +
        "Cần ít nhất một mã lỗi hoặc một từ khóa. Có mã lỗi thì phải ghi nguồn lỗi."),
      ...rows,
      el("div", { class: "nb-field" }, el("label", { for: "nb-f-status" }, "Trạng thái"), status),
      el("p", { class: "hint" }, "\"Đã hiệu quả trên máy này\" đặt bằng nút riêng ở danh sách, sau khi quét lại thấy lỗi đã hết."),
    ].filter(Boolean), "Lưu");
    if (!ok) return null;
    current = { status: status.value };
    for (const [key, , kind] of NB_FIELDS) {
      const v = inputs[key].value;
      current[key] = kind === "list" ? v.split("\n").map((x) => x.trim()).filter(Boolean) : v;
    }
    try {
      const r = await invoke("so_tay_luu", { muc: current, moi: isNew });
      if (r.ok) return r;
      error = r.message;
    } catch (e) {
      error = errorText(e);
    }
  }
}

function renderNotebook(container) {
  const msg = el("div", {});
  const notes = el("div", {});
  const listBox = el("div", {});
  const search = el("input", { type: "search", id: "nb-search", maxlength: 200, autocomplete: "off",
    placeholder: "Tên, mã lỗi, nguồn, từ khóa..." });
  const addBtn = el("button", { type: "button", class: "primary" }, "Thêm mục...");
  const importBtn = el("button", { type: "button" }, "Nhập...");
  const exportBtn = el("button", { type: "button" }, "Xuất...");
  const restoreBtn = el("button", { type: "button" }, "Hiện lại mục gốc đã ẩn");
  const all = [addBtn, importBtn, exportBtn, restoreBtn];
  let view = null;
  /** Mục đang mở xem (giữ qua các lần vẽ lại). */
  const opened = new Set();
  const ORIGIN = { base: "Sổ gốc", user: "Của bạn", override: "Gốc đã sửa" };

  const busy = (b) => {
    all.forEach((x) => { x.disabled = b; });
    listBox.querySelectorAll("button").forEach((x) => { x.disabled = b || (view && view.readOnly); });
    if (!b && view) {
      restoreBtn.disabled = view.hiddenCount === 0 || view.readOnly;
      addBtn.disabled = importBtn.disabled = view.readOnly;
    }
  };
  const say = (kind, text) => fill(msg, el("div", { class: "note " + kind }, text));

  function lines(label, items) {
    if (!items || items.length === 0) return null;
    return el("div", {}, el("strong", {}, label + ":"), el("ul", {}, items.map((x) => el("li", {}, x))));
  }
  function text(label, value) {
    return value ? el("p", {}, el("strong", {}, label + ": "), value) : null;
  }

  function show(v) {
    view = v;
    fill(notes,
      v.readOnly ? el("div", { class: "note warn" }, "Sổ do bản app mới hơn tạo nên đang chỉ đọc. Hãy cập nhật app.") : null,
      ...v.warnings.map((w) => el("div", { class: "note warn" }, w)));
    restoreBtn.textContent = v.hiddenCount ? "Hiện lại mục gốc đã ẩn (" + v.hiddenCount + ")" : "Hiện lại mục gốc đã ẩn";
    const q = search.value.trim();
    fill(listBox, el("div", { class: "card" },
      el("h3", {}, q ? "Kết quả tìm (" + v.entries.length + "/" + v.total + ")" : "Các mục (" + v.total + ")"),
      v.entries.length === 0 ? el("p", { class: "hint" }, q ? "Không có mục nào khớp." : "Sổ đang trống.") : null,
      v.entries.map((e) => el("details", { class: "nb-entry" + (e.worked ? " worked" : ""), open: opened.has(e.form.id),
        onToggle: (ev) => { if (ev.target.open) opened.add(e.form.id); else opened.delete(e.form.id); } },
        el("summary", {}, el("strong", {}, e.form.title), " ",
          el("span", { class: "nb-tag" }, ORIGIN[e.origin] || e.origin),
          el("span", { class: "nb-tag status-" + e.form.status + (e.worked ? " worked" : "") }, e.statusLabel),
          el("span", { class: "hint" }, " " + e.form.source + (e.form.codes.length ? " / " + e.form.codes.join(", ") : ""))),
        el("p", { class: "hint" }, "Mã mục: " + e.form.id + (e.updated ? ". Cập nhật: " + e.updated : "") + "."),
        text("Áp dụng cho", e.form.appliesTo),
        text("Triệu chứng", e.form.symptoms),
        lines("Nguyên nhân", e.form.causes),
        lines("Cách kiểm tra", e.form.checks),
        lines("Các bước sửa (bạn tự làm, app không chạy)", e.form.fixSteps),
        text("Rủi ro", e.form.risks),
        text("Hoàn tác", e.form.undo),
        lines("Từ khóa", e.form.keywords),
        lines("Link tham khảo", e.form.references),
        e.actions.length ? el("p", { class: "hint" }, "Mã hành động gợi ý (chưa có nút sửa): " + e.actions.join(", ")) : null,
        el("div", { class: "row" },
          el("button", { type: "button", class: "small", onClick: () => editItem(e) }, "Sửa"),
          el("button", { type: "button", class: "small", onClick: () => removeItem(e) }, e.origin === "base" ? "Ẩn" : "Xóa"),
          e.worked ? null : el("button", { type: "button", class: "small", onClick: () => markWorked(e) },
            "Đánh dấu \"Đã hiệu quả trên máy này\""))))));
    busy(false);
  }

  async function load() {
    try {
      show(await invoke("so_tay_danh_sach", { tim: search.value }));
    } catch (e) {
      say("bad", errorText(e));
    }
  }

  async function change(fn) {
    busy(true);
    fill(msg);
    try {
      const r = await fn();
      if (r) {
        show(r.view);
        say(r.ok ? "ok" : "bad", r.message);
        if (search.value.trim()) await load();
      }
    } catch (e) {
      say("bad", errorText(e));
    } finally {
      busy(false);
    }
  }

  async function editItem(e) {
    const r = await editEntry(e.form, false, "Sửa mục: " + e.form.title);
    if (r) await change(async () => r);
  }

  async function removeItem(e) {
    const base = e.origin === "base";
    const body = [el("p", {}, (base ? "Ẩn" : "Xóa") + " mục \"" + e.form.title + "\"?")];
    if (base) body.push(el("p", { class: "hint" }, "Mục của sổ gốc chỉ bị ẩn, bấm \"Hiện lại mục gốc đã ẩn\" để lấy lại."));
    if (e.origin === "override") body.push(el("p", { class: "hint" }, "Bản bạn sửa bị xóa, app dùng lại bản gốc."));
    if (await showModal("Xác nhận", body, base ? "Ẩn" : "Xóa")) await change(() => invoke("so_tay_xoa", { ma: e.form.id }));
  }

  async function markWorked(e) {
    const box = (id, label) => el("div", { class: "row" },
      el("input", { type: "checkbox", id }), el("label", { for: id }, label));
    const ok = await showModal("Đã hiệu quả trên máy này", [
      el("p", {}, "Chỉ đánh dấu khi bạn chắc chắn. Phải tick đủ 3 ô:"),
      box("nb-w1", "Tôi đã sửa theo mục \"" + e.form.title + "\"."),
      box("nb-w2", "Tôi đã quét lại bằng Bác sĩ máy tính và lỗi không còn."),
      box("nb-w3", "Tôi xác nhận ghi trạng thái này."),
      e.form.references.length ? null : el("div", { class: "note warn" }, "Mục chưa có link tham khảo nên chưa ghi được trạng thái này. Hãy Sửa và thêm link trước."),
    ].filter(Boolean), "Ghi");
    if (!ok) return;
    const v = (id) => document.getElementById(id).checked;
    const args = { ma: e.form.id, daSua: v("nb-w1"), quetLaiSach: v("nb-w2"), xacNhan: v("nb-w3") };
    await change(() => invoke("so_tay_da_hieu_qua", args));
  }

  addBtn.addEventListener("click", async () => {
    const r = await editEntry({ status: "draft" }, true, "Thêm mục sổ tay");
    if (r) await change(async () => r);
  });
  importBtn.addEventListener("click", async () => {
    const ok = await showModal("Nhập sổ tay", [
      el("p", {}, "Chọn file sổ tay (.json, tối đa 1.000.000 byte, 500 mục)."),
      el("p", { class: "hint" }, "Mục nhập vào đều thành \"Nháp\" và bị bỏ mã hành động. Mục trùng mã với mục đang có thì bỏ qua."),
    ], "Chọn file...");
    if (ok) await change(() => invoke("so_tay_nhap"));
  });
  exportBtn.addEventListener("click", async () => {
    busy(true);
    fill(msg);
    try {
      const t = await invoke("so_tay_xuat");
      if (t) say("ok", t);
    } catch (e) {
      say("bad", errorText(e));
    } finally {
      busy(false);
    }
  });
  restoreBtn.addEventListener("click", () => change(() => invoke("so_tay_hien_lai")));
  let timer = null;
  search.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(load, 250);
  });

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Sổ tay lỗi"),
      el("p", {}, "Danh sách lỗi đã biết và cách xử lý. Bác sĩ máy tính dùng sổ này khi nhờ AI giải thích. " +
        "Sổ chỉ là chữ để đọc: app không chạy lệnh nào trong sổ, các bước sửa bạn tự làm."),
      el("p", { class: "hint" }, "Sổ gốc đi kèm app không bị sửa: sửa một mục gốc sẽ tạo bản của bạn, xóa mục gốc chỉ ẩn nó. " +
        "Mỗi lần ghi, app giữ 3 bản sao lưu (.bak)."),
      el("div", { class: "row" }, el("label", { for: "nb-search" }, "Tìm:"), search),
      el("div", { class: "row" }, addBtn, importBtn, exportBtn, restoreBtn)),
    notes, msg, listBox);

  busy(true);
  load();
}

// ---------- Trang PDF: Đọc chữ + Word <-> PDF ----------

function renderPdf(container) {
  const statusBox = el("div", {});
  const jobs = el("div", {});
  let status = null;
  /** Các thẻ đăng ký để vẽ lại khi trạng thái đổi. */
  const onStatus = [];

  function setupButton(text, cmd) {
    const b = el("button", { type: "button" }, text);
    b.addEventListener("click", async () => {
      const done = await previewAndRun(cmd, {}, jobs, (x) => { b.disabled = x; });
      if (done && done.outcome === "succeeded") refreshStatus();
    });
    return b;
  }

  async function refreshStatus() {
    try {
      status = await invoke("trang_thai_doc_chu");
    } catch (e) {
      fill(statusBox, el("div", { class: "note bad" }, errorText(e)));
      return;
    }
    const s = status;
    const lines = [];
    lines.push(s.tesseract
      ? el("div", { class: "note ok" }, "Tesseract (đọc chữ từ ảnh): đã cài (" + s.tesseractPath + ").")
      : el("div", { class: "note warn" }, "Tesseract (đọc chữ từ ảnh): CHƯA cài. Trang PDF có sẵn chữ vẫn đọc được. ",
        setupButton("Cài Tesseract", "xem_truoc_cai_tesseract")));
    if (s.tesseract) {
      const missing = [s.vie ? null : "tiếng Việt", s.eng ? null : "tiếng Anh"].filter(Boolean);
      lines.push(missing.length === 0
        ? el("div", { class: "note ok" }, "Dữ liệu tiếng Việt + tiếng Anh: đã có.")
        : el("div", { class: "note warn" }, "Thiếu dữ liệu " + missing.join(", ") + ". ",
          setupButton("Tải dữ liệu Việt + Anh", "xem_truoc_tai_du_lieu_ocr")));
    }
    if (s.pdfium === "ready") {
      lines.push(el("div", { class: "note ok" }, "Thư viện đọc PDF: đã có."));
    } else {
      lines.push(el("div", { class: "note warn" },
        s.pdfium === "wrongHash"
          ? "Thư viện đọc PDF có trên máy nhưng SAI MÃ kiểm tra nên không dùng. Hãy tải lại. "
          : "Thư viện đọc PDF: CHƯA có. Cần để đọc chữ PDF và kiểm tra kết quả chuyển Word. ",
        setupButton("Tải thư viện đọc PDF", "xem_truoc_tai_pdfium")));
    }
    fill(statusBox, lines);
    onStatus.forEach((fn) => fn());
  }

  tabbed(container, [
    { name: "Đọc chữ (OCR)", render: (c) => renderOcr(c) },
    { name: "Word ↔ PDF", render: (c) => renderWord(c) },
    { name: "Tách / Ghép PDF", render: (c) => renderPdfTools(c) },
    { name: "Xem file", render: (c) => renderViewer(c) },
  ]);
  container.prepend(statusBox);
  container.append(jobs);

  function renderOcr(c) {
    const local = el("div", {});
    const pathText = el("span", { class: "mono" }, "Chưa chọn file.");
    const mode = el("select", { id: "ocr-mode" });
    const readBtn = el("button", { type: "button", class: "primary" }, "Đọc chữ");
    const resultBox = el("div", {});
    let path = null;
    let running = false;
    let readBusy = () => {};
    const busy = (b) => {
      running = b;
      pick.disabled = b;
      readBtn.disabled = b || !path;
      readBusy(b);
    };
    const pick = pickButton("Chọn file...", "chon_file_doc_chu", (p) => {
      path = p;
      pathText.textContent = p;
      fill(resultBox);
      fill(local);
      busy(running);
    });
    onStatus.push(() => {
      const keep = mode.value;
      fill(mode, status.modes.map((t, i) => el("option", { value: String(i) }, t)));
      if (keep) mode.value = keep;
    });

    function drawResult(d) {
      let token = d.token;
      const ticks = new Set();
      const pageText = el("textarea", { class: "report", rows: 8, readonly: true });
      const pageTitle = el("h3", {}, "Chữ của trang");
      const pageBox = el("div", { class: "card", hidden: true }, pageTitle, pageText);
      const all = el("textarea", { class: "report", rows: 14, readonly: true });
      all.value = d.text;
      const copyMsg = el("div", {});
      const copyBtn = el("button", { type: "button" }, "Sao chép");
      const saveBtn = el("button", { type: "button" }, "Lưu .txt");
      const docxBtn = el("button", { type: "button" }, "Lưu thành Word (.docx)");
      const pdfBtn = el("button", { type: "button" }, "Lưu thành PDF");
      const openBtn = el("button", { type: "button", hidden: true }, "Mở thư mục");
      const reMode = el("select", { id: "ocr-remode" }, status.modes.map((t, i) => el("option", { value: String(i) }, t)));
      reMode.value = mode.value;
      const reLayout = el("select", { id: "ocr-layout" }, status.layouts.map((t, i) => el("option", { value: String(i) }, t)));
      const reBtn = el("button", { type: "button" }, "OCR lại các trang đã tick");
      const tbody = el("tbody", {});
      let selectedRow = -1;
      readBusy = (b) => {
        saveBtn.disabled = docxBtn.disabled = pdfBtn.disabled = copyBtn.disabled = b;
        reBtn.disabled = b || ticks.size === 0 || !status.tesseract;
      };

      function rows(pages) {
        fill(tbody, pages.map((p, i) => {
          const box = el("input", { type: "checkbox", "aria-label": "Chọn trang " + p.number });
          box.checked = ticks.has(p.number);
          box.addEventListener("click", (e) => e.stopPropagation());
          box.addEventListener("change", () => {
            if (box.checked) ticks.add(p.number); else ticks.delete(p.number);
            readBusy(running);
          });
          const cls = [p.error ? "page-bad" : p.low ? "page-low" : null, i === selectedRow ? "selected" : null]
            .filter(Boolean).join(" ");
          return el("tr", {
            class: cls || null,
            onClick: () => {
              selectedRow = i;
              pageTitle.textContent = "Chữ của trang " + p.number;
              pageText.value = p.text;
              pageBox.hidden = false;
              rows(pages);
            },
          },
          el("td", {}, box),
          el("td", { class: "num" }, p.number),
          el("td", {}, p.method + (p.forced ? " (OCR lại)" : "")),
          el("td", {}, p.reason),
          el("td", { class: "num" }, p.layerChars),
          el("td", { class: "num" }, p.ocrWords),
          el("td", { class: "num" }, p.duplicates),
          el("td", { class: "num" }, p.confidence === null || p.confidence === undefined ? "" : p.confidence + "%"),
          el("td", {}, p.error || ""));
        }));
      }

      const summary = el("p", {}, d.summary);
      function update(nd) {
        d = nd;
        token = nd.token;
        summary.textContent = nd.summary;
        all.value = nd.text;
        if (selectedRow >= 0 && nd.pages[selectedRow]) pageText.value = nd.pages[selectedRow].text;
        rows(nd.pages);
      }
      rows(d.pages);

      copyBtn.addEventListener("click", () => copyText(all.value, all, copyMsg));
      async function saveAs(cmd, args) {
        openBtn.hidden = true;
        const done = await previewAndRun(cmd, { maQuet: token, ...args }, local, busy);
        if (done && done.outcome === "succeeded") openBtn.hidden = false;
      }
      saveBtn.addEventListener("click", () => saveAs("xem_truoc_luu_chu", {}));
      docxBtn.addEventListener("click", () => saveAs("xem_truoc_luu_chu_tai_lieu", { dinhDang: "docx" }));
      pdfBtn.addEventListener("click", () => saveAs("xem_truoc_luu_chu_tai_lieu", { dinhDang: "pdf" }));
      openBtn.addEventListener("click", () => {
        invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
      });
      reBtn.addEventListener("click", async () => {
        busy(true);
        fill(local);
        const done = await runRead("doc_lai_trang", { maQuet: token, cacTrang: [...ticks].sort((a, b) => a - b),
          kieu: Number(reMode.value), boCuc: Number(reLayout.value) }, local, "OCR lại");
        if (done && done.data) {
          fill(local);
          update(done.data);
        }
        busy(false);
      });
      readBusy(false);

      fill(resultBox,
        el("div", { class: "card" },
          el("h3", {}, "Kết quả: " + d.name),
          summary,
          el("div", { class: "note warn" }, status.reviewNote),
          el("div", { class: "scroll" }, el("table", { class: "programs ocr-pages" },
            el("thead", {}, el("tr", {},
              el("th", {}, ""), el("th", {}, "Trang"), el("th", {}, "Cách đọc"), el("th", {}, "Lý do"),
              el("th", {}, "Ký tự có sẵn"), el("th", {}, "Chữ OCR"), el("th", {}, "Chữ trùng đã bỏ"),
              el("th", {}, "Độ tin cậy"), el("th", {}, "Lỗi"))),
            tbody)),
          el("p", { class: "hint" }, "Bấm một hàng để xem chữ của riêng trang đó. Màu vàng: OCR đọc kém, nên xem lại. Màu đỏ: trang lỗi."),
          el("div", { class: "row" },
            el("label", { for: "ocr-remode" }, "Kiểu đọc:"), reMode,
            el("label", { for: "ocr-layout" }, "Bố cục:"), reLayout, reBtn),
          status.tesseract ? null : el("p", { class: "hint" }, "OCR lại cần cài Tesseract.")),
        pageBox,
        el("div", { class: "card" },
          el("h3", {}, "Toàn bộ chữ"),
          all,
          el("div", { class: "row" }, copyBtn, saveBtn, docxBtn, pdfBtn, openBtn),
          el("p", { class: "hint" }, "Lưu luôn tạo file MỚI cạnh file gốc (tên-chu.txt / .docx / .pdf), không ghi đè file nào. " +
            "Word và PDF chỉ có chữ đã đọc (không giữ ảnh, bố cục gốc) và cần Microsoft Word trên máy."),
          copyMsg));
    }

    readBtn.addEventListener("click", async () => {
      busy(true);
      readBusy = () => {};
      fill(resultBox);
      fill(local);
      const done = await runRead("doc_chu", { duongDan: path, kieu: Number(mode.value) }, local, "Đọc chữ");
      if (done && done.data) {
        fill(local);
        drawResult(done.data);
      }
      busy(false);
    });
    busy(false);

    c.append(el("div", { class: "card" },
      el("h3", {}, "Đọc chữ từ ảnh hoặc PDF"),
      el("p", {}, "Chọn ảnh (png, jpg, bmp, tif) hoặc file PDF (tối đa 100 trang). Trang PDF có sẵn chữ thì lấy chữ có sẵn, " +
        "trang scan thì đọc bằng OCR. Việc này chỉ đọc, không sửa file gốc."),
      el("div", { class: "row" }, pick, pathText),
      el("div", { class: "row" }, el("label", { for: "ocr-mode" }, "Kiểu đọc:"), mode, readBtn)),
    local, resultBox);
  }

  function renderWord(c) {
    const local = el("div", {});
    const pathText = el("span", { class: "mono" }, "Chưa chọn file.");
    const outText = el("span", { class: "mono" }, "Cạnh file gốc.");
    const precheckBox = el("div", {});
    const resultBox = el("div", {});
    const toPdf = el("button", { type: "button" }, "Word sang PDF...");
    const toWord = el("button", { type: "button" }, "PDF sang Word...");
    const outBtn = el("button", { type: "button" }, "Chọn thư mục lưu...");
    const sameBtn = el("button", { type: "button" }, "Lưu cạnh file gốc");
    const convertBtn = el("button", { type: "button", class: "primary" }, "Chuyển");
    let path = null;
    let dir = null;
    let outDir = "";
    let running = false;
    let blocked = false;
    const busy = (b) => {
      running = b;
      toPdf.disabled = toWord.disabled = outBtn.disabled = sameBtn.disabled = b;
      convertBtn.disabled = b || !path || blocked;
    };

    async function choose(direction) {
      let p;
      try {
        p = await invoke("chon_file_word", { huong: direction });
      } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      if (!p) return;
      path = p;
      dir = direction;
      blocked = false;
      pathText.textContent = (direction === "wordToPdf" ? "Word sang PDF: " : "PDF sang Word: ") + p;
      convertBtn.textContent = "Chuyển";
      fill(precheckBox);
      fill(resultBox);
      fill(local);
      if (direction === "pdfToWord") {
        busy(true);
        const done = await runRead("xem_truoc_pdf", { duongDan: p }, local, "Xem trước file PDF");
        if (done && done.data) {
          fill(local);
          const d = done.data;
          const warn = d.warnings.length > 0 || d.general.length > 0;
          if (warn) convertBtn.textContent = "Vẫn chuyển";
          fill(precheckBox, el("div", { class: "card" },
            el("h3", {}, "Xem trước"),
            el("div", { class: "note " + (!d.available || warn ? "warn" : "ok") }, d.summary),
            d.general.map((g) => el("p", {}, g)),
            d.warnings.length ? el("ul", {}, d.warnings.map((w) => el("li", {}, "Trang " + w.page + ": " + w.text))) : null,
            d.hasScanned ? el("p", { class: "hint" },
              "Trang scan chỉ chuyển thành ảnh trong Word. Muốn lấy chữ, hãy dùng thẻ Đọc chữ (OCR).") : null,
            warn ? el("p", { class: "hint" }, "Vẫn muốn chuyển thì bấm \"Vẫn chuyển\"; không thì chọn file khác.") : null));
        } else if (done) {
          // File có mật khẩu / hỏng: không cho chuyển.
          blocked = true;
        }
        busy(false);
      } else {
        busy(false);
      }
    }

    toPdf.addEventListener("click", () => choose("wordToPdf"));
    toWord.addEventListener("click", () => choose("pdfToWord"));
    outBtn.addEventListener("click", async () => {
      try {
        const d = await invoke("chon_thu_muc");
        if (d) { outDir = d; outText.textContent = d; }
      } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
      }
    });
    sameBtn.addEventListener("click", () => { outDir = ""; outText.textContent = "Cạnh file gốc."; });

    convertBtn.addEventListener("click", async () => {
      fill(resultBox);
      const done = await previewAndRun("xem_truoc_chuyen_word", { huong: dir, duongDan: path, thuMuc: outDir }, local, busy);
      if (!done || done.outcome !== "succeeded") return;
      let r = null;
      try { r = await invoke("ket_qua_chuyen_word"); } catch (e) { /* đã có câu báo trong khung việc */ }
      if (!r) return;
      fill(local);
      const openFile = el("button", { type: "button" }, "Mở file");
      const openDir = el("button", { type: "button" }, "Mở thư mục");
      openFile.addEventListener("click", () => invoke("mo_file_ket_qua").catch((e) => showMessage("Không mở được", errorText(e))));
      openDir.addEventListener("click", () => invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e))));
      fill(resultBox, el("div", { class: "card" },
        el("h3", {}, "Kết quả: " + r.fileName),
        el("div", { class: "note " + (r.suspect ? "warn" : "ok") },
          r.lines.map((l) => el("div", { class: l.bold ? "strong" : null }, l.text))),
        el("div", { class: "row" }, openFile, openDir)));
    });
    busy(false);

    c.append(el("div", { class: "card" },
      el("h3", {}, "Chuyển Word ↔ PDF"),
      el("div", { class: "note warn" }, "Cần cài Microsoft Word trên máy. Tool PC mở Word chạy ẩn để chuyển."),
      el("p", {}, "Luôn tạo file MỚI, không sửa file gốc. Mỗi lần một file."),
      el("div", { class: "row" }, toPdf, toWord),
      el("div", { class: "row" }, pathText),
      el("div", { class: "row" }, el("span", {}, "Lưu vào:"), outText, outBtn, sameBtn),
      el("p", { class: "hint" }, "Không lưu được vào thư mục Windows, Program Files hay đường dẫn mạng."),
      el("div", { class: "row" }, convertBtn),
      confirmHint()), precheckBox, local, resultBox);
  }

  function renderPdfTools(c) {
    const local = el("div", {});
    const baseName = (p) => p.split(/[\\/]/).pop();
    const MAX_FILES = 200;
    let running = false;
    const buttons = [];
    const busy = (b) => {
      running = b;
      buttons.forEach((x) => { x.disabled = b; });
      drawList();
      drawOne();
    };
    const btn = (text, cls) => {
      const b = el("button", { type: "button", class: cls || null }, text);
      buttons.push(b);
      return b;
    };
    const openDir = el("button", { type: "button", hidden: true }, "Mở thư mục kết quả");
    openDir.addEventListener("click", () => {
      invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
    });

    /** Đọc số trang các file (việc chỉ đọc). Trả về danh sách {path, name, pages, error}. */
    async function countPages(paths) {
      fill(local);
      const done = await runRead("dem_trang_pdf", { cacDuongDan: paths }, local, "Đọc số trang");
      if (done && done.data) {
        fill(local);
        return done.data;
      }
      return null;
    }

    async function run(viec) {
      openDir.hidden = true;
      const done = await previewAndRun("xem_truoc_tach_ghep", { viec }, local, busy);
      if (done && done.outcome === "succeeded") openDir.hidden = false;
    }

    function outPicker() {
      const state = { dir: "" };
      const text = el("span", { class: "mono" }, "Cạnh file gốc.");
      const choose = btn("Chọn thư mục lưu...");
      const same = btn("Lưu cạnh file gốc");
      choose.addEventListener("click", async () => {
        try {
          const d = await invoke("chon_thu_muc");
          if (d) { state.dir = d; text.textContent = d; }
        } catch (e) {
          await showMessage("Không mở được hộp chọn", errorText(e));
        }
      });
      same.addEventListener("click", () => { state.dir = ""; text.textContent = "Cạnh file gốc."; });
      state.row = el("div", { class: "row" }, el("span", {}, "Lưu vào:"), text, choose, same);
      return state;
    }

    // ----- Một file: tách / lấy trang / xoay
    let one = null; // {path, name, pages}
    const oneText = el("span", { class: "mono" }, "Chưa chọn file.");
    const pickOne = btn("Chọn file PDF...");
    const pagesBox = el("input", { type: "text", id: "pdft-trang", placeholder: "ví dụ: 1-3, 5, 8-" });
    const angle = el("select", { id: "pdft-goc" },
      el("option", { value: "90" }, "90° (theo chiều kim đồng hồ)"),
      el("option", { value: "180" }, "180°"),
      el("option", { value: "270" }, "270° (ngược chiều kim đồng hồ)"));
    const splitBtn = btn("Mỗi trang một file", "primary");
    const extractBtn = btn("Lấy các trang thành 1 file");
    const rotateBtn = btn("Xoay trang");
    const oneOut = outPicker();
    function drawOne() {
      const none = !one || one.pages === null;
      splitBtn.disabled = extractBtn.disabled = rotateBtn.disabled = running || none;
    }
    pickOne.addEventListener("click", async () => {
      let p;
      try { p = await invoke("chon_file_pdf"); } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      if (!p) return;
      one = null;
      oneText.textContent = p;
      openDir.hidden = true;
      busy(true);
      const info = await countPages([p]);
      busy(false);
      if (!info) return;
      const f = info[0];
      one = f;
      oneText.textContent = f.error ? p + " (không đọc được: " + f.error + ")" : p + " (" + f.pages + " trang)";
      drawOne();
    });
    const oneForm = (kieu) => ({ kieu, duongDan: one.path, trang: pagesBox.value, goc: Number(angle.value), thuMuc: oneOut.dir });
    splitBtn.addEventListener("click", () => run(oneForm("tach")));
    extractBtn.addEventListener("click", () => run(oneForm("lay")));
    rotateBtn.addEventListener("click", () => run(oneForm("xoay")));

    // ----- Ghép nhiều file
    let files = []; // {path, name, pages, error, trang}
    const tbody = el("tbody", {});
    const addBtn = btn("Thêm file PDF...");
    const clearBtn = btn("Xóa danh sách");
    const nameBox = el("input", { type: "text", id: "pdft-ten", placeholder: "PDF-ghep" });
    const mergeBtn = btn("Ghép", "primary");
    const mergeOut = outPicker();
    const totalText = el("p", { class: "hint" });
    function drawList() {
      fill(tbody, files.map((f, i) => {
        const box = el("input", { type: "text", "aria-label": "Trang của " + f.name, placeholder: "tất cả" });
        box.value = f.trang;
        box.disabled = running;
        box.addEventListener("input", () => { f.trang = box.value; });
        const move = (d) => {
          const j = i + d;
          if (j < 0 || j >= files.length) return;
          [files[i], files[j]] = [files[j], files[i]];
          drawList();
        };
        const up = el("button", { type: "button", title: "Lên", disabled: running || i === 0, onClick: () => move(-1) }, "↑");
        const down = el("button", { type: "button", title: "Xuống", disabled: running || i === files.length - 1, onClick: () => move(1) }, "↓");
        const del = el("button", { type: "button", title: "Bỏ khỏi danh sách", disabled: running,
          onClick: () => { files.splice(i, 1); drawList(); } }, "✕");
        return el("tr", { class: f.error ? "page-bad" : null, title: f.path },
          el("td", { class: "num" }, i + 1),
          el("td", {}, f.name),
          el("td", { class: "num" }, f.pages === null ? "" : f.pages),
          el("td", {}, f.error ? f.error : box),
          el("td", {}, up, down, del));
      }));
      const bad = files.some((f) => f.error);
      const pages = files.reduce((n, f) => n + (f.pages || 0), 0);
      totalText.textContent = files.length === 0 ? "Chưa có file nào."
        : files.length + " file, " + pages + " trang (nếu lấy tất cả)." + (bad ? " Có file không đọc được: hãy bỏ khỏi danh sách." : "");
      mergeBtn.disabled = running || files.length < 2 || bad;
      clearBtn.disabled = running || files.length === 0;
    }
    addBtn.addEventListener("click", async () => {
      let picked;
      try { picked = await invoke("chon_nhieu_pdf"); } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      if (!picked || picked.length === 0) return;
      const room = MAX_FILES - files.length;
      if (picked.length > room) {
        await showMessage("Quá nhiều file", "Mỗi lần ghép tối đa " + MAX_FILES + " file. Chỉ thêm " + Math.max(room, 0) + " file đầu.");
        picked = picked.slice(0, Math.max(room, 0));
      }
      if (picked.length === 0) return;
      openDir.hidden = true;
      busy(true);
      const info = await countPages(picked);
      busy(false);
      if (!info) return;
      files = files.concat(info.map((f) => ({ ...f, trang: "" })));
      drawList();
    });
    clearBtn.addEventListener("click", () => { files = []; drawList(); });
    mergeBtn.addEventListener("click", () => run({
      kieu: "ghep",
      cacFile: files.map((f) => ({ duongDan: f.path, trang: f.trang })),
      thuMuc: mergeOut.dir,
      ten: nameBox.value,
    }));

    busy(false);
    c.append(
      el("div", { class: "card" },
        el("h3", {}, "Tách, lấy trang, xoay một file PDF"),
        el("p", {}, "Luôn tạo file MỚI, không sửa file gốc. File có mật khẩu không mở được."),
        el("div", { class: "row" }, pickOne, oneText),
        el("div", { class: "row" }, el("label", { for: "pdft-trang" }, "Trang (lấy / xoay):"), pagesBox),
        el("p", { class: "hint" }, "Gõ số trang, cách nhau bằng dấu phẩy: 1-3, 5, 8- (8- là từ trang 8 tới cuối). Để trống = tất cả."),
        el("div", { class: "row" }, splitBtn, extractBtn),
        el("div", { class: "row" }, el("label", { for: "pdft-goc" }, "Góc xoay:"), angle, rotateBtn),
        oneOut.row,
        el("p", { class: "hint" }, "Mỗi trang một file: tạo thư mục mới tên-tach chứa tên-trang-001.pdf, tên-trang-002.pdf... (tối đa 500 trang). " +
          "Lấy trang: tên-trang-chon.pdf. Xoay: tên-xoay.pdf (đủ mọi trang, chỉ trang chọn bị xoay).")),
      el("div", { class: "card" },
        el("h3", {}, "Ghép nhiều file PDF thành 1 file"),
        el("p", {}, "Thêm file theo thứ tự muốn ghép, dùng ↑ ↓ để đổi thứ tự. Ô Trang để trống = lấy cả file, hoặc gõ 2-4 để chỉ lấy vài trang. " +
          "Một file có thể thêm nhiều lần để lấy các đoạn khác nhau."),
        el("div", { class: "row" }, addBtn, clearBtn),
        el("div", { class: "scroll" }, el("table", { class: "programs" },
          el("thead", {}, el("tr", {}, el("th", {}, "#"), el("th", {}, "File"), el("th", {}, "Số trang"),
            el("th", {}, "Trang lấy"), el("th", {}, ""))),
          tbody)),
        totalText,
        el("div", { class: "row" }, el("label", { for: "pdft-ten" }, "Tên file mới:"), nameBox, el("span", {}, ".pdf")),
        mergeOut.row,
        el("div", { class: "row" }, mergeBtn),
        el("p", { class: "hint" }, "File ghép không giữ mục lục (bookmark) của file gốc; chữ ký số (nếu có) không còn hiệu lực. " +
          "Không lưu được vào thư mục Windows, Program Files hay đường dẫn mạng."),
        confirmHint()),
      local,
      el("div", { class: "row" }, openDir));
  }

  function renderViewer(c) {
    const local = el("div", {});
    let doc = null; // {id, name, pages, ratios}
    let page = 1;
    let zoom = 0; // 0 = vừa bề rộng khung; còn lại là tỉ lệ (1 = 100%).
    let drawSeq = 0;
    const cache = new Map(); // "trang@rộng" -> data URL, giữ vài trang gần nhất
    const CACHE_MAX = 6;

    const openBtn = el("button", { type: "button", class: "primary" }, "Mở file...");
    const nameText = el("span", { class: "mono" }, "Chưa mở file nào.");
    const prevBtn = el("button", { type: "button", title: "Trang trước (←)" }, "◀ Trước");
    const nextBtn = el("button", { type: "button", title: "Trang sau (→)" }, "Sau ▶");
    const pageBox = el("input", { type: "number", min: "1", class: "viewer-page-input", "aria-label": "Số trang" });
    const pageTotal = el("span", {}, "/ 0");
    const outBtn = el("button", { type: "button", title: "Thu nhỏ" }, "−");
    const inBtn = el("button", { type: "button", title: "Phóng to" }, "+");
    const fitBtn = el("button", { type: "button" }, "Vừa khung");
    const zoomText = el("span", {}, "Vừa khung");
    const extBtn = el("button", { type: "button" }, "Mở bằng ứng dụng khác");
    const saveOneBtn = el("button", { type: "button" }, "Lưu trang này thành ảnh");
    const saveAllBtn = el("button", { type: "button" }, "Lưu mọi trang thành ảnh");
    const openDir = el("button", { type: "button", hidden: true }, "Mở thư mục ảnh");
    const thumbs = el("div", { class: "viewer-thumbs", "aria-label": "Các trang" });
    const mainImg = el("img", { alt: "" });
    const mainMsg = el("div", { class: "hint" }, "Bấm \"Mở file...\" để chọn file PDF, Word, Excel hoặc PowerPoint.");
    const main = el("div", { class: "viewer-main" }, mainMsg, mainImg);
    const box = el("div", { class: "viewer", tabindex: "0" }, thumbs, main);
    mainImg.hidden = true;
    let busyFlag = false;

    function buttons() {
      const none = !doc;
      openBtn.disabled = busyFlag;
      prevBtn.disabled = none || page <= 1;
      nextBtn.disabled = none || page >= doc.pages;
      pageBox.disabled = outBtn.disabled = inBtn.disabled = fitBtn.disabled = none;
      extBtn.disabled = saveOneBtn.disabled = saveAllBtn.disabled = none || busyFlag;
    }
    const busy = (b) => { busyFlag = b; buttons(); };

    /** Bề rộng ảnh cần dựng (điểm ảnh thật của màn hình). */
    function targetWidth() {
      const avail = Math.max(main.clientWidth - 28, 200);
      const css = zoom === 0 ? avail : Math.round(800 * zoom);
      return { css, px: Math.min(4000, Math.round(css * (window.devicePixelRatio || 1))) };
    }

    async function pageImage(p, px) {
      const key = p + "@" + px;
      if (cache.has(key)) return cache.get(key);
      const url = await invoke("xem_trang", { ma: doc.id, trang: p, rong: px });
      cache.set(key, url);
      while (cache.size > CACHE_MAX) cache.delete(cache.keys().next().value);
      return url;
    }

    async function draw() {
      if (!doc) return;
      const seq = ++drawSeq;
      pageBox.value = String(page);
      buttons();
      thumbs.querySelectorAll(".viewer-thumb").forEach((t, i) => t.classList.toggle("active", i + 1 === page));
      const active = thumbs.children[page - 1];
      if (active) active.scrollIntoView({ block: "nearest" });
      zoomText.textContent = zoom === 0 ? "Vừa khung" : Math.round(zoom * 100) + "%";
      const { css, px } = targetWidth();
      try {
        const url = await pageImage(page, px);
        if (seq !== drawSeq) return;
        mainImg.src = url;
        mainImg.style.width = css + "px";
        mainImg.hidden = false;
        mainMsg.textContent = "";
        main.scrollTop = 0;
        // Dựng sẵn trang sau cho lật nhanh.
        if (page < doc.pages) pageImage(page + 1, px).catch(() => {});
      } catch (e) {
        if (seq !== drawSeq) return;
        mainImg.hidden = true;
        mainMsg.textContent = errorText(e);
      }
    }

    function go(p) {
      if (!doc) return;
      const n = Math.min(Math.max(1, Math.round(p) || 1), doc.pages);
      if (n !== page) { page = n; draw(); } else { pageBox.value = String(page); }
    }

    // Ảnh nhỏ: chỉ dựng khi cuộn tới, lần lượt từng ảnh.
    let observer = null;
    const thumbQueue = [];
    let thumbRunning = false;
    async function runThumbs() {
      if (thumbRunning) return;
      thumbRunning = true;
      while (thumbQueue.length) {
        const { id, p, holder } = thumbQueue.shift();
        if (!doc || doc.id !== id) continue;
        try {
          const url = await invoke("xem_trang", { ma: id, trang: p, rong: Math.round(130 * (window.devicePixelRatio || 1)) });
          if (doc && doc.id === id) holder.replaceChildren(el("img", { src: url, alt: "Trang " + p }));
        } catch (e) { /* để ô xám */ }
      }
      thumbRunning = false;
    }
    function buildThumbs() {
      if (observer) observer.disconnect();
      thumbQueue.length = 0;
      const id = doc.id;
      observer = new IntersectionObserver((entries) => {
        for (const en of entries) {
          if (!en.isIntersecting) continue;
          observer.unobserve(en.target);
          const p = Number(en.target.dataset.page);
          thumbQueue.push({ id, p, holder: en.target.querySelector(".holder") });
        }
        runThumbs();
      }, { root: thumbs, rootMargin: "200px" });
      fill(thumbs, doc.ratios.map((r, i) => {
        const holder = el("div", { class: "holder" }, el("div", { class: "ph", style: "aspect-ratio: 1 / " + (r || 1.414) }));
        const t = el("button", { type: "button", class: "viewer-thumb", "data-page": String(i + 1),
          onClick: () => go(i + 1) }, holder, "Trang " + (i + 1));
        observer.observe(t);
        return t;
      }));
    }

    openBtn.addEventListener("click", async () => {
      let p;
      try { p = await invoke("chon_file_xem"); } catch (e) {
        await showMessage("Không mở được hộp chọn", errorText(e));
        return;
      }
      if (!p) return;
      busy(true);
      fill(local);
      openDir.hidden = true;
      const done = await runRead("mo_file_xem", { duongDan: p }, local, "Mở file");
      busy(false);
      if (!done || !done.data) {
        // Không xem được trong app (ví dụ máy chưa có Office): cho mở bằng chương trình khác.
        const other = el("button", { type: "button" }, "Mở bằng ứng dụng khác");
        other.addEventListener("click", () => {
          invoke("mo_file_bang_app", { duongDan: p }).catch((e) => showMessage("Không mở được", errorText(e)));
        });
        local.append(el("div", { class: "row" }, other));
        return;
      }
      fill(local);
      doc = done.data;
      cache.clear();
      page = 1;
      zoom = 0;
      nameText.textContent = doc.name + " (" + doc.pages + " trang" +
        (doc.office ? ", " + doc.office + " đã chuyển sang PDF tạm để xem" : "") + ")";
      pageTotal.textContent = "/ " + doc.pages;
      pageBox.max = String(doc.pages);
      buildThumbs();
      draw();
      box.focus();
    });
    prevBtn.addEventListener("click", () => go(page - 1));
    nextBtn.addEventListener("click", () => go(page + 1));
    pageBox.addEventListener("change", () => go(Number(pageBox.value)));
    const zooms = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];
    function currentZoom() {
      return zoom === 0 ? targetWidth().css / 800 : zoom;
    }
    inBtn.addEventListener("click", () => {
      const z = currentZoom();
      zoom = zooms.find((x) => x > z + 0.01) || zooms[zooms.length - 1];
      draw();
    });
    outBtn.addEventListener("click", () => {
      const z = currentZoom();
      zoom = [...zooms].reverse().find((x) => x < z - 0.01) || zooms[0];
      draw();
    });
    fitBtn.addEventListener("click", () => { zoom = 0; draw(); });
    box.addEventListener("keydown", (e) => {
      if (!doc || e.target === pageBox) return;
      const k = e.key;
      if (k === "ArrowRight" || k === "PageDown") { go(page + 1); e.preventDefault(); }
      else if (k === "ArrowLeft" || k === "PageUp") { go(page - 1); e.preventDefault(); }
      else if (k === "Home") { go(1); e.preventDefault(); }
      else if (k === "End") { go(doc.pages); e.preventDefault(); }
    });
    let resizeTimer = null;
    new ResizeObserver(() => {
      if (!doc || zoom !== 0) return;
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(draw, 250);
    }).observe(main);
    extBtn.addEventListener("click", () => {
      invoke("mo_file_xem_bang_app", { ma: doc.id }).catch((e) => showMessage("Không mở được", errorText(e)));
    });
    async function saveImages(trang) {
      openDir.hidden = true;
      const done = await previewAndRun("xem_truoc_luu_anh", { ma: doc.id, trang }, local, busy);
      if (done && done.outcome === "succeeded") openDir.hidden = false;
    }
    saveOneBtn.addEventListener("click", () => saveImages(page));
    saveAllBtn.addEventListener("click", () => saveImages(null));
    openDir.addEventListener("click", () => {
      invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e)));
    });
    buttons();

    c.append(el("div", { class: "card" },
      el("h3", {}, "Xem file PDF, Word, Excel, PowerPoint"),
      el("p", {}, "PDF xem ngay. Word / Excel / PowerPoint cần Microsoft Office trên máy: Tool PC nhờ Office (chạy ẩn, tắt macro, " +
        "chỉ đọc) chuyển sang PDF tạm rồi hiện ở đây, mất vài giây tới vài chục giây. File gốc không bị sửa. " +
        "Máy không có Office thì dùng nút \"Mở bằng ứng dụng khác\"."),
      el("div", { class: "row" }, openBtn, nameText),
      el("div", { class: "row" }, prevBtn, pageBox, pageTotal, nextBtn,
        el("span", {}, "  Cỡ:"), outBtn, zoomText, inBtn, fitBtn),
      box,
      el("p", { class: "hint" }, "Phím ← → (hoặc PageUp / PageDown) để lật trang. Trang hiện dạng ảnh: chưa bôi đen, chép hay tìm chữ được; " +
        "cần chép chữ thì dùng thẻ Đọc chữ (OCR)."),
      el("div", { class: "row" }, extBtn, saveOneBtn, saveAllBtn, openDir),
      el("p", { class: "hint" }, "Lưu ảnh tạo file PNG MỚI cạnh file đang xem (một trang: tên-trang-N.png; mọi trang: thư mục tên-anh, tối đa 200 trang). " +
        "Ảnh không nén nên khá nặng.")),
    local);
  }

  refreshStatus();
}

async function toggleSafeMode(on) {
  if (!on) {
    const sure = await showModal("Tắt Chế độ an toàn?", [
      el("p", {}, "Khi tắt, các nút sửa / dọn / cài / gỡ sẽ được phép thay đổi máy (vẫn hỏi xác nhận từng lần)."),
    ], "Tắt Chế độ an toàn");
    if (!sure) return;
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

  loadSpecTicker();
  setupLowEnd();

  document.getElementById("home-button").addEventListener("click", () => showPage(null));
  document.getElementById("open-log-dir").addEventListener("click", () => {
    invoke("mo_thu_muc_nhat_ky").catch((e) => showMessage("Không mở được", errorText(e)));
  });

  showPage(null);
  checkUpdateQuietly();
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
