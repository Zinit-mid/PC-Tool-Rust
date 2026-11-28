// Không mở cửa sổ đen (console) kèm app trên Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    pctool_app::window::run();

    #[cfg(not(windows))]
    {
        eprintln!(
            "{} chỉ chạy trên Windows. Trên máy này chỉ build và test được phần cầu nối.",
            pctool_core::APP_NAME
        );
        std::process::exit(1);
    }
}
