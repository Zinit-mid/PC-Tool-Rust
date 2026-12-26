// Màn hình Scan tài liệu từ máy in / máy scan (Windows WIA 2.0, tối ưu Brother MFC-L2701D/DW).
// Xây dựng DOM bằng hàm el() an toàn, không dùng chuỗi HTML hay liên kết ngoài.

function renderScanner(root) {
  const statusBox = el("div", {});
  const devicesBox = el("div", {});
  const resultBox = el("div", {});

  let devices = [];
  let selectedIdx = 0;
  let outDir = "";

  const sourceSel = el("select", {},
    el("option", { value: "auto" }, "Tự động (có giấy trên khay ADF thì dùng khay, không thì mặt kính)"),
    el("option", { value: "feeder" }, "Khay nạp giấy liên tục (ADF — tối đa 35 tờ Brother 2701)"),
    el("option", { value: "flatbed" }, "Mặt kính (Flatbed — 1 trang)")
  );
  const colorSel = el("select", {},
    el("option", { value: "color" }, "Màu"),
    el("option", { value: "gray" }, "Xám (tiết kiệm dung lượng)"),
    el("option", { value: "bw" }, "Đen trắng (rõ văn bản)")
  );
  const dpiSel = el("select", {},
    el("option", { value: "300" }, "300 DPI (Khuyên dùng cho văn bản & OCR)"),
    el("option", { value: "200" }, "200 DPI (Nhanh, gọn)"),
    el("option", { value: "150" }, "150 DPI (Xem nhanh)"),
    el("option", { value: "600" }, "600 DPI (Chi tiết cao, chậm)")
  );
  const prefixInput = el("input", { type: "text", value: "TaiLieu-Brother", placeholder: "Tên tệp scan" });
  const maxPagesInput = el("input", { type: "number", value: "35", min: "1", max: "100" });
  const exportPdfChk = el("input", { type: "checkbox", checked: true });
  const dirLabel = el("code", {}, "Đang tải...");

  function renderDevices(list, hint) {
    devices = list || [];
    devicesBox.replaceChildren();
    if (hint) devicesBox.append(el("p", { class: "hint" }, hint));
    if (!devices.length) return;
    if (selectedIdx >= devices.length) selectedIdx = 0;
    const ul = el("ul", {});
    devices.forEach((d, idx) => {
      const caps = [];
      if (d.supportsAdf) caps.push(d.adfReady ? "Khay ADF (đang có giấy)" : "Khay ADF");
      if (d.supportsFlatbed) caps.push("Mặt kính");
      const btn = el("button", {
        type: "button",
        class: idx === selectedIdx ? "primary small" : "small",
        onClick: () => {
          selectedIdx = idx;
          renderDevices(devices, hint);
        },
      }, idx === selectedIdx ? "Đang chọn" : "Chọn máy này");
      ul.append(el("li", {},
        btn, " ",
        el("strong", {}, d.name || "Máy scan WIA"),
        d.isBrother ? " [Brother]" : "",
        caps.length ? " — " + caps.join(", ") : ""
      ));
    });
    devicesBox.append(ul);
  }

  function renderResult(res) {
    resultBox.replaceChildren();
    if (!res) return;
    const card = el("div", { class: "card" },
      el("h3", {}, "Kết quả scan gần nhất (" + res.pages.length + " trang)"),
      el("p", {}, "Thiết bị: " + res.deviceName + " · Nguồn giấy: " + (res.sourceUsed === "feeder" ? "Khay nạp giấy (ADF)" : "Mặt kính"))
    );
    if (res.pdfPath) {
      card.append(el("p", {}, "Tệp PDF đã ghép: ", el("code", {}, res.pdfPath)));
    }
    if (res.warnings && res.warnings.length) {
      for (const w of res.warnings) {
        card.append(el("div", { class: "note warn" }, w));
      }
    }
    const actions = el("div", { class: "row" },
      el("button", {
        type: "button",
        class: "primary",
        onClick: async () => {
          try {
            await invoke("gui_ban_scan_sang_dt", {});
            statusBox.replaceChildren(el("div", { class: "note ok" },
              "Đã đưa bản scan vào hàng đợi gửi sang CAMSCAN. Mở mục 'Kết nối điện thoại' để tải về trên Android."));
          } catch (e) {
            statusBox.replaceChildren(el("div", { class: "note bad" }, String(e)));
          }
        },
      }, "Gửi bản scan sang CAMSCAN"),
      el("button", {
        type: "button",
        onClick: () => showPage("pdf"),
      }, "Mở công cụ PDF / OCR"),
      el("button", {
        type: "button",
        onClick: async () => {
          try { await invoke("mo_thu_muc_ket_qua", {}); } catch (e) {
            statusBox.replaceChildren(el("div", { class: "note bad" }, String(e)));
          }
        },
      }, "Mở thư mục lưu")
    );
    card.append(actions);

    const list = el("ul", {});
    for (const p of res.pages) {
      list.append(el("li", {},
        "Trang " + p.pageNum + " (" + Math.max(1, Math.round(p.sizeBytes / 1024)) + " KB): ",
        el("code", {}, p.path)
      ));
    }
    card.append(list);
    resultBox.append(card);
  }

  async function discover() {
    statusBox.replaceChildren();
    const ev = await runRead("quet_may_scan", {}, statusBox, "Tìm máy scan");
    if (ev && ev.data) {
      renderDevices(ev.data.devices, ev.data.hint);
    }
  }

  async function doScan() {
    if (!devices.length) {
      statusBox.replaceChildren(el("div", { class: "note warn" }, "Hãy bấm 'Tìm máy scan' trước khi quét."));
      return;
    }
    statusBox.replaceChildren();
    const form = {
      deviceIndex: selectedIdx,
      source: sourceSel.value,
      color: colorSel.value,
      dpi: Number(dpiSel.value) || 300,
      maxPages: Number(maxPagesInput.value) || 35,
      outDir: outDir,
      namePrefix: prefixInput.value.trim() || "Scan",
      exportPdf: !!exportPdfChk.checked,
    };
    const ev = await runRead("thuc_hien_scan", { cauHinh: form }, statusBox, "Scan tài liệu");
    if (ev && ev.data) {
      renderResult(ev.data);
    }
  }

  const topCard = el("div", { class: "card" },
    el("h3", {}, "Scan tài liệu từ máy in đa năng (Brother MFC-L2701D/DW & WIA 2.0)"),
    el("p", { class: "hint" },
      "Hỗ trợ Mặt kính và Khay nạp giấy tự động (ADF). Với Brother MFC-L2701D/DW, hãy đảm bảo máy đã bật, cắm USB hoặc cùng Wi-Fi và cài đủ gói Brother Full Driver."),
    el("div", { class: "row" },
      el("button", { type: "button", class: "primary", onClick: () => void discover() }, "Tìm máy scan"),
      el("button", { type: "button", onClick: () => showPage("printer") }, "Máy in bị lỗi? Kiểm tra Máy in")
    ),
    devicesBox
  );

  const formCard = el("div", { class: "card" },
    el("h3", {}, "Tùy chọn quét"),
    el("div", { class: "row" }, el("label", {}, "Nguồn giấy: ", sourceSel)),
    el("div", { class: "row" }, el("label", {}, "Chế độ màu: ", colorSel), el("label", {}, "Độ phân giải: ", dpiSel)),
    el("div", { class: "row" },
      el("label", {}, "Tên tệp: ", prefixInput),
      el("label", {}, "Số trang ADF tối đa: ", maxPagesInput)
    ),
    el("div", { class: "row" },
      el("label", {}, exportPdfChk, " Tự động ghép thành 1 tệp PDF khổ A4 sau khi quét")
    ),
    el("div", { class: "row" },
      el("span", {}, "Thư mục lưu: "), dirLabel,
      el("button", {
        type: "button",
        class: "small",
        onClick: async () => {
          try {
            const picked = await invoke("chon_thu_muc", {});
            if (picked) {
              outDir = picked;
              dirLabel.textContent = outDir;
            }
          } catch (e) {
            statusBox.replaceChildren(el("div", { class: "note bad" }, String(e)));
          }
        },
      }, "Chọn thư mục")
    ),
    el("div", { class: "row" },
      el("button", { type: "button", class: "primary", onClick: () => void doScan() }, "Bắt đầu Scan")
    )
  );

  root.append(topCard, formCard, statusBox, resultBox);

  void (async () => {
    try {
      outDir = await invoke("thu_muc_scan_mac_dinh", {});
      dirLabel.textContent = outDir;
      const last = await invoke("ket_qua_scan_gan_nhat", {});
      if (last) renderResult(last);
    } catch (_) {}
  })();
}
