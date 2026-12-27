// Màn hình Scan tài liệu đa hãng (WIA 2.0 + eSCL/AirScan mạng LAN), công cụ chỉnh trang kiểu NAPS2 và bảng kiểm tra kết quả.
// Xây dựng DOM bằng hàm el() an toàn, không dùng chuỗi HTML hay liên kết ngoài.

function renderScanner(root) {
  const PROFILE_KEY = "pctool_scan_profile_v1";
  const statusBox = el("div", {});
  const devicesBox = el("div", {});
  const resultBox = el("div", {});

  let devices = [];
  let selectedIdx = 0;
  let outDir = "";
  let currentResult = null;
  let inspectedPageId = null;
  let previewData = null;
  let previewZoom = "fit"; // fit | 100 | 150 | 200
  let editingImage = false;

  const sourceSel = el("select", {},
    el("option", { value: "auto" }, "Tự động (có giấy khay ADF thì dùng khay, trống tự quét Mặt kính)"),
    el("option", { value: "flatbed" }, "Mặt kính (Flatbed — đặt tài liệu trên kính)"),
    el("option", { value: "feeder" }, "Khay nạp giấy liên tục (ADF — nhiều tờ)"),
    el("option", { value: "duplex" }, "Quét 2 mặt tự động (ADF Duplex — nếu máy hỗ trợ)")
  );
  const colorSel = el("select", {},
    el("option", { value: "color" }, "Màu"),
    el("option", { value: "gray" }, "Xám (nhẹ dung lượng)"),
    el("option", { value: "bw" }, "Đen trắng (rõ văn bản)")
  );
  const dpiSel = el("select", {},
    el("option", { value: "300" }, "300 DPI (Khuyên dùng cho văn bản & OCR)"),
    el("option", { value: "200" }, "200 DPI (Nhanh, gọn)"),
    el("option", { value: "150" }, "150 DPI (Xem nhanh)"),
    el("option", { value: "600" }, "600 DPI (Chi tiết cao, chậm)")
  );
  const prefixInput = el("input", { type: "text", value: "TaiLieu-Scan", placeholder: "Tên tệp scan" });
  const maxPagesInput = el("input", { type: "number", value: "35", min: "1", max: "100" });
  const exportPdfChk = el("input", { type: "checkbox", checked: true });
  const nativeDialogChk = el("input", { type: "checkbox", checked: false });
  const dirLink = el("button", {
    type: "button",
    class: "path-link",
    title: "Nhấp để mở thư mục lưu bản scan trong Explorer",
    onClick: async () => {
      try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
    },
  }, "Đang tải...");

  const netIpInput = el("input", { type: "text", placeholder: "IP máy in Wi-Fi (vd: 192.168.1.50)" });
  const netPortInput = el("input", { type: "number", placeholder: "Cổng (trống = tự dò 80/8080)" });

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
    ctl.addEventListener("change", saveProfile);
  }

  function sourceLabel(src) {
    if (src === "feeder") return "Khay ADF";
    if (src === "duplex") return "ADF 2 mặt";
    if (src === "dialog") return "Hộp thoại Windows";
    if (src === "import") return "Ảnh nhập";
    return "Mặt kính";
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

  function renderDevices(list, hint) {
    devices = list || [];
    devicesBox.replaceChildren();
    if (hint) devicesBox.append(el("p", { class: "hint" }, hint));
    if (!devices.length) return;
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
  }

  async function inspectPage(pageId) {
    inspectedPageId = pageId;
    try {
      previewData = await invoke("xem_anh_trang_scan", { maTrang: pageId });
      renderResult(currentResult);
    } catch (e) {
      previewData = null;
      showNote("bad", "Không mở được ảnh xem trước: " + String(e));
      renderResult(currentResult);
    }
  }

  async function markStatus(pageId, status) {
    try {
      currentResult = await invoke("danh_gia_trang_scan", { maTrang: pageId, trangThai: status });
      if (previewData && previewData.page && previewData.page.id === pageId) {
        const updated = currentResult.pages.find((p) => p.id === pageId);
        if (updated) previewData.page = updated;
      }
      renderResult(currentResult);
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  async function editOrder(pageId, action, msg) {
    try {
      currentResult = await invoke("sap_xep_trang_scan", { maTrang: pageId || "", thaoTac: action });
      if (action === "clear") {
        inspectedPageId = null;
        previewData = null;
        showNote("warn", "Đã xóa toàn bộ trang khỏi bảng scan.");
        renderResult(currentResult);
        return;
      }
      if (msg) showNote("ok", msg);
      if (action === "delete" && inspectedPageId === pageId) {
        inspectedPageId = currentResult.pages[0] ? currentResult.pages[0].id : null;
        previewData = null;
        if (inspectedPageId) {
          await inspectPage(inspectedPageId);
          return;
        }
      }
      renderResult(currentResult);
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  async function applyImageEdit(pageId, op, label) {
    if (editingImage) return;
    editingImage = true;
    showNote("ok", "Đang áp dụng: " + label + "...");
    try {
      const updated = await invoke("sua_anh_trang_scan", { maTrang: pageId, thaoTac: op });
      previewData = updated;
      if (currentResult && currentResult.pages) {
        currentResult.pages = currentResult.pages.map((p) => (p.id === pageId ? updated.page : p));
        currentResult.pdfPath = null;
      }
      showNote("ok", "Đã áp dụng '" + label + "' trực tiếp lên ảnh Trang " + updated.page.pageNum + " (sẽ giữ nguyên khi xuất PDF).");
      renderResult(currentResult);
    } catch (e) {
      showNote("bad", String(e));
    } finally {
      editingImage = false;
    }
  }

  async function importImageFromPc() {
    try {
      const picked = await invoke("chon_file", {});
      if (!picked) return;
      showNote("ok", "Đang nhập ảnh vào bảng scan...");
      currentResult = await invoke("nhap_anh_vao_scan", {
        duongDan: picked,
        thuMuc: outDir || null,
        tenFile: prefixInput.value.trim() || null,
      });
      const lastPage = currentResult.pages[currentResult.pages.length - 1];
      showNote("ok", "Đã nhập ảnh vào Trang " + (lastPage ? lastPage.pageNum : currentResult.pages.length) + ".");
      if (lastPage) {
        await inspectPage(lastPage.id);
      } else {
        renderResult(currentResult);
      }
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  async function runScan(extra, label) {
    if (!nativeDialogChk.checked && !devices.length) {
      showNote("warn", "Hãy bấm 'Tìm máy scan (USB / WIA)' hoặc thêm máy mạng eSCL (hoặc tick Hộp thoại Windows) trước khi quét.");
      return;
    }
    saveProfile();
    statusBox.replaceChildren();
    const form = buildForm(extra);
    const ev = await runRead("thuc_hien_scan", { cauHinh: form }, statusBox, label || "Scan tài liệu");
    if (ev && ev.data) {
      currentResult = ev.data;
      const targetId = (extra && extra.replacePageId)
        ? (currentResult.pages.find((p) => p.pageNum === (previewData && previewData.page ? previewData.page.pageNum : 1))?.id || currentResult.pages[0]?.id)
        : (extra && extra.append
          ? currentResult.pages[currentResult.pages.length - 1]?.id
          : currentResult.pages[0]?.id);
      if (targetId) {
        await inspectPage(targetId);
      } else {
        renderResult(currentResult);
      }
    }
  }

  function renderResult(res) {
    currentResult = res;
    resultBox.replaceChildren();
    if (!res || !res.pages || !res.pages.length) return;

    const okCount = res.pages.filter((p) => p.reviewStatus === "ok").length;
    const rescanCount = res.pages.filter((p) => p.reviewStatus === "rescan").length;

    const card = el("div", { class: "card" },
      el("h3", {}, "Bảng dữ liệu kiểm tra kết quả scan (" + res.pages.length + " trang)"),
      el("p", { class: "hint" },
        "Nhấp vào từng dòng để xem rõ, xoay/làm nét thật (kiểu NAPS2), sắp xếp 2 mặt, đánh dấu Đạt hoặc Scan lại đúng trang lỗi. " +
        "Thiết bị: " + res.deviceName + " · Đạt: " + okCount + " · Cần scan lại: " + rescanCount + ".")
    );

    if (res.pdfPath) {
      card.append(el("p", {},
        "Tệp PDF hiện tại: ",
        el("button", {
          type: "button",
          class: "path-link",
          title: "Nhấp để mở thư mục chứa tệp PDF trong Explorer",
          onClick: async () => {
            try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
          },
        }, res.pdfPath)
      ));
    } else {
      card.append(el("p", { class: "hint" }, "Danh sách hoặc ảnh trang vừa thay đổi — bấm 'Xuất PDF từ bảng này' để lưu tệp PDF mới nhất."));
    }

    if (res.warnings && res.warnings.length) {
      for (const w of res.warnings) {
        card.append(el("div", { class: "note warn" }, w));
      }
    }

    // Thanh công cụ nhanh kiểu NAPS2 (Scan thêm, Nhập ảnh, Đảo ngược, Xen kẽ 2 mặt, Xóa bảng)
    const napsBar = el("div", { class: "row" },
      el("button", {
        type: "button",
        class: "primary small",
        onClick: () => void runScan({ append: true }, "Scan thêm trang"),
      }, "+ Scan thêm trang"),
      el("button", {
        type: "button",
        class: "small",
        onClick: () => void importImageFromPc(),
      }, "+ Nhập ảnh từ máy"),
      res.pages.length >= 2 ? el("button", {
        type: "button",
        class: "small",
        title: "Đảo ngược thứ tự toàn bộ các trang (1,2,3 -> 3,2,1)",
        onClick: () => void editOrder("", "reverse", "Đã đảo ngược thứ tự toàn bộ trang."),
      }, "Đảo ngược thứ tự") : null,
      res.pages.length >= 3 ? el("button", {
        type: "button",
        class: "small",
        title: "Ghép 2 nửa danh sách thành xen kẽ (1,3,5 + 2,4,6 -> 1,2,3,4,5,6)",
        onClick: () => void editOrder("", "interleave", "Đã xen kẽ 2 mặt (1,2,3,4...)."),
      }, "Xen kẽ 2 mặt") : null,
      res.pages.length >= 3 ? el("button", {
        type: "button",
        class: "small",
        title: "Dùng cho khay ADF 1 mặt: quét mặt lẻ 1,3,5 rồi lật xấp quét 6,4,2 -> ghép thành 1,2,3,4,5,6",
        onClick: () => void editOrder("", "interleave_reverse", "Đã xen kẽ 2 mặt (đảo nửa sau — chuẩn khay ADF 1 mặt)."),
      }, "Xen kẽ 2 mặt (mặt sau ngược)") : null,
      el("button", {
        type: "button",
        class: "small",
        onClick: () => void editOrder("", "clear"),
      }, "Xóa bảng")
    );
    card.append(napsBar);

    // Bảng dữ liệu kiểm tra từng trang
    const tbody = el("tbody", {}, res.pages.map((p, idx) => {
      const isSelected = p.id === inspectedPageId;
      const dim = (p.width && p.height) ? (p.width + "×" + p.height + " px") : "JPEG";
      return el("tr", {
        class: isSelected ? "scan-row-active" : "",
        onClick: () => void inspectPage(p.id),
      },
        el("td", {}, el("strong", {}, "Trang " + p.pageNum)),
        el("td", {}, el("code", {}, p.fileName || ("trang-" + p.pageNum + ".jpg"))),
        el("td", {}, sourceLabel(p.sourceUsed) + " · " + p.dpi + " DPI · " + p.colorMode),
        el("td", {}, dim + " · " + fmtSize(p.sizeBytes)),
        el("td", {}, statusBadge(p.reviewStatus)),
        el("td", { class: "scan-actions-cell" },
          el("button", {
            type: "button",
            class: "small primary",
            onClick: (e) => { e.stopPropagation(); void inspectPage(p.id); },
          }, "Xem"),
          el("button", {
            type: "button",
            class: "small",
            onClick: (e) => { e.stopPropagation(); void markStatus(p.id, "ok"); },
          }, "Đạt"),
          el("button", {
            type: "button",
            class: "small",
            onClick: (e) => {
              e.stopPropagation();
              void runScan({ replacePageId: p.id }, "Scan lại trang " + p.pageNum);
            },
          }, "Scan lại"),
          el("button", {
            type: "button",
            class: "small",
            disabled: idx === 0,
            onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "up"); },
          }, "↑"),
          el("button", {
            type: "button",
            class: "small",
            disabled: idx === res.pages.length - 1,
            onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "down"); },
          }, "↓"),
          el("button", {
            type: "button",
            class: "small",
            onClick: (e) => { e.stopPropagation(); void editOrder(p.id, "delete"); },
          }, "Xóa")
        )
      );
    }));

    const table = el("table", { class: "scan-table" },
      el("thead", {}, el("tr", {},
        el("th", {}, "Trang"),
        el("th", {}, "Tên tệp"),
        el("th", {}, "Nguồn & Thông số"),
        el("th", {}, "Kích thước"),
        el("th", {}, "Trạng thái"),
        el("th", {}, "Kiểm tra & Thao tác")
      )),
      tbody
    );
    card.append(el("div", { class: "scan-table-wrap" }, table));

    // Khung xem trước & chỉnh ảnh thật (kiểu NAPS2) của dòng đang nhấp chọn
    if (previewData && previewData.page && previewData.dataUrl) {
      const curPage = previewData.page;
      const curIdx = res.pages.findIndex((x) => x.id === curPage.id);
      const prevPage = curIdx > 0 ? res.pages[curIdx - 1] : null;
      const nextPage = (curIdx >= 0 && curIdx + 1 < res.pages.length) ? res.pages[curIdx + 1] : null;

      const zoomClass = previewZoom === "100" ? "scan-zoom-100"
        : previewZoom === "150" ? "scan-zoom-150"
        : previewZoom === "200" ? "scan-zoom-200"
        : "scan-zoom-fit";

      const previewBox = el("div", { class: "scan-preview-box" },
        el("div", { class: "row" },
          el("strong", {}, "Đang kiểm tra Trang " + curPage.pageNum + " / " + res.pages.length + " — " + curPage.fileName),
          statusBadge(curPage.reviewStatus)
        ),
        el("div", { class: "row" },
          el("button", {
            type: "button",
            class: "small",
            disabled: !prevPage,
            onClick: () => { if (prevPage) void inspectPage(prevPage.id); },
          }, "← Trang trước"),
          el("button", {
            type: "button",
            class: "small",
            disabled: !nextPage,
            onClick: () => { if (nextPage) void inspectPage(nextPage.id); },
          }, "Trang sau →"),
          el("button", {
            type: "button",
            class: "small primary",
            onClick: async () => {
              await markStatus(curPage.id, "ok");
              if (nextPage) void inspectPage(nextPage.id);
            },
          }, "Đạt ✓ (qua trang kế)"),
          el("button", {
            type: "button",
            class: "small",
            onClick: () => void markStatus(curPage.id, "rescan"),
          }, "Đánh dấu cần scan lại"),
          el("button", {
            type: "button",
            class: "small",
            onClick: () => void runScan({ replacePageId: curPage.id }, "Scan lại trang " + curPage.pageNum),
          }, "Scan lại ngay trang này"),
          el("button", {
            type: "button",
            class: "small",
            onClick: () => { previewZoom = "fit"; renderResult(currentResult); },
          }, "Vừa khung"),
          el("button", {
            type: "button",
            class: "small",
            onClick: () => {
              previewZoom = previewZoom === "fit" ? "100" : previewZoom === "100" ? "150" : "200";
              renderResult(currentResult);
            },
          }, "Phóng to +")
        ),
        el("div", { class: "row" },
          el("span", { class: "hint" }, "Chỉnh ảnh thật (lưu vào PDF):"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "rotate_left", "Xoay trái 90°"),
          }, "⟲ Xoay trái 90°"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "rotate_right", "Xoay phải 90°"),
          }, "⟳ Xoay phải 90°"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "rotate_180", "Xoay 180°"),
          }, "⇅ Xoay 180°"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "enhance", "Làm rõ văn bản"),
          }, "Làm rõ văn bản"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "gray", "Chuyển Xám"),
          }, "Xám"),
          el("button", {
            type: "button",
            class: "small",
            disabled: editingImage,
            onClick: () => void applyImageEdit(curPage.id, "bw", "Trắng đen rõ chữ"),
          }, "Trắng đen")
        ),
        el("div", { class: "scan-preview-stage" },
          el("img", {
            class: "scan-preview-img " + zoomClass,
            src: previewData.dataUrl,
            alt: "Xem trước trang scan " + curPage.pageNum,
          })
        )
      );
      card.append(previewBox);
    }

    // Thanh hành động xuất & chia sẻ
    const actions = el("div", { class: "row" },
      el("button", {
        type: "button",
        class: "primary",
        onClick: async () => {
          try {
            currentResult = await invoke("xuat_pdf_ban_scan", {
              tenFile: prefixInput.value.trim() || null,
              boTrangLoi: false,
            });
            showNote("ok", "Đã xuất tệp PDF mới từ bảng (" + currentResult.pages.length + " trang): " + currentResult.pdfPath);
            renderResult(currentResult);
          } catch (e) { showNote("bad", String(e)); }
        },
      }, "Xuất PDF từ bảng này"),
      rescanCount > 0 ? el("button", {
        type: "button",
        onClick: async () => {
          try {
            currentResult = await invoke("xuat_pdf_ban_scan", {
              tenFile: prefixInput.value.trim() || null,
              boTrangLoi: true,
            });
            showNote("ok", "Đã xuất PDF (bỏ qua " + rescanCount + " trang đánh dấu lỗi): " + currentResult.pdfPath);
            renderResult(currentResult);
          } catch (e) { showNote("bad", String(e)); }
        },
      }, "Xuất PDF (bỏ trang cần scan lại)") : null,
      el("button", {
        type: "button",
        onClick: async () => {
          try {
            await invoke("gui_ban_scan_sang_dt", {});
            showNote("ok", "Đã đưa bản scan vào hàng đợi gửi sang CAMSCAN. Mở mục 'Kết nối điện thoại' để tải về trên Android.");
          } catch (e) { showNote("bad", String(e)); }
        },
      }, "Gửi sang CAMSCAN"),
      el("button", {
        type: "button",
        onClick: () => showPage("pdf"),
      }, "Mở công cụ PDF / OCR"),
      el("button", {
        type: "button",
        onClick: async () => {
          try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) { showNote("bad", String(e)); }
        },
      }, "Mở thư mục lưu")
    );
    card.append(actions);
    resultBox.append(card);
  }

  async function discover() {
    statusBox.replaceChildren();
    const ev = await runRead("quet_may_scan", {}, statusBox, "Tìm máy scan");
    if (ev && ev.data) {
      renderDevices(ev.data.devices, ev.data.hint);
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
      renderDevices(list, "Đã thêm máy scan mạng chuẩn eSCL/AirScan (không cần cài driver hãng).");
      showNote("ok", "Đã kết nối máy scan mạng tại " + ip + " thành công.");
    } catch (e) {
      showNote("bad", String(e));
    }
  }

  const topCard = el("div", { class: "card" },
    el("h3", {}, "1. Chọn máy scan (đa hãng: Brother, HP, Canon, Epson, Ricoh, Xerox, Kyocera, Fujitsu...)"),
    el("p", { class: "hint" },
      "Hỗ trợ máy scan USB/driver Windows (WIA 2.0) và máy in Wi-Fi/LAN chuẩn eSCL/AirScan. Chế độ Tự động sẽ tự quét Mặt kính nếu khay ADF trống."),
    el("div", { class: "row" },
      el("button", { type: "button", class: "primary", onClick: () => void discover() }, "Tìm máy scan (USB / WIA)"),
      el("button", { type: "button", onClick: () => showPage("printer") }, "Máy in lỗi? Kiểm tra Máy in")
    ),
    el("div", { class: "row" },
      netIpInput,
      netPortInput,
      el("button", { type: "button", onClick: () => void addNetScanner() }, "+ Thêm máy scan Wi-Fi / LAN (eSCL)")
    ),
    devicesBox
  );

  const formCard = el("div", { class: "card" },
    el("h3", {}, "2. Tùy chọn quét (tự nhớ cấu hình gần nhất kiểu NAPS2)"),
    el("div", { class: "row" }, el("label", {}, "Nguồn giấy: ", sourceSel)),
    el("div", { class: "row" }, el("label", {}, "Chế độ màu: ", colorSel), el("label", {}, "Độ phân giải: ", dpiSel)),
    el("div", { class: "row" },
      el("label", {}, "Tên tệp: ", prefixInput),
      el("label", {}, "Số trang ADF tối đa: ", maxPagesInput)
    ),
    el("div", { class: "row" },
      el("label", {}, exportPdfChk, " Tự động ghép thành 1 tệp PDF khổ A4 sau khi quét"),
      el("label", {}, nativeDialogChk, " Dùng hộp thoại chuẩn Windows (dự phòng cho máy scan đời cũ)")
    ),
    el("div", { class: "row" },
      el("span", {}, "Thư mục lưu: "), dirLink,
      el("button", {
        type: "button",
        class: "small",
        onClick: async () => {
          try {
            const picked = await invoke("chon_thu_muc", {});
            if (picked) {
              outDir = picked;
              dirLink.textContent = outDir;
            }
          } catch (e) { showNote("bad", String(e)); }
        },
      }, "Chọn thư mục")
    ),
    el("div", { class: "row" },
      el("button", { type: "button", class: "primary", onClick: () => void runScan({}, "Scan tài liệu") }, "Bắt đầu Scan"),
      el("button", { type: "button", onClick: () => void runScan({ append: true }, "Scan thêm trang") }, "+ Scan thêm trang"),
      el("button", { type: "button", onClick: () => void importImageFromPc() }, "+ Nhập ảnh từ máy")
    )
  );

  root.append(topCard, formCard, statusBox, resultBox);

  void (async () => {
    try {
      outDir = await invoke("thu_muc_scan_mac_dinh", {});
      dirLink.textContent = outDir;
      const cached = await invoke("ds_may_scan", {});
      if (cached && cached.length) {
        renderDevices(cached, "Danh sách máy scan đã dò trong phiên này.");
      } else {
        void discover();
      }
      const last = await invoke("ket_qua_scan_gan_nhat", {});
      if (last && last.pages && last.pages.length) {
        currentResult = last;
        await inspectPage(last.pages[0].id);
      }
    } catch (_) {}
  })();
}
