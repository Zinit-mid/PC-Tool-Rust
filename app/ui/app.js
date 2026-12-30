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

// Chỉ gói thông tin đã sẵn sàng. Để cảnh báo và nút khắc phục bên ngoài.
function readyDetails(label, lines) {
  if (!lines.length) return null;
  return el("details", { class: "ready-details" },
    el("summary", { title: "Mở hoặc thu gọn chi tiết" },
      el("span", { "aria-hidden": "true", class: "ready-check" }, "✓"), label),
    el("ul", {}, lines.map(line => el("li", {}, line))));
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
  early: new Map(),
  active: new Map(),
  recent: [],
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
  document.body.classList.toggle("lightweight", !!v.active);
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
async function runFix(preview, container, retryUninstall = false) {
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
  if (retryUninstall) {
    body.unshift(el("div", { class: "note warn" },
      "Windows không tạo được điểm khôi phục. Chưa có ứng dụng nào bị gỡ. " +
      "Nếu tiếp tục, bạn có thể phải cài lại ứng dụng và mất dữ liệu cục bộ. " +
      "Hãy sao lưu dữ liệu cần giữ. Lựa chọn này chỉ áp dụng cho lần gỡ bên dưới."));
  }
  const agreed = await showModal(preview.title, body, retryUninstall ? "Vẫn gỡ lần này" : "Đồng ý");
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
  if (retryUninstall) container.replaceChildren();
  return watchJob(jobId, container, preview.title);
}

/** Vẽ khung tiến độ của một việc chạy nền; trả về Promise của sự kiện "xong". */
// Một việc rất nhanh có thể hoàn tất trước khi invoke trả mã về giao diện.
function bindJob(id, fn) {
  app.jobListeners.set(id, fn);
  const ev = app.early.get(id);
  app.early.delete(id);
  if (ev) queueMicrotask(() => fn(ev));
}

function watchJob(jobId, container, title) {
  const entry = { id: jobId, title, start: Date.now(), text: "Đang bắt đầu…" };
  app.active.set(jobId, entry);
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
    bindJob(jobId, (ev) => {
      if (ev.loai === "tienDo") {
        entry.text = ev.text;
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
      app.active.delete(jobId);
      app.recent.unshift({ ...entry, end: Date.now(), outcome: ev.outcome, text: ev.message });
      app.recent.length = Math.min(app.recent.length, 100);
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
  { title: "Kiểm tra & sửa lỗi", items: ["status", "doctor", "notebook", "printer", "hardware", "disks", "devtest", "netspeed", "defender", "security"] },
  { title: "Dọn dẹp & ứng dụng", items: ["cleanup", "startup", "installer", "inventory", "uninstall"] },
  { title: "Tài liệu & video", items: ["video", "pdf", "filee", "scanner", "connect"] },
  { title: "Cá nhân & Đám mây (Có khóa)", items: ["github", "gdrive", "gmail"] },
  { title: "Khác", items: ["tasks", "settings"] },
];

const PAGES = {
  status: { name: "Tình trạng máy", desc: "Xem nhanh Defender, ổ đĩa, cập nhật... (chỉ đọc, mở khi cần).", render: (c) => c.append(renderOverview()) },
  doctor: { name: "Bác sĩ máy tính", desc: "Quét máy (chỉ đọc), AI giải thích lỗi, xuất báo cáo.", render: renderDoctor },
  notebook: { name: "Sổ tay lỗi", desc: "Lỗi đã biết và cách sửa (chữ để đọc), AI dùng khi giải thích.", render: renderNotebook },
  printer: { name: "Máy in", desc: "Quét lỗi máy in, gợi ý và hướng dẫn sửa, dọn lệnh in kẹt.", render: renderPrinter },
  disks: { name: "Quản lý ổ đĩa & phân vùng", desc: "Chia ổ C D E, thu nhỏ, mở rộng, tạo phân vùng, đổi ký tự, BitLocker.", render: renderDisks },
  hardware: { name: "Thông số phần cứng", desc: "CPU, RAM, ổ đĩa, GPU, pin, sức khỏe máy.", render: renderHardware },
  devtest: { name: "Test phím, chuột, loa", desc: "Bấm thử từng phím, nút chuột, con lăn; nghe loa trái / phải.", render: renderDeviceTest },
  startup: { name: "Khởi động cùng Windows", desc: "App tự chạy khi bật máy: tắt bớt cho máy lên nhanh (bật lại được).", render: renderStartup },
  security: { name: "Quét bảo mật & Chạy ngầm", desc: "Quét virus bằng Defender, tìm chương trình chạy ngầm đáng ngờ, tắt theo dõi / quảng cáo.", render: renderSecurity },
  netspeed: { name: "Tốc độ mạng", desc: "Đo tốc độ tải về, tải lên và ping (máy chủ Cloudflare).", render: renderNetSpeed },
  defender: { name: "Windows Defender", desc: "Xem trạng thái, tắt tạm 15/30/60 phút có hẹn giờ bật lại.", render: renderDefender },
  cleanup: { name: "Dọn dẹp", desc: "Dọn rác, thư mục thông minh, file cứng đầu.", render: renderCleanup },
  inventory: { name: "Sao lưu & cài lại ứng dụng", desc: "Chỉ lưu phần mềm cài thêm, bỏ ứng dụng hệ thống; cài lại bằng WinGet sau khi cài Windows.", render: renderInventory },
  installer: { name: "Cài nhanh ứng dụng", desc: "Cài app bằng winget, bộ chọn sẵn, lối tắt web.", render: renderInstaller },
  uninstall: { name: "Gỡ ứng dụng", desc: "Chương trình, ứng dụng Store, tàn dư (chỉ cách ly).", render: renderUninstall },
  video: { name: "Cắt / ghép video", desc: "Cắt, ghép, đổi định dạng video và trích xuất MP3.", render: renderVideo },
  pdf: { name: "PDF & tài liệu", desc: "Xem file, đọc chữ (OCR), chuyển Word ↔ PDF, tách trang, ghép file và xoay PDF.", render: renderPdf },
  filee: { name: "Đổi định dạng file (Filee)", desc: "Chuyển đổi 300+ định dạng (ảnh, tài liệu, âm thanh, video, nén...) offline qua Filee CLI.", render: renderFilee },
  scanner: { name: "Scan từ máy in / máy scan", desc: "Hỗ trợ đa hãng (HP, Canon, Epson, Brother, Ricoh, Xerox, Kyocera, Fujitsu...) qua USB/WIA và Wi-Fi eSCL; có bảng kiểm tra xem trước và scan lại từng trang.", render: renderScanner },
  connect: { name: "Kết nối điện thoại", desc: "Truyền PDF và ảnh 2 chiều với CAMSCAN Android trong mạng LAN / Wi-Fi qua mã QR.", render: renderConnect },
  github: { name: "Dọn dẹp kho GitHub", desc: "Quét Releases & Artifacts, giữ lại X bản mới nhất, xóa an toàn (cần mở khóa).", render: renderGitHub },
  gmail: { name: "Dọn dẹp Gmail", desc: "Quét và chuyển thư quảng cáo / rác vào Thùng rác Gmail, dọn Thùng rác (có khóa Vault).", render: renderGmail },
  gdrive: { name: "Google Drive (rclone)", desc: "Upload / tải về file lớn Google Drive qua rclone.exe (cần mở khóa).", render: renderGDrive },
  tasks: { name: "Tác vụ và khôi phục", desc: "Theo dõi tiến độ, dừng việc đang chạy, khôi phục file trùng và xuất báo cáo.", render: renderTasks },
  settings: { name: "Cài đặt", desc: "Chế độ an toàn, Defender, nhật ký, cập nhật.", render: renderSettings },
};

function showPage(id) {
  document.querySelector(".pw-studio")?.dispatchEvent(new Event("leave"));
  app.page = id;
  document.getElementById("page").scrollTop = 0;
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
  return pinUI.home();
}

function recoveryButton(jobs, busy) {
  return el("button", { type: "button", onClick: () =>
    previewAndRun("xem_truoc_khoi_phuc_trung", {}, jobs, busy) }, "Khôi phục lần chuyển gần nhất");
}

async function registryRows(box, jobs, busy, list, selected) {
  const restore = !list;
  box.replaceChildren();
  try {
    const rows = restore ? await invoke("ban_sao_cau_hinh") : await invoke("quet_cau_hinh", { maDs: list.token, dong: selected });
    box.append(el("p", { class: "hint" }, restore ?
      "Khôi phục chỉ khi khóa gốc đã mất. Không ghi đè cấu hình đang dùng." :
      "Các khóa có thể thuộc ứng dụng hoặc được dùng chung. Chỉ sao lưu cấu hình của tài khoản này, không xóa khóa."));
    if (!rows.length) box.append(el("p", {}, restore ? "Chưa có bản sao." : "Không thấy khóa cấu hình khớp theo tên hãng và sản phẩm."));
    for (const [hang, sanPham, flag] of rows) {
      const btn = el("button", { type: "button", disabled: flag !== restore, onClick: async () => {
        const done = await previewAndRun("xem_truoc_cau_hinh", { hang, sanPham, maDs: list?.token ?? null, dong: selected ?? null, khoiPhuc: restore }, jobs, busy);
        if (done?.outcome === "succeeded") btn.disabled = true;
      } }, restore ? (flag ? "Khôi phục" : "Khóa đang tồn tại") : (flag ? "Đã có bản sao" : "Sao lưu"));
      box.append(el("div", { class: "row" }, el("span", { class: "mono" }, "HKCU\\Software\\" + hang + "\\" + sanPham), btn));
    }
  } catch (e) { box.append(el("div", { class: "note warn" }, errorText(e))); }
}

function renderTasks(container) {
  const running = el("div", {});
  const history = el("div", {});
  const jobs = el("div", {});
  const health = el("div", { "aria-live": "polite" });
  let healthReport = "";
  const lock = (b) => { recovery.disabled = old.disabled = registry.disabled = b; };
  const recovery = recoveryButton(jobs, lock);
  const old = pickButton("Khôi phục từ thư mục cũ", "chon_thu_muc", (duongDan) =>
    previewAndRun("khoi_phuc_thu_muc", { duongDan }, jobs, lock));
  const keys = el("div", {});
  const registry = el("button", { type: "button", onClick: () => registryRows(keys, jobs, lock) }, "Xem bản sao Registry");
  const labels = { succeeded: "Hoàn tất", failed: "Lỗi", blocked: "Bị chặn", cancelled: "Đã dừng",
    unverified: "Chưa xác minh", stillPresent: "Vẫn còn", simulated: "Chạy thử" };
  const summary = (v) => new Date(v.start).toLocaleTimeString("vi-VN") + " · " + v.title;
  let prev = "";
  function refresh() {
    const key = [...app.active.keys()].join(",") + "/" + (app.recent[0]?.id || 0);
    if (prev !== key) {
      prev = key;
      running.replaceChildren();
      if (!app.active.size) running.append(el("p", { class: "hint" }, "Không có tác vụ đang chạy."));
      for (const v of app.active.values()) {
        const stop = el("button", { type: "button", onClick: async () => {
          stop.disabled = true;
          try { await invoke("dung_viec", { maViec: v.id }); stop.textContent = "Đang dừng…"; }
          catch (e) { stop.disabled = false; await showMessage("Không dừng được", errorText(e)); }
        } }, "Dừng");
        running.append(el("div", { class: "row" }, el("strong", {}, summary(v)),
          el("span", { id: "progress-" + v.id, class: "hint" }), stop));
      }
      history.replaceChildren();
      if (!app.recent.length) history.append(el("p", { class: "hint" }, "Chưa có kết quả trong phiên này."));
      for (const v of app.recent) history.append(el("details", {},
        el("summary", {}, summary(v) + " · " + (labels[v.outcome] || v.outcome) + " · " + Math.ceil((v.end-v.start)/1000) + " giây"),
        el("p", {}, v.text)));
    }
    for (const v of app.active.values()) {
      const line = running.querySelector("#progress-" + v.id);
      if (line) line.textContent = v.text;
    }
  }
  const check = el("button", { type: "button", onClick: async () => {
    check.disabled = true;
    try {
      const [pong, view, lines] = await Promise.all([invoke("ping"), invoke("lay_cai_dat"), invoke("lay_nhat_ky")]);
      if (pong !== "pong" || !view.version || !Array.isArray(lines)) throw new Error("Dữ liệu trả về không hợp lệ.");
      const [video,ocr] = await Promise.allSettled([invoke("trang_thai_video"),invoke("trang_thai_doc_chu")]);
      const deps = [["FFmpeg",video.value?.installed],["PDFium",ocr.value ? ocr.value.pdfium === "ready" : undefined],["Tesseract",ocr.value?.tesseract],["OCR Việt",ocr.value?.vie],["OCR Anh",ocr.value?.eng]];
      healthReport = "Tool PC " + view.version + " · Giao diện, kết nối Rust và nhật ký hoạt động. " +
        (view.readOnly ? "Cài đặt đang ở chế độ chỉ đọc." : "Đã đọc cài đặt.") + " " + deps.map(([name,ok]) => name + " " + (ok === undefined ? "chưa xác minh" : ok ? "sẵn sàng" : "chưa sẵn sàng")).join(" · ");
      const ready = deps.filter(([, ok]) => ok === true).map(([name]) => name);
      const issues = deps.filter(([, ok]) => !ok).map(([name, ok]) =>
        name + (ok === undefined ? " chưa xác minh" : " chưa sẵn sàng"));
      if (view.readOnly) issues.unshift("Cài đặt đang ở chế độ chỉ đọc");
      fill(health, readyDetails("Kiểm tra ứng dụng · " + ready.length + "/" + deps.length, [
        "Tool PC " + view.version + " · Giao diện, kết nối Rust và nhật ký hoạt động.",
        ...(view.readOnly ? [] : ["Đã đọc cài đặt."]),
        ...ready.map(name => name + " sẵn sàng"),
      ]), issues.length ? el("div", { class: "note warn" }, issues.join(" · ")) : null);
    } catch (e) {
      healthReport = errorText(e);
      fill(health, el("div", { class: "note bad" }, healthReport));
    }
    finally { check.disabled = false; }
  } }, "Kiểm tra ứng dụng");
  const save = el("button", { type: "button", onClick: () => {
    const rows = app.recent.map((v) => summary(v) + " · " + (labels[v.outcome] || v.outcome) + "\n" + v.text);
    const data = ["Tool PC " + app.settings.version, healthReport, ...rows].join("\n\n");
    const url = URL.createObjectURL(new Blob(["\uFEFF", data], { type: "text/plain;charset=utf-8" }));
    const a = el("a", { href: url, download: "Tool-PC-bao-cao.txt" });
    container.append(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  } }, "Xuất báo cáo phiên này");
  container.append(el("div", { class: "card" }, el("h3", {}, "Đang chạy"), running),
    el("div", { class: "card" }, el("h3", {}, "Khôi phục file trùng"),
      el("p", {}, "Trả lại các file đã chuyển vào thư mục riêng trong phiên này, theo từng lần từ mới đến cũ. Không ghi đè file hiện có."),
      el("div", { class: "row" }, recovery, old),
      el("p", { class: "hint" }, "Sau khi mở lại app, chọn thư mục _PCTool_Trung_ chứa khoi-phuc.tsv. Chỉ khôi phục định dạng dữ liệu được hỗ trợ, đúng SHA256 và còn thư mục gốc. File khác xem vi-tri-cu.csv."),
      registry, keys, jobs),
    el("div", { class: "card" }, el("h3", {}, "100 tác vụ gần nhất trong phiên"), history,
      el("div", { class: "row" }, check, save), health,
      el("p", { class: "hint" }, "Báo cáo lưu trên máy có thể chứa tên file và đường dẫn. Kiểm tra trước khi chia sẻ.")));
  refresh();
  const timer = setInterval(() => { if (container.isConnected) refresh(); else clearInterval(timer); }, 500);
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
    bindJob(jobId, (ev) => {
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
function tabbed(container, tabs, statusBox = null) {
  const body = el("div", {});
  const buttons = tabs.map((t, i) => el("button", {
    type: "button", class: "tab", role: "tab",
    onClick: () => select(i),
  }, t.name));
  // Vẽ mỗi thẻ một lần, đổi thẻ chỉ ẩn / hiện nên kết quả quét không mất.
  const panes = tabs.map(() => el("div", { role: "tabpanel" }));
  const drawn = new Set();
  function select(i) {
    const old = buttons.find(b => b.classList.contains("active"));
    buttons.forEach((b, j) => {
      b.classList.toggle("active", i === j);
      b.setAttribute("aria-selected", String(i === j));
      b.tabIndex = i === j ? 0 : -1;
    });
    pinUI.slide(old, buttons[i]);
    panes.forEach((p, j) => { p.hidden = i !== j; });
    if (!drawn.has(i)) { drawn.add(i); tabs[i].render(panes[i]); }
  }
  body.append(...panes);
  const bar = el("div", { class: "tabs", role: "tablist", onKeydown: e => pinUI.keys(e, buttons) }, buttons);
  container.append(statusBox ? el("div", { class: "tool-strip" }, bar, statusBox) : bar, body);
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
  const sizeBtn = el("button", { type: "button" }, "Phân tích dung lượng");
  const restoreBtn = recoveryButton(jobs, (b) => busy(b));
  const planBtn = el("button", { type: "button" }, "Xem gợi ý sắp xếp");
  const sortBtn = el("button", { type: "button" }, "Sắp xếp theo loại");
  let running = false;
  const busy = (b) => {
    running = b;
    pick.disabled = b;
    scanBtn.disabled = b || !path;
    const drive = !!path && /^[A-Za-z]:\\$/.test(path);
    sizeBtn.textContent = drive ? "Phân tích toàn ổ đĩa" : "Phân tích dung lượng";
    sizeBtn.disabled = b || !path;
    if (drive) scanBtn.disabled = true;
    restoreBtn.disabled = b;
    planBtn.disabled = b || !path || drive;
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
  sizeBtn.addEventListener("click", () => read("phan_tich_dung_luong", "Phân tích dung lượng", ([total, count, rows]) => {
    result.append(el("div", { class: "card" }, el("h3", {}, formatBytesVi(total) + " · " + count + " file đọc được"),
      el("p", { class: "hint" }, "Tối đa 30 mục lớn nhất trong thư mục. Bỏ qua liên kết và file không đọc được."),
      el("table", { class: "findings" }, el("tbody", {}, rows.map(([name, n]) =>
        el("tr", {}, el("td", {}, name), el("td", {}, formatBytesVi(n)), el("td", {}, total ? (100*n/total).toFixed(1) + "%" : "0%")))))));
  }));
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
      el("p", {}, "Chọn ổ đĩa để xem dung lượng hoặc chọn thư mục để tìm file trùng và gợi ý " +
        "sắp xếp theo loại. Mỗi nhóm giữ lại một bản (cũ nhất hoặc mới nhất, bạn chọn), các bản thừa thì:"),
      el("ul", {},
        el("li", {}, "Chuyển vào thư mục riêng: sang thư mục bắt đầu bằng _PCTool_, có file vi-tri-cu.csv để bạn kéo lại."),
        el("li", {}, "Xóa file trùng: vào Thùng rác của Windows, lấy lại được bằng Khôi phục. " +
          "Chỉ dùng được cho ổ cứng trong máy (ổ USB / ổ mạng không có Thùng rác).")),
      el("div", { class: "row" }, pick, pathText),
      el("div", { class: "row" }, sizeBtn, scanBtn, keepSel),
      el("div", { class: "row" }, moveBtn, trashBtn, restoreBtn),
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

// Sao lưu danh sách phần mềm trước khi cài Windows.
function renderInventory(container) {
  const row = (...nodes) => el("div", {class:"row"}, ...nodes);
  const button = (text, onClick, cls = "") => el("button", {type:"button",class:cls,onClick}, text);
  const jobs = el("div"), note = el("div"), results = el("div"), summary = el("div");
  const withTool = el("input", {type:"checkbox", checked:true});
  const picked = new Set();
  const excluded = new Set();
  let view = null, busy = false, page = 0, matches = [], groups = {};
  const labels = {winget:"Cài được bằng WinGet", registry:"Phần mềm cài thêm", store:"Ứng dụng Store cài thêm"};
  const filter = el("select", {"aria-label":"Nguồn danh sách",onChange:refresh});
  const search = el("input", {type:"search",placeholder:"Tìm tên, mã gói, thư mục…","aria-label":"Tìm ứng dụng",onInput:refresh});
  const scan = button("Quét phần mềm đã cài", () => run(async () => {
    const done = await runRead("quet_ung_dung_c",{},jobs,"Quét phần mềm cài thêm");
    if (done?.data) load(done.data);
  }),"primary");
  const open = button("Mở danh sách đã lưu", () => run(async () => {
    const saved = await invoke("mo_ung_dung_c");
    if (saved) load(saved);
  }));
  const save = button("Lưu bản sao", () => run(async () => {
    const path = await invoke("luu_ung_dung_c",{token:view.token,kemTool:withTool.checked,boQua:[...excluded]});
    if (!path) return;
    const unsafe = /^c:/i.test(path);
    fill(note,el("div",{class:"note "+(unsafe?"warn":"ok")},
      "Đã kiểm tra tệp vừa lưu · "+path,
      unsafe ? el("strong",{}," · Hãy chép cả thư mục sang USB hoặc ổ khác trước khi cài lại Windows.") : null));
  }));
  const install = button("Cài lại", () => run(async () => {
    await previewAndRun("cai_lai_ung_dung_c",{token:view.token,cacMuc:[...picked]},jobs,()=>{});
  }),"primary");
  const mark = button("Chọn kết quả lọc", () => {
    for (const i of matches) {
      if (picked.size >= 500) break;
      picked.add(i);
    }
    draw();
  });
  const clear = button("Bỏ chọn cài lại", () => {picked.clear();draw();});
  const keepAll = button("Đưa tất cả vào bản sao", () => {excluded.clear();draw();});
  const keepCount = el("span", {class:"hint"});
  const prev = button("‹ Trước",()=>{page--;draw();});
  const next = button("Sau ›",()=>{page++;draw();});
  const pageText = el("span"), body = el("tbody"), controls = el("div",{},
    row(filter, search), row(keepAll, keepCount), row(mark, clear, install),
    el("p",{class:"hint"},"Bỏ dấu tích ở cột Lưu nếu không muốn đưa mục đó vào bản sao. Cột Cài lại dành riêng cho gói WinGet (tối đa 500 mỗi lần)."),
    el("table",{class:"inventory-table"},el("thead",{},el("tr",{},...["Lưu","Cài lại","Ứng dụng / mã gói","Phiên bản cũ","Thông tin"].map(t=>el("th",{},t)))),body),
    row(prev,pageText,next));
  const panel = el("div",{class:"card"},summary,controls);
  panel.hidden = true;
  function state() {
    scan.disabled = open.disabled = busy;
    const kept = view ? view.report.apps.length - excluded.size : 0;
    save.disabled = busy || !view || kept === 0;
    save.textContent = "Lưu bản sao (" + kept + ")";
    keepAll.disabled = busy || !excluded.size;
    keepCount.textContent = kept + " mục được chọn lưu";
    controls.inert = busy;
    withTool.disabled = busy;
    install.disabled = !picked.size || busy;
    clear.disabled = !picked.size;
    install.textContent = "Cài lại (" + picked.size + ")";
    mark.disabled = filter.value!=="winget" || !matches.length || picked.size>=500;
  }
  async function run(fn) {
    if (busy) return;
    busy=true; state(); fill(note); fill(jobs);
    try {await fn();}
    catch(e){fill(note,el("div",{class:"note bad"},errorText(e)));}
    finally{busy=false;state();}
  }
  function load(data) {
    view=data; picked.clear(); excluded.clear(); search.value="";
    const r=data.report;
    groups=Object.fromEntries(Object.keys(labels).map(k=>[k,[]]));
    r.apps.forEach((a,i)=>groups[a.kind].push(i));
    fill(filter,Object.entries(labels).map(([k,t])=>el("option",{value:k},t+" ("+groups[k].length+")")));
    filter.value = Object.keys(labels).find(k=>groups[k].length) || "winget";
    fill(summary,
      el("h3",{},groups.winget.length+" gói cài tự động · "+new Date(r.created*1000).toLocaleString("vi-VN")),
      el("p",{class:"hint"},"Đã lọc ứng dụng Windows cài sẵn, driver, thư viện hệ thống và file EXE rời. WinGet chỉ giữ gói đối chiếu được khi quét. Các nguồn có thể trùng tên; bỏ dấu Lưu ở từng dòng không cần sao lưu."),
      r.skipped?el("div",{class:"note warn"},"Đã bỏ qua "+r.skipped+" mục hệ thống, phụ thuộc hoặc chưa xác minh."):null,
      ...r.notes.map(t=>el("div",{class:"note warn"},t)));
    panel.hidden=false;
    refresh();
  }
  function refresh() {
    const q=search.value.trim().toLowerCase();
    matches=groups[filter.value].filter(i=>{
      const a=view.report.apps[i];
      return (a.name+" "+a.path+" "+a.version).toLowerCase().includes(q);
    });
    page=0;draw();
  }
  function draw() {
    const count=Math.max(1,Math.ceil(matches.length/50));
    page=Math.max(0,Math.min(page,count-1));
    pageText.textContent=matches.length+" mục · Trang "+(page+1)+"/"+count;
    prev.disabled=!page; next.disabled=page+1>=count;
    fill(body,matches.slice(page*50,page*50+50).map(i=>{
      const a=view.report.apps[i];
      const check=a.kind==="winget" ? el("input",{type:"checkbox","aria-label":a.name,checked:picked.has(i),
        onChange:e=>{
          if(e.target.checked && picked.size>=500){e.target.checked=false;return;}
          if(e.target.checked)picked.add(i);else picked.delete(i);
          state();
        }}) : null;
      const keep = el("input",{type:"checkbox","aria-label":"Lưu "+a.name,checked:!excluded.has(i),onChange:e=>{
        if(e.target.checked)excluded.delete(i);else excluded.add(i);
        state();
      }});
      return el("tr",{},el("td",{},keep),el("td",{},check||"—"),el("td",{},a.name),el("td",{},a.version||"—"),
        el("td",{},a.kind==="winget"?"Cài bằng WinGet":a.path||"Chưa rõ nơi cài"));
    }));
    state();
  }
  container.append(el("div",{class:"card"},
    el("h3",{},"Trước khi cài Windows"),
    el("p",{},"Chỉ đọc ứng dụng cài thêm đã đăng ký trên máy (kể cả ổ D/E), không lưu ứng dụng có sẵn của Windows, driver, runtime hoặc EXE rời. Kiểm tra danh sách rồi lưu sang ổ D, E hoặc USB. Bản sao chỉ chứa danh sách, không chứa dữ liệu, giấy phép hay bộ cài."),
    row(scan,save,el("label",{},withTool," Chép kèm Tool-PC.exe")),
    el("h3",{},"Sau khi cài Windows"),
    row(open,el("span",{class:"hint"},"Mở Ung-dung.json, chọn các gói cần dùng rồi bấm Cài lại."))),
    note,jobs,panel);
  state();
}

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
    bindJob(jobId, (ev) => {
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
  const reg = el("button", { type: "button", onClick: () => registryRows(extra, jobs, busy, list, selected) }, "Quét Registry");
  const help = el("button", { type: "button", onClick: async () => {
    const name = list?.rows[selected]?.name || "";
    const hang = /kaspersky/i.test(name) ? "kaspersky" : /wps office|kingsoft/i.test(name) ? "wps" : "windows";
    try { await invoke("ho_tro_go", { hang }); }
    catch (e) { await showMessage("Không mở được hướng dẫn", errorText(e)); }
  } }, "Gỡ bằng Windows");
  const activityBtn = el("button", { type: "button" }, "Xem đang chạy");
  const stopBtn = el("button", { type: "button" }, "Dừng chương trình");
  const leftoverBtn = el("button", { type: "button" }, "Quét tàn dư");
  const moveBtn = el("button", { type: "button" }, "Chuyển tàn dư");
  const selText = el("span", { class: "hint" }, "Chưa chọn dòng nào (bấm vào một dòng).");
  let running = false;

  const busy = (b) => {
    const changed = running !== b;
    running = b;
    const row = selected !== null && list ? list.rows[selected] : null;
    const program = row && !row.isStore;
    loadBtn.disabled = b;
    bloatBtn.disabled = b || !list;
    uninstallBtn.disabled = b || ticked.size === 0;
    tickAll.disabled = b;
    if (changed && list) draw();
    reg.disabled = b || !program;
    help.disabled = b;
    help.textContent = /kaspersky/i.test(row?.name || "") ? "Hỗ trợ Kaspersky và kavremover" :
      /wps office|kingsoft/i.test(row?.name || "") ? "Hướng dẫn gỡ WPS" : "Gỡ bằng Windows";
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
        const box = el("input", { type: "checkbox", checked: ticked.has(r.index), disabled: running || !r.allowed,
          "aria-label": r.name,
          onChange: (e) => { if (e.target.checked) ticked.add(r.index); else ticked.delete(r.index); draw(); busy(running); },
          onClick: (e) => e.stopPropagation() });
        const cls = [r.allowed ? "" : "blocked", r.index === selected ? "selected" : ""].join(" ").trim();
        return el("tr", { class: cls || null, title: r.allowed ? (r.warning || null) : r.reason,
          onClick: () => select(r.index) },
          el("td", {}, box),
          el("td", {}, el("div", { class: "un-name" }, appBadge(r.name, icons.get(r.index)),
            el("div", {}, r.name, r.installation ? el("div", { class: "hint" }, r.installation) : null, r.allowed ? null : el("div", { class: "hint" }, r.reason)))),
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
      bindJob(id, (ev) => {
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
    if (running || !list || !ticked.size) return;
    const chosen = [...ticked];
    if (chosen.length > 50) return showMessage("Quá nhiều mục", "Mỗi lần chỉ gỡ tối đa 50 ứng dụng.");
    busy(true);
    try {
      jobs.replaceChildren();
      const scan = await runRead("kiem_tra_truoc_go", { maDs: list.token, cacDong: chosen }, jobs, "Kiểm tra trước khi gỡ");
      if (scan?.outcome === "cancelled" || !container.isConnected) return;
      const [active, unknown] = scan?.data || [[], chosen.map(i => list.rows[i].name)];
      if (active.length || unknown.length) {
        const details = [el("p", {}, "Hãy lưu tài liệu và đóng ứng dụng trước khi tiếp tục. Tool PC không tự dừng tiến trình.")];
        if (active.length) details.push(el("strong", {}, "Đang chạy"), el("ul", {}, active.map(v => el("li", {}, v))));
        if (unknown.length) details.push(el("p", {}, "Chưa kiểm tra được: " + unknown.join(", ")));
        if (!await showModal("Trước khi gỡ", details, "Xem trước lệnh gỡ")) return;
      }
    } finally { busy(false); }
    if (!container.isConnected) return;
    let done = await previewAndRun("xem_truoc_go", { maDs: list.token, cacDong: chosen }, jobs, busy);
    const retry = done?.data?.uninstallRetry;
    if (retry) {
      if (!container.isConnected) {
        invoke("bo_sua", { ma: retry.token }).catch(() => {});
        return;
      }
      busy(true);
      try {
        done = await runFix(retry, jobs, true);
      } finally {
        busy(false);
      }
      if (!done) {
        jobs.append(el("p", { class: "hint" },
          "Đã giữ các mục đã tick. Bạn có thể kiểm tra Bảo vệ hệ thống rồi thử lại, hoặc chọn Gỡ bằng Windows."));
        return;
      }
    }
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      ticked.clear(); activityToken = leftoverToken = null; draw(); busy(false);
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
      el("div", { class: "row" }, uninstallBtn, bloatBtn, help),
      el("div", { class: "row" }, selText),
      el("div", { class: "row" }, activityBtn, stopBtn, leftoverBtn, moveBtn, reg),
      confirmHint()),
    jobs, info, extra, tableBox);
}

// ---------- Trang Khởi động cùng Windows ----------

function renderStartup(container) {
  const jobs = el("div", {}), stats = el("span"), detail = el("div", { class: "win-detail" });
  const button = (label, onClick) => el("button", { type:"button", onClick }, label);
  const scan = button("↻  Quét lại", load);
  const action = button("Bật / Tắt", toggle);
  const search = el("input", { type:"search", placeholder:"Tìm tên, nhà phát hành hoặc lệnh chạy", "aria-label":"Tìm ứng dụng khởi động" });
  const filter = el("select", { "aria-label":"Lọc danh sách" },
    ["Ứng dụng", "Đang bật", "Đã tắt", "Tác vụ hẹn giờ", "Tất cả"].map((v,i)=>el("option",{value:i},v)));
  const header = el("tr"), body = el("tbody");
  let list=null, selected=null, running=false, key="name", order=1;
  const norm = s => (s || "").toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g,"").replace(/đ/g,"d");
  const cols=[["name","Tên"],["publisher","Nhà phát hành"],["enabled","Trạng thái"],["impact","Ảnh hưởng khởi động"]];
  function draw() {
    const q=norm(search.value.trim()), f=Number(filter.value);
    const rows=(list?.rows || []).filter(r =>
      [!r.isTask,!r.isTask && r.enabled,!r.isTask && !r.enabled,r.isTask,true][f] &&
      norm([r.name,r.publisher,r.command,r.place].join(" ")).includes(q));
    const val = r => key==="impact" ? Number(r.enabled) : String(r[key] || "");
    rows.sort((a,b)=>order*String(val(a)).localeCompare(String(val(b)),"vi",{numeric:true,sensitivity:"base"}) || a.index-b.index);
    if (!rows.includes(selected)) selected=null;
    stats.textContent = list ? rows.length+" mục  ·  "+rows.filter(r=>r.enabled).length+" đang bật" : running ? "Đang quét…" : "Chưa có dữ liệu";
    scan.disabled=running;
    action.disabled=running || !selected || selected.packaged;
    action.textContent=selected ? (selected.enabled ? "⊘  Tắt" : "✓  Bật") : "Bật / Tắt";
    fill(header,cols.map(([k,title])=>el("th",{"aria-sort":k!==key?"none":order===1?"ascending":"descending"},
      button(title+(key===k?(order===1?"  ↑":"  ↓"):""),()=>{order=k===key?-order:1;key=k;draw();}))));
    const lines=rows.map(r=>{
      const icon=r.icon ? el("img",{src:"data:image/png;base64,"+r.icon,alt:""}) : el("span",{class:"win-icon"},r.name.slice(0,1).toUpperCase());
      const row=el("tr",{tabindex:"0","aria-selected":r===selected?"true":"false",onClick:()=>{selected=r;draw();},
        onKeydown:e=>{if(e.key==="Enter" || e.key===" "){e.preventDefault();selected=r;draw();body.children[rows.indexOf(r)]?.focus();}}},
        el("td",{title:r.name},el("div",{class:"win-name"},icon,el("span",{},r.name))),
        el("td",{title:r.publisher},r.publisher || "—"),
        el("td",{},r.enabled?"Đang bật":"Đã tắt"),
        el("td",{},r.enabled?"Chưa đo":"Không có"));
      return row;
    });
    fill(body,lines.length ? lines : el("tr",{},el("td",{colspan:4},running?"Đang đọc danh sách…":list?"Không có mục phù hợp.":"Bấm Quét lại để đọc danh sách.")));
    fill(detail,selected ? [el("strong",{},selected.name+" · "+selected.place),el("div",{},selected.command),
      selected.packaged ? "Đổi trạng thái trong Cài đặt Windows → Ứng dụng → Khởi động." : null] :
      "Chọn một dòng để xem lệnh chạy và bật hoặc tắt ứng dụng. Thay đổi có hiệu lực ở lần đăng nhập tiếp theo.");
  }
  function busy(b) { running=b;draw(); }
  async function load() {
    if (running) return;
    const prior=selected;
    list=null;selected=null;fill(jobs);busy(true);
    try {
      const done=await runRead("quet_khoi_dong",{},jobs,"Đọc danh sách khởi động");
      if (done?.data) {
        list=done.data;fill(jobs);
        selected=prior && list.rows.find(r=>r.name===prior.name && r.place===prior.place && r.command===prior.command);
      }
    } finally {busy(false);}
  }
  async function toggle() {
    const r=selected;
    if (running || !r || r.packaged) return;
    const done=await previewAndRun("xem_truoc_doi_khoi_dong",{maDs:list.token,dong:r.index,bat:!r.enabled},jobs,busy);
    if (done?.outcome==="succeeded") await load();
  }
  search.addEventListener("input",draw);
  filter.addEventListener("change",draw);
  container.append(el("section",{class:"win-start"},
    el("div",{class:"win-tools"},search,filter),
    el("div",{class:"win-tools"},el("strong",{},"Ứng dụng khởi động"),scan,action),
    el("div",{class:"win-stats"},stats),
    el("div",{class:"win-scroll"},el("table",{},el("thead",{},header),body)),detail),jobs,confirmHint());
  load();
}

// ---------- Trang Quét bảo mật & Chạy ngầm ----------
function renderSecurity(container) {
  tabbed(container, [
    { name: "Quét virus", render: renderSecVirus },
    { name: "Chạy ngầm", render: renderSecProcesses },
    { name: "Theo dõi & quảng cáo", render: renderSecTelemetry },
  ]);
}

function renderSecVirus(container) {
  const jobs = el("div", {});
  const out = el("div", {});
  const quick = el("button", { type: "button", class: "primary" }, "Quét nhanh (1-3 phút)");
  const full = el("button", { type: "button" }, "Quét toàn bộ (lâu, có thể vài giờ)");
  const status = el("button", { type: "button" }, "Xem kết quả gần đây");
  const busy = (b) => { quick.disabled = b; full.disabled = b; status.disabled = b; };

  function show(report) {
    if (!report.available) {
      out.replaceChildren(el("div", { class: "note warn" },
        "Không đọc được Windows Defender (có thể máy đang dùng phần mềm diệt virus khác)."));
      return;
    }
    const parts = [el("p", { class: "hint" },
      "Defender: " + (report.antivirusEnabled ? "đang bật" : "đang TẮT") +
      "; bảo vệ thời gian thực: " + (report.realtimeEnabled ? "bật" : "TẮT") +
      (report.signatureAgeDays === null ? "" : "; dữ liệu nhận diện cũ " + report.signatureAgeDays + " ngày"))];
    if (report.threats.length === 0) {
      parts.push(el("div", { class: "note ok" }, "Defender không ghi nhận mối đe dọa nào gần đây."));
    } else {
      const unresolved = report.threats.filter((t) => !t.resolved).length;
      if (unresolved > 0) {
        parts.push(el("div", { class: "note bad" }, "Defender ghi nhận " + report.threats.length +
          " mục gần đây, trong đó " + unresolved +
          " mục chưa xử lý xong. Mở Windows Security → Bảo vệ khỏi virus để xử lý."));
      } else {
        parts.push(el("div", { class: "note warn" }, "Defender ghi nhận " + report.threats.length +
          " mục trong lịch sử gần đây và đều đã xử lý (chặn / cách ly / xóa)."));
      }
      parts.push(el("table", { class: "findings" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Tên"), el("th", {}, "Lúc"), el("th", {}, "Trạng thái"), el("th", {}, "Tệp / dòng lệnh"))),
        el("tbody", {}, report.threats.map((t) => el("tr", {},
          el("td", {}, t.name),
          el("td", {}, t.time),
          el("td", {}, t.resolved ? t.status : el("strong", {}, t.status)),
          el("td", { class: "mono", style: "word-break:break-word;white-space:pre-wrap" }, t.resource))))));
    }
    out.replaceChildren(...parts);
  }

  async function go(cmd, args, title) {
    busy(true);
    jobs.replaceChildren();
    out.replaceChildren();
    const done = await runRead(cmd, args, jobs, title);
    if (done && done.data) { jobs.replaceChildren(); show(done.data); }
    busy(false);
  }
  quick.addEventListener("click", () => go("quet_virus", { loai: "quick" }, "Quét nhanh bằng Windows Defender"));
  full.addEventListener("click", () => go("quet_virus", { loai: "full" }, "Quét toàn bộ bằng Windows Defender"));
  status.addEventListener("click", () => go("doc_defender", {}, "Đọc trạng thái Windows Defender"));

  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Quét virus & mã độc"),
      el("p", {}, "Dùng chính Windows Defender có sẵn của Windows (Tool PC không tự viết phần mềm diệt virus). " +
        "Có nút Dừng khi đang quét. Tool PC chỉ quét và báo kết quả; việc cách ly / xóa do Defender xử lý."),
      el("div", { class: "row" }, quick, full, status)),
    jobs, out);
}

function renderSecProcesses(container) {
  const jobs = el("div", {});
  const box = el("div", { class: "hint" }, "Bấm \"Đọc danh sách\" để xem các chương trình đang chạy.");
  const loadBtn = el("button", { type: "button", class: "primary" }, "Đọc danh sách");
  const stopBtn = el("button", { type: "button", disabled: true }, "Dừng các mục đã chọn");
  const checked = new Map();
  let list = [];
  let running = false;
  const RISK = { suspicious: "Đáng ngờ", heavy: "Ngốn RAM", normal: "Bình thường", protected: "Hệ thống (được bảo vệ)" };

  function sync() { stopBtn.disabled = running || checked.size === 0; }
  const busy = (b) => { running = b; loadBtn.disabled = b; sync(); };

  function draw() {
    box.replaceChildren(el("table", { class: "findings" },
      el("thead", {}, el("tr", {}, el("th", {}, ""), el("th", {}, "Tên"), el("th", {}, "Mức"),
        el("th", {}, "RAM"), el("th", {}, "CPU (giây)"), el("th", {}, "Vị trí / lý do"))),
      el("tbody", {}, list.map((p) => el("tr", { class: p.risk === "protected" ? "blocked" : null },
        el("td", {}, p.risk === "protected" ? null : el("input", {
          type: "checkbox",
          onChange: (e) => { if (e.target.checked) checked.set(p.pid, p); else checked.delete(p.pid); sync(); },
        })),
        el("td", {}, p.name + " (" + p.pid + ")"),
        el("td", {}, RISK[p.risk] || p.risk),
        el("td", {}, p.ramMb + " MB"),
        el("td", {}, String(p.cpuSeconds)),
        el("td", { class: "mono" }, (p.path || "(không đọc được đường dẫn)") + (p.reason ? "  -  " + p.reason : "")))))));
  }

  async function load() {
    busy(true);
    checked.clear();
    jobs.replaceChildren();
    const done = await runRead("quet_tien_trinh", {}, jobs, "Đọc danh sách tiến trình");
    if (done && done.data) { jobs.replaceChildren(); list = done.data; draw(); }
    busy(false);
  }

  async function stopSelected() {
    const muc = [...checked.values()].map((p) => ({ pid: p.pid, name: p.name }));
    const done = await previewAndRun("xem_truoc_dung_tien_trinh", { muc }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
      jobs.append(el("p", { class: "hint" }, "Bấm \"Đọc danh sách\" để xem lại."));
    }
  }

  loadBtn.addEventListener("click", load);
  stopBtn.addEventListener("click", stopSelected);
  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Chương trình chạy ngầm"),
      el("p", {}, "Liệt kê chương trình đang chạy, đánh dấu cái chạy từ thư mục lạ (Temp, AppData\\Roaming, Public...) " +
        "hoặc ngốn nhiều RAM. Tiến trình hệ thống, Windows Defender và Tool PC được bảo vệ, không dừng được. " +
        "\"Đáng ngờ\" chưa chắc là virus: hãy tra tên trước khi dừng."),
      el("div", { class: "row" }, loadBtn, stopBtn),
      confirmHint()),
    jobs, box);
}

function renderSecTelemetry(container) {
  const jobs = el("div", {});
  const box = el("div", { class: "hint" }, "Bấm \"Đọc trạng thái\" để xem.");
  const loadBtn = el("button", { type: "button", class: "primary" }, "Đọc trạng thái");
  let running = false;
  let items = [];
  const STATE = { active: "Đang bật (theo dõi)", disabled: "Đã tắt", missing: "Máy không có" };
  const busy = (b) => { running = b; loadBtn.disabled = b; draw(); };

  function draw() {
    if (items.length === 0) return;
    const act = items.filter((i) => i.state === "active");
    const off = items.filter((i) => i.state === "disabled");
    const bulk = el("div", { class: "row" },
      el("button", { type: "button", class: "primary", disabled: running || act.length === 0,
        onClick: () => change(act.map((i) => i.id), false) }, "Tắt tất cả (" + act.length + ")"),
      el("button", { type: "button", disabled: running || off.length === 0,
        onClick: () => change(off.map((i) => i.id), true) }, "Bật lại tất cả đã tắt (" + off.length + ")"));
    box.replaceChildren(bulk, el("table", { class: "findings" },
      el("thead", {}, el("tr", {}, el("th", {}, "Mục"), el("th", {}, "Trạng thái"), el("th", {}, ""))),
      el("tbody", {}, items.map((i) => el("tr", { class: i.state === "missing" ? "blocked" : null },
        el("td", {}, el("strong", {}, i.title), el("div", { class: "hint" }, i.desc)),
        el("td", {}, STATE[i.state] || i.state),
        el("td", {}, i.state === "missing" ? null : el("button", { type: "button", disabled: running,
          onClick: () => change([i.id], i.state === "disabled") }, i.state === "disabled" ? "Bật lại" : "Tắt")))))));
  }

  async function load() {
    busy(true);
    jobs.replaceChildren();
    const done = await runRead("quet_theo_doi", {}, jobs, "Đọc trạng thái theo dõi / quảng cáo");
    if (done && done.data) { jobs.replaceChildren(); items = done.data; }
    busy(false);
  }

  async function change(ma, bat) {
    const done = await previewAndRun("xem_truoc_doi_theo_doi", { ma, bat }, jobs, busy);
    if (done && done.outcome !== "simulated" && done.outcome !== "blocked") await load();
  }

  loadBtn.addEventListener("click", load);
  container.append(
    el("div", { class: "card" },
      el("h3", {}, "Theo dõi & quảng cáo của Windows"),
      el("p", {}, "Tắt dịch vụ / tác vụ thu thập dữ liệu và các gợi ý quảng cáo của Windows. Danh sách cố định, " +
        "có điểm khôi phục, bật lại được bất cứ lúc nào. Không đụng Defender, Tường lửa hay Windows Update."),
      el("div", { class: "row" }, loadBtn),
      confirmHint()),
    jobs, box);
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
  const statusBox = el("div", { class: "tool-status" });
  const jobs = el("div", {});
  let installed = false;
  let formats = [];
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
    formats = s.formats;
    const installBtn = el("button", { type: "button", class: "primary" }, "Cài FFmpeg + FFprobe");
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
      ? readyDetails("FFmpeg đã cài", ["FFmpeg: " + s.ffmpeg, "FFprobe: đã nhận diện."])
      : el("div", { class: "note warn" }, "Thiếu FFmpeg hoặc FFprobe. Tải trực tiếp 119,5 MB cho tài khoản này, không cần WinGet hay quyền quản trị. ", installBtn));
    onStatus.forEach((fn) => fn());
    return s;
  }

  tabbed(container, [
    { name: "Cắt video", render: (c) => renderCut(c) },
    { name: "Ghép video", render: (c) => renderMerge(c) },
    { name: "Đổi định dạng", render: renderConvert },
    { name: "Trang web công cụ", render: (c) => renderVideoPages(c) },
  ], statusBox);
  container.append(jobs);

  // Nút "Chọn nơi lưu..." dùng chung cho các thẻ video. Không chọn = lưu cạnh file gốc như cũ.
  // Rust kiểm tra lại lúc xem trước: đuôi đúng, không ghi đè, không lưu vào thư mục hệ thống.
  function savePlace(suggest, target = null) {
    let place = null;
    const text = el("span", { class: "mono" }, "Mặc định: lưu cạnh file gốc.");
    const pickBtn = el("button", { type: "button" }, "Chọn nơi lưu...");
    const resetBtn = el("button", { type: "button", hidden: true }, "Lưu cạnh file gốc");
    pickBtn.addEventListener("click", async () => {
      let p;
      try {
        p = await invoke("chon_noi_luu_video", { tenGoiY: suggest(), dinhDang: target ? target() : null });
      } catch (e) {
        await showMessage("Không mở được hộp lưu", errorText(e));
        return;
      }
      if (!p) return;
      place = p;
      text.textContent = "Lưu vào: " + p;
      resetBtn.hidden = false;
    });
    function reset() {
      place = null;
      text.textContent = "Mặc định: lưu cạnh file gốc.";
      resetBtn.hidden = true;
    }
    resetBtn.addEventListener("click", reset);
    return {
      row: el("div", {},
        el("div", { class: "row" }, pickBtn, resetBtn, text),
        el("p", { class: "hint" }, target
          ? "Giữ nguyên file gốc. Nếu trùng tên, ứng dụng tự thêm (2), (3)…"
          : "Đuôi file tự theo kiểu xuất (.mp4 khi mã hóa lại, giữ đuôi gốc khi làm nhanh). " +
          "Tên đã có thì thêm (2), không ghi đè. Không lưu được vào thư mục Windows / Program Files.")),
      reset,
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

  function renderConvert(c) {
    const local = el("div", { "aria-live": "polite" });
    const pathText = el("span", { class: "mono" }, "Chưa chọn video.");
    const info = el("div", {});
    const plan = el("p", { class: "hint", "aria-live": "polite" });
    const target = el("select", { id: "video-target" });
    const copy = el("input", { type: "checkbox", checked: true });
    const gpu = el("input", { type: "checkbox", checked: true });
    const convert = el("button", { type: "button", class: "primary" }, "Đổi sang MP4");
    const open = el("button", { type: "button", hidden: true,
      onClick: () => invoke("mo_thu_muc_ket_qua").catch((e) => showMessage("Không mở được", errorText(e))),
    }, "Mở thư mục chứa file kết quả");
    let path = null;
    let source = null;
    let running = false;
    const save = savePlace(() => baseName(path) + "." + target.value, () => target.value);

    function busy(b) {
      running = b;
      if (!target.options.length && formats.length) {
        for (const f of formats) target.append(el("option", { value: f.value }, f.label));
      }
      const silent = source && !source.metadata.audioCodec;
      const mp3 = target.querySelector('option[value="mp3"]');
      if (mp3) mp3.disabled = !!silent;
      if (silent && target.value === "mp3") target.value = "mp4";
      const option = formats.find((f) => f.value === target.value);
      const audioOnly = target.value === "mp3";
      const remux = copy.checked && source?.remuxTargets.includes(target.value);
      pick.disabled = b || !installed;
      target.disabled = copy.disabled = b || !option;
      gpu.disabled = b || !option?.supportsNvenc;
      convert.disabled = b || !installed || !path || !option || (audioOnly && !!silent);
      save.disable(convert.disabled);
      convert.textContent = audioOnly ? "Trích xuất MP3" : "Đổi sang " + (option?.label || "MP4");
      if (!source) {
        plan.textContent = "Chọn video để xem thông số và cách chuyển đổi.";
      } else {
        const m = source.metadata;
        const keepVideo = copy.checked && m.container === "dav" && m.videoCodec === "h264" && option?.supportsNvenc;
        const encoding = audioOnly ? "Trích xuất và mã hóa tiếng sang MP3."
          : target.value === "webm" ? "Mã hóa hình VP9 và tiếng Opus nếu có."
          : target.value === "avi" ? "Mã hóa hình MPEG-4 và tiếng MP3 nếu có."
          : keepVideo ? "Giữ nguyên hình H.264 và chuyển tiếng sang AAC."
          : "Mã hóa hình H.264 và tiếng AAC nếu có." + (gpu.checked ? " Nếu NVIDIA không khả dụng, dùng CPU." : "");
        plan.textContent = (remux ? "Có thể sao chép luồng trực tiếp, không cần mã hóa lại." : encoding)
          + (silent ? " Video không có âm thanh nên không thể trích xuất MP3." : "");
      }
    }

    const pick = pickButton("Chọn video hoặc DAV...", "chon_video_doi_dinh_dang", async (p) => {
      path = source = null;
      open.hidden = true;
      pathText.textContent = p;
      save.reset();
      fill(info);
      fill(local);
      busy(true);
      try {
        const done = await runRead("doc_thong_so_video", { duongDan: p }, local, "Đọc thông số video");
        if (done?.data) {
          path = p;
          source = done.data;
          info.textContent = source.metadata.container.toUpperCase() + " · " + source.duration + " · " + source.summary;
          fill(local);
        } else if (done?.outcome !== "cancelled" && p.toLowerCase().endsWith(".dav")) {
          info.textContent = "Nếu đầu ghi bảo vệ video bằng mật khẩu, hãy xuất bản ghi không mã hóa rồi thử lại.";
        }
      } finally {
        busy(false);
      }
    });
    for (const control of [target, copy, gpu]) control.addEventListener("change", () => {
      if (control === target) save.reset();
      open.hidden = true;
      fill(local);
      busy(running);
    });
    convert.addEventListener("click", async () => {
      open.hidden = true;
      const tuyChon = { targetFormat: target.value, preferRemux: copy.checked, useHwAccel: gpu.checked && !gpu.disabled };
      const done = await previewAndRun("xem_truoc_doi_dinh_dang_video",
        { duongDan: path, noiLuu: save.value(), tuyChon }, local, busy);
      open.hidden = done?.outcome !== "succeeded";
    });
    onStatus.push(() => busy(running));
    busy(false);
    c.append(el("div", { class: "card" },
      el("h3", {}, "Đổi định dạng video hoặc trích xuất âm thanh"),
      el("div", { class: "row" }, pick, pathText),
      info,
      el("div", { class: "row" }, el("label", { for: "video-target" }, "Định dạng đích"), target),
      el("div", { class: "row" },
        el("label", {}, copy, " Ưu tiên sao chép luồng khi tương thích"),
        el("label", {}, gpu, " Ưu tiên NVIDIA NVENC khi mã hóa H.264")),
      plan, save.row,
      el("div", { class: "row" }, convert, open),
      el("p", { class: "hint" }, "Chỉ lấy luồng hình và tiếng đầu tiên. Không kèm phụ đề hoặc các bản âm thanh khác.")), local);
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
    bindJob(id, (ev) => {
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
      const version = "Kết nối Ollama thành công (phiên bản " + d.version + "). ";
      fill(aiStatus, d.hasModel
        ? readyDetails("Ollama sẵn sàng", [version, "Đã có model " + d.model + ", bấm Nhờ AI giải thích được."])
        : el("div", { class: "note warn" }, version,
          "Nhưng CHƯA có model " + d.model + ": hãy tải bằng lệnh \"ollama pull " + d.model + "\" rồi kiểm tra lại."));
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
  const statusBox = el("div", { class: "tool-status" });
  const jobs = el("div", {});
  let status = null;
  const onStatus = [];

  function setupButton(text, cmd) {
    const b = el("button", { type: "button" }, text);
    b.addEventListener("click", async () => {
      const done = await previewAndRun(cmd, {}, jobs, (x) => {
        b.disabled = x;
      });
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
    const ready = [];
    const warnings = [];
    if (s.tesseract) {
      ready.push("Tesseract (đọc chữ từ ảnh): đã cài (" + s.tesseractPath + ").");
      const missing = [s.vie ? null : "tiếng Việt", s.eng ? null : "tiếng Anh"].filter(Boolean);
      if (!missing.length) ready.push("Dữ liệu tiếng Việt + tiếng Anh: đã có.");
      else
        warnings.push(
          el(
            "div",
            { class: "note warn" },
            "Thiếu dữ liệu " + missing.join(", ") + ". ",
            setupButton("Tải dữ liệu Việt + Anh", "xem_truoc_tai_du_lieu_ocr"),
          ),
        );
    } else {
      warnings.push(
        el(
          "div",
          { class: "note warn" },
          "Tesseract (đọc chữ từ ảnh): CHƯA cài. Trang PDF có sẵn chữ vẫn đọc được. ",
          setupButton("Cài Tesseract", "xem_truoc_cai_tesseract"),
        ),
      );
    }
    if (s.pdfium === "ready") {
      ready.push("Thư viện đọc PDF: đã có.");
    } else {
      warnings.push(
        el(
          "div",
          { class: "note warn" },
          s.pdfium === "wrongHash"
            ? "Thư viện đọc PDF có trên máy nhưng SAI MÃ kiểm tra nên không dùng. Hãy tải lại. "
            : "Thư viện đọc PDF: CHƯA có. Cần để đọc chữ PDF và kiểm tra kết quả chuyển Word. ",
          setupButton("Tải thư viện đọc PDF", "xem_truoc_tai_pdfium"),
        ),
      );
    }
    fill(statusBox, readyDetails("PDF & OCR · " + ready.length + "/3", ready), warnings);
    onStatus.forEach((fn) => fn());
  }

  // Một tài liệu, một trang đang xem, một tập trang được chọn.
  const box = (cls, ...kids) => el("div", { class: "pw-" + cls }, ...kids);
  const row = (...kids) => box("row", ...kids);
  const btn = (text, fn, cls = "") => el("button", { type: "button", class: cls, onClick: fn }, text);
  const selectBox = (title, pairs) =>
    el(
      "select",
      { "aria-label": title, title },
      pairs.map(([value, text]) => el("option", { value }, text)),
    );
  const nameOf = (p) => p.split(/[\\/]/).pop();
  const local = box("jobs"),
    note = box("hint"),
    label = box("name", "Chọn PDF, ảnh hoặc tài liệu Office");
  const strip = box("strip"),
    tally = el("strong"),
    pageLabel = el("strong");
  const source = el("img", { alt: "Trang gốc", hidden: true, draggable: "false" });
  const blank = box("blank", "Mở tệp để xem từng trang");
  const stage = box("stage", source, blank);
  stage.tabIndex = 0;
  stage.setAttribute("aria-label", "Trang gốc. Dùng phím trái hoặc phải để lật trang.");
  const sheet = box("sheet"),
    proof = box("proof", sheet);
  const editor = el("textarea", { "aria-label": "Nội dung trang hiện tại", spellcheck: "false" });
  const summary = box("note"),
    files = box("jobs"),
    crops = box("strip"),
    stats = box("stats");
  const mode = selectBox("Định dạng xuất", [
    ["pdfSmart", "Word · Giữ bố cục và sửa chữ"],
    ["pdfImage", "Word · Ảnh toàn trang (không sửa chữ)"],
    ["pdfFlow", "Word · Bảng và đoạn (pdf2docx)"],
    ["pdfAI", "Word · Bản scan (PaddleOCR)"],
    ["docx", "Chữ đã sửa → DOCX (cần MS Word)"],
    ["txt", "TXT · Chữ đã sửa"],
    ["pdf", "Chữ đã sửa → PDF (cần MS Word)"],
    ["mathtype", "MS Word · MathType OLE (thử nghiệm)"],
    ["pdfLayout", "MS Word · Ảnh toàn bộ PDF"],
    ["pdfMath", "MS Word · Phương trình OMML"],
    ["pdfToWord", "MS Word · Tự chuyển PDF"],
    ["wordToPdf", "Word sang PDF (cần MS Word)"],
  ]);
  const hint = box("hint");
  let path = "",
    doc = null,
    data = null,
    page = 1,
    zoom = 100,
    seq = 0,
    editing = false,
    busy = false;
  let picked = new Set(),
    cards = [],
    observer,
    dirty = false,
    start = null;
  let merging = [],
    imageUrl = null;
  const cache = new Map();
  const isPdf = () => /\.pdf$/i.test(path);
  const isWord = () => /\.(doc|docx|docm|rtf)$/i.test(path);
  const isImage = () => /\.(png|jpe?g|bmp|tiff?)$/i.test(path);
  const textExport = () => ["docx", "txt", "pdf", "mathtype"].includes(mode.value);
  const numbers = () => [...picked].sort((a, b) => a - b);
  const content = () =>
    data ? (range.value ? [...picked] : numbers()).map((n) => data.pages[n - 1]?.text ?? "").join("\n\n") : "";
  const call = (cmd, args) => invoke(cmd, args).catch((e) => showMessage("Không mở được", errorText(e)));
  const open = btn("＋ Mở tệp", choose, "pw-blue");
  const read = btn("Đọc chữ (OCR)", () => recognize(false), "pw-blue");
  const reread = btn("OCR lại trang đã chọn", () => recognize(true));
  const preview = btn("Xem trước", () => {
    editing = false;
    update();
  });
  const edit = btn("Sửa nội dung", async () => {
    if (custom()) {
      if (draft && !await showModal("Chuyển sang sửa chữ OCR?", [el("p", {}, "Bản Word tạm sẽ bị bỏ. Chế độ sửa chữ chỉ giữ văn bản.")])) return;
      mode.value = "docx";
    }
    editing = true;
    update();
    editor.focus();
  });
  const save = btn("Xuất Word", exportDoc, "pw-green");
  const copy = btn("Sao chép chữ", async () => {
    try {
      await navigator.clipboard.writeText(content());
      summary.textContent = "Đã sao chép chữ của các trang đã chọn.";
    } catch {
      await showModal("Sao chép chữ", [el("textarea", { readonly: true }, content())], null);
    }
  });
  const zoomBtn = btn("Vừa khung", () => resize(100));
  const range = el("input", { type: "text", placeholder: "1-3, 5", "aria-label": "Nhập khoảng trang" });
  const jump = el("input", { type: "number", min: 1, "aria-label": "Đến trang" });
  const prev = btn("‹", () => show(page - 1)),
    next = btn("›", () => show(page + 1));
  prev.title = "Trang trước";
  next.title = "Trang sau";
  const language = selectBox("Cách đọc chữ", []),
    layout = selectBox("Bố cục OCR lại", []);
  const ai = el("input", { type: "checkbox" }),
    model = el("input", { type: "text", value: "qwen2.5vl:7b", "aria-label": "Model Ollama Vision" });
  const ocrOptions = el(
    "details",
    { class: "pw-more" },
    el("summary", {}, "Tùy chọn OCR và AI"),
    row("Đọc chữ", language),
    row("Bố cục khi OCR lại", layout),
    row(el("label", {}, ai, " Dùng Ollama Vision khi nhận diện toàn tệp"), model),
    box("hint", "AI chạy cục bộ, cần mở Ollama và tải model Vision. OCR lại các trang đã chọn dùng Tesseract."),
  );
  onStatus.push(() => {
    for (const [field, choices] of [
      [language, status.modes],
      [layout, status.layouts],
    ]) {
      const keep = field.value;
      fill(
        field,
        (choices || []).map((t, i) => el("option", { value: String(i) }, t)),
      );
      if (keep) field.value = keep;
    }
    update();
  });
  const selection = () => {
    const list = range.value ? [...picked] : numbers(),
      specs = [];
    for (let i = 0; i < list.length; i++) {
      const first = list[i];
      while (list[i + 1] === list[i] + 1) i++;
      specs.push(first === list[i] ? String(first) : first + "-" + list[i]);
    }
    return specs.join(",");
  };
  const angle = selectBox(
    "Góc xoay theo chiều kim đồng hồ",
    [90, 180, 270].map((a) => [a, a + "°"]),
  );
  const extract = btn("Tách trang", () => pdfAction("lay"));
  const separate = btn("Mỗi trang một file", () => pdfAction("tach"));
  const rotate = btn("Xoay trang", () => pdfAction("xoay"));
  rotate.title = "Xoay trang đã chọn, giữ đủ các trang trong bản mới";
  const ext = btn("Mở bằng ứng dụng khác", () =>
    doc?.id ? call("mo_file_xem_bang_app", { ma: doc.id }) : call("mo_file_bang_app", { duongDan: path }),
  );
  const png = btn("Ảnh trang này", () => saveImages(page));
  const pngAll = btn("Ảnh mọi trang", () => saveImages(null));
  const splitFormat = selectBox("Định dạng tách trang", [
    ["docx", "Word (.docx)"], ["pdf", "PDF (.pdf)"],
  ]);
  splitFormat.addEventListener("change", update);
  const outText = box("hint");
  const addCurrent = btn("＋ Trang đã chọn", () => {
    if (!isPdf() || !picked.size || merging.length >= 200) return;
    merging.push({ path, name: nameOf(path), pages: doc.pages, trang: selection() });
    drawMerge();
  });
  const addFiles = btn("＋ Thêm PDF", addPdfs);
  const mergeName = el("input", { type: "text", placeholder: "PDF-ghep", "aria-label": "Tên file ghép" });
  const mergeList = box("merge-list"),
    mergeCount = el("strong");
  const merge = btn(
    "Ghép và lưu",
    () =>
      makePdf({
        kieu: "ghep",
        ten: mergeName.value,
        cacFile: merging.map((f) => ({ duongDan: f.path, trang: f.trang })),
      }),
    "pw-blue",
  );
  const clear = btn("Xóa danh sách", () => {
    merging = [];
    drawMerge();
  });
  const mergeArea = box(
    "merge",
    row(mergeCount, addCurrent, addFiles, clear),
    mergeList,
    row("Tên tệp", mergeName, ".pdf", merge),
    box(
      "hint",
      "Mỗi dòng có thể chọn trang riêng, ví dụ 1-3, 5. Trống là tất cả. File ghép không giữ mục lục và hiệu lực chữ ký số.",
    ),
  );
  const toggleMerge = btn("Ghép file", () => {
    mergeArea.hidden = !mergeArea.hidden;
    toggleMerge.setAttribute("aria-expanded", String(!mergeArea.hidden));
    toggleMerge.classList.toggle("active", !mergeArea.hidden);
    if (!mergeArea.hidden && !merging.length && isPdf() && picked.size) addCurrent.click();
  });
  mergeArea.hidden = true;
  toggleMerge.setAttribute("aria-expanded", "false");
  function drawMerge() {
    fill(
      mergeList,
      merging.map((f, i) => {
        const spec = el("input", {
          type: "text",
          value: f.trang,
          placeholder: "Tất cả",
          "aria-label": "Trang của " + f.name,
          onInput: (e) => {
            f.trang = e.target.value;
          },
        });
        const move = (j) => {
          [merging[i], merging[j]] = [merging[j], merging[i]];
          drawMerge();
        };
        const up = btn("↑", () => move(i - 1)),
          down = btn("↓", () => move(i + 1)),
          remove = btn("Bỏ", () => {
            merging.splice(i, 1);
            drawMerge();
          });
        up.disabled = !i;
        down.disabled = i === merging.length - 1;
        up.title = "Lên";
        down.title = "Xuống";
        return row(
          el(
            "span",
            { class: "pw-name", title: f.path },
            i + 1 + ". " + f.name + " · " + (f.pages ?? "—") + " trang",
          ),
          f.error ? el("span", { class: "note bad" }, f.error) : spec,
          up,
          down,
          remove,
        );
      }),
    );
    mergeCount.textContent =
      merging.length + " tệp · " + merging.reduce((sum, f) => sum + (f.pages || 0), 0) + " trang gốc";
    merge.disabled = merging.length < 2 || merging.some((f) => f.error || !f.pages);
    clear.disabled = !merging.length;
    addFiles.disabled = merging.length >= 200;
    update();
  }
  async function task(fn) {
    if (busy) return;
    busy = true;
    workspace.inert = true;
    update();
    fill(local);
    try {
      await fn();
    } catch (e) {
      fill(local, el("div", { class: "note bad" }, errorText(e)));
      revealResult();
    } finally {
      busy = false;
      workspace.inert = false;
      update();
    }
  }
  async function addPdfs() {
    await task(async () => {
      const paths = await invoke("chon_nhieu_pdf");
      if (!paths?.length) return;
      if (paths.length + merging.length > 200) throw new Error("Mỗi lần ghép tối đa 200 tệp.");
      const result = await runRead("dem_trang_pdf", { cacDuongDan: paths }, local, "Đếm trang PDF");
      if (result?.data) {
        merging.push(...result.data.map((f) => ({ ...f, trang: "" })));
        fill(local);
        drawMerge();
      }
    });
  }
  async function write(cmd, args, word = false, draftFile = false) {
    fill(files);
    const done = await previewAndRun(cmd, args, local, () => {});
    if (done?.outcome !== "succeeded" && done?.outcome !== "unverified") return;
    const report = word ? await invoke("ket_qua_chuyen_word") : null;
    fill(
      files,
      report
        ? el(
            "div",
            { class: "note " + (report.suspect ? "warn" : "ok") },
            el("strong", {}, report.fileName),
            report.lines.map((l) => el("div", { class: l.bold ? "strong" : null }, l.text)),
          )
        : null,
      row(
        word || draftFile ? btn("Mở file", () => call("mo_file_ket_qua")) : null,
        btn("Mở thư mục kết quả", () => call("mo_thu_muc_ket_qua")),
      ),
    );
  }
  function makePdf(viec) {
    return task(async () => {
      const thuMuc = await invoke("chon_thu_muc");
      if (!thuMuc) return;
      await write("xem_truoc_tach_ghep", { viec: { ...viec, thuMuc } });
    });
  }
  function pdfAction(kieu) {
    if (!picked.size) return;
    if (isWord() && doc?.id && ["lay", "tach"].includes(kieu)) {
      return makePdf({ kieu, maWord: doc.id, docx: splitFormat.value === "docx", trang: selection() });
    }
    if (!isPdf()) return;
    return makePdf({ kieu, duongDan: path, trang: selection(), goc: Number(angle.value) });
  }
  function saveImages(trang) {
    return task(() => write("xem_truoc_luu_anh", { ma: doc.id, trang }));
  }
  // Một bản nháp ứng với đúng tệp, chế độ và thứ tự trang. Không dùng lại khi đổi lựa chọn.
  const custom = () => ["pdfSmart", "pdfAI", "pdfFlow", "pdfImage"].includes(mode.value);
  const order = () => range.value ? [...picked] : numbers();
  const draftKey = () => [doc?.id, mode.value, ...order()].join(":");
  let draft = null, wordPage = 0, renderKey = "", lastSource = 0;
  function discardDraft() {
    if (draft) invoke("bo_ban_nhap_word", {ma: draft.id}).catch(() => {});
    draft = null;
    renderKey = "";
    lastSource = wordPage = 0;
  }
  const wordPrev = btn("‹", () => showWord(wordPage - 1));
  const wordNext = btn("›", () => showWord(wordPage + 1));
  const wordCount = el("strong");
  const wordNav = row(wordPrev, wordCount, wordNext, btn("Dựng lại", () => task(buildDraft)));
  async function showWord(n) {
    if (!draft?.pages || n < 1 || n > draft.pages) return;
    wordPage = n;
    wordPrev.disabled = n === 1;
    wordNext.disabled = n === draft.pages;
    wordCount.textContent = "Word " + n + " / " + draft.pages;
    const key = draft.id + ":" + n;
    if (key === renderKey) return;
    renderKey = key;
    sheet.textContent = "Đang dựng trang Word…";
    try {
      const src = await invoke("xem_trang_word", {ma: draft.id, trang: n});
      if (renderKey !== key) return;
      fill(sheet, el("img", {src, alt: "Bản Word trang " + n}));
      proof.scrollTop = 0;
    } catch (e) {
      if (renderKey === key) sheet.textContent = errorText(e);
    }
  }
  const direct = btn("Xuất Word ngay", () => task(() => buildDraft(true)), "pw-green");
  function revealResult() {
    requestAnimationFrame(() => {
      if (local.isConnected) local.scrollIntoView({block: "center"});
    });
  }
  async function buildDraft(instant = false) {
    const kieu = mode.value, trang = order(), key = draftKey();
    if (!doc?.id || !trang.length || trang.length > 100) return;
    fill(files);
    if (!await invoke("da_cai_bo_cuc", {kieu})) {
      const setup = await previewAndRun("cai_bo_cuc", {kieu}, local, () => {});
      if (setup?.outcome !== "succeeded" || !container.isConnected) return;
    }
    const folder = instant ? await invoke("chon_thu_muc") : null;
    if (instant && !folder) return;
    const [plan, id] = await invoke("dung_bo_cuc", {
      ma: doc.id, kieu, trang, thuMuc: instant ? folder : null,
    });
    const done = await runFix(plan, local);
    if (done?.outcome !== "succeeded") {
      if (done) revealResult();
      return;
    }
    if (instant) {
      fill(files, row(btn("Mở tệp DOCX", () => call("mo_file_ket_qua")),
        btn("Mở thư mục kết quả", () => call("mo_thu_muc_ket_qua"))));
      revealResult();
      return;
    }
    discardDraft();
    if (!container.isConnected || key !== draftKey()) {
      await invoke("bo_ban_nhap_word", {ma:id});
      return;
    }
    draft = {...await invoke("ban_nhap_word", {ma:id}), key, trang};
    fill(local);
    update();
  }
  function layoutView() {
    if (draft && draft.key !== draftKey()) discardDraft();
    wordNav.hidden = !draft?.pages;
    direct.hidden = !custom() || !!draft;
    sheet.classList.toggle("pw-page-image", custom() || mode.value === "pdfLayout");
    if (!custom()) { save.classList.add("pw-green"); return false; }
    save.disabled = !doc?.id || !picked.size || picked.size > 100;
    direct.disabled = save.disabled;
    save.textContent = draft ? "Lưu Word" : "Xem trước DOCX";
    save.classList.toggle("pw-green", !!draft);
    hint.textContent = !doc?.id ? "Mở PDF để dựng bản Word." :
      save.disabled ? "Chọn từ 1 đến 100 trang để dựng Word." :
      (mode.value === "pdfImage" ? "Giữ nguyên hình thức từng trang, không sửa được chữ." :
       mode.value === "pdfFlow" ? "Ưu tiên bảng và đoạn sửa được. Bản xem chỉ minh họa nội dung, có thể dồn trang." :
       mode.value === "pdfAI" ? "PaddleOCR đọc trang thiếu chữ. Lần đầu cần mạng để tải mô hình." :
       "Chữ ngang được tách thành hộp chữ. Nét vẽ và chữ xoay có thể nằm trong ảnh nền. Kiểm tra kích thước và dấu tiếng Việt trước khi dùng.") +
       " Dùng trang đã chọn từ PDF gốc, bỏ qua sửa chữ OCR. Không cần Microsoft Word.";
    summary.textContent = draft ? draft.message + (draft.pages ? " Bản xem tham khảo từ DOCX." : "") :
      (data ? "Đã đọc OCR. Chọn Chữ đã sửa để hiệu chỉnh văn bản." : "");
    if (draft?.pages) {
      if (lastSource !== page) {
        lastSource = page;
        const index = draft.trang.indexOf(page);
        if (index < 0 || index >= draft.pages) {
          renderKey = "";
          sheet.textContent = index < 0 ? "Trang gốc này chưa được chọn." : "Số trang đã thay đổi. Dùng mũi tên Word để xem.";
          wordCount.textContent = "Word · " + draft.pages + " trang";
          wordPage = 0;
          wordPrev.disabled = true;
          wordNext.disabled = false;
        } else showWord(index + 1);
      }
    } else {
      sheet.textContent = draft ? "Chưa xem được bản nháp. Bạn vẫn có thể lưu DOCX và mở bằng ứng dụng khác." :
        "Chọn Xem trước DOCX hoặc Xuất Word ngay để lưu thẳng ra tệp.";
    }
    return true;
  }
  function update() {
    const current = data?.pages[page - 1],
      total = doc?.pages || 0;
    range.disabled = !total;
    const selected = !!picked.size,
      canRead = isImage() || isPdf();
    tally.textContent = "Đã chọn " + picked.size + "/" + total;
    pageLabel.textContent = total ? "/ " + total : "/ —";
    jump.value = total ? page : "";
    jump.max = total;
    jump.disabled = !total;
    prev.disabled = !doc || page <= 1;
    next.disabled = page >= total;
    cards.forEach((card, i) => {
      card.classList.toggle("current", i + 1 === page);
      card.querySelector("input").checked = picked.has(i + 1);
    });
    open.disabled = busy;
    read.disabled = !canRead || (isPdf() && total > 100);
    reread.disabled = !data || !selected || !status?.tesseract;
    splitFormat.hidden = !isWord();
    const editable = isWord() && splitFormat.value === "docx";
    const format = editable ? "Word" : "PDF";
    extract.title = "Lưu các trang đã chọn thành một file " + format;
    separate.title = "Lưu mỗi trang đã chọn thành một file " + format;
    rotate.disabled = angle.disabled = !isPdf() || !selected;
    extract.disabled = !selected || !(isPdf() || (isWord() && doc?.id));
    separate.disabled = extract.disabled || picked.size > 500;
    addCurrent.disabled = rotate.disabled || merging.length >= 200;
    png.disabled = !doc?.id;
    pngAll.disabled = !doc?.id || total > 200;
    ext.disabled = !path || isImage();
    copy.disabled = !content().trim();
    for (const option of mode.options) {
      option.disabled =
        option.value === "wordToPdf"
          ? !isWord()
          : option.value.startsWith("pdf") && option.value !== "pdf"
            ? !isPdf()
            : !canRead;
    }
    mode.disabled = !canRead && !isWord();
    save.disabled = textExport() ? copy.disabled : mode.selectedOptions[0]?.disabled;
    save.textContent =
      mode.value === "txt" ? "Lưu TXT" : ["wordToPdf", "pdf"].includes(mode.value) ? "Xuất PDF" : "Xuất Word";
    edit.disabled = !current || (!textExport() && !custom());
    editor.hidden = !editing || edit.disabled;
    proof.hidden = !editor.hidden;
    preview.classList.toggle("active", editor.hidden);
    edit.classList.toggle("active", !editor.hidden);
    if (!editor.hidden && editor.value !== current.text) editor.value = current.text;
    hint.textContent = textExport()
      ? "Xuất nội dung đã sửa của trang đã tick, lưu cạnh tệp gốc. Hình cắt lưu riêng." +
        (mode.value === "mathtype" ? " Cần Word và MathType 7 với MathPage 64-bit. Mỗi công thức một dòng." : "")
      : isWord()
        ? "Chuyển toàn bộ tài liệu Word sang PDF."
        : "Chuyển toàn bộ PDF gốc bằng Word, bỏ qua dấu tick và sửa chữ. " +
          (mode.value === "pdfLayout"
            ? "Mỗi trang là một ảnh."
            : mode.value === "pdfMath"
              ? "Nhận phương trình đơn giản trên dòng riêng, không nhận công thức trong ảnh."
              : "Word tự dựng lại bố cục.");
    const bad = data?.pages.filter((p) => p.error || p.low || !p.text.trim()) || [];
    summary.textContent = data
      ? (bad.length
          ? "Cần kiểm tra trang " + bad.map((p) => p.number).join(", ")
          : data.summary || "Đã đọc chữ.") + (current?.error ? " · " + current.error : "")
      : isWord()
        ? "Có thể xuất PDF từ tệp Word gốc."
        : canRead
          ? "Bấm Đọc chữ (OCR) để nhận diện."
          : "";
    if (layoutView()) { /* Bản dựng có điều hướng trang riêng. */ }
    else if (mode.value === "pdfLayout" && !source.hidden)
      fill(sheet, el("img", { src: source.src, alt: "Bố cục trang gốc" }));
    else
      sheet.textContent = current
        ? current.text || "Trang này chưa có chữ."
        : "Nội dung nhận diện sẽ xuất hiện ở đây.";
    outText.textContent = editable
      ? "Tách Word cần Microsoft Word. Bảng, đầu trang và bố cục có thể thay đổi. Chọn PDF để giữ bản xem."
      : isWord() || isPdf() ? "Khi tách trang, bạn sẽ chọn thư mục lưu." : "";
    split.disabled = shadow.disabled = source.hidden;
    review.disabled = !bad.length;
    model.disabled = !ai.checked;
  }
  function resize(n) {
    zoom = Math.max(50, Math.min(300, n));
    zoomBtn.textContent = zoom === 100 ? "Vừa khung" : zoom + "%";
    wrap.className = "pw-wrap pw-z" + zoom;
  }
  async function show(n) {
    if (!doc || !Number.isInteger(n) || n < 1 || n > doc.pages) {
      update();
      return;
    }
    const id = ++seq;
    page = n;
    start = null;
    source.hidden = true;
    overlay.width = 0;
    blank.hidden = false;
    blank.textContent = "Đang dựng trang…";
    update();
    const thumb = cards[n - 1];
    if (thumb) strip.scrollLeft = thumb.offsetLeft - (strip.clientWidth - thumb.offsetWidth) / 2;
    try {
      const url =
        imageUrl ||
        cache.get(n) ||
        (doc.id ? await invoke("xem_trang", { ma: doc.id, trang: n, rong: 1500 }) : null);
      if (id !== seq) return;
      if (!url) {
        blank.textContent = "Không có bản xem trước. " + (doc.reason || "");
        return;
      }
      if (!cache.has(n) && cache.size >= 4) cache.delete(cache.keys().next().value);
      cache.set(n, url);
      source.src = url;
      originalUrl = source.src;
      shadow.textContent = "Khử bóng";
      source.hidden = false;
      blank.hidden = true;
      stage.scrollTop = stage.scrollLeft = 0;
      update();
    } catch (e) {
      if (id === seq) blank.textContent = errorText(e);
    }
  }
  jump.addEventListener("change", () => show(Number(jump.value)));
  jump.addEventListener("keydown", (e) => {
    if (e.key === "Enter") jump.blur();
  });
  stage.addEventListener("keydown", (e) => {
    if (!doc) return;
    const to = {
      ArrowLeft: page - 1,
      PageUp: page - 1,
      ArrowRight: page + 1,
      PageDown: page + 1,
      Home: 1,
      End: doc.pages,
    }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      show(to);
    }
  });
  function select(test) {
    picked = new Set(cards.map((_, i) => i + 1).filter(test));
    range.value = "";
    update();
  }
  function applyRange() {
    if (!doc || busy) return;
    if (!range.value.trim() || /^(all|tất cả|tat ca)$/i.test(range.value.trim())) return select(() => true);
    const set = new Set();
    for (const part of range.value.split(",")) {
      const match = part.trim().match(/^(\d+)(?:\s*-\s*(\d*))?$/);
      const from = Number(match?.[1]),
        to = match?.[2] === "" ? doc.pages : Number(match?.[2] ?? from);
      if (!match || from < 1 || to > doc.pages || to < from) {
        range.value = selection();
        return showMessage("Khoảng trang không hợp lệ", "Nhập số trang từ 1 đến " + doc.pages + ", ví dụ 1-3, 5.");
      }
      for (let i = from; i <= to; i++) set.add(i);
    }
    picked = set;
    show([...set][0]);
  }
  range.addEventListener("change", applyRange);
  range.addEventListener("keydown", (e) => {
    if (e.key === "Enter") applyRange();
  });
  function buildStrip() {
    observer?.disconnect();
    const opened = doc;
    let queue = Promise.resolve();
    observer = new IntersectionObserver(
      (entries) => {
        for (const item of entries)
          if (item.isIntersecting) {
            const img = item.target;
            observer.unobserve(img);
            queue = queue.then(async () => {
              if (opened !== doc || !img.isConnected) return;
              try {
                if (imageUrl) img.src = imageUrl;
                else if (opened.id)
                  img.src = await invoke("xem_trang", { ma: opened.id, trang: +img.dataset.n, rong: 130 });
              } catch {
                img.alt = "—";
              }
            });
          }
      },
      { root: strip },
    );
    cards = Array.from({ length: doc.pages }, (_, i) => {
      const n = i + 1,
        img = el("img", { "data-n": n, alt: "Trang " + n });
      const check = el("input", {
        type: "checkbox",
        "aria-label": "Chọn trang " + n,
        onChange: () => {
          check.checked ? picked.add(n) : picked.delete(n);
          range.value = "";
          update();
        },
      });
      observer.observe(img);
      return box(
        "thumb",
        check,
        btn([img, "Trang " + n], () => show(n)),
      );
    });
    fill(strip, cards);
    select(() => true);
  }
  async function choose() {
    if (
      busy ||
      (dirty &&
        !(await showModal("Mở tệp khác?", [el("p", {}, "Phần chữ đang sửa sẽ bị bỏ. Hãy lưu trước nếu cần.")])))
    )
      return;
    await task(async () => {
      const choice = await invoke("chon_file_xem");
      if (!choice) return;
      const [p, url] = choice;
      const image = /\.(png|jpe?g|bmp|tiff?)$/i.test(p);
      let opened;
      if (image) opened = { name: nameOf(p), pages: 1, reason: "Ảnh TIFF hoặc ảnh lớn vẫn có thể đọc chữ." };
      else {
        const done = await runRead("mo_file_xem", { duongDan: p }, local, "Mở tài liệu");
        if (done?.outcome === "cancelled") return;
        opened = done?.data;
        if (!opened) {
          opened = { name: nameOf(p), pages: 0, reason: done?.message || local.textContent };
          if (/\.pdf$/i.test(p)) {
            const info = await runRead("dem_trang_pdf", { cacDuongDan: [p] }, local, "Đếm trang");
            opened.pages = info?.data?.[0]?.pages || 0;
          }
        }
      }
      seq++;
      cache.clear();
      doc = opened;
      imageUrl = url;
      path = p;
      data = null;
      page = 1;
      dirty = editing = false;
      splitFormat.value = /\.docx?$/i.test(path) ? "docx" : "pdf";
      splitFormat.options[0].disabled = !/\.docx?$/i.test(path);
      mode.value = isWord() ? "wordToPdf" : isPdf() ? "pdfSmart" : "docx";
      range.value = "";
      label.textContent = doc.name;
      label.title = p;
      fill(crops);
      fill(files);
      fill(local);
      fill(stats);
      resize(100);
      note.textContent = doc.office
        ? doc.office + " đã tạo PDF tạm để xem."
        : doc.pages > 100
          ? "Tách tối đa 100 trang mỗi tệp để đọc OCR."
          : "";
      source.hidden = true;
      blank.hidden = false;
      blank.textContent = opened.reason || "Không có bản xem trước.";
      buildStrip();
      if (doc.pages) await show(1);
    });
  }
  async function recognize(again) {
    if (
      busy ||
      (dirty &&
        !(await showModal("Đọc lại chữ?", [
          el(
            "p",
            {},
            again
              ? "Chữ đã sửa của các trang đang tick sẽ được thay thế."
              : "Chữ đã sửa của toàn bộ tài liệu sẽ được thay thế.",
          ),
        ])))
    )
      return;
    await task(async () => {
      const done = again
        ? await runRead(
            "doc_lai_trang",
            { maQuet: data.token, cacTrang: numbers(), kieu: Number(language.value), boCuc: Number(layout.value) },
            local,
            "OCR lại trang đã chọn",
          )
        : await runRead(
            "doc_chu",
            {
              duongDan: path,
              kieu: Number(language.value),
              modelAi: ai.checked ? model.value.trim() || "qwen2.5vl:7b" : null,
            },
            local,
            "Nhận diện tài liệu",
          );
      if (!done?.data) return;
      const result = done.data;
      if (again) for (const p of result.pages) if (!picked.has(p.number)) p.text = data.pages[p.number - 1].text;
      data = result;
      editing = false;
      if (!again) dirty = false;
      if (!textExport() && !custom()) mode.value = "docx";
      if (!doc.pages) {
        doc.pages = data.pages.length;
        buildStrip();
        await show(1);
      }
      fill(local);
      fill(
        stats,
        el(
          "details",
          { class: "pw-more" },
          el("summary", {}, "Chi tiết OCR · " + data.pages.length + " trang"),
          box("hint", status?.reviewNote || "Kiểm tra lại chữ và số."),
          row(
            btn("Chọn trang cần kiểm tra", () =>
              select((n) => {
                const p = data.pages[n - 1];
                return p && (p.error || p.low || !p.text.trim());
              }),
            ),
            btn("Xem toàn bộ chữ", () =>
              showModal(
                "Nội dung tất cả trang",
                [el("textarea", { class: "pw-all", readonly: true }, data.pages.map((p) => p.text).join("\n\n"))],
                null,
              ),
            ),
          ),
          data.pages.map((p) =>
            btn(
              "Trang " +
                p.number +
                " · " +
                p.method +
                (p.forced ? " (OCR lại)" : "") +
                " · " +
                (p.confidence == null ? "—" : p.confidence + "%") +
                " · " +
                p.layerChars +
                " ký tự gốc · " +
                p.ocrWords +
                " từ OCR · bỏ " +
                p.duplicates +
                " chữ trùng · " +
                (p.error || p.reason || ""),
              () => show(p.number),
            ),
          ),
        ),
      );
      note.textContent = "Chọn ảnh nhỏ để xem và sửa từng trang.";
    });
  }
  async function exportDoc() {
    if (busy || save.disabled) return;
    await task(async () => {
      if (custom()) {
        if (!draft) return buildDraft();
        const folder = await invoke("chon_thu_muc");
        if (!folder) return;
        await write("luu_ban_nhap_word", {ma:draft.id, thuMuc:folder}, false, true);
        revealResult();
        return;
      }
      if (textExport())
        return write("xem_truoc_luu_chu_tai_lieu", {
          maQuet: data.token,
          dinhDang: mode.value,
          noiDung: content(),
        });
      if (isPdf()) {
        const result = await runRead("xem_truoc_pdf", { duongDan: path }, local, "Kiểm tra trước khi chuyển");
        const d = result?.data;
        if (!d) return;
        if (
          !(await showModal(
            "Chuyển toàn bộ PDF gốc?",
            [
              el("p", {}, d.summary),
              ...d.general.map((g) => el("p", {}, g)),
              ...d.warnings.map((w) => el("p", {}, "Trang " + w.page + ": " + w.text)),
              d.hasScanned ? el("p", {}, "Trang scan có thể chỉ hiện ảnh. Dùng OCR nếu muốn lấy chữ.") : null,
              el("p", {}, "Không áp dụng dấu tick và phần sửa chữ. Cần Microsoft Word."),
            ],
            "Tiếp tục",
          ))
        )
          return;
      }
      const folder = await invoke("chon_thu_muc");
      if (!folder) return;
      return write("xem_truoc_chuyen_word", { huong: mode.value, duongDan: path, thuMuc: folder }, true);
    });
  }
  editor.addEventListener("input", () => {
    data.pages[page - 1].text = editor.value;
    dirty = true;
    update();
  });
  mode.addEventListener("change", () => {
    editing = false;
    update();
  });
  ai.addEventListener("change", update);
  const overlay = el("canvas", { class: "pw-overlay" });
  const wrap = box("wrap", source, overlay);
  fill(stage, wrap, blank);
  const ctx = overlay.getContext("2d");
  function point(e) {
    const rect = overlay.getBoundingClientRect();
    return [
      Math.round(Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)) * overlay.width),
      Math.round(Math.max(0, Math.min(1, (e.clientY - rect.top) / rect.height)) * overlay.height),
    ];
  }
  overlay.addEventListener("pointerdown", (e) => {
    if (source.hidden || !source.naturalWidth || !source.complete || e.button !== 0) return;
    overlay.width = source.naturalWidth;
    overlay.height = source.naturalHeight;
    overlay.setPointerCapture(e.pointerId);
    start = point(e);
  });
  overlay.addEventListener("pointermove", (e) => {
    if (!start) return;
    const [x, y] = point(e);
    ctx.clearRect(0, 0, overlay.width, overlay.height);
    ctx.fillStyle = "#10b39b30";
    ctx.strokeStyle = "#008978";
    ctx.lineWidth = 4;
    ctx.fillRect(...start, x - start[0], y - start[1]);
    ctx.strokeRect(...start, x - start[0], y - start[1]);
  });
  overlay.addEventListener("pointercancel", () => {
    start = null;
    ctx.clearRect(0, 0, overlay.width, overlay.height);
  });
  overlay.addEventListener("pointerup", (e) => {
    if (!start) return;
    const [x, y] = point(e),
      [a, b] = start;
    start = null;
    ctx.clearRect(0, 0, overlay.width, overlay.height);
    const w = Math.abs(x - a),
      h = Math.abs(y - b);
    if (w < 12 || h < 12) return;
    addCut(Math.min(x, a), Math.min(y, b), w, h, false);
  });
  function addCut(x, y, w, h, auto) {
    const cut = el("canvas", { width: w, height: h });
    cut.getContext("2d").drawImage(source, x, y, w, h, 0, 0, w, h);
    const tile = box(
      "cut",
      cut,
      row(
        "Tr. " + page,
        btn("Sao chép ảnh", async () => {
          try {
            const blob = await new Promise((resolve) => cut.toBlob(resolve));
            await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
            note.textContent = "Đã sao chép ảnh. Dán vào Word bằng Ctrl + V.";
          } catch {
            note.textContent = "Không sao chép được ảnh. Hãy kiểm tra quyền bảng tạm.";
          }
        }),
        btn("×", () => tile.remove()),
      ),
    );
    if (auto) tile.dataset.auto = String(page);
    crops.prepend(tile);
  }
  // Estimate paper brightness from the upper decile of small tiles, interpolate across seams.
  function flattenPaper(pixels, w, h) {
    const step = Math.max(24, Math.round(w / 24)),
      cols = Math.ceil(w / step),
      rows = Math.ceil(h / step);
    const light = new Float32Array(cols * rows),
      hist = new Uint32Array(256);
    for (let y = 0; y < rows; y++)
      for (let x = 0; x < cols; x++) {
        hist.fill(0);
        let n = 0;
        for (let j = y * step; j < Math.min(h, (y + 1) * step); j += 2)
          for (let i = x * step; i < Math.min(w, (x + 1) * step); i += 2) {
            const k = 4 * (j * w + i);
            hist[(pixels[k] + 2 * pixels[k + 1] + pixels[k + 2]) >> 2]++;
            n++;
          }
        let v = 255,
          sum = 0;
        while (v > 0 && (sum += hist[v]) < n * 0.1) v--;
        light[y * cols + x] = Math.max(128, v);
      }
    for (let y = 0; y < h; y++) {
      const gy = Math.max(0, y / step - 0.5),
        a = Math.floor(gy) * cols,
        b = Math.min(a + cols, (rows - 1) * cols),
        ty = gy % 1;
      for (let x = 0; x < w; x++) {
        const gx = Math.max(0, x / step - 0.5),
          i = Math.floor(gx),
          j = Math.min(i + 1, cols - 1),
          tx = gx % 1;
        const bg =
          (1 - ty) * ((1 - tx) * light[a + i] + tx * light[a + j]) +
          ty * ((1 - tx) * light[b + i] + tx * light[b + j]);
        for (let k = 4 * (y * w + x), end = k + 3; k < end; k++) pixels[k] = Math.min(255, (pixels[k] * 258) / bg);
      }
    }
  }
  // Group nearby ink cells. Reject text lines, page borders and nested regions.
  function findFigures(pixels, w, h) {
    const cell = Math.max(3, Math.round(w / 300)),
      cols = Math.ceil(w / cell),
      rows = Math.ceil(h / cell);
    const mask = new Uint8Array(cols * rows),
      queue = new Int32Array(mask.length),
      regions = [];
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const k = 4 * (y * w + x);
        if (Math.min(pixels[k], pixels[k + 1], pixels[k + 2]) < 162)
          mask[Math.floor(y / cell) * cols + Math.floor(x / cell)] = 1;
      }
    for (let p = 0; p < mask.length; p++) {
      if (!mask[p]) continue;
      let left = cols,
        right = 0,
        top = rows,
        bottom = 0,
        tail = 1;
      queue[0] = p;
      mask[p] = 0;
      for (let q = 0; q < tail; q++) {
        const x = queue[q] % cols,
          y = Math.floor(queue[q] / cols);
        left = Math.min(left, x);
        right = Math.max(right, x);
        top = Math.min(top, y);
        bottom = Math.max(bottom, y);
        for (let j = Math.max(0, y - 1); j <= Math.min(rows - 1, y + 1); j++)
          for (let i = Math.max(0, x - 1); i <= Math.min(cols - 1, x + 1); i++) {
            const idx = j * cols + i;
            if (mask[idx]) {
              mask[idx] = 0;
              queue[tail++] = idx;
            }
          }
      }
      const rw = right - left + 1,
        rh = bottom - top + 1;
      if (
        rw < cols * 0.048 ||
        rh < cols * 0.045 ||
        rw * rh > mask.length * 0.84 ||
        tail < rw * rh * 0.055 ||
        rw > rh * 10
      )
        continue;
      regions.push([
        Math.max(0, (left - 1) * cell),
        Math.max(0, (top - 1) * cell),
        Math.min(w, (right + 2) * cell),
        Math.min(h, (bottom + 2) * cell),
      ]);
    }
    return regions
      .filter(
        ([x, y, r, b], idx) =>
          !regions.some(
            ([u, v, s, t], i) =>
              i !== idx && u <= x && v <= y && s >= r && t >= b && (u < x || v < y || s > r || t > b),
          ),
      )
      .sort((a, b) => a[1] - b[1])
      .slice(0, 24);
  }
  let originalUrl = "";
  function restorePage() {
    if (originalUrl) source.src = originalUrl;
    shadow.textContent = "Khử bóng";
    ctx.clearRect(0, 0, overlay.width, overlay.height);
  }
  function processPage(split) {
    if (source.hidden || !source.complete || !source.naturalWidth) {
      note.textContent = "Hãy mở và chờ trang hiển thị.";
      return;
    }
    if (!split && originalUrl !== source.src) {
      restorePage();
      note.textContent = "Đã hiện lại bản gốc.";
      return;
    }
    const w = source.naturalWidth,
      h = source.naturalHeight;
    if (w * h > 16000000) {
      note.textContent = "Trang quá lớn để xử lý ảnh.";
      return;
    }
    const canvas = el("canvas", { width: w, height: h }),
      paint = canvas.getContext("2d");
    paint.fillStyle = "white";
    paint.fillRect(0, 0, w, h);
    paint.drawImage(source, 0, 0);
    const frame = paint.getImageData(0, 0, w, h);
    if (!split || originalUrl === source.src) flattenPaper(frame.data, w, h);
    if (!split) {
      paint.putImageData(frame, 0, 0);
      source.src = canvas.toDataURL("image/png");
      shadow.textContent = "Hoàn tác khử bóng";
      note.textContent = "Đã làm sáng nền trang xem và các hình cắt tiếp theo. OCR và Word vẫn dùng tệp gốc.";
      return;
    }
    const boxes = findFigures(frame.data, w, h);
    for (const tile of crops.querySelectorAll("[data-auto]")) if (+tile.dataset.auto === page) tile.remove();
    overlay.width = w;
    overlay.height = h;
    ctx.strokeStyle = "#008978";
    ctx.lineWidth = 4;
    for (const [x, y, r, b] of boxes) {
      addCut(x, y, r - x, b - y, true);
      ctx.strokeRect(x, y, r - x, b - y);
    }
    note.textContent = boxes.length
      ? "Đã tách " + boxes.length + " vùng ở trang " + page + ". Kiểm tra hình bên dưới, bấm × để bỏ vùng thừa."
      : "Chưa tìm thấy hình rõ ràng. Kéo chuột trên trang để cắt thủ công.";
  }
  const shadow = btn("Khử bóng", () => processPage(false));
  const split = btn("Tự tách hình", () => processPage(true), "pw-blue");
  const review = btn("Soát lỗi", () => {
    const bad = data.pages.filter((p) => p.low || p.error || !p.text.trim());
    if (bad.length) show((bad.find((p) => p.number > page) || bad[0]).number);
  });
  const controls = box("tools", open, splitFormat, extract, separate, angle, rotate, toggleMerge, statusBox);
  const workspace = box(
    "workspace",
    controls,
    outText,
    mergeArea,
    box(
      "grid",
      box(
        "panel",
        box("head", el("strong", {}, "Tệp gốc"), label),
        row(
          tally,
          btn("Chọn hết", () => select(() => true)),
          btn("Bỏ hết", () => select(() => false)),
          btn("Đảo chọn", () => select((n) => !picked.has(n))),
          range,
          btn("Áp dụng", applyRange),
        ),
        strip,
        row(
          prev,
          jump,
          pageLabel,
          next,
          btn("−", () => resize(zoom - 25)),
          zoomBtn,
          btn("+", () => resize(zoom + 25)),
          split,
          shadow,
        ),
        note,
        stage,
        box(
          "hint",
          "Bấm ảnh nhỏ để xem, tick để chọn trang. Kéo trên bản gốc để cắt hình. Khử bóng chỉ áp dụng cho ảnh xem và hình cắt.",
        ),
        crops,
        row(png, pngAll, ext),
        box("hint", "Ảnh PNG lưu cạnh tệp gốc, tối đa 200 trang. Word, Excel và PowerPoint cần Office để xem."),
      ),
      box(
        "panel",
        box("head", el("strong", {}, "Kết quả & xuất tệp"), row(preview, edit)),
        row(read, reread, review),
        ocrOptions,
        summary,
        row(mode, direct, save, copy),
        hint,
        wordNav,
        proof,
        editor,
        stats,
      ),
    ),
  );
  const wrapper = box("studio", local, files, workspace);
  wrapper.addEventListener("leave", discardDraft);
  container.append(wrapper, jobs);
  drawMerge();
  resize(100);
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

// ---------- Cá nhân & Đám mây: Khóa bảo mật + Dọn dẹp kho GitHub ----------

function formatBytesVi(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024 * 1024) return (n / (1024 * 1024 * 1024)).toFixed(2) + " GB";
  if (n >= 1024 * 1024) return (n / (1024 * 1024)).toFixed(2) + " MB";
  if (n >= 1024) return (n / 1024).toFixed(1) + " KB";
  return n + " B";
}

function formatDateShort(iso) {
  if (!iso) return "—";
  return String(iso).slice(0, 10);
}

/**
 * Cổng khóa bảo mật dùng chung cho nhóm "Cá nhân & Đám mây".
 * - Chưa thiết lập: form tạo Tên đăng nhập + Mật khẩu (nhập 2 lần).
 * - Đang khóa: form đăng nhập.
 * - Đã mở khóa: thanh công cụ (tên user, Đổi mật khẩu, Khóa ngay) + gọi `renderBody(body, status)`.
 */
function renderVaultGate(container, renderBody) {
  const host = el("div", {});
  container.append(host);

  async function refresh() {
    fill(host, el("div", { class: "card" }, el("p", {}, "Đang kiểm tra trạng thái khóa bảo mật...")));
    let st;
    try {
      st = await invoke("trang_thai_khoa");
    } catch (e) {
      fill(host, el("div", { class: "note bad" }, "Không đọc được trạng thái khóa: " + errorText(e)));
      return;
    }

    if (!st.configured) {
      renderSetupForm(st);
    } else if (!st.unlocked) {
      renderLoginForm(st);
    } else {
      renderUnlocked(st);
    }
  }

  function renderSetupForm() {
    const userIn = el("input", { type: "text", placeholder: "Ví dụ: admin", autocomplete: "username" });
    const passIn = el("input", { type: "password", placeholder: "Ít nhất 4 ký tự", autocomplete: "new-password" });
    const confirmIn = el("input", { type: "password", placeholder: "Nhập lại mật khẩu", autocomplete: "new-password" });
    const msg = el("div", {});

    const submit = async () => {
      fill(msg);
      try {
        await invoke("thiet_lap_khoa", {
          tenDangNhap: userIn.value,
          matKhau: passIn.value,
          nhapLai: confirmIn.value,
        });
        await refresh();
      } catch (e) {
        fill(msg, el("div", { class: "note bad" }, errorText(e)));
      }
    };

    const form = el("form", { onSubmit: (e) => { e.preventDefault(); submit(); } },
      el("div", { class: "card" },
        el("h3", {}, "Thiết lập khóa bảo mật lần đầu"),
        el("p", { class: "hint" },
          "Mật khẩu được băm nhiều vòng bằng SHA-256 kèm muối ngẫu nhiên và chỉ lưu cục bộ trên máy này (%ProgramData%\\PCTool\\vault-auth.json). Nếu quên mật khẩu, bạn cần xóa file khóa cục bộ để thiết lập lại."),
        el("div", { class: "field" }, el("label", {}, "Tên đăng nhập"), userIn),
        el("div", { class: "field" }, el("label", {}, "Mật khẩu"), passIn),
        el("div", { class: "field" }, el("label", {}, "Nhập lại mật khẩu"), confirmIn),
        msg,
        el("div", { class: "row" },
          el("button", { type: "submit", class: "primary" }, "Tạo khóa & Mở"))));
    fill(host, form);
  }

  function renderLoginForm(st) {
    const userIn = el("input", {
      type: "text",
      value: st.username || "",
      placeholder: "Tên đăng nhập",
      autocomplete: "username",
    });
    const passIn = el("input", { type: "password", placeholder: "Mật khẩu", autocomplete: "current-password" });
    const msg = el("div", {});

    const submit = async () => {
      fill(msg);
      try {
        await invoke("mo_khoa", { tenDangNhap: userIn.value, matKhau: passIn.value });
        await refresh();
      } catch (e) {
        fill(msg, el("div", { class: "note bad" }, errorText(e)));
      }
    };

    const form = el("form", { onSubmit: (e) => { e.preventDefault(); submit(); } },
      el("div", { class: "card" },
        el("h3", {}, "Mở khóa khu vực Cá nhân & Đám mây"),
        el("p", { class: "hint" }, "Chỉ mở khóa cho phiên chạy này; tắt app là tự động khóa lại."),
        el("div", { class: "field" }, el("label", {}, "Tên đăng nhập"), userIn),
        el("div", { class: "field" }, el("label", {}, "Mật khẩu"), passIn),
        msg,
        el("div", { class: "row" },
          el("button", { type: "submit", class: "primary" }, "Mở khóa"))));
    fill(host, form);
  }

  function renderUnlocked(st) {
    const changeBox = el("div", { hidden: true });
    const oldIn = el("input", { type: "password", placeholder: "Mật khẩu hiện tại" });
    const newIn = el("input", { type: "password", placeholder: "Mật khẩu mới (ít nhất 4 ký tự)" });
    const cfmIn = el("input", { type: "password", placeholder: "Nhập lại mật khẩu mới" });
    const changeMsg = el("div", {});

    const savePass = async () => {
      fill(changeMsg);
      try {
        const res = await invoke("doi_mat_khau_khoa", {
          matKhauCu: oldIn.value,
          matKhauMoi: newIn.value,
          nhapLai: cfmIn.value,
        });
        oldIn.value = "";
        newIn.value = "";
        cfmIn.value = "";
        fill(changeMsg, el("div", { class: "note ok" }, res));
      } catch (e) {
        fill(changeMsg, el("div", { class: "note bad" }, errorText(e)));
      }
    };

    changeBox.append(el("div", { class: "card" },
      el("h3", {}, "Đổi mật khẩu khóa bảo mật"),
      el("div", { class: "field" }, el("label", {}, "Mật khẩu hiện tại"), oldIn),
      el("div", { class: "field" }, el("label", {}, "Mật khẩu mới"), newIn),
      el("div", { class: "field" }, el("label", {}, "Nhập lại mật khẩu mới"), cfmIn),
      changeMsg,
      el("div", { class: "row" },
        el("button", { type: "button", class: "primary", onClick: savePass }, "Lưu mật khẩu mới"),
        el("button", { type: "button", onClick: () => { changeBox.hidden = true; } }, "Đóng"))));

    const bar = el("div", { class: "card row" },
      el("span", { class: "strong" }, "Đã mở khóa: " + (st.username || "")),
      el("button", { type: "button", onClick: () => { changeBox.hidden = !changeBox.hidden; } }, "Đổi mật khẩu"),
      el("button", {
        type: "button",
        onClick: async () => {
          await invoke("khoa_ngay");
          await refresh();
        },
      }, "Khóa ngay"));

    const body = el("div", {});
    fill(host, bar, changeBox, body);
    renderBody(body, st, refresh);
  }

  refresh();
}

function renderGitHub(container) {
  renderVaultGate(container, (body, initialStatus, refreshGate) => {
    let vaultStatus = initialStatus;
    let scanReport = null;
    let selectedRepoName = null;
    let selectedReleases = new Set();
    let selectedArtifacts = new Set();
    let currentWarning = null;

    const tokenIn = el("input", {
      type: "password",
      placeholder: "Dán GitHub Token (Fine-grained PAT có quyền Releases & Actions)...",
    });
    const saveDpapiCb = el("input", { type: "checkbox" });
    if (!vaultStatus.dpapiSupported) saveDpapiCb.disabled = true;

    const tokenStatus = el("div", {});
    const jobBox = el("div", {});
    const reposBox = el("div", {});
    const detailBox = el("div", {});

    function updateTokenStatus() {
      const parts = [];
      if (vaultStatus.hasSessionGithubToken) parts.push("Đã có Token trong RAM của phiên này.");
      else parts.push("Chưa có Token trong phiên này.");
      if (vaultStatus.hasSavedGithubToken) parts.push("Đã lưu bản mã hóa (Windows DPAPI) trên máy.");
      fill(tokenStatus, el("p", { class: "hint" }, parts.join(" ")));
    }

    async function applyToken() {
      try {
        vaultStatus = await invoke("luu_token_github", {
          token: tokenIn.value,
          luuMaHoa: !!saveDpapiCb.checked,
        });
        tokenIn.value = "";
        updateTokenStatus();
        await showMessage("Đã kết nối", "Đã nạp GitHub Token cho phiên này.");
      } catch (e) {
        await showMessage("Token không hợp lệ", errorText(e));
      }
    }

    async function clearToken() {
      try {
        vaultStatus = await invoke("xoa_token_github");
        scanReport = null;
        selectedRepoName = null;
        updateTokenStatus();
        fill(reposBox);
        fill(detailBox);
      } catch (e) {
        await showMessage("Không xóa được token", errorText(e));
      }
    }

    async function startScan() {
      fill(jobBox);
      try {
        const jobId = await invoke("quet_github");
        const ev = await watchJob(jobId, jobBox, "Quét tất cả kho GitHub");
        if (ev && ev.data) {
          scanReport = ev.data;
          renderReposTable();
          if (selectedRepoName) {
            const stillThere = scanReport.repos.find((r) => r.full_name === selectedRepoName);
            if (stillThere) selectRepo(stillThere);
            else {
              selectedRepoName = null;
              fill(detailBox);
            }
          }
        }
      } catch (e) {
        await showMessage("Không quét được", errorText(e));
      }
    }

    function renderReposTable() {
      if (!scanReport) {
        fill(reposBox);
        return;
      }
      const summary = el("p", { class: "hint" },
        "Tổng cộng: " + scanReport.repos.length + " kho · " +
        scanReport.total_releases + " Releases (" + formatBytesVi(scanReport.total_release_bytes) + ") · " +
        scanReport.total_artifacts + " Artifacts (" + formatBytesVi(scanReport.total_artifact_bytes) + ").");

      const rows = scanReport.repos.map((r) => {
        const vis = r.private ? "Riêng tư" : "Công khai";
        const relInfo = r.release_count + " bản · " + formatBytesVi(r.release_total_bytes) +
          (r.release_count > 0
            ? " (" + formatDateShort(r.release_oldest_date) + " → " + formatDateShort(r.release_newest_date) + ")"
            : "");
        const artInfo = r.artifact_count + " bản · " + formatBytesVi(r.artifact_total_bytes) +
          (r.artifact_count > 0
            ? " (" + formatDateShort(r.artifact_oldest_date) + " → " + formatDateShort(r.artifact_newest_date) + ")"
            : "");
        return el("tr", {},
          el("td", {},
            el("strong", {}, r.full_name),
            " ",
            el("span", { class: "hint" }, "[" + vis + "]"),
            r.is_self_update_repo ? el("span", { class: "note warn" }, " Tự cập nhật") : null),
          el("td", {}, relInfo),
          el("td", {}, artInfo),
          el("td", {},
            el("button", {
              type: "button",
              class: selectedRepoName === r.full_name ? "primary" : "",
              onClick: () => selectRepo(r),
            }, "Chọn dọn")));
      });

      const table = el("table", { class: "table" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Kho"),
          el("th", {}, "Releases"),
          el("th", {}, "Artifacts"),
          el("th", {}, ""))),
        el("tbody", {}, rows));

      fill(reposBox, el("div", { class: "card" }, el("h3", {}, "Danh sách kho GitHub"), summary, table));
    }

    function selectRepo(repo) {
      selectedRepoName = repo.full_name;
      selectedReleases = new Set();
      selectedArtifacts = new Set();
      currentWarning = null;
      renderReposTable();
      renderRepoDetail(repo);
    }

    function renderRepoDetail(repo) {
      const keepRelIn = el("input", { type: "number", min: "0", value: repo.is_self_update_repo ? "2" : "1" });
      const keepArtIn = el("input", { type: "number", min: "0", value: "0" });
      const warnBox = el("div", {});
      const listBox = el("div", {});

      function updateWarning() {
        const allRelSelected = repo.is_self_update_repo && repo.releases.length > 0 &&
          selectedReleases.size === repo.releases.length;
        const msg = currentWarning || (allRelSelected
          ? "CẢNH BÁO NGUY HIỂM: Bạn đang chọn xóa toàn bộ Releases của kho PC-Tool-Rust! Điều này sẽ làm hỏng tính năng Tự cập nhật của app."
          : null);
        fill(warnBox, msg ? el("div", { class: "note bad" }, msg) : null);
      }

      function renderLists() {
        updateWarning();
        const relItems = repo.releases.length === 0
          ? el("p", { class: "hint" }, "Không có Release nào.")
          : el("div", {}, repo.releases.map((r) => {
              const cb = el("input", {
                type: "checkbox",
                checked: selectedReleases.has(r.id),
                onChange: () => {
                  if (cb.checked) selectedReleases.add(r.id);
                  else selectedReleases.delete(r.id);
                  currentWarning = null;
                  updateWarning();
                },
              });
              return el("label", { class: "check-row" },
                cb,
                " ",
                el("strong", {}, r.tag_name || ("#" + r.id)),
                r.name && r.name !== r.tag_name ? " — " + r.name : "",
                " · " + formatDateShort(r.published_at || r.created_at) +
                " · " + r.assets_count + " file (" + formatBytesVi(r.total_assets_bytes) + ")");
            }));

        const artItems = repo.artifacts.length === 0
          ? el("p", { class: "hint" }, "Không có Artifact nào.")
          : el("div", {}, repo.artifacts.map((a) => {
              const cb = el("input", {
                type: "checkbox",
                checked: selectedArtifacts.has(a.id),
                onChange: () => {
                  if (cb.checked) selectedArtifacts.add(a.id);
                  else selectedArtifacts.delete(a.id);
                },
              });
              return el("label", { class: "check-row" },
                cb,
                " ",
                el("strong", {}, a.name),
                " (#" + a.id + ") · " + formatDateShort(a.created_at) +
                " · " + formatBytesVi(a.size_in_bytes) +
                (a.expired ? " [Hết hạn]" : ""));
            }));

        fill(listBox,
          el("h4", {}, "Releases (" + repo.releases.length + ")"),
          relItems,
          el("h4", {}, "Actions Artifacts (" + repo.artifacts.length + ")"),
          artItems);
      }

      async function applySuggestion() {
        const keepRel = Math.max(0, parseInt(keepRelIn.value, 10) || 0);
        const keepArt = Math.max(0, parseInt(keepArtIn.value, 10) || 0);
        try {
          const s = await invoke("goi_y_don_github", {
            kho: repo.full_name,
            giuReleases: keepRel,
            giuArtifacts: keepArt,
          });
          selectedReleases = new Set(s.release_ids_to_delete);
          selectedArtifacts = new Set(s.artifact_ids_to_delete);
          currentWarning = s.danger_warning || null;
          renderLists();
        } catch (e) {
          await showMessage("Không tính được gợi ý", errorText(e));
        }
      }

      async function deleteSelected() {
        const relIds = Array.from(selectedReleases);
        const artIds = Array.from(selectedArtifacts);
        if (relIds.length === 0 && artIds.length === 0) {
          await showMessage("Chưa chọn mục nào", "Hãy bấm Áp dụng gợi ý hoặc tự tick các Release/Artifact cần xóa.");
          return;
        }
        try {
          const preview = await invoke("xem_truoc_xoa_github", {
            kho: repo.full_name,
            releaseIds: relIds,
            artifactIds: artIds,
          });
          const done = await runFix(preview, jobBox);
          if (done && done.success) {
            await startScan();
          }
        } catch (e) {
          await showMessage("Chưa xóa được", errorText(e));
        }
      }

      const warns = (repo.warnings || []).map((w) => el("div", { class: "note warn" }, w));
      fill(detailBox, el("div", { class: "card" },
        el("h3", {}, "Dọn dẹp kho: " + repo.full_name),
        warns,
        el("div", { class: "row" },
          el("label", {}, "Giữ lại Releases mới nhất: ", keepRelIn),
          el("label", {}, "Giữ lại Artifacts mới nhất: ", keepArtIn),
          el("button", { type: "button", onClick: applySuggestion }, "Áp dụng gợi ý")),
        warnBox,
        listBox,
        el("div", { class: "row" },
          el("button", { type: "button", class: "primary", onClick: deleteSelected }, "Xóa vĩnh viễn các mục đã chọn"))));

      renderLists();
    }

    updateTokenStatus();
    const tokenCard = el("div", { class: "card" },
      el("h3", {}, "Kết nối GitHub"),
      el("p", { class: "hint" },
        "Dùng GitHub Fine-grained PAT (quyền đọc/xóa Releases và Actions). Token chỉ giữ trong RAM hoặc mã hóa bằng Windows DPAPI nếu bạn chọn lưu."),
      el("div", { class: "field" }, el("label", {}, "GitHub Token"), tokenIn),
      el("label", { class: "check-row" },
        saveDpapiCb,
        " Lưu mã hóa trên máy này bằng Windows DPAPI (đỡ phải dán lại mỗi lần mở app)"),
      tokenStatus,
      el("div", { class: "row" },
        el("button", { type: "button", class: "primary", onClick: applyToken }, "Nạp Token"),
        el("button", { type: "button", onClick: startScan }, "Quét tất cả kho"),
        el("button", { type: "button", onClick: clearToken }, "Xóa Token")));

    body.append(tokenCard, jobBox, reposBox, detailBox);
  });
}

// ---------- Trang Dọn dẹp Gmail (Có khóa Vault) ----------

function renderGmail(container) {
  renderVaultGate(container, (body) => {
    const authCard = el("div", { class: "card" });
    const keepCard = el("div", { class: "card" });
    const scanCard = el("div", { class: "card" });
    const jobs = el("div", {});
    const resultBox = el("div", {});
    body.append(authCard, keepCard, scanCard, jobs, resultBox);

    let status = null;
    let report = null;
    let running = false;
    let currentScope = "inbox";
    let pageIndex = 0;
    let pageTokens = [null];
    const selected = new Map(); // id -> subject

    const scopeSel = el("select", {
      onChange: () => {
        currentScope = scopeSel.value;
      },
    },
      el("option", { value: "inbox" }, "Hộp thư đến (Inbox) — 100 thư/lần"),
      el("option", { value: "all" }, "Tất cả hộp thư (trừ Thùng rác & Spam)"),
      el("option", { value: "unread" }, "Thư chưa đọc"),
      el("option", { value: "promotions" }, "Quảng cáo / Khuyến mãi"),
      el("option", { value: "social" }, "Thông báo mạng xã hội"),
      el("option", { value: "newsletters" }, "Bản tin có nút Hủy đăng ký"),
      el("option", { value: "large" }, "Thư đính kèm nặng (>5 MB)"),
      el("option", { value: "spam" }, "Thư rác (Spam)"));
    const keywordInput = el("input", {
      type: "text",
      placeholder: "Lọc thêm người gửi / tiêu đề (tùy chọn, vd: shopee)...",
      autocomplete: "off",
      onKeydown: (e) => {
        if (e.key === "Enter" && !running && status && status.connected) {
          void scanMailbox(0, true);
        }
      },
    });

    function fmtSize(n) {
      if (!n || n <= 0) return "";
      if (n >= 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + " MB";
      if (n >= 1024) return Math.max(1, Math.round(n / 1024)) + " KB";
      return n + " B";
    }

    function setBusy(b) {
      running = b;
      drawScanControls();
      if (report) drawReport();
    }

    async function refreshStatus() {
      try {
        status = await invoke("trang_thai_gmail");
      } catch (e) {
        authCard.replaceChildren(el("div", { class: "note bad" }, errorText(e)));
        return;
      }
      drawAuth();
      drawKeep();
      drawScanControls();
    }

    async function scanMailbox(targetIdx, resetStack) {
      if (running || !(status && status.connected)) return;
      if (resetStack) {
        pageTokens = [null];
        targetIdx = 0;
      }
      const token = pageTokens[targetIdx] || null;
      setBusy(true);
      selected.clear();
      jobs.replaceChildren();
      resultBox.replaceChildren();
      const done = await runRead("quet_gmail", {
        phamVi: scopeSel.value || "inbox",
        tuKhoa: keywordInput.value.trim() || null,
        pageToken: token,
      }, jobs, "Quét hộp thư Gmail (100 thư/lần)");
      running = false;
      if (done && done.data) {
        jobs.replaceChildren();
        report = done.data;
        currentScope = report.scope || scopeSel.value || "inbox";
        pageIndex = targetIdx;
        if (report.nextPageToken) {
          pageTokens[targetIdx + 1] = report.nextPageToken;
        } else {
          pageTokens.length = targetIdx + 1;
        }
        drawScanControls();
        drawReport();
      } else {
        drawScanControls();
      }
    }

    async function trashSelected() {
      if (running || !(status && status.connected) || selected.size === 0) return;
      const ids = [...selected.keys()];
      const tieuDeMau = [...selected.values()].slice(0, 8);
      const done = await previewAndRun("xem_truoc_chuyen_thung_gmail", { ids, tieuDeMau }, jobs, setBusy);
      if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
        const removedSet = new Set(ids);
        selected.clear();
        if (report && Array.isArray(report.messages)) {
          report.messages = report.messages.filter((m) => !removedSet.has(m.id));
          if (Array.isArray(report.topSenders)) {
            report.topSenders = report.topSenders
              .map((s) => {
                const remain = (s.messageIds || []).filter((id) => !removedSet.has(id));
                return { ...s, messageIds: remain, count: remain.length };
              })
              .filter((s) => s.count > 0);
          }
          report.trashEstimate = (report.trashEstimate || 0) + ids.length;
        }
        drawScanControls();
        if (report) drawReport();
        jobs.append(el("p", { class: "hint" },
          "Đã chuyển " + ids.length + " thư vào Thùng rác Gmail. Bấm \"Quét hộp thư (100 thư/lần)\" hoặc \"100 thư tiếp theo →\" để tải thêm."));
      }
    }

    function drawAuth() {
      if (status && status.connected) {
        const logoutBtn = el("button", {
          type: "button",
          onClick: async () => {
            try {
              await invoke("dang_xuat_gmail");
              report = null;
              pageIndex = 0;
              pageTokens = [null];
              selected.clear();
              resultBox.replaceChildren();
              await refreshStatus();
            } catch (e) {
              jobs.replaceChildren(el("div", { class: "note bad" }, errorText(e)));
            }
          },
        }, "Đăng xuất / Xóa token");
        authCard.replaceChildren(
          el("h3", {}, "Kết nối Gmail"),
          el("p", {}, "Đang kết nối tài khoản: ", el("strong", {}, status.email || "(không rõ)")),
          el("div", { class: "row" }, logoutBtn));
        return;
      }

      const cid = el("input", { type: "text", placeholder: "Google OAuth Client ID", autocomplete: "off" });
      const csec = el("input", { type: "password", placeholder: "Google OAuth Client Secret", autocomplete: "off" });
      const loginBtn = el("button", {
        type: "button",
        class: "primary",
        onClick: async () => {
          setBusy(true);
          jobs.replaceChildren();
          const done = await runRead("dang_nhap_gmail", {
            clientId: cid.value.trim(),
            clientSecret: csec.value.trim(),
          }, jobs, "Đăng nhập Gmail");
          setBusy(false);
          if (done && done.data) {
            jobs.replaceChildren();
            await refreshStatus();
          }
        },
      }, "Đăng nhập Gmail");

      authCard.replaceChildren(
        el("h3", {}, "Kết nối Gmail (OAuth2)"),
        el("p", {}, "Dùng chung Client ID & Client Secret trên Google Cloud (nhớ bật thêm Gmail API và thêm Gmail của bạn vào Test users). " +
          "Token được mã hóa bằng Windows DPAPI trên máy này."),
        el("div", { class: "row" }, cid, csec, loginBtn));
    }

    function drawKeep() {
      const ta = el("textarea", {
        rows: "2",
        placeholder: "Ví dụ: @vietcombank.com.vn, boss@congty.vn (ngăn cách bằng dấu phẩy hoặc xuống dòng)",
      });
      ta.value = (status && status.keepList ? status.keepList : []).join(", ");
      const msg = el("div", {});
      const saveBtn = el("button", {
        type: "button",
        onClick: async () => {
          msg.replaceChildren();
          try {
            const saved = await invoke("luu_giu_lai_gmail", { danhSach: [ta.value] });
            if (status) status.keepList = saved;
            msg.replaceChildren(el("div", { class: "note ok" }, "Đã lưu " + saved.length + " mục giữ lại."));
          } catch (e) {
            msg.replaceChildren(el("div", { class: "note bad" }, errorText(e)));
          }
        },
      }, "Lưu danh sách giữ lại");
      keepCard.replaceChildren(
        el("h3", {}, "Danh sách người gửi luôn giữ lại"),
        el("p", { class: "hint" }, "Các địa chỉ / tên miền dưới đây sẽ luôn được đánh dấu \"Giữ\" để tránh chọn xóa nhầm."),
        ta,
        el("div", { class: "row" }, saveBtn),
        msg);
    }

    function drawScanControls() {
      const connected = !!(status && status.connected);
      scopeSel.disabled = running || !connected;
      keywordInput.disabled = running || !connected;

      const scanBtn = el("button", {
        type: "button",
        class: "primary",
        disabled: running || !connected,
        onClick: () => void scanMailbox(0, true),
      }, "Quét hộp thư (100 thư/lần)");

      const trashBtn = el("button", {
        type: "button",
        disabled: running || !connected || selected.size === 0,
        onClick: () => void trashSelected(),
      }, "Chuyển vào Thùng rác (" + selected.size + " thư)");

      const emptyBtn = el("button", {
        type: "button",
        class: "danger",
        disabled: running || !connected,
        onClick: async () => {
          const done = await previewAndRun("xem_truoc_don_thung_gmail", {}, jobs, setBusy);
          if (done && done.outcome !== "simulated" && done.outcome !== "blocked") {
            if (report) report.trashEstimate = 0;
            drawScanControls();
            jobs.append(el("p", { class: "hint" }, "Đã dọn sạch Thùng rác Gmail."));
          }
        },
      }, "Dọn sạch Thùng rác Gmail (xóa vĩnh viễn)");

      const summaryText = report
        ? ((report.scopeTitle || "Hộp thư") + ": đang hiện " + (report.messages ? report.messages.length : 0) +
          " thư (Trang " + (pageIndex + 1) + " · ước tính ~" + (report.totalEstimate || 0) +
          " thư) · Thùng rác Gmail: ~" + (report.trashEstimate || 0) + " thư.")
        : "Chọn hộp thư muốn quét (mặc định Hộp thư đến) rồi bấm \"Quét hộp thư (100 thư/lần)\" để xem 100 thư mỗi trang và chọn xóa.";

      scanCard.replaceChildren(
        el("h3", {}, "Quét hộp thư & Dọn dẹp Gmail"),
        el("p", { class: "hint" }, summaryText),
        el("div", { class: "row" }, scopeSel, keywordInput),
        el("div", { class: "row" }, scanBtn, trashBtn, emptyBtn),
        confirmHint());
    }

    function buildPagerBar(msgs) {
      const hasPrev = pageIndex > 0;
      const hasNext = !!(report && report.nextPageToken);
      const startNum = pageIndex * 100 + 1;
      const endNum = pageIndex * 100 + msgs.length;
      return el("div", { class: "row" },
        el("button", {
          type: "button",
          disabled: running || !hasPrev,
          onClick: () => void scanMailbox(pageIndex - 1, false),
        }, "← 100 thư trước"),
        el("strong", {}, msgs.length > 0
          ? ("Trang " + (pageIndex + 1) + " (thư " + startNum + "–" + endNum + ")")
          : ("Trang " + (pageIndex + 1) + " (0 thư)")),
        el("button", {
          type: "button",
          class: hasNext ? "primary" : null,
          disabled: running || !hasNext,
          onClick: () => void scanMailbox(pageIndex + 1, false),
        }, "100 thư tiếp theo →"));
    }

    function drawReport() {
      if (!report) return;
      const msgs = Array.isArray(report.messages) ? report.messages : [];
      resultBox.replaceChildren();
      tabbed(resultBox, [
        {
          name: "Hộp thư (" + msgs.length + " thư · Trang " + (pageIndex + 1) + ")",
          render: (tab) => {
            const selectable = msgs.filter((m) => !m.protected);
            const selectableNoStar = selectable.filter((m) => !m.starred);
            const allSelected = selectable.length > 0 && selectable.every((m) => selected.has(m.id));

            const pickAllBtn = el("button", {
              type: "button",
              disabled: running || selectable.length === 0,
              onClick: () => {
                for (const m of selectable) selected.set(m.id, (m.fromEmail || m.from) + ": " + m.subject);
                drawScanControls();
                drawReport();
              },
            }, "Chọn cả trang (" + selectable.length + " thư)");

            const pickNoStarBtn = el("button", {
              type: "button",
              disabled: running || selectableNoStar.length === 0,
              onClick: () => {
                selected.clear();
                for (const m of selectableNoStar) selected.set(m.id, (m.fromEmail || m.from) + ": " + m.subject);
                drawScanControls();
                drawReport();
              },
            }, "Chọn nhanh trừ gắn sao (" + selectableNoStar.length + " thư)");

            const clearSelBtn = el("button", {
              type: "button",
              disabled: running || selected.size === 0,
              onClick: () => {
                selected.clear();
                drawScanControls();
                drawReport();
              },
            }, "Bỏ chọn (" + selected.size + ")");

            const masterChk = el("input", {
              type: "checkbox",
              checked: allSelected,
              disabled: running || selectable.length === 0,
              title: "Chọn / bỏ chọn toàn bộ thư trên trang này (trừ danh sách giữ lại)",
              onChange: (e) => {
                if (e.target.checked) {
                  for (const m of selectable) selected.set(m.id, (m.fromEmail || m.from) + ": " + m.subject);
                } else {
                  for (const m of selectable) selected.delete(m.id);
                }
                drawScanControls();
                drawReport();
              },
            });

            const bottomTrashBtn = el("button", {
              type: "button",
              class: "primary",
              disabled: running || selected.size === 0,
              onClick: () => void trashSelected(),
            }, "Chuyển vào Thùng rác (" + selected.size + " thư)");

            function syncSelectionUi() {
              const allNow = selectable.length > 0 && selectable.every((m) => selected.has(m.id));
              masterChk.checked = allNow;
              clearSelBtn.textContent = "Bỏ chọn (" + selected.size + ")";
              clearSelBtn.disabled = running || selected.size === 0;
              bottomTrashBtn.textContent = "Chuyển vào Thùng rác (" + selected.size + " thư)";
              bottomTrashBtn.disabled = running || selected.size === 0;
              drawScanControls();
            }

            const box = el("div", { class: "card" },
              el("h4", {}, (report.scopeTitle || "Hộp thư") + " — hiển thị " + msgs.length + " thư (ước tính ~" + (report.totalEstimate || 0) + " thư)"),
              el("div", { class: "row" }, pickAllBtn, pickNoStarBtn, clearSelBtn),
              buildPagerBar(msgs));

            if (msgs.length === 0) {
              box.append(el("p", { class: "hint" }, "Không có thư nào trong phạm vi này."));
            } else {
              const startNum = pageIndex * 100;
              box.append(el("table", { class: "findings" },
                el("thead", {}, el("tr", {},
                  el("th", {}, masterChk),
                  el("th", {}, "#"),
                  el("th", {}, "Người gửi"),
                  el("th", {}, "Tiêu đề"),
                  el("th", {}, "Dung lượng"),
                  el("th", {}, "Ngày"))),
                el("tbody", {}, msgs.map((m, idx) => {
                  const toggleRow = (checked) => {
                    if (m.protected) return;
                    if (checked) selected.set(m.id, (m.fromEmail || m.from) + ": " + m.subject);
                    else selected.delete(m.id);
                    syncSelectionUi();
                  };
                  const chk = m.protected ? null : el("input", {
                    type: "checkbox",
                    checked: selected.has(m.id),
                    disabled: running,
                    onClick: (e) => e.stopPropagation(),
                    onChange: (e) => toggleRow(e.target.checked),
                  });
                  const prefix = (m.starred ? "★ " : "") + (m.unread ? "[Mới] " : "");
                  const subjNode = m.unread
                    ? el("strong", {}, prefix + m.subject)
                    : el("span", {}, prefix + m.subject);
                  return el("tr", {
                    class: m.protected ? "blocked" : null,
                    onClick: () => {
                      if (!chk || running) return;
                      chk.checked = !chk.checked;
                      toggleRow(chk.checked);
                    },
                  },
                    el("td", {}, m.protected ? "Giữ" : chk),
                    el("td", {}, String(startNum + idx + 1)),
                    el("td", {}, m.fromEmail || m.from),
                    el("td", {}, subjNode),
                    el("td", {}, fmtSize(m.sizeEstimate)),
                    el("td", {}, m.date));
                }))));
              box.append(el("div", { class: "row" }, bottomTrashBtn, buildPagerBar(msgs)));
            }
            tab.append(box);
          },
        },
        {
          name: "Theo người gửi (" + (report.topSenders ? report.topSenders.length : 0) + ")",
          render: (tab) => {
            if (!report.topSenders || report.topSenders.length === 0) {
              tab.append(el("p", { class: "hint" }, "Chưa có dữ liệu người gửi trong 100 thư này."));
              return;
            }
            tab.append(el("table", { class: "findings" },
              el("thead", {}, el("tr", {},
                el("th", {}, ""),
                el("th", {}, "Người gửi"),
                el("th", {}, "Số thư trong trang này"),
                el("th", {}, "Tiêu đề mẫu"))),
              el("tbody", {}, report.topSenders.map((s) => {
                const allChecked = !s.protected && s.messageIds.length > 0 && s.messageIds.every((id) => selected.has(id));
                return el("tr", { class: s.protected ? "blocked" : null },
                  el("td", {}, s.protected ? "Giữ" : el("input", {
                    type: "checkbox",
                    checked: allChecked,
                    disabled: running,
                    onChange: (e) => {
                      for (let i = 0; i < s.messageIds.length; i++) {
                        const id = s.messageIds[i];
                        if (e.target.checked) selected.set(id, s.email + ": " + (s.sampleSubjects[0] || ""));
                        else selected.delete(id);
                      }
                      drawScanControls();
                    },
                  })),
                  el("td", {}, s.email),
                  el("td", {}, String(s.count)),
                  el("td", {}, (s.sampleSubjects || []).join(" | ")));
              }))));
          },
        },
      ]);
    }

    refreshStatus();
  });
}

function renderGDrive(container) {
  renderVaultGate(container, (body) => {
    const statusBox = el("div", {});
    const jobBox = el("div", {});
    const browserBox = el("div", {});
    body.append(statusBox, jobBox, browserBox);

    let currentRemote = "";
    let currentPath = "";
    let selectedLocalPath = "";

    async function loadStatus() {
      fill(statusBox, el("div", { class: "card" }, el("p", {}, "Đang kiểm tra rclone.exe...")));
      fill(browserBox);
      let st;
      try {
        st = await invoke("trang_thai_gdrive");
      } catch (e) {
        fill(statusBox, el("div", { class: "note bad" }, "Không kiểm tra được rclone: " + errorText(e)));
        return;
      }

      if (!st.installed) {
        fill(statusBox, el("div", { class: "card" },
          el("h3", {}, "Chưa cài đặt rclone.exe"),
          el("p", { class: "hint" },
            "Google Drive file lớn dùng công cụ dòng lệnh rclone.exe. Bạn có thể bấm nút bên dưới để cài nhanh qua winget."),
          el("div", { class: "row" },
            el("button", {
              type: "button",
              class: "primary",
              onClick: async () => {
                try {
                  const preview = await invoke("xem_truoc_cai_rclone");
                  const done = await runFix(preview, jobBox);
                  if (done?.outcome === "succeeded") await loadStatus();
                } catch (e) {
                  await showMessage("Chưa cài được rclone", errorText(e));
                }
              },
            }, "Cài rclone (winget)"),
            el("button", { type: "button", onClick: loadStatus }, "Kiểm tra lại"))));
        return;
      }

      function buildConnectPanel(defaultName, onDone) {
        const nameIn = el("input", {
          type: "text",
          value: defaultName,
          placeholder: "Tên gợi nhớ (vd: gdrive)",
          autocomplete: "off",
        });
        const cidIn = el("input", {
          type: "text",
          placeholder: "Client ID riêng (để trống = dùng mặc định của rclone)",
          autocomplete: "off",
        });
        const csecIn = el("input", {
          type: "password",
          placeholder: "Client Secret riêng (tùy chọn)",
          autocomplete: "off",
        });
        const connectBtn = el("button", {
          type: "button",
          class: "primary",
          onClick: async () => {
            connectBtn.disabled = true;
            fill(jobBox);
            try {
              const jobId = await invoke("ket_noi_gdrive", {
                tenRemote: nameIn.value.trim() || "gdrive",
                clientId: cidIn.value.trim() || null,
                clientSecret: csecIn.value.trim() || null,
              });
              const ev = await watchJob(jobId, jobBox, "Đăng nhập Google Drive qua trình duyệt");
              if (ev && ev.data && ev.data.remote) {
                currentRemote = ev.data.remote;
                await loadStatus();
                if (onDone) onDone();
                return;
              }
            } catch (e) {
              await showMessage("Chưa kết nối được Google Drive", errorText(e));
            } finally {
              connectBtn.disabled = false;
            }
          },
        }, "Kết nối Google Drive ngay (mở trình duyệt)");

        return el("div", {},
          el("p", { class: "hint" },
            "Không cần mở PowerShell hay gõ lệnh. Chỉ cần bấm nút bên dưới, Tool PC sẽ mở trình duyệt để bạn đăng nhập tài khoản Google và bấm Cho phép."),
          el("div", { class: "row" },
            el("label", {}, "Tên kết nối: ", nameIn),
            connectBtn,
            el("button", { type: "button", onClick: loadStatus }, "Tải lại danh sách")),
          el("details", {},
            el("summary", {}, "Tùy chọn nâng cao: dùng Google Client ID / Secret riêng (không bắt buộc)"),
            el("div", { class: "row" }, cidIn, csecIn)));
      }

      const rcloneInfo = readyDetails("rclone đã cài", ["rclone đã sẵn sàng (" + (st.version || "rclone") + ")"]);
      if (!st.remotes || st.remotes.length === 0) {
        fill(statusBox, el("div", { class: "card" },
          rcloneInfo,
          el("h3", {}, "Kết nối tài khoản Google Drive"),
          buildConnectPanel("gdrive")));
        return;
      }

      if (!currentRemote || !st.remotes.includes(currentRemote)) {
        currentRemote = st.remotes[0];
      }

      const remoteSelect = el("select", {
        onChange: () => {
          currentRemote = remoteSelect.value;
          currentPath = "";
          pathIn.value = "";
        },
      }, st.remotes.map((r) => el("option", { value: r, selected: r === currentRemote }, r + ":")));

      const pathIn = el("input", {
        type: "text",
        value: currentPath,
        placeholder: "Thư mục trên Drive (để trống = thư mục gốc)",
      });

      const localLabel = el("span", { class: "hint" }, selectedLocalPath || "Chưa chọn file/thư mục trên máy");

      let listedPath = "";

      async function listCurrent() {
        const target = pathIn.value.trim().replace(/^\/+|\/+$/g, "");
        currentPath = target;
        fill(jobBox);
        try {
          const jobId = await invoke("liet_ke_gdrive", {
            remote: currentRemote,
            duongDan: target,
          });
          const ev = await watchJob(jobId, jobBox, "Đọc danh sách " + currentRemote + ":" + target);
          if (ev && Array.isArray(ev.data)) {
            listedPath = target;
            renderEntries(ev.data);
          }
        } catch (e) {
          await showMessage("Không đọc được danh sách", errorText(e));
        }
      }

      const newFolderIn = el("input", {
        type: "text",
        placeholder: "Tên thư mục mới (ví dụ: Backup-2026)",
      });

      async function createFolder() {
        const name = newFolderIn.value.trim().replace(/^\/+|\/+$/g, "");
        if (!name) {
          await showMessage("Chưa nhập tên thư mục", "Hãy nhập tên thư mục mới muốn tạo trên Google Drive.");
          return;
        }
        const base = pathIn.value.trim().replace(/^\/+|\/+$/g, "");
        const fullPath = base ? (base + "/" + name) : name;
        try {
          const preview = await invoke("xem_truoc_tao_thu_muc_gdrive", {
            remote: currentRemote,
            duongDanDrive: fullPath,
          });
          const done = await runFix(preview, jobBox);
          if (done && done.success) {
            newFolderIn.value = "";
            await listCurrent();
          }
        } catch (e) {
          await showMessage("Chưa tạo được thư mục", errorText(e));
        }
      }

      async function pickLocal(isDir) {
        try {
          const picked = await invoke(isDir ? "chon_thu_muc" : "chon_file");
          if (picked) {
            selectedLocalPath = picked;
            localLabel.textContent = picked;
          }
        } catch (e) {
          await showMessage("Không chọn được", errorText(e));
        }
      }

      async function uploadSelected() {
        if (!selectedLocalPath) {
          await showMessage("Chưa chọn file/thư mục", "Hãy bấm Chọn file hoặc Chọn thư mục trên máy trước.");
          return;
        }
        currentPath = pathIn.value.trim().replace(/^\/+|\/+$/g, "");
        try {
          const preview = await invoke("xem_truoc_upload_gdrive", {
            duongDanMay: selectedLocalPath,
            remote: currentRemote,
            thuMucDrive: currentPath,
          });
          const done = await runFix(preview, jobBox);
          if (done && done.success) await listCurrent();
        } catch (e) {
          await showMessage("Chưa upload được", errorText(e));
        }
      }

      async function downloadEntry(entry) {
        try {
          const targetDir = await invoke("chon_thu_muc");
          if (!targetDir) return;
          const fullRemotePath = listedPath ? (listedPath + "/" + entry.name) : entry.name;
          const preview = await invoke("xem_truoc_download_gdrive", {
            remote: currentRemote,
            duongDanDrive: fullRemotePath,
            thuMucLuu: targetDir,
            laThuMuc: !!entry.isDir,
          });
          await runFix(preview, jobBox);
        } catch (e) {
          await showMessage("Chưa tải về được", errorText(e));
        }
      }

      async function deleteEntry(entry) {
        try {
          const fullRemotePath = listedPath ? (listedPath + "/" + entry.name) : entry.name;
          const preview = await invoke("xem_truoc_xoa_gdrive", {
            remote: currentRemote,
            duongDanDrive: fullRemotePath,
            laThuMuc: !!entry.isDir,
          });
          const done = await runFix(preview, jobBox);
          if (done && done.success) await listCurrent();
        } catch (e) {
          await showMessage("Chưa xóa được", errorText(e));
        }
      }

      async function cleanupTrash() {
        try {
          const preview = await invoke("xem_truoc_don_rac_gdrive", {
            remote: currentRemote,
          });
          await runFix(preview, jobBox);
        } catch (e) {
          await showMessage("Chưa dọn được Thùng rác", errorText(e));
        }
      }

      function renderEntries(entries) {
        const upBtn = listedPath
          ? el("button", {
              type: "button",
              onClick: () => {
                const parts = listedPath.split("/");
                parts.pop();
                currentPath = parts.join("/");
                pathIn.value = currentPath;
                listCurrent();
              },
            }, "← Lên thư mục cha")
          : null;

        const rows = entries.map((e) => {
          const nameCell = e.isDir
            ? el("button", {
                type: "button",
                onClick: () => {
                  currentPath = listedPath ? (listedPath + "/" + e.name) : e.name;
                  pathIn.value = currentPath;
                  listCurrent();
                },
              }, "📁 " + e.name)
            : el("span", {}, "📄 " + e.name);

          return el("tr", {},
            el("td", {}, nameCell),
            el("td", {}, e.isDir ? "Thư mục" : formatBytesVi(e.size)),
            el("td", {}, formatDateShort(e.modTime)),
            el("td", {},
              el("div", { class: "row" },
                el("button", {
                  type: "button",
                  onClick: () => downloadEntry(e),
                }, "Tải về máy"),
                el("button", {
                  type: "button",
                  onClick: () => deleteEntry(e),
                }, "Xóa"))));
        });

        const table = entries.length === 0
          ? el("p", { class: "hint" }, "Thư mục này trống.")
          : el("table", { class: "table" },
              el("thead", {}, el("tr", {},
                el("th", {}, "Tên"),
                el("th", {}, "Dung lượng"),
                el("th", {}, "Cập nhật"),
                el("th", {}, ""))),
              el("tbody", {}, rows));

        fill(browserBox, el("div", { class: "card" },
          el("h3", {}, "Nội dung trên " + currentRemote + ":" + (listedPath || "/")),
          upBtn ? el("div", { class: "row" }, upBtn) : null,
          table));
      }

      fill(statusBox,
        el("div", { class: "card" },
          el("div", { class: "drive-title" }, el("h3", {}, "Google Drive"), rcloneInfo),
          el("div", { class: "row" },
            el("label", {}, "Remote: ", remoteSelect),
            pathIn,
            el("button", { type: "button", class: "primary", onClick: listCurrent }, "Tải danh sách"),
            el("button", {
              type: "button",
              onClick: () => {
                currentPath = "";
                pathIn.value = "";
                listCurrent();
              },
            }, "Về thư mục gốc")),
          el("div", { class: "row" },
            newFolderIn,
            el("button", { type: "button", onClick: createFolder }, "+ Tạo thư mục mới"),
            el("button", { type: "button", onClick: cleanupTrash }, "Dọn sạch Thùng rác Drive")),
          el("details", {},
            el("summary", {}, "+ Thêm / kết nối lại tài khoản Google Drive khác (không cần PowerShell)"),
            buildConnectPanel("gdrive" + (st.remotes.length + 1)))),
        el("div", { class: "card" },
          el("h3", {}, "Upload file / thư mục lớn lên Google Drive"),
          el("p", { class: "hint" }, "Dùng rclone copy (--drive-chunk-size 64M), có tiến độ và nút Dừng."),
          el("div", { class: "row" },
            el("button", { type: "button", onClick: () => pickLocal(false) }, "Chọn file..."),
            el("button", { type: "button", onClick: () => pickLocal(true) }, "Chọn thư mục..."),
            el("button", { type: "button", class: "primary", onClick: uploadSelected }, "Upload lên thư mục hiện tại")),
          el("p", {}, localLabel)));
    }

    loadStatus();
  });
}

// ---------- Khởi động ----------

// Chỉ chạy khi tự kiểm bản exe. Gọi qua WebView để phát hiện quyền bị thiếu.
// Mã 0 không trỏ đến tệp thật. Không cài đặt hoặc ghi tệp trong phép thử.
async function checkWordBridge() {
  const ready = await invoke("da_cai_bo_cuc", { kieu: "pdfSmart" });
  if (typeof ready !== "boolean") throw new Error("Không kiểm tra được bộ dựng Word.");
  const missing = "Bản nháp đã đổi";
  for (const [cmd, args, expected] of [
    ["xem_truoc_phan_vung", { yeuCau: { disk: 0, token: "", op: "resize" } }, "Thông tin ổ đĩa không hợp lệ"],
    ["cai_lai_ung_dung_c", { token: 0, cacMuc: [] }, "Danh sách đã thay đổi"],
    ["cai_bo_cuc", { kieu: "" }, "Cách dựng Word không hợp lệ"],
    ["dung_bo_cuc", { ma: 0, kieu: "pdfSmart", trang: [1], thuMuc: null }, "File đang xem đã đổi"],
    ["ban_nhap_word", { ma: 0 }, missing],
    ["xem_trang_word", { ma: 0, trang: 1 }, missing],
    ["luu_ban_nhap_word", { ma: 0, thuMuc: "" }, missing],
  ]) {
    try {
      await invoke(cmd, args);
    } catch (e) {
      if (errorText(e).includes(expected)) continue;
      throw new Error(cmd + " · " + errorText(e));
    }
    throw new Error(cmd + " đã nhận dữ liệu thử không hợp lệ.");
  }
  await invoke("bo_ban_nhap_word", { ma: 0 });
}

async function start() {
  const pong = await invoke("ping");
  if (pong === "pong-self-test") await checkWordBridge();
  else if (pong !== "pong") throw new Error("Lệnh ping trả về sai: " + pong);

  await listen("viec", (e) => {
    const fn = app.jobListeners.get(e.payload.jobId);
    if (fn) fn(e.payload);
    else {
      if (app.early.size >= 16) app.early.delete(app.early.keys().next().value);
      app.early.set(e.payload.jobId, e.payload);
    }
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

  pinUI.init();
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
