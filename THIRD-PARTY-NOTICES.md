# Thư viện và dữ liệu bên thứ ba dùng trong Tool PC (bản Rust)

Crate Rust (tải qua Cargo, không chép code vào dự án; danh sách đầy đủ trong `Cargo.lock`):
serde, serde_json, thiserror (MIT/Apache-2.0), pdfium-render (MIT/Apache-2.0), tauri và
tauri-plugin-dialog (MIT/Apache-2.0).

Chương trình chạy riêng, KHÔNG đóng gói kèm Tool PC (người dùng tự cài khi cần):
FFmpeg (bản Gyan, LGPL/GPL), Tesseract OCR (Apache-2.0) và dữ liệu tessdata_fast (Apache-2.0),
pdfium.dll (bblanchon/pdfium-binaries, BSD-3-Clause/Apache-2.0),
Filee (`KnifeLemon/Filee`, MIT — gọi qua `filee` CLI; các engine tùy chọn bên trong Filee giữ nguyên giấy phép gốc của từng engine).

## Dữ liệu lấy từ dự án khác

| Dự án | Giấy phép | Lấy gì | Nằm ở |
|---|---|---|---|
| Win11Debloat (Raphire) | MIT | Danh sách tên gói app rác cài sẵn (bản `Config/Apps.json`, chỉ các app chọn sẵn và đánh giá "safe"; đã bỏ bớt vài app) | `core/src/uninstall/bloat.rs` |

Ý tưởng tham khảo, không chép code: Autoruns (Sysinternals) cho các nơi app tự chạy khi bật máy
(`core/src/startup`).

## MIT License (Win11Debloat)
Copyright (c) 2020 Raphire (https://github.com/Raphire)

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Pin UI

Search Card and Liquid Tabs from [Pin UI](https://github.com/shadcn-labs/pin-ui)
are adapted for native DOM, CSS and Web Animations in app/ui/pin.js and
app/ui/style.css. No Pin UI branding or demo assets are bundled.

MIT License

Copyright (c) 2026 Rachit Thakur

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
