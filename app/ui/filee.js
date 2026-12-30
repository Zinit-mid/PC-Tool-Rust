// Màn hình Chuyển đổi file đa năng (gọi công cụ ngoài `filee` CLI - KnifeLemon/Filee, MIT).

function renderFilee(content) {
  const statusCard = el("div", { class: "card" }, el("p", { class: "hint" }, "Đang kiểm tra công cụ Filee..."));
  const workCard = el("div", { class: "card" });
  const jobBox = el("div", {});
  content.append(statusCard, workCard, jobBox);

  const state = {
    files: [],
    outputDir: "",
    popularFormats: ["pdf", "png", "jpg", "webp", "docx", "xlsx", "mp4", "mp3", "zip"],
  };

  function renderWork(installed) {
    workCard.replaceChildren();
    if (!installed) {
      workCard.append(
        el("h3", {}, "Chuyển đổi 300+ định dạng offline"),
        el("p", { class: "hint" }, "Cài đặt Filee (giấy phép MIT, chạy hoàn toàn trên máy, không tải file lên mạng) để sử dụng tính năng này.")
      );
      return;
    }

    const fileListEl = el("div", { class: "note" });
    function refreshFiles() {
      fileListEl.replaceChildren();
      if (state.files.length === 0) {
        fileListEl.textContent = "Chưa chọn file nào.";
        return;
      }
      fileListEl.append(
        el("strong", {}, `Đã chọn ${state.files.length} file:`),
        el("ul", { style: "margin:6px 0 0 18px;padding:0;" },
          ...state.files.slice(0, 20).map((f) => el("li", {}, f)),
          ...(state.files.length > 20 ? [el("li", { class: "hint" }, `... và ${state.files.length - 20} file khác`)] : [])
        )
      );
    }
    refreshFiles();

    const formatInput = el("input", {
      type: "text",
      placeholder: "Ví dụ: pdf, jpg, webp, docx, mp3...",
      value: "pdf",
      style: "width:180px;",
    });

    const chipRow = el("div", { class: "row", style: "flex-wrap:wrap;gap:6px;margin-top:6px;" },
      ...state.popularFormats.map((fmt) =>
        el("button", {
          type: "button",
          onClick: () => { formatInput.value = fmt; },
        }, fmt.toUpperCase())
      )
    );

    const outDirLabel = el("span", { class: "hint" }, state.outputDir || "Lưu ngay cạnh file gốc");
    const qualityInput = el("input", {
      type: "number",
      min: "1",
      max: "100",
      placeholder: "Mặc định",
      style: "width:100px;",
    });
    const overwriteCheck = el("input", { type: "checkbox" });

    const convertBtn = el("button", {
      type: "button",
      class: "primary",
      onClick: async () => {
        const target = formatInput.value.trim();
        if (state.files.length === 0) {
          await showMessage("Thiếu file", "Hãy chọn ít nhất 1 file để chuyển đổi.");
          return;
        }
        if (!target) {
          await showMessage("Thiếu định dạng", "Hãy nhập hoặc chọn định dạng đích.");
          return;
        }
        let quality = null;
        if (qualityInput.value.trim() !== "") {
          const q = Number(qualityInput.value.trim());
          if (!Number.isInteger(q) || q < 1 || q > 100) {
            await showMessage("Chất lượng không hợp lệ", "Chất lượng phải là số nguyên từ 1 đến 100.");
            return;
          }
          quality = q;
        }
        try {
          const preview = await invoke("xem_truoc_chuyen_filee", {
            cacFile: state.files,
            dinhDangDich: target,
            thuMucLuu: state.outputDir || null,
            chatLuong: quality,
            ghiDe: overwriteCheck.checked,
          });
          await runFix(preview, jobBox);
        } catch (e) {
          await showMessage("Không chuyển đổi được", errorText(e));
        }
      },
    }, "Chuyển đổi ngay");

    workCard.append(
      el("h3", {}, "Chọn file và định dạng đích"),
      el("div", { class: "row" },
        el("button", {
          type: "button",
          class: "primary",
          onClick: async () => {
            try {
              const picked = await invoke("chon_file_filee");
              if (Array.isArray(picked) && picked.length > 0) {
                state.files = picked;
                refreshFiles();
              }
            } catch (e) {
              await showMessage("Không chọn được file", errorText(e));
            }
          },
        }, "Chọn file..."),
        el("button", {
          type: "button",
          onClick: () => {
            state.files = [];
            refreshFiles();
          },
        }, "Xóa danh sách")
      ),
      fileListEl,
      el("div", { class: "row", style: "margin-top:12px;" },
        el("label", {}, "Định dạng đích: ", formatInput)
      ),
      chipRow,
      el("div", { class: "row", style: "margin-top:12px;" },
        el("button", {
          type: "button",
          onClick: async () => {
            try {
              const dir = await invoke("chon_thu_muc", { tieuDe: "Chọn thư mục lưu kết quả" });
              if (dir) {
                state.outputDir = dir;
                outDirLabel.textContent = dir;
              }
            } catch (e) {
              await showMessage("Không chọn được thư mục", errorText(e));
            }
          },
        }, "Chọn thư mục lưu..."),
        el("button", {
          type: "button",
          onClick: () => {
            state.outputDir = "";
            outDirLabel.textContent = "Lưu ngay cạnh file gốc";
          },
        }, "Mặc định"),
        outDirLabel
      ),
      el("div", { class: "row", style: "margin-top:10px;" },
        el("label", {}, "Chất lượng (1–100, tùy chọn): ", qualityInput),
        el("label", { style: "margin-left:12px;" }, overwriteCheck, " Ghi đè nếu file đã tồn tại")
      ),
      el("div", { class: "row", style: "margin-top:12px;" }, convertBtn)
    );
  }

  async function loadStatus() {
    try {
      const data = await invoke("trang_thai_filee");
      const st = data.status || {};
      if (Array.isArray(data.popularFormats) && data.popularFormats.length > 0) {
        state.popularFormats = data.popularFormats;
      }
      statusCard.replaceChildren(
        el("h3", {}, "Trạng thái Filee (CLI)"),
        st.installed
          ? el("div", { class: "note ok" },
              `Đã sẵn sàng (${st.version || "filee"}). Đường dẫn: ${st.executable || "filee"}`
            )
          : el("div", { class: "note warn" },
              "Máy chưa có Filee. Bạn có thể cài đặt trực tiếp qua WinGet (mã gói: KnifeLemon.Filee)."
            ),
        el("div", { class: "row", style: "margin-top:8px;" },
          ...(!st.installed ? [
            el("button", {
              type: "button",
              class: "primary",
              onClick: async () => {
                try {
                  const preview = await invoke("xem_truoc_cai_filee");
                  const done = await runFix(preview, jobBox);
                  if (done?.outcome === "succeeded") await loadStatus();
                } catch (e) {
                  await showMessage("Chưa cài được Filee", errorText(e));
                }
              },
            }, "Cài Filee (WinGet)")
          ] : []),
          el("button", {
            type: "button",
            onClick: loadStatus,
          }, "Kiểm tra lại")
        )
      );
      renderWork(!!st.installed);
    } catch (e) {
      statusCard.replaceChildren(el("div", { class: "note bad" }, "Không kiểm tra được Filee: " + errorText(e)));
    }
  }

  loadStatus();
}
