// Màn hình Scan tài liệu phong cách NAPS2: thanh công cụ biểu tượng gọn phía trên + vùng trắng làm việc rộng.
// Hỗ trợ đa hãng (WIA 2.0 + eSCL mạng LAN), tự chuyển Mặt kính khi ADF trống, chỉnh ảnh thật và bảng kiểm tra.
// Xây dựng DOM bằng hàm el() an toàn, không dùng chuỗi HTML hay liên kết ngoài.

function renderScanner(root) {
  const PROFILE_KEY = "pctool_scan_profile_v1";
  const shell = el("div", { class: "naps-shell" });
  const toolbarEl = el("div", { class: "naps-toolbar" });
  const profileStripEl = el("div", { class: "naps-profile-strip" });
  const drawerEl = el("div", { class: "naps-drawer" });
  const subbarEl = el("div", {});
  const statusBox = el("div", {});
  const canvasEl = el("div", { class: "naps-canvas" });
  const footerEl = el("div", { class: "naps-footer-bar" });
  const viewerEl = el("div", {});
  const devicesBox = el("div", {});

  let devices = [];
  let selectedIdx = 0;
  let outDir = "";
  let currentResult = null;
  let inspectedPageId = null;
  let previewData = null;
  let viewerOpen = false;
  let viewerNote = null;
  const thumbCache = new Map();
  let thumbSize = "md"; // sm | md | lg
  let previewZoom = "fit"; // fit | 100 | 150 | 200
  let viewMode = "grid"; // grid | table
  let showProfiles = false;
  let activeSubbar = ""; // "" | "edit" | "order"
  let editingImage = false;
  let busyScanning = false;

  const sourceSel = el("select", {},
    el("option", { value: "auto" }, "Tự động (khay ADF nếu có giấy, trống tự quét Mặt kính)"),
    el("option", { value: "flatbed" }, "Mặt kính (Flatbed — đặt tài liệu trên kính)"),
    el("option", { value: "feeder" }, "Khay nạp giấy liên tục (ADF — nhiều tờ)"),
    el("option", { value: "duplex" }, "Quét 2 mặt tự động (ADF Duplex)")
  );
  const colorSel = el("select", {},
    el("option", { value: "color" }, "Màu"),
    el("option", { value: "gray" }, "Xám"),
    el("option", { value: "bw" }, "Đen trắng")
  );
  const dpiSel = el("select", {},
    el("option", { value: "300" }, "300 DPI (Chuẩn văn bản & OCR)"),
    el("option", { value: "200" }, "200 DPI (Nhanh, gọn)"),
    el("option", { value: "150" }, "150 DPI (Xem nhanh)"),
    el("option", { value: "600" }, "600 DPI (Chi tiết cao)")
  );
  const prefixInput = el("input", { type: "text", value: "TaiLieu-Scan", placeholder: "Tên tệp scan" });
  const maxPagesInput = el("input", { type: "number", value: "35", min: "1", max: "100" });
  const exportPdfChk = el("input", { type: "checkbox", checked: true });
  const nativeDialogChk = el("input", { type: "checkbox", checked: false });
  const netIpInput = el("input", { type: "text", placeholder: "IP máy scan Wi-Fi (vd: 192.168.1.50)" });
  const netPortInput = el("input", { type: "number", placeholder: "Cổng (trống = tự dò)" });
  const drawerDirLabel = el("code", {}, "Đang tải...");

  function saveProfile() {
    try {
      localStorage.setItem(PROFILE_KEY, JSON.stringify({
        source: sourceSel.value,
        color: colorSel.value,
        dpi: dpiSel.value,
        prefix: prefixInput.value.trim() || "TaiLieu-Scan",
        maxPages: maxPagesInput.value,
        exportPdf: !!exportPdfChk.checked,
      }));
    } catch (_) {}
  }

  function loadProfile() {
    try {
      const raw = localStorage.getItem(PROFILE_KEY);
      if (!raw) return;
      const p = JSON.parse(raw);
      if (p.source) sourceSel.value = p.source;
      if (p.color) colorSel.value = p.color;
      if (p.dpi) dpiSel.value = String(p.dpi);
      if (p.prefix) prefixInput.value = p.prefix;
      if (p.maxPages) maxPagesInput.value = String(p.maxPages);
      if (typeof p.exportPdf === "boolean") exportPdfChk.checked = p.exportPdf;
    } catch (_) {}
  }
  loadProfile();
  for (const ctl of [sourceSel, colorSel, dpiSel, prefixInput, maxPagesInput, exportPdfChk]) {
    ctl.addEventListener("change", () => {
      saveProfile();
      renderProfileStrip();
    });
  }

  function sourceLabel(src) {
    if (src === "feeder") return "Khay ADF";
    if (src === "duplex") return "ADF 2 mặt";
    if (src === "dialog") return "Hộp thoại Windows";
    if (src === "import") return "Ảnh nhập";
    if (src === "auto") return "Tự động";
    return "Mặt kính";
  }

  function colorLabel(c) {
    if (c === "gray") return "Xám";
    if (c === "bw") return "Đen trắng";
    return "Màu";
  }

  function statusBadge(st) {
    if (st === "ok") return el("span", { class: "scan-badge scan-badge-ok" }, "Đạt");
    if (st === "rescan") return el("span", { class: "scan-badge scan-badge-rescan" }, "Cần scan lại");
    return el("span", { class: "scan-badge scan-badge-pending" }, "Chưa xem");
  }

  function fmtSize(n) {
    if (n >= 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + " MB";
    return Math.max(1, Math.round(n / 1024)) + " KB";
  }

  function showNote(kind, msg) {
    statusBox.replaceChildren(el("div", { class: "note " + kind }, msg));
  }

  function hasPages() {
    return !!(currentResult && currentResult.pages && currentResult.pages.length);
  }

  function buildForm(extra) {
    return {
      deviceIndex: devices.length ? selectedIdx : null,
      source: sourceSel.value,
      color: colorSel.value,
      dpi: Number(dpiSel.value) || 300,
      maxPages: Number(maxPagesInput.value) || 35,
      outDir: outDir,
      namePrefix: prefixInput.value.trim() || "Scan",
      exportPdf: !!exportPdfChk.checked,
      useNativeDialog: !!nativeDialogChk.checked,
      append: !!(extra && extra.append),
      replacePageId: (extra && extra.replacePageId) || null,
    };
  }

  function toolButton(iconText, iconClass, label, opts) {
    const o = opts || {};
    return el("button", {
      type: "button",
      class: "naps-tool-btn" + (o.active ? " active" : ""),
      disabled: !!o.disabled,
      title: o.title || label,
      onClick: o.onClick,
    },
      el("span", { class: "naps-ico " + iconClass }, iconText),
      el("span", {}, label)
    );
  }

  function renderToolbar() {
    const pagesExist = hasPages();
    const hasSelected = !!(inspectedPageId && pagesExist);
    toolbarEl.replaceChildren(
      toolButton("▶", "naps-ico-scan", "Scan", {
        disabled: busyScanning,
        title: pagesExist
          ? "Quét thêm trang mới nối vào vùng làm việc (giống NAPS2)"
          : "Bắt đầu quét tài liệu ngay từ máy scan đang chọn",
        onClick: () => void runScan({ append: pagesExist }, pagesExist ? "Scan thêm trang" : "Scan tài liệu"),
      }),
      toolButton("▤", "naps-ico-profiles", "Hồ sơ", {
        active: showProfiles,
        title: "Chọn máy scan, nguồn giấy (Mặt kính / ADF), DPI, màu và thư mục lưu",
        onClick: () => {
          showProfiles = !showProfiles;
          renderAll();
        },
      }),
      toolButton("abc", "naps-ico-ocr", "OCR", {
        title: "Mở công cụ nhận dạng chữ OCR / xử lý PDF của Tool PC",
        onClick: () => showPage("pdf"),
      }),
      toolButton("📥", "naps-ico-import", "Nhập ảnh", {
        disabled: busyScanning,
        title: "Nhập ảnh JPG, PNG, BMP hoặc TIFF từ máy tính vào phiên scan",
        onClick: () => void importImageFromPc(),
      }),
      el("div", { class: "naps-sep" }),
      toolButton("PDF", "naps-ico-pdf", "Lưu PDF", {
        disabled: !pagesExist || busyScanning,
        title: "Lưu toàn bộ các trang hiện có thành 1 tệp PDF khổ A4",
        onClick: () => void exportPdf(false),
      }),
      toolButton("🖼", "naps-ico-img", "Lưu ảnh", {
        disabled: !pagesExist,
        title: "Mở thư mục chứa các ảnh JPG và tệp PDF đã quét trong Explorer",
        onClick: async () => {
          try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
        },
      }),
      toolButton("📱", "naps-ico-phone", "Gửi ĐT", {
        disabled: !pagesExist,
        title: "Gửi thẳng bản scan sang ứng dụng CAMSCAN trên điện thoại",
        onClick: async () => {
          try {
            await invoke("gui_ban_scan_sang_dt", {});
            showNote("ok", "Đã đưa bản scan vào hàng đợi gửi sang CAMSCAN. Mở mục 'Kết nối điện thoại' để tải về trên Android.");
          } catch (e) { showNote("bad", String(e)); }
        },
      }),
      el("div", { class: "naps-sep" }),
      toolButton("✎", "naps-ico-edit", "Chỉnh ảnh", {
        active: activeSubbar === "edit",
        disabled: !hasSelected,
        title: "Xoay trái/phải 90°, xoay 180°, làm rõ văn bản, chuyển Xám hoặc Trắng đen (lưu thật vào PDF)",
        onClick: () => {
          activeSubbar = activeSubbar === "edit" ? "" : "edit";
          renderToolbar();
          renderSubbar();
        },
      }),
      toolButton("⇄", "naps-ico-order", "Sắp xếp", {
        active: activeSubbar === "order",
        disabled: !pagesExist,
        title: "Đảo ngược thứ tự, xen kẽ 2 mặt thủ công, xóa trang hoặc tạo phiên mới",
        onClick: () => {
          activeSubbar = activeSubbar === "order" ? "" : "order";
          renderToolbar();
          renderSubbar();
        },
      })
    );
  }

  function renderProfileStrip() {
    const dev = devices[selectedIdx];
    const devText = nativeDialogChk.checked
      ? "Hộp thoại Windows WIA"
      : (dev ? dev.name : "Chưa chọn máy scan (bấm Hồ sơ để tìm)");
    const left = el("div", { class: "row" },
      el("strong", {}, devText),
      el("span", {}, "· " + sourceLabel(sourceSel.value) + " · " + (dpiSel.value || "300") + " DPI · " + colorLabel(colorSel.value)),
      outDir ? el("button", {
        type: "button",
        class: "path-link",
        title: "Nhấp để mở thư mục lưu bản scan trong Explorer",
        onClick: async () => {
          try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
        },
      }, outDir) : null
    );
    const right = el("div", { class: "row" },
      el("button", {
        type: "button",
        class: "small" + (viewMode === "grid" ? " primary" : ""),
        onClick: () => { viewMode = "grid"; renderProfileStrip(); renderCanvas(); },
      }, "Lưới NAPS2"),
      el("button", {
        type: "button",
        class: "small" + (viewMode === "table" ? " primary" : ""),
        onClick: () => { viewMode = "table"; renderProfileStrip(); renderCanvas(); },
      }, "Bảng dữ liệu")
    );
    profileStripEl.replaceChildren(left, right);
  }

  function renderDevices(list, hint) {
    devices = list || [];
    devicesBox.replaceChildren();
    if (hint) devicesBox.append(el("p", { class: "hint" }, hint));
    if (!devices.length) {
      renderProfileStrip();
      return;
    }
    if (selectedIdx >= devices.length) selectedIdx = 0;

    const tbl = el("table", { class: "scan-table" },
      el("thead", {}, el("tr", {},
        el("th", {}, "Chọn"),
        el("th", {}, "Hãng"),
        el("th", {}, "Tên thiết bị"),
        el("th", {}, "Kết nối"),
        el("th", {}, "Hỗ trợ")
      )),
      el("tbody", {}, devices.map((d, idx) => {
        const caps = [];
        if (d.supportsFlatbed) caps.push("Mặt kính");
        if (d.supportsAdf) caps.push("Khay ADF");
        if (d.supportsDuplex) caps.push("2 mặt");
        const rowClass = idx === selectedIdx ? "scan-row-active" : "";
        const pick = () => {
          selectedIdx = idx;
          renderDevices(devices, hint);
          renderProfileStrip();
        };
        return el("tr", { class: rowClass, onClick: pick },
          el("td", {}, el("button", {
            type: "button",
            class: idx === selectedIdx ? "primary small" : "small",
            onClick: (e) => { e.stopPropagation(); pick(); },
          }, idx === selectedIdx ? "Đang chọn" : "Chọn")),
          el("td", {}, el("strong", {}, d.vendor || "Khác")),
          el("td", {}, d.name || "Máy scan"),
          el("td", {}, d.connection || (d.backend === "escl" ? "Mạng LAN (eSCL)" : "USB / WIA")),
          el("td", {}, caps.join(", ") || "Mặc định")
        );
      }))
    );
    devicesBox.append(el("div", { class: "scan-table-wrap" }, tbl));
    renderProfileStrip();
  }

  function renderDrawer() {
    drawerEl.hidden = !showProfiles;
    if (!showProfiles) return;
    drawerDirLabel.textContent = outDir || "Đang tải...";
    drawerEl.replaceChildren(
      el("div", { class: "row" },
        el("strong", {}, "Hồ sơ máy scan (tự lưu cho lần sau)"),
        el("button", { type: "button", class: "small primary", onClick: () => void discover() }, "Tìm máy scan (USB / WIA)"),
        el("button", { type: "button", class: "small", onClick: () => showPage("printer") }, "Kiểm tra Máy in"),
        el("button", {
          type: "button",
          class: "small",
          onClick: () => { showProfiles = false; renderAll(); },
        }, "Thu gọn ▲")
      ),
      el("div", { class: "row" },
        netIpInput,
        netPortInput,
        el("button", { type: "button", class: "small", onClick: () => void addNetScanner() }, "+ Thêm máy scan Wi-Fi / LAN (eSCL)")
      ),
      devicesBox,
      el("div", { class: "row" },
        el("label", {}, "Nguồn giấy: ", sourceSel),
        el("label", {}, "Màu: ", colorSel),
        el("label", {}, "DPI: ", dpiSel)
      ),
      el("div", { class: "row" },
        el("label", {}, "Tên tệp: ", prefixInput),
        el("label", {}, "Trang ADF tối đa: ", maxPagesInput),
        el("span", {}, "Thư mục lưu: "),
        drawerDirLabel,
        el("button", {
          type: "button",
          class: "small",
          onClick: async () => {
            try {
              const picked = await invoke("chon_thu_muc", {});
              if (picked) {
                outDir = picked;
                drawerDirLabel.textContent = outDir;
                renderProfileStrip();
              }
            } catch (e) { showNote("bad", String(e)); }
          },
        }, "Đổi thư mục")
      ),
      el("div", { class: "row" },
        el("label", {}, exportPdfChk, " Tự ghép PDF khổ A4 sau khi quét"),
        el("label", {}, nativeDialogChk, " Dùng hộp thoại chuẩn Windows (máy đời cũ)")
      )
    );
  }

  function renderSubbar() {
    subbarEl.replaceChildren();
    if (!activeSubbar || !hasPages()) return;

    if (activeSubbar === "edit" && inspectedPageId) {
      const pid = inspectedPageId;
      subbarEl.append(el("div", { class: "naps-subbar" },
        el("strong", {}, "Chỉnh ảnh trang đang chọn (lưu thật vào PDF):"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "rotate_left", "Xoay trái 90°") }, "⟲ Xoay trái 90°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "rotate_right", "Xoay phải 90°") }, "⟳ Xoay phải 90°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "rotate_180", "Xoay 180°") }, "⇅ Xoay 180°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "flip_h", "Lật ngang") }, "⇄ Lật ngang"),
        el("button", { type: "button", class: "small primary", disabled: editingImage, onClick: () => void applyImageEdit(pid, "enhance", "Làm rõ văn bản") }, "Làm rõ văn bản"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "gray", "Chuyển Xám") }, "Xám"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(pid, "bw", "Trắng đen rõ chữ") }, "Trắng đen")
      ));
    } else if (activeSubbar === "order") {
      const n = currentResult.pages.length;
      const rescanCount = currentResult.pages.filter((p) => p.reviewStatus === "rescan").length;
      subbarEl.append(el("div", { class: "naps-subbar" },
        el("strong", {}, "Sắp xếp & phiên quét:"),
        el("button", { type: "button", class: "small", disabled: n < 2, onClick: () => void editOrder("", "reverse", "Đã đảo ngược thứ tự toàn bộ trang.") }, "Đảo ngược thứ tự"),
        el("button", { type: "button", class: "small", disabled: n < 3, onClick: () => void editOrder("", "interleave", "Đã xen kẽ 2 mặt (1,2,3,4...).") }, "Xen kẽ 2 mặt"),
        el("button", { type: "button", class: "small", disabled: n < 3, onClick: () => void editOrder("", "interleave_reverse", "Đã xen kẽ 2 mặt (đảo nửa sau — chuẩn ADF 1 mặt).") }, "Xen kẽ 2 mặt (mặt sau ngược)"),
        rescanCount > 0 ? el("button", { type: "button", class: "small primary", onClick: () => void exportPdf(true) }, "Lưu PDF (bỏ " + rescanCount + " trang lỗi)") : null,
        el("button", { type: "button", class: "small", onClick: () => void runScan({ append: false }, "Scan tài liệu mới") }, "Scan phiên mới"),
        el("button", { type: "button", class: "small", onClick: () => void editOrder("", "clear") }, "Xóa tất cả trang")
      ));
    }
  }

  async function ensureThumbs(pages) {
    for (const p of pages) {
      if (thumbCache.has(p.id)) continue;
      try {
        const view = await invoke("xem_anh_trang_scan", { maTrang: p.id });
        if (view && view.dataUrl) {
          thumbCache.set(p.id, view.dataUrl);
          if (viewMode === "grid") renderCanvas();
        }
      } catch (_) {}
    }
  }

  async function loadPagePreview(pageId, forceReload) {
    inspectedPageId = pageId;
    const cachedUrl = !forceReload ? thumbCache.get(pageId) : null;
    const cachedPage = currentResult && currentResult.pages
      ? currentResult.pages.find((p) => p.id === pageId)
      : null;
    if (cachedUrl && cachedPage) {
      previewData = { page: cachedPage, dataUrl: cachedUrl };
      renderAll();
      return;
    }
    if (viewerOpen) renderViewer();
    try {
      previewData = await invoke("xem_anh_trang_scan", { maTrang: pageId });
      if (previewData && previewData.dataUrl) {
        thumbCache.set(pageId, previewData.dataUrl);
      }
      renderAll();
    } catch (e) {
      previewData = null;
      const errMsg = "Không mở được ảnh xem trước: " + String(e);
      showNote("bad", errMsg);
      if (viewerOpen) viewerNote = { kind: "bad", msg: errMsg };
      renderAll();
    }
  }

  async function openViewer(pageId) {
    viewerOpen = true;
    viewerNote = null;
    previewZoom = "fit";
    await loadPagePreview(pageId);
  }

  function closeViewer() {
    if (!viewerOpen) return;
    viewerOpen = false;
    viewerNote = null;
    renderAll();
  }

  async function markStatus(pageId, status) {
    try {
      currentResult = await invoke("danh_gia_trang_scan", { maTrang: pageId, trangThai: status });
      if (previewData && previewData.page && previewData.page.id === pageId) {
        const updated = currentResult.pages.find((p) => p.id === pageId);
        if (updated) previewData.page = updated;
      }
      if (viewerOpen) {
        viewerNote = {
          kind: "ok",
          msg: status === "ok" ? "Đã đánh dấu trang này: Đạt." : "Đã đánh dấu trang này: Cần scan lại.",
        };
      }
      renderAll();
    } catch (e) {
      showNote("bad", String(e));
      if (viewerOpen) {
        viewerNote = { kind: "bad", msg: String(e) };
        renderViewer();
      }
    }
  }

  async function editOrder(pageId, action, msg) {
    try {
      currentResult = await invoke("sap_xep_trang_scan", { maTrang: pageId || "", thaoTac: action });
      if (action === "clear") {
        inspectedPageId = null;
        previewData = null;
        viewerOpen = false;
        viewerNote = null;
        thumbCache.clear();
        activeSubbar = "";
        showNote("warn", "Đã xóa toàn bộ trang khỏi vùng làm việc.");
        renderAll();
        return;
      }
      if (action === "delete") thumbCache.delete(pageId);
      if (msg) showNote("ok", msg);
      if (action === "delete" && inspectedPageId === pageId) {
        inspectedPageId = currentResult.pages[0] ? currentResult.pages[0].id : null;
        previewData = null;
        if (inspectedPageId) {
          await loadPagePreview(inspectedPageId);
          return;
        }
        viewerOpen = false;
        viewerNote = null;
      }
      renderAll();
    } catch (e) {
      showNote("bad", String(e));
      if (viewerOpen) {
        viewerNote = { kind: "bad", msg: String(e) };
        renderViewer();
      }
    }
  }

  async function applyImageEdit(pageId, op, label) {
    if (editingImage) return;
    editingImage = true;
    renderSubbar();
    const busyMsg = "Đang áp dụng: " + label + "...";
    showNote("ok", busyMsg);
    if (viewerOpen) {
      viewerNote = { kind: "", msg: busyMsg };
      renderViewer();
    }
    try {
      const updated = await invoke("sua_anh_trang_scan", { maTrang: pageId, thaoTac: op });
      previewData = updated;
      if (updated && updated.dataUrl) thumbCache.set(pageId, updated.dataUrl);
      if (currentResult && currentResult.pages) {
        currentResult.pages = currentResult.pages.map((p) => (p.id === pageId ? updated.page : p));
        currentResult.pdfPath = null;
      }
      const doneMsg = "Đã áp dụng '" + label + "' cho Trang " + updated.page.pageNum + ".";
      showNote("ok", doneMsg);
      if (viewerOpen) viewerNote = { kind: "ok", msg: doneMsg };
      renderAll();
    } catch (e) {
      showNote("bad", String(e));
      if (viewerOpen) {
        viewerNote = { kind: "bad", msg: String(e) };
        renderViewer();
      }
    } finally {
      editingImage = false;
      renderSubbar();
      if (viewerOpen) renderViewer();
    }
  }

  async function exportPdf(skipRescan) {
    try {
      currentResult = await invoke("xuat_pdf_ban_scan", {
        tenFile: prefixInput.value.trim() || null,
        boTrangLoi: !!skipRescan,
      });
      showNote("ok", "Đã lưu tệp PDF (" + currentResult.pages.length + " trang): " + currentResult.pdfPath);
      renderAll();
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  async function importImageFromPc() {
    try {
      const picked = await invoke("chon_file", {});
      if (!picked) return;
      showNote("ok", "Đang nhập ảnh vào phiên scan...");
      currentResult = await invoke("nhap_anh_vao_scan", {
        duongDan: picked,
        thuMuc: outDir || null,
        tenFile: prefixInput.value.trim() || null,
      });
      const lastPage = currentResult.pages[currentResult.pages.length - 1];
      showNote("ok", "Đã nhập ảnh vào Trang " + (lastPage ? lastPage.pageNum : currentResult.pages.length) + ".");
      if (lastPage) {
        await loadPagePreview(lastPage.id);
      } else {
        renderAll();
      }
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  async function runScan(extra, label) {
    if (!nativeDialogChk.checked && !devices.length) {
      showProfiles = true;
      viewerOpen = false;
      renderAll();
      showNote("warn", "Chưa tìm thấy máy scan nào. Hãy bấm 'Tìm máy scan (USB / WIA)' hoặc thêm máy mạng eSCL trong mục Hồ sơ.");
      return;
    }
    const wasViewerOpen = viewerOpen && !!(extra && extra.replacePageId);
    const oldPageNum = previewData && previewData.page ? previewData.page.pageNum : 1;
    saveProfile();
    busyScanning = true;
    if (wasViewerOpen) {
      viewerNote = { kind: "", msg: "Đang scan lại trang " + oldPageNum + "..." };
      renderViewer();
    }
    renderToolbar();
    statusBox.replaceChildren();
    try {
      const form = buildForm(extra);
      const ev = await runRead("thuc_hien_scan", { cauHinh: form }, statusBox, label || "Scan tài liệu");
      if (ev && ev.data) {
        if (!(extra && (extra.append || extra.replacePageId))) thumbCache.clear();
        currentResult = ev.data;
        if (extra && extra.replacePageId) thumbCache.delete(extra.replacePageId);
        const targetId = (extra && extra.replacePageId)
          ? (currentResult.pages.find((p) => p.pageNum === oldPageNum)?.id || currentResult.pages[0]?.id)
          : (extra && extra.append
            ? currentResult.pages[currentResult.pages.length - 1]?.id
            : currentResult.pages[0]?.id);
        if (wasViewerOpen && targetId) {
          viewerNote = { kind: "ok", msg: "Đã scan lại Trang " + oldPageNum + " xong." };
          await loadPagePreview(targetId);
        } else {
          inspectedPageId = targetId || null;
          previewData = null;
          renderAll();
        }
        void ensureThumbs(currentResult.pages || []);
      }
    } finally {
      busyScanning = false;
      renderToolbar();
      if (viewerOpen) renderViewer();
    }
  }

  function renderCanvas() {
    canvasEl.replaceChildren();
    if (!hasPages()) {
      const dev = devices[selectedIdx];
      canvasEl.append(el("div", { class: "naps-empty" },
        el("strong", {}, dev ? ("Sẵn sàng scan từ: " + dev.name) : "Chưa có trang scan nào"),
        el("span", {}, "Đặt tài liệu trên mặt kính hoặc khay ADF rồi bấm nút Scan ở thanh trên cùng — hoặc bấm Nhập ảnh để ghép ảnh có sẵn."),
        el("div", { class: "row" },
          el("button", { type: "button", class: "primary", onClick: () => void runScan({}, "Scan tài liệu") }, "▶ Bắt đầu Scan ngay"),
          el("button", { type: "button", onClick: () => { showProfiles = true; renderAll(); } }, "Mở Hồ sơ máy scan")
        )
      ));
      return;
    }

    const res = currentResult;
    const topContent = el("div", {});

    if (res.warnings && res.warnings.length) {
      for (const w of res.warnings) {
        topContent.append(el("div", { class: "note warn" }, w));
      }
    }

    if (viewMode === "grid") {
      const sizeCls = thumbSize === "sm" ? "naps-thumb-sm" : thumbSize === "lg" ? "naps-thumb-lg" : "naps-thumb-md";
      const grid = el("div", { class: "naps-grid" }, res.pages.map((p) => {
        const isSel = p.id === inspectedPageId;
        const srcUrl = thumbCache.get(p.id);
        return el("div", {
          class: "naps-thumb-card " + sizeCls + (isSel ? " selected" : ""),
          title: "Nhấp để mở cửa sổ xem toàn trang " + p.pageNum,
          onClick: () => void openViewer(p.id),
        },
          el("div", { class: "naps-thumb-box" },
            srcUrl
              ? el("img", { class: "naps-thumb-img", src: srcUrl, alt: "Trang " + p.pageNum })
              : el("span", {}, "Trang " + p.pageNum)
          ),
          el("div", { class: "row" },
            el("strong", {}, "Trang " + p.pageNum),
            statusBadge(p.reviewStatus)
          ),
          el("span", { class: "hint" }, fmtSize(p.sizeBytes) + " · " + sourceLabel(p.sourceUsed))
        );
      }));
      topContent.append(grid);
    } else {
      const tbody = el("tbody", {}, res.pages.map((p, idx) => {
        const isSelected = p.id === inspectedPageId;
        const dim = (p.width && p.height) ? (p.width + "×" + p.height + " px") : "JPEG";
        return el("tr", {
          class: isSelected ? "scan-row-active" : "",
          title: "Nhấp để mở cửa sổ xem toàn trang " + p.pageNum,
          onClick: () => void openViewer(p.id),
        },
          el("td", {}, el("strong", {}, "Trang " + p.pageNum)),
          el("td", {}, el("code", {}, p.fileName || ("trang-" + p.pageNum + ".jpg"))),
          el("td", {}, sourceLabel(p.sourceUsed) + " · " + p.dpi + " DPI · " + colorLabel(p.colorMode)),
          el("td", {}, dim + " · " + fmtSize(p.sizeBytes)),
          el("td", {}, statusBadge(p.reviewStatus)),
          el("td", { class: "scan-actions-cell" },
            el("button", { type: "button", class: "small primary", onClick: (e) => { e.stopPropagation(); void openViewer(p.id); } }, "Xem toàn trang"),
            el("button", { type: "button", class: "small", onClick: (e) => { e.stopPropagation(); void markStatus(p.id, "ok"); } }, "Đạt"),
            el("button", { type: "button", class: "small", onClick: (e) => { e.stopPropagation(); void runScan({ replacePageId: p.id }, "Scan lại trang " + p.pageNum); } }, "Scan lại"),
            el("button", { type: "button", class: "small", disabled: idx === 0, onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "up"); } }, "↑"),
            el("button", { type: "button", class: "small", disabled: idx === res.pages.length - 1, onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "down"); } }, "↓"),
            el("button", { type: "button", class: "small", onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "delete"); } }, "Xóa")
          )
        );
      }));
      topContent.append(el("div", { class: "scan-table-wrap" }, el("table", { class: "scan-table" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Trang"),
          el("th", {}, "Tên tệp"),
          el("th", {}, "Nguồn & Thông số"),
          el("th", {}, "Kích thước"),
          el("th", {}, "Trạng thái"),
          el("th", {}, "Thao tác")
        )),
        tbody
      )));
    }

    canvasEl.append(topContent);
  }

  function stepZoom(dir) {
    const levels = ["fit", "100", "150", "200"];
    const idx = levels.indexOf(previewZoom);
    const nextIdx = Math.max(0, Math.min(levels.length - 1, (idx < 0 ? 0 : idx) + dir));
    previewZoom = levels[nextIdx];
    renderViewer();
  }

  function renderViewer() {
    viewerEl.replaceChildren();
    if (!viewerOpen || !hasPages()) return;

    const res = currentResult;
    const curPage = (previewData && previewData.page)
      ? (res.pages.find((x) => x.id === previewData.page.id) || previewData.page)
      : res.pages.find((x) => x.id === inspectedPageId);
    if (!curPage) return;

    const curIdx = res.pages.findIndex((x) => x.id === curPage.id);
    const prevPage = curIdx > 0 ? res.pages[curIdx - 1] : null;
    const nextPage = (curIdx >= 0 && curIdx + 1 < res.pages.length) ? res.pages[curIdx + 1] : null;
    const imgUrl = (previewData && previewData.page && previewData.page.id === curPage.id && previewData.dataUrl)
      ? previewData.dataUrl
      : thumbCache.get(curPage.id);

    const zoomLabel = previewZoom === "fit" ? "Vừa trang" : (previewZoom + "%");
    const imgZoomCls = previewZoom === "100" ? "naps-viewer-img-100"
      : previewZoom === "150" ? "naps-viewer-img-150"
      : previewZoom === "200" ? "naps-viewer-img-200"
      : "naps-viewer-img-fit";
    const dimText = (curPage.width && curPage.height)
      ? (curPage.width + "×" + curPage.height + " px · " + fmtSize(curPage.sizeBytes))
      : fmtSize(curPage.sizeBytes);

    const topBar = el("div", { class: "naps-viewer-bar" },
      el("div", { class: "row" },
        el("button", { type: "button", class: "primary", onClick: () => closeViewer() }, "← Quay lại danh sách (Esc)"),
        el("span", { class: "naps-viewer-title" }, "Trang " + curPage.pageNum + " / " + res.pages.length + " — " + curPage.fileName),
        statusBadge(curPage.reviewStatus),
        el("span", { class: "naps-viewer-meta" }, dimText)
      ),
      el("div", { class: "row" },
        el("button", { type: "button", class: "small", disabled: !prevPage, onClick: () => { if (prevPage) void loadPagePreview(prevPage.id); } }, "← Trang trước"),
        el("button", { type: "button", class: "small", disabled: !nextPage, onClick: () => { if (nextPage) void loadPagePreview(nextPage.id); } }, "Trang sau →"),
        el("button", { type: "button", class: "small" + (previewZoom === "fit" ? " primary" : ""), onClick: () => { previewZoom = "fit"; renderViewer(); } }, "Vừa trang"),
        el("button", { type: "button", class: "small", disabled: previewZoom === "fit", onClick: () => stepZoom(-1) }, "−"),
        el("span", { class: "naps-viewer-meta" }, zoomLabel),
        el("button", { type: "button", class: "small", disabled: previewZoom === "200", onClick: () => stepZoom(1) }, "+")
      )
    );

    const toolsBar = el("div", { class: "naps-viewer-tools" },
      el("div", { class: "row" },
        el("button", {
          type: "button",
          class: "small viewer-ok",
          onClick: async () => {
            await markStatus(curPage.id, "ok");
            if (nextPage) void loadPagePreview(nextPage.id);
          },
        }, nextPage ? "Đạt ✓ → Trang kế" : "Đạt ✓"),
        el("button", { type: "button", class: "small viewer-warn", onClick: () => void markStatus(curPage.id, "rescan") }, "Cần scan lại"),
        el("button", { type: "button", class: "small", disabled: busyScanning, onClick: () => void runScan({ replacePageId: curPage.id }, "Scan lại trang " + curPage.pageNum) }, "Scan lại trang này"),
        el("button", { type: "button", class: "small", disabled: busyScanning, onClick: () => void editOrder(curPage.id, "delete") }, "Xóa trang")
      ),
      el("div", { class: "row" },
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "rotate_left", "Xoay trái 90°") }, "⟲ Trái 90°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "rotate_right", "Xoay phải 90°") }, "⟳ Phải 90°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "rotate_180", "Xoay 180°") }, "⇅ 180°"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "flip_h", "Lật ngang") }, "⇄ Lật"),
        el("button", { type: "button", class: "small primary", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "enhance", "Làm rõ văn bản") }, "Làm rõ chữ"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "gray", "Chuyển Xám") }, "Xám"),
        el("button", { type: "button", class: "small", disabled: editingImage, onClick: () => void applyImageEdit(curPage.id, "bw", "Trắng đen rõ chữ") }, "Trắng đen")
      )
    );

    const stageEl = el("div", {
      class: "naps-viewer-stage" + (previewZoom !== "fit" ? " zoomed" : ""),
      onClick: (e) => {
        if (e.target === stageEl) closeViewer();
      },
    },
      imgUrl
        ? el("img", {
            class: "naps-viewer-img " + imgZoomCls,
            src: imgUrl,
            alt: "Xem toàn trang " + curPage.pageNum,
            title: previewZoom === "fit" ? "Nhấp vào ảnh để phóng to 150%" : "Nhấp vào ảnh để thu về vừa toàn trang",
            onClick: (e) => {
              e.stopPropagation();
              previewZoom = previewZoom === "fit" ? "150" : "fit";
              renderViewer();
            },
          })
        : el("span", { class: "naps-viewer-meta" }, "Đang tải ảnh đầy đủ của Trang " + curPage.pageNum + "...")
    );

    const overlay = el("div", { class: "naps-viewer-overlay" },
      topBar,
      toolsBar,
      viewerNote ? el("div", { class: "naps-viewer-note " + (viewerNote.kind || "") }, viewerNote.msg) : null,
      stageEl
    );
    viewerEl.append(overlay);
  }

  function renderFooter() {
    const zoomMinus = el("button", {
      type: "button",
      class: "naps-zoom-btn",
      title: "Thu nhỏ ảnh thu gọn trên lưới",
      onClick: () => {
        thumbSize = thumbSize === "lg" ? "md" : "sm";
        renderCanvas();
      },
    }, "−");
    const zoomPlus = el("button", {
      type: "button",
      class: "naps-zoom-btn",
      title: "Phóng to ảnh thu gọn trên lưới",
      onClick: () => {
        thumbSize = thumbSize === "sm" ? "md" : "lg";
        renderCanvas();
      },
    }, "+");

    const rightInfo = el("div", { class: "row" });
    if (hasPages()) {
      const okCount = currentResult.pages.filter((p) => p.reviewStatus === "ok").length;
      const rescanCount = currentResult.pages.filter((p) => p.reviewStatus === "rescan").length;
      rightInfo.append(el("span", { class: "hint" },
        currentResult.pages.length + " trang · Đạt: " + okCount + " · Cần scan lại: " + rescanCount + " · Nhấp vào trang để xem toàn màn hình"));
      if (currentResult.pdfPath) {
        rightInfo.append(el("button", {
          type: "button",
          class: "path-link",
          title: "Nhấp để mở thư mục chứa tệp PDF trong Explorer",
          onClick: async () => {
            try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
          },
        }, currentResult.pdfPath));
      }
    } else {
      rightInfo.append(el("span", { class: "hint" }, "0 trang · Sẵn sàng"));
    }

    footerEl.replaceChildren(
      el("div", { class: "naps-zoom-group" }, zoomMinus, zoomPlus),
      rightInfo
    );
  }

  function renderAll() {
    renderToolbar();
    renderProfileStrip();
    renderDrawer();
    renderSubbar();
    renderCanvas();
    renderFooter();
    renderViewer();
  }

  async function discover() {
    statusBox.replaceChildren();
    const ev = await runRead("quet_may_scan", {}, statusBox, "Tìm máy scan");
    if (ev && ev.data) {
      renderDevices(ev.data.devices, ev.data.hint);
      if (!ev.data.devices || !ev.data.devices.length) showProfiles = true;
      renderAll();
    }
  }

  async function addNetScanner() {
    const ip = netIpInput.value.trim();
    if (!ip) {
      showNote("warn", "Hãy nhập địa chỉ IP mạng LAN của máy in/scan Wi-Fi (ví dụ 192.168.1.50).");
      return;
    }
    const portNum = netPortInput.value.trim() ? Number(netPortInput.value.trim()) : null;
    try {
      showNote("ok", "Đang dò máy scan mạng eSCL tại " + ip + "...");
      const list = await invoke("them_may_scan_mang", { ip, cong: portNum });
      selectedIdx = Math.max(0, list.length - 1);
      renderDevices(list, "Đã thêm máy scan mạng chuẩn eSCL/AirScan.");
      showNote("ok", "Đã kết nối máy scan mạng tại " + ip + " thành công.");
      renderAll();
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  function onViewerKeyDown(e) {
    if (!shell.isConnected) {
      window.removeEventListener("keydown", onViewerKeyDown);
      return;
    }
    if (!viewerOpen || !hasPages()) return;
    if (e.key === "Escape") {
      e.preventDefault();
      closeViewer();
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      const pages = currentResult.pages;
      const curIdx = pages.findIndex((p) => p.id === inspectedPageId);
      if (curIdx < 0) return;
      const nextIdx = e.key === "ArrowLeft" ? curIdx - 1 : curIdx + 1;
      if (nextIdx >= 0 && nextIdx < pages.length) {
        e.preventDefault();
        void loadPagePreview(pages[nextIdx].id);
      }
    } else if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      stepZoom(1);
    } else if (e.key === "-") {
      e.preventDefault();
      stepZoom(-1);
    } else if (e.key === "0") {
      e.preventDefault();
      previewZoom = "fit";
      renderViewer();
    }
  }
  window.addEventListener("keydown", onViewerKeyDown);

  shell.append(toolbarEl, profileStripEl, drawerEl, subbarEl, statusBox, canvasEl, footerEl);
  root.append(shell, viewerEl);
  renderAll();

  void (async () => {
    try {
      outDir = await invoke("thu_muc_scan_mac_dinh", {});
      drawerDirLabel.textContent = outDir;
      const cached = await invoke("ds_may_scan", {});
      if (cached && cached.length) {
        renderDevices(cached, "Danh sách máy scan đã tải sẵn tức thì (bấm 'Tìm máy scan' nếu mới cắm thêm máy).");
      } else {
        void discover();
      }
      const last = await invoke("ket_qua_scan_gan_nhat", {});
      if (last && last.pages && last.pages.length) {
        currentResult = last;
        inspectedPageId = last.pages[0].id;
        renderAll();
        void ensureThumbs(last.pages);
      } else {
        renderAll();
      }
    } catch (_) {}
  })();
}
