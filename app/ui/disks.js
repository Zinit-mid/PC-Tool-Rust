// Quản lý phân vùng: dữ liệu đọc từ Windows; chỉ gửi lựa chọn đã định kiểu về Rust.
"use strict";
function renderDisks(container) {
  const MiB = 1024 ** 2;
  const gib = n => n > 0 && n < 1024 * MiB ? (n/MiB).toLocaleString("vi-VN",{maximumFractionDigits:2})+" MiB" : (n / 1024 ** 3).toLocaleString("vi-VN", { maximumFractionDigits: 2 }) + " GiB";
  const enc = s => ({ Pending: "Chưa kiểm tra mã hóa", Clear: "Không mã hóa", Encrypted: "BitLocker / mã hóa", Unknown: "Chưa xác minh mã hóa" }[s] || "Chưa xác minh");
  const type = p => p.os ? "Windows" : p.protected ? (p.kind || "Phân vùng bảo vệ") : (p.label || p.kind || "Phân vùng");
  const reportBox = el("div", {});
  const editor = el("div", { class: "card", hidden: true });
  const jobs = el("div", {});
  const status = el("p", { role: "status", class: "hint" });
  const scanButton = el("button", { type: "button", class: "primary" }, "Quét / làm mới");
  const fieldset = el("fieldset", { class: "disk-controls" }, reportBox, editor);
  let snapshot = null;
  let selected = null;
  let busy = false;

  async function refresh() {
    if (busy) return;
    busy = true;
    scanButton.disabled = true;
    fieldset.disabled = true;
    snapshot = null;
    selected = null;
    editor.hidden = true;
    reportBox.replaceChildren();
    status.textContent = "Đang đọc sơ đồ ổ đĩa…";
    try {
      const r = await invoke("quet_phan_vung", {disk:null,partition:null});
      snapshot = r;
      status.textContent = r.disks.length + " ổ vật lý được Windows nhận diện. " + (r.admin ? "Chọn phân vùng để kiểm tra chi tiết." : "Đang xem với quyền thường. Để chỉnh sửa, hãy mở Tool PC bằng Run as administrator.");
      draw();
    } catch (e) {
      status.textContent = "Không quét được: " + errorText(e);
    } finally {
      busy = false;
      scanButton.disabled = false;
      fieldset.disabled = false;
    }
  }

  function draw() {
    reportBox.replaceChildren();
    if (!snapshot?.disks.length) {
      reportBox.append(el("div", { class: "note warn" }, "Không tìm thấy ổ đĩa."));
      return;
    }
    for (const d of snapshot.disks) {
      const entries = [
        ...d.partitions.map(p => ({ p, offset: p.offset, size: p.size, text: (p.letter ? p.letter + ": · " : "") + type(p) })),
        ...d.gaps.map(g => ({ g, offset: g.offset, size: g.size, text: "Chưa cấp phát" })),
      ].sort((a, b) => a.offset - b.offset);
      const choose = async e => {
        if (busy) return;
        selected = {d,...e};
        draw();
        if (!snapshot.admin || !d.writable || e.p?.protected || e.g) {
          showEditor();
        } else {
          busy = fieldset.disabled = scanButton.disabled = true;
          editor.hidden = false;
          fill(editor,el("p",{role:"status"},"Đang kiểm tra BitLocker và giới hạn dung lượng của " + e.text + "…"));
          editor.scrollIntoView({block:"nearest"});
          try {
            const r = await invoke("quet_phan_vung",{disk:d.number, partition:e.p.number});
            const fresh = r.disks.find(x=>x.number===d.number && x.id===d.id && x.token===d.token);
            const part = fresh?.partitions.find(x=>x.number===e.p.number && x.offset===e.offset);
            if (!part) throw new Error("Bố cục ổ đã thay đổi. Hãy quét lại.");
            snapshot.usedLetters=r.usedLetters;
            snapshot.admin=r.admin;
            Object.assign(e.p,part);
            d.writable=fresh.writable;
            draw();
            showEditor();
          } catch(err) {
            fill(editor,el("p",{class:"note bad"},errorText(err)));
          } finally { busy = fieldset.disabled = scanButton.disabled = false; }
        }
        editor.scrollIntoView({block:"nearest"});
      };
      const map = el("div", { class: "disk-map", "aria-label": "Sơ đồ phân vùng đĩa " + d.number },
        entries.map(e => {
          const b = el("button", { type: "button", class: "disk-segment " + (e.g ? "disk-free" : e.p.protected ? "disk-protected" : "disk-data"),
            title: e.text + " • " + gib(e.size), "aria-pressed": String(selected?.d.number === d.number && selected?.offset === e.offset),
            onClick: () => choose(e) }, el("strong", {}, e.text), el("span", {}, gib(e.size)));
          b.style.flexGrow = String(Math.max(1, e.size / Math.max(d.size, 1) * 100));
          return b;
        }));
      const table = el("table", { class: "findings disk-table" },
        el("thead", {}, el("tr", {}, ["Phân vùng", "Dung lượng", "Còn trống", "Định dạng", "Trạng thái", ""].map(s => el("th", {}, s)))),
        el("tbody", {}, entries.map(e => el("tr", {},
          el("td", {}, e.text),
          el("td", {}, gib(e.size)),
          el("td", {}, e.g ? gib(e.size) : e.p.fs ? gib(e.p.free) : "—"),
          el("td", {}, e.p?.fs || "—"),
          el("td", {}, e.g ? "Chưa cấp phát" : e.p.protected ? "Bảo vệ · " + enc(e.p.encryption) : enc(e.p.encryption)),
          el("td", {}, el("button", { type: "button", onClick: () => choose(e) }, "Chọn"))))));
      reportBox.append(el("div", { class: "card disk-card" },
        el("div", { class: "row disk-heading" }, el("h3", {}, "Đĩa " + d.number + " · " + d.name),
          el("strong", {}, gib(d.size))),
        el("p", { class: "hint" }, [d.bus, d.style, d.health, snapshot.admin && d.writable ? "Chọn để kiểm tra thao tác" : "Chỉ đọc / không hỗ trợ thay đổi"].join(" · ")),
        map, el("div",{class:"disk-scroll"},table)));
    }
  }

  function showEditor() {
    editor.hidden = false;
    const { d, p, g } = selected;
    const letterChoices = Array.from({length: 23}, (_, i) => String.fromCharCode(68+i)).filter(l => !snapshot.usedLetters.includes(l));
    const op = el("select", { "aria-label": "Thao tác" });
    const settings = el("div", {});
    const warning = el("div", { class: "note warn" },
      "Hãy sao lưu dữ liệu quan trọng sang ổ khác. Không tắt máy, tháo ổ hoặc thoát ứng dụng khi đang ghi phân vùng.");
    const consent = el("input", { type: "checkbox" });
    const apply = el("button", { type: "button", class: "primary", disabled: true }, "Xem trước thay đổi");
    const options = [];
    if (snapshot.admin && d.writable) {
      if (g && g.size >= 64 * MiB && letterChoices.length) options.push(["create", "Tạo phân vùng mới"]);
      if (p && !p.protected && p.encryption === "Clear") {
        if (Math.ceil(p.min/MiB) <= Math.floor((p.size-1)/MiB)) options.push(["shrink", "Thu nhỏ / chia ổ"]);
        if (Math.ceil((p.size+1)/MiB) <= Math.floor(p.max/MiB)) options.push(["extend", "Mở rộng / gộp vùng trống"]);
        if (p.edit && letterChoices.length) options.push(["letter", "Đổi ký tự ổ"]);
        if (p.edit) options.push(["label", "Đổi tên ổ"]);
      }
    }
    fill(editor, el("h3", {}, "Đĩa " + d.number + " · " + (p ? (p.letter ? p.letter + ": · " : "") + type(p) : "Vùng chưa cấp phát") + " · " + gib(selected.size)));
    if (!options.length) {
      editor.append(el("p", { class: "note warn" }, p?.protected ? "Phân vùng hệ thống hoặc được bảo vệ." :
        g && g.size < 64*MiB ? "Cần ít nhất 64 MiB chưa cấp phát để tạo phân vùng." :
        !snapshot.admin || p?.reason==="admin" ? "Để chỉnh sửa, đóng Tool PC rồi nhấp chuột phải vào Tool-PC.exe và chọn Run as administrator (Chạy với quyền quản trị)." :
        !d.writable ? "Đĩa chỉ đọc, ngoại tuyến hoặc không đáp ứng yêu cầu an toàn." :
        p?.reason==="page" ? "Ổ đang chứa bộ nhớ ảo Windows (pagefile). Đã khóa thay đổi để bảo vệ hệ thống." :
        p?.reason==="unknown" ? "Không xác minh được vị trí bộ nhớ ảo Windows." :
        p?.reason==="health" ? "Không xác nhận được trạng thái tốt của phân vùng." :
        p?.encryption !== "Clear" && p ?
        "Không thay đổi: phân vùng được bảo vệ, đang mã hóa hoặc chưa xác minh được BitLocker." :
        "Không có thao tác khả dụng. Windows chưa trả về giới hạn đổi kích thước phù hợp hoặc phân vùng không hỗ trợ chỉnh sửa."));
      return;
    }
    for (const [id, name] of options) op.append(el("option", { value: id }, name));
    let readForm = () => ({});
    const field = (label, input) => el("label", { class: "disk-field" }, el("span", {}, label), input);
    function fields() {
      const mode = op.value;
      consent.checked = false;
      apply.disabled = true;
      settings.replaceChildren();
      if (mode === "create") {
        const max = Math.floor(g.size/MiB);
        const size = el("input", { type: "number", min: 64, max, step: 1, value: max });
        const letter = el("select", {}, letterChoices.map(l => el("option", { value: l }, l + ":")));
        const fs = el("select", {}, ["NTFS", "exFAT"].map(f => el("option", { value: f }, f)));
        const label = el("input", { type: "text", maxlength: 15, value: "Data" });
        settings.append(el("div", { class: "disk-fields" }, field("Dung lượng mới (MiB)", size),
          field("Ký tự ổ", letter), field("Hệ thống tệp", fs), field("Tên ổ", label)));
        readForm = () => {
          const n = Number(size.value);
          if (!Number.isSafeInteger(n) || n < 64 || n > max) throw new Error("Dung lượng từ 64 đến " + max + " MiB.");
          return { op: "create", offset: g.offset, size: n*MiB, letter: letter.value, fs: fs.value, label: label.value };
        };
      } else if (mode === "shrink" || mode === "extend") {
        const min = mode === "shrink" ? Math.max(1, Math.ceil(p.min/MiB)) : Math.ceil((p.size+1)/MiB);
        const max = mode === "shrink" ? Math.floor((p.size-1)/MiB) : Math.floor(p.max/MiB);
        const input = el("input", { type: "number", min, max, step: 1, value: mode === "shrink" ? Math.max(min, Math.min(max, Math.floor(p.size/MiB) - 20*1024)) : max });
        const estimate = el("p", { class: "note" });
        const update = () => {
          const n = Number(input.value);
          estimate.textContent = n >= min && n <= max ?
            gib(p.size) + " → " + gib(n*MiB) + " · " + (mode === "shrink" ? "Tạo vùng trống " : "Sử dụng vùng trống ") + gib(Math.abs(p.size-n*MiB)) :
            "Dung lượng ngoài giới hạn cho phép.";
        };
        input.addEventListener("input", update); update();
        settings.append(field("Tổng dung lượng sau thay đổi (MiB)", input),
          el("p", { class: "hint" }, "Giới hạn Windows: " + min.toLocaleString("vi-VN") + " – " + max.toLocaleString("vi-VN") + " MiB."), estimate);
        readForm = () => {
          const n = Number(input.value);
          if (!Number.isSafeInteger(n) || n < min || n > max) throw new Error("Dung lượng ngoài giới hạn Windows.");
          return { op: "resize", partition: p.number, size: n*MiB };
        };
      } else if (mode === "letter") {
        const letter = el("select", {}, letterChoices.map(l => el("option", { value: l }, l + ":")));
        settings.append(field("Ký tự mới", letter), el("p", { class: "hint" }, "Phần mềm và lối tắt đang dùng ký tự cũ có thể không hoạt động."));
        readForm = () => ({ op: "letter", partition: p.number, letter: letter.value });
      } else {
        const label = el("input", { type: "text", maxlength: 15, value: p.label || "Data" });
        settings.append(field("Tên mới", label));
        readForm = () => ({ op: "label", partition: p.number, label: label.value });
      }
    }
    op.addEventListener("change", fields);
    consent.addEventListener("change", () => { apply.disabled = !consent.checked; });
    apply.addEventListener("click", async () => {
      if (busy || !consent.checked) return;
      let request;
      try { request = { disk: d.number, token: d.token, ...readForm() }; }
      catch (e) { await showMessage("Kiểm tra lại", errorText(e)); return; }
      busy = true;
      scanButton.disabled = true;
      fieldset.disabled = true;
      jobs.replaceChildren();
      status.textContent = "Đang kiểm tra bố cục thực tế trước khi xác nhận…";
      try {
        const preview = await invoke("xem_truoc_phan_vung", { yeuCau: request });
        await runFix(preview, jobs);
      } catch (e) {
        await showMessage("Chưa thực hiện", errorText(e));
      } finally {
        busy = false;
        await refresh();
      }
    });
    editor.append(field("Thao tác", op), settings, warning,
      el("label", { class: "row" }, consent, "Tôi đã sao lưu dữ liệu cần giữ và hiểu rủi ro."), apply);
    fields();
  }

  scanButton.addEventListener("click", refresh);
  container.append(el("div", { class: "card" },
    el("h3", {}, "Quản lý ổ đĩa & phân vùng"),
    el("p", {}, "Chia ổ bằng cách thu nhỏ phân vùng, sau đó tạo ổ mới từ vùng chưa cấp phát. Mở rộng chỉ khi Windows cho phép."),
    el("p", { class: "hint" }, "Không xóa / định dạng phân vùng hiện có, không chuyển GPT/MBR, không di chuyển vùng Recovery. 1 GiB = 1024 MiB."),
    el("div", { class: "row" }, scanButton), status), jobs, fieldset);
  refresh();
}
