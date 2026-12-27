// Màn hình Kết nối điện thoại (CamScan Connect v1 — LAN nội bộ, không gửi lên mạng).
// Xây dựng DOM bằng hàm el() an toàn, không dùng chuỗi HTML hay liên kết ngoài.

function renderConnect(root) {
  const statusBox = el("div", {});
  const body = el("div", {});

  function drawQr(canvas, size, bits) {
    if (!size || !bits || bits.length !== size * size) return;
    const quiet = 4;
    const scale = Math.max(3, Math.floor(220 / (size + quiet * 2)));
    const dim = (size + quiet * 2) * scale;
    canvas.width = dim;
    canvas.height = dim;
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, dim, dim);
    ctx.fillStyle = "#0d2439";
    for (let r = 0; r < size; r++) {
      for (let c = 0; c < size; c++) {
        if (bits.charAt(r * size + c) === "1") {
          ctx.fillRect((c + quiet) * scale, (r + quiet) * scale, scale, scale);
        }
      }
    }
  }

  function fmtSize(n) {
    if (n >= 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + " MB";
    return Math.max(1, Math.round(n / 1024)) + " KB";
  }

  function showErr(e) {
    statusBox.replaceChildren(el("div", { class: "note bad" }, String(e)));
  }

  async function refresh() {
    try {
      const st = await invoke("trang_thai_ket_noi_dt", {});
      paint(st);
    } catch (e) {
      showErr(e);
    }
  }

  function paint(st) {
    body.replaceChildren();

    const ctrlCard = el("div", { class: "card" },
      el("h3", {}, "Kết nối điện thoại CAMSCAN (mạng LAN / Wi-Fi)"),
      el("p", { class: "hint" },
        "Truyền tài liệu 2 chiều trực tiếp trong cùng mạng Wi-Fi hoặc điểm phát sóng (Hotspot). " +
        "Không dùng Internet, không tự chạy tệp nhận được, đối chiếu SHA-256 mọi tệp.")
    );

    const row = el("div", { class: "row" });
    if (!st.running) {
      row.append(
        el("button", {
          type: "button",
          class: "primary",
          onClick: async () => {
            try {
              const next = await invoke("bat_ket_noi_dt", { cong: null });
              statusBox.replaceChildren(el("div", { class: "note ok" },
                "Đã bật máy chủ LAN tại " + next.ip + ":" + next.port + ". Mở CAMSCAN trên Android để quét mã QR."));
              paint(next);
            } catch (e) { showErr(e); }
          },
        }, "Bật kết nối điện thoại")
      );
    } else {
      row.append(
        el("button", {
          type: "button",
          onClick: async () => {
            try {
              const next = await invoke("tat_ket_noi_dt", {});
              statusBox.replaceChildren(el("div", { class: "note warn" }, "Đã tắt kết nối điện thoại."));
              paint(next);
            } catch (e) { showErr(e); }
          },
        }, "Tắt kết nối"),
        el("button", {
          type: "button",
          onClick: async () => {
            try {
              const next = await invoke("tao_lai_pin_dt", {});
              statusBox.replaceChildren(el("div", { class: "note ok" }, "Đã tạo mã PIN & QR mới."));
              paint(next);
            } catch (e) { showErr(e); }
          },
        }, "Tạo mã PIN mới"),
        el("button", {
          type: "button",
          onClick: () => void refresh(),
        }, "Làm mới")
      );
    }
    ctrlCard.append(row);

    // Tự bật khi mở Tool PC (nhớ thiết bị đã ghép nối)
    const autoChk = el("input", { type: "checkbox" });
    autoChk.checked = Boolean(st.autoStart);
    autoChk.addEventListener("change", async () => {
      try {
        const next = await invoke("dat_tu_bat_ket_noi_dt", { bat: autoChk.checked });
        statusBox.replaceChildren(el("div", { class: "note ok" },
          autoChk.checked
            ? "Đã bật: Tool PC sẽ nhớ điện thoại và tự mở kết nối LAN khi khởi động."
            : "Đã tắt tự bật kết nối LAN khi khởi động."));
        paint(next);
      } catch (e) { showErr(e); }
    });
    ctrlCard.append(el("label", { class: "row" },
      autoChk,
      el("span", {}, "Tự bật kết nối LAN khi mở Tool PC (ghi nhớ điện thoại đã ghép nối, không cần quét QR lại)")
    ));

    // Chẩn đoán và mở tường lửa Windows (chỉ cho mạng LAN cùng lớp mạng)
    if (st.firewall) {
      const fwClass = st.firewall.needsFix ? "note warn" : (st.firewall.ruleExists ? "note ok" : "hint");
      const fwBox = el("div", { class: fwClass },
        el("div", {}, st.firewall.summary),
        el("div", { class: "row" },
          el("button", {
            type: "button",
            class: st.firewall.needsFix ? "primary" : "small",
            onClick: async () => {
              try {
                const next = await invoke("mo_tuong_lua_ket_noi_dt", {});
                statusBox.replaceChildren(el("div", { class: "note ok" },
                  "Đã mở tường lửa Windows cho cổng " + next.port + " (chỉ thiết bị trong cùng mạng LAN)."));
                paint(next);
              } catch (e) { showErr(e); }
            },
          }, st.firewall.ruleExists ? "Cập nhật luật tường lửa (" + st.port + ")" : "Mở tường lửa Windows cho cổng " + st.port + " (LAN nội bộ)")
        )
      );
      ctrlCard.append(fwBox);
    }

    // Thư mục nhận tệp
    const dirRow = el("div", { class: "row" },
      el("span", {}, "Thư mục lưu tệp nhận từ điện thoại: "),
      el("button", {
        type: "button",
        class: "path-link",
        title: "Nhấp để mở thư mục nhận trong Explorer",
        onClick: async () => {
          try { await invoke("mo_thu_muc_nhan_dt", {}); } catch (e) { showErr(e); }
        },
      }, st.receiveDir),
      el("button", {
        type: "button",
        class: "small",
        onClick: async () => {
          try {
            const picked = await invoke("chon_thu_muc", {});
            if (!picked) return;
            const next = await invoke("doi_thu_muc_nhan_dt", { thuMuc: picked });
            statusBox.replaceChildren(el("div", { class: "note ok" }, "Đã đổi thư mục nhận tệp."));
            paint(next);
          } catch (e) { showErr(e); }
        },
      }, "Đổi thư mục"),
      el("button", {
        type: "button",
        class: "small",
        onClick: async () => {
          try { await invoke("mo_thu_muc_nhan_dt", {}); } catch (e) { showErr(e); }
        },
      }, "Mở thư mục")
    );
    ctrlCard.append(dirRow);
    body.append(ctrlCard);

    if (st.running) {
      const qrCard = el("div", { class: "card" },
        el("h3", {}, "Quét mã QR hoặc nhập tay trên CAMSCAN"),
        el("p", {}, "Máy tính: " + st.pcName + " · Địa chỉ LAN: " + st.ip + ":" + st.port + " · Mã PIN: " + st.pin)
      );
      if (Array.isArray(st.lanCandidates) && st.lanCandidates.length > 1) {
        const ipSel = el("select", { "aria-label": "Chọn địa chỉ IP mạng LAN" });
        for (const cand of st.lanCandidates) {
          const opt = el("option", { value: cand.ip },
            cand.ip + " — " + cand.adapter + (cand.isVirtual ? " (card ảo/VPN)" : ""));
          if (cand.ip === st.ip) opt.selected = true;
          ipSel.append(opt);
        }
        ipSel.addEventListener("change", async () => {
          try {
            const next = await invoke("chon_ip_ket_noi_dt", { ip: ipSel.value });
            statusBox.replaceChildren(el("div", { class: "note ok" }, "Đã đổi IP hiển thị sang " + next.ip + "."));
            paint(next);
          } catch (e) { showErr(e); }
        });
        qrCard.append(el("div", { class: "row" },
          el("span", {}, "Nếu máy có nhiều card mạng/VPN, chọn đúng IP Wi-Fi/LAN:"),
          ipSel
        ));
      }
      if (st.pinLocked) {
        qrCard.append(el("div", { class: "note bad" }, "Mã PIN đã bị khóa do nhập sai quá 5 lần. Hãy bấm 'Tạo mã PIN mới'."));
      }
      if (st.qrSize > 0 && st.qrBits) {
        const canvas = el("canvas", { "aria-label": "Mã QR ghép nối CAMSCAN" });
        drawQr(canvas, st.qrSize, st.qrBits);
        qrCard.append(canvas);
      }
      body.append(qrCard);
    }

    // Gửi tệp từ PC sang điện thoại
    const outCard = el("div", { class: "card" },
      el("h3", {}, "Gửi tệp từ PC sang điện thoại (" + st.outbox.length + ")"),
      el("div", { class: "row" },
        el("button", {
          type: "button",
          class: "primary",
          onClick: async () => {
            try {
              const picked = await invoke("chon_file", {});
              if (!picked) return;
              const next = await invoke("them_file_gui_dt", { duongDan: picked });
              statusBox.replaceChildren(el("div", { class: "note ok" }, "Đã đưa tệp vào hàng đợi gửi sang CAMSCAN."));
              paint(next);
            } catch (e) { showErr(e); }
          },
        }, "Chọn tệp để gửi sang điện thoại")
      )
    );
    if (!st.outbox.length) {
      outCard.append(el("p", { class: "hint" }, "Chưa có tệp nào trong hàng đợi gửi."));
    } else {
      const list = el("ul", {});
      for (const item of st.outbox) {
        list.append(el("li", {},
          el("span", {}, item.name + " (" + fmtSize(item.size) + ")" + (item.downloaded ? " — Điện thoại đã tải" : " — Chờ tải")),
          " ",
          el("button", {
            type: "button",
            class: "small",
            onClick: async () => {
              try { paint(await invoke("bo_file_gui_dt", { maFile: item.id })); } catch (e) { showErr(e); }
            },
          }, "Bỏ")
        ));
      }
      outCard.append(list);
    }
    body.append(outCard);

    // Tệp đã nhận từ điện thoại
    const rxCard = el("div", { class: "card" },
      el("h3", {}, "Tệp đã nhận từ điện thoại (" + st.received.length + ")")
    );
    if (!st.received.length) {
      rxCard.append(el("p", { class: "hint" }, "Chưa nhận tệp nào trong phiên này."));
    } else {
      rxCard.append(el("p", { class: "hint" }, "Nhấp trực tiếp vào đường dẫn bên dưới để mở thư mục chứa tệp và chọn sẵn tệp đó."));
      const list = el("ul", {});
      for (const f of st.received) {
        list.append(el("li", {},
          el("strong", {}, f.savedName),
          " (" + fmtSize(f.size) + ", từ " + f.fromDevice + ") — ",
          el("button", {
            type: "button",
            class: "path-link",
            title: "Nhấp để mở thư mục và bôi chọn sẵn tệp này",
            onClick: async () => {
              try { await invoke("mo_vi_tri_file_nhan_dt", { maFile: f.id }); } catch (e) { showErr(e); }
            },
          }, f.path)
        ));
      }
      rxCard.append(list);
    }
    body.append(rxCard);

    // Thiết bị đã ghép nối
    const devCard = el("div", { class: "card" },
      el("h3", {}, "Thiết bị điện thoại đang tin cậy (" + st.devices.length + ")")
    );
    if (!st.devices.length) {
      devCard.append(el("p", { class: "hint" }, "Chưa có điện thoại nào ghép nối."));
    } else {
      const list = el("ul", {});
      for (const d of st.devices) {
        list.append(el("li", {},
          el("span", {}, d.deviceName + " (" + d.deviceId + ") "),
          el("button", {
            type: "button",
            class: "small",
            onClick: async () => {
              try {
                const next = await invoke("thu_hoi_thiet_bi_dt", { maThietBi: d.deviceId });
                statusBox.replaceChildren(el("div", { class: "note warn" }, "Đã thu hồi quyền thiết bị " + d.deviceName + "."));
                paint(next);
              } catch (e) { showErr(e); }
            },
          }, "Thu hồi")
        ));
      }
      devCard.append(list);
    }
    body.append(devCard);
  }

  root.append(statusBox, body);
  void refresh();
}
