// Danh sách lệnh giao diện được phép gọi. Dùng chung cho build.rs (sinh quyền "allow-...")
// và cho test kiểm tra file capabilities. Thêm lệnh mới: thêm ở đây VÀ trong capabilities/main.json.
pub const COMMANDS: &[&str] = &[
    "ping",
    "bao_san_sang",
    "lay_cai_dat",
    "doi_cai_dat",
    "lay_nhat_ky",
    "mo_thu_muc_nhat_ky",
    "xac_nhan_sua",
    "bo_sua",
    "dung_viec",
    "doc_phan_cung",
    "kiem_tra_defender",
    "xem_truoc_tat_defender",
    "xem_truoc_bat_defender",
];
