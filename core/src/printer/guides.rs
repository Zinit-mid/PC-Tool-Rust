//! Hướng dẫn sửa từng bước (chữ) cho lỗi máy in, kể cả việc app không tự làm được
//! (kẹt giấy, cáp, IP máy in đổi...). Không có hướng dẫn nào tắt tính năng bảo mật của Windows.

use serde::Serialize;

use super::report::codes;

/// Các bước cho một mã lỗi. Mã lạ thì trả rỗng.
pub fn steps(code: &str) -> &'static [&'static str] {
    match code {
        codes::SPOOLER_STOPPED => &[
            "Bấm nút \"Khởi động lại dịch vụ in\" bên dưới.",
            "Nếu dịch vụ vẫn tự tắt sau vài phút: bấm \"Dọn hàng đợi in kẹt\" (lệnh in hỏng hay làm dịch vụ chết), rồi khởi động lại dịch vụ in lần nữa.",
            "Vẫn lỗi: gỡ driver máy in mới cài gần đây rồi cài lại bản chính hãng.",
        ],
        codes::QUEUE_STUCK | codes::WAITING => &[
            "Bấm \"Dọn hàng đợi in kẹt\": app tắt dịch vụ in, chuyển các lệnh in kẹt vào thùng Tool PC, rồi bật lại.",
            "In lại tài liệu cần in.",
            "Nếu lệnh in lại kẹt: tắt máy in 30 giây rồi bật lại, kiểm tra giấy và đèn báo.",
        ],
        codes::OFFLINE_FLAG => &[
            "Bấm \"Bỏ chế độ Offline\".",
            "Hoặc tự làm: Cài đặt > Bluetooth & thiết bị > Máy in > chọn máy in > Mở hàng đợi in > menu Printer > bỏ tick \"Use Printer Offline\".",
        ],
        codes::DRIVER_MISSING | codes::DRIVER_GONE => &[
            "Cách dễ nhất: mở trang Máy in của Windows, xóa máy in này, bấm \"Thêm thiết bị\" để Windows tự tìm driver.",
            "Nếu Windows không tìm được: vào trang hỗ trợ của hãng (HP, Canon, Epson, Brother...), nhập đúng tên model in trên máy in, tải driver cho Windows 10/11 64-bit.",
            "Chạy bộ cài của hãng, làm theo hướng dẫn, rồi quét lại.",
        ],
        codes::DRIVER_GENERIC => &[
            "Tải driver chính hãng đúng model từ trang hỗ trợ của hãng.",
            "Cài xong, mở trang Máy in, chọn máy in > Thuộc tính máy in > thẻ Nâng cao > chọn driver mới.",
        ],
        codes::STATUS => &[
            "Nhìn đèn báo / màn hình trên máy in để biết lỗi (hết giấy, kẹt giấy, nắp mở, hết mực).",
            "Xử lý xong, nhấn nút OK / Tiếp tục trên máy in.",
            "Quét lại để kiểm tra.",
        ],
        codes::NET_UNREACHABLE => &[
            "Kiểm tra máy in đang bật và đã nối mạng (dây LAN hoặc Wi-Fi, đèn mạng sáng).",
            "In trang cấu hình mạng từ máy in (thường giữ nút Wi-Fi hoặc vào menu Network) để xem IP hiện tại.",
            "Nếu IP khác IP trong cổng của máy in: mở Thuộc tính máy in > thẻ Cổng > Cấu hình cổng, sửa đúng IP. Hoặc xóa máy in rồi thêm lại bằng IP mới.",
            "Nên đặt IP cố định cho máy in trên modem / router để không bị đổi nữa.",
        ],
        codes::PORT_CLOSED => &[
            "Máy in có trên mạng nhưng không nhận lệnh in ở cổng này.",
            "Máy in chia sẻ từ máy khác: kiểm tra máy đó đang bật, máy in vẫn đang chia sẻ, và bạn có quyền truy cập.",
            "Máy in mạng: kiểm tra số cổng trong Thuộc tính máy in > Cổng (thường là 9100, kiểu RAW).",
        ],
        codes::USB => &[
            "Tắt máy in, rút cáp USB, chờ 10 giây, cắm lại và bật máy in.",
            "Cắm thẳng vào máy tính (không qua hub), thử cổng USB khác.",
            "Quét lại.",
        ],
        codes::WSD => &[
            "Cổng WSD hay mất kết nối khi IP máy in đổi.",
            "Nên thêm lại máy in bằng địa chỉ IP: Thêm thiết bị > \"Máy in tôi muốn không có trong danh sách\" > Thêm bằng địa chỉ TCP/IP.",
        ],
        codes::NO_PRINTER => &[
            "Bật máy in và nối với máy tính (USB) hoặc cùng mạng.",
            "Mở trang Máy in của Windows, bấm \"Thêm thiết bị\" và chờ Windows tìm.",
            "Không thấy máy in: cài bộ driver của hãng, bộ cài sẽ tự thêm máy in.",
        ],
        codes::PNP => &[
            "Mở Trình quản lý thiết bị, tìm thiết bị có dấu chấm than (mục Máy in / Print queues / Thiết bị khác).",
            "Chuột phải > Cập nhật driver > Tự động tìm driver.",
            "Không được: chuột phải > Gỡ thiết bị, rút cáp máy in, khởi động lại máy, cắm lại để Windows cài lại.",
        ],
        codes::EVENTS => &[
            "Nếu đang in được bình thường thì có thể bỏ qua.",
            "Nếu không in được: xem các lỗi khác ở trên trước; mã lỗi lạ thì xem mục \"Lỗi hay gặp\".",
        ],
        _ => &[],
    }
}

/// Một lỗi hay gặp mà Windows báo trong hộp thoại (người dùng nhìn thấy mã khi in).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommonError {
    pub code: &'static str,
    pub title: &'static str,
    pub cause: &'static str,
    pub steps: &'static [&'static str],
}

/// Lỗi hay gặp. Lưu ý: KHÔNG hướng dẫn sửa registry để tắt bản vá bảo mật (cách hay thấy trên mạng
/// cho lỗi 0x0000011b), vì làm vậy mở lại lỗ hổng PrintNightmare.
pub const COMMON_ERRORS: &[CommonError] = &[
    CommonError {
        code: "0x0000011b",
        title: "Không kết nối được máy in chia sẻ (0x0000011b)",
        cause: "Bản vá bảo mật của Windows yêu cầu kết nối máy in chia sẻ an toàn hơn; máy chia sẻ hoặc máy của bạn chưa cập nhật.",
        steps: &[
            "Cập nhật Windows ở CẢ HAI máy (máy cắm máy in và máy của bạn), khởi động lại cả hai.",
            "Hoặc bỏ qua máy chia sẻ: nếu máy in có cổng mạng, thêm máy in trực tiếp bằng địa chỉ IP (Thêm thiết bị > Thêm bằng địa chỉ TCP/IP).",
            "Không làm theo hướng dẫn trên mạng bảo sửa registry RpcAuthnLevelPrivacyEnabled = 0: cách đó tắt bản vá bảo mật.",
        ],
    },
    CommonError {
        code: "0x00000709",
        title: "Không đặt được máy in mặc định (0x00000709)",
        cause: "Windows đang tự quản lý máy in mặc định, hoặc máy in chia sẻ bị lỗi kết nối.",
        steps: &[
            "Cài đặt > Bluetooth & thiết bị > Máy in: tắt \"Để Windows quản lý máy in mặc định\".",
            "Chọn máy in > Đặt làm mặc định.",
            "Nếu là máy in chia sẻ: làm như lỗi 0x0000011b.",
        ],
    },
    CommonError {
        code: "0x0000007c",
        title: "Không cài được máy in chia sẻ (0x0000007c)",
        cause: "Driver trên máy chia sẻ không hợp với máy của bạn, hoặc thiếu bản cập nhật.",
        steps: &[
            "Cập nhật Windows ở cả hai máy.",
            "Cài sẵn driver của hãng trên máy của bạn trước, rồi mới thêm máy in chia sẻ.",
        ],
    },
    CommonError {
        code: "0x00000bcb",
        title: "Thiếu driver khi thêm máy in chia sẻ (0x00000bcb)",
        cause: "Windows không cho tự tải driver từ máy chia sẻ (chính sách bảo mật).",
        steps: &[
            "Tải và cài driver của hãng trên máy của bạn trước.",
            "Thêm lại máy in chia sẻ.",
        ],
    },
    CommonError {
        code: "driver-unavailable",
        title: "\"Driver is unavailable\" / Driver không khả dụng",
        cause: "Driver bị hỏng hoặc không hợp sau khi cập nhật Windows.",
        steps: &[
            "Mở trang Máy in, xóa máy in đó.",
            "Bấm \"Thêm thiết bị\" để Windows cài lại; không được thì cài bộ driver mới nhất của hãng.",
        ],
    },
    CommonError {
        code: "blank-page",
        title: "In ra trang trắng / chữ lỗi, ký tự lạ",
        cause: "Hết mực / đầu phun tắc, hoặc driver sai model (driver Generic).",
        steps: &[
            "In trang thử từ chính máy in (không qua máy tính). Trang thử cũng trắng: lỗi mực / đầu phun, không phải lỗi máy tính.",
            "Trang thử in đẹp: cài driver chính hãng đúng model thay cho driver Generic.",
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_steps_and_no_registry_bypass() {
        for code in [
            codes::SPOOLER_STOPPED,
            codes::QUEUE_STUCK,
            codes::OFFLINE_FLAG,
            codes::DRIVER_MISSING,
            codes::DRIVER_GONE,
            codes::DRIVER_GENERIC,
            codes::STATUS,
            codes::NET_UNREACHABLE,
            codes::PORT_CLOSED,
            codes::USB,
            codes::WSD,
            codes::NO_PRINTER,
            codes::PNP,
            codes::EVENTS,
        ] {
            assert!(!steps(code).is_empty(), "{code}");
        }
        assert!(steps("lạ").is_empty());
        let e = COMMON_ERRORS
            .iter()
            .find(|e| e.code == "0x0000011b")
            .unwrap();
        // Chỉ được nhắc tới để CẢNH BÁO không làm.
        let joined = e.steps.join(" ");
        assert!(joined.contains("Không làm theo"));
        assert!(joined.contains("tắt bản vá"));
    }
}
