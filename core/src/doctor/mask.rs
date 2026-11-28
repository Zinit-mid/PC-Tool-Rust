//! Che dữ liệu riêng tư trước khi gửi AI và trước khi xuất báo cáo: tên người dùng, tên máy,
//! IP, MAC, GUID/SID (mã máy), email, mật khẩu, token, khóa API.
//!
//! Che theo mẫu nên có thể sót kiểu lạ; báo cáo luôn ghi "nên xem lại trước khi gửi người khác".
//! Tự viết (không dùng thư viện regex) để không thêm crate.

pub const USER: &str = "<người dùng>";
pub const MACHINE: &str = "<tên máy>";
pub const IP: &str = "<IP>";
pub const MAC: &str = "<MAC>";
pub const ID: &str = "<mã>";
pub const EMAIL: &str = "<email>";
pub const SECRET: &str = "<đã che>";

/// Các khóa mà giá trị phía sau (`khóa=giá trị`, `khóa: giá trị`) là bí mật.
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "pass",
    "mật khẩu",
    "mat khau",
    "token",
    "secret",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "accesskey",
    "client_secret",
    "authorization",
    "bearer",
];

/// Bộ che. `names` là tên người dùng và tên máy thật (lấy lúc quét) để che cả khi chúng
/// xuất hiện ngoài đường dẫn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Masker {
    user_names: Vec<String>,
    machine_names: Vec<String>,
}

impl Masker {
    pub fn new(user_names: &[&str], machine_names: &[&str]) -> Self {
        // Tên quá ngắn (1 ký tự) che sẽ làm nát cả câu, bỏ qua.
        let keep = |v: &[&str]| {
            let mut out: Vec<String> = v
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| s.chars().count() >= 2)
                .collect();
            // Tên dài che trước để "Zen Nguyen" không bị che dở thành "<..> Nguyen".
            out.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
            out.dedup();
            out
        };
        Self {
            user_names: keep(user_names),
            machine_names: keep(machine_names),
        }
    }

    /// Che một đoạn chữ. Gọi nhiều lần cho cùng một đoạn vẫn ra cùng kết quả.
    pub fn mask(&self, text: &str) -> String {
        let mut s = mask_user_paths(text);
        for n in &self.user_names {
            s = replace_word_ci(&s, n, USER);
        }
        for n in &self.machine_names {
            s = replace_word_ci(&s, n, MACHINE);
        }
        s = mask_secret_values(&s);
        mask_tokens(&s)
    }
}

/// `C:\Users\zen\...` → `C:\Users\<người dùng>\...` (cả `/` và chữ hoa/thường).
fn mask_user_paths(text: &str) -> String {
    let lower = text.to_lowercase();
    // to_lowercase có thể đổi độ dài byte với vài ký tự lạ; khi đó không dám cắt theo vị trí.
    if lower.len() != text.len() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &lower[i..];
        let hit = ["\\users\\", "/users/"]
            .iter()
            .find(|p| rest.starts_with(**p))
            .copied();
        if let Some(p) = hit {
            let start = i + p.len();
            let end = text[start..]
                .find(['\\', '/', '"', '\'', ';', ',', '\r', '\n', '\t'])
                .map_or(text.len(), |k| start + k);
            out.push_str(&text[i..start]);
            let name = &text[start..end];
            let is_shared = ["public", "default", "all users", "default user"]
                .contains(&name.to_lowercase().as_str());
            if name.is_empty() || is_shared || name.starts_with('<') {
                out.push_str(name);
            } else {
                out.push_str(USER);
            }
            i = end;
        } else {
            let ch = text[i..].chars().next().expect("còn ký tự");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Thay `word` (không phân biệt hoa/thường) khi nó đứng riêng, không nằm giữa một từ khác.
fn replace_word_ci(text: &str, word: &str, with: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let w: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    if w.is_empty() {
        return text.to_string();
    }
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let fits = i + w.len() <= chars.len() && lower[i..i + w.len()] == w[..];
        let left_ok = i == 0 || !is_word_char(chars[i - 1]);
        let right_ok = i + w.len() >= chars.len() || !is_word_char(chars[i + w.len()]);
        if fits && left_ok && right_ok {
            out.push_str(with);
            i += w.len();
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// `password=abc`, `Token: xyz`, `Authorization: Bearer abc` → giá trị bị che.
fn mask_secret_values(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        if i == 0 || !is_word_char(chars[i - 1]) {
            for key in SECRET_KEYS {
                let k: Vec<char> = key.chars().collect();
                if i + k.len() > chars.len() || lower[i..i + k.len()] != k[..] {
                    continue;
                }
                let mut j = i + k.len();
                if j < chars.len() && is_word_char(chars[j]) {
                    continue; // "passport" không phải "pass"
                }
                // Bỏ dấu nháy, khoảng trắng, rồi cần ':' hoặc '=' (riêng "bearer" chỉ cần khoảng trắng).
                while j < chars.len() && matches!(chars[j], '"' | '\'' | ' ') {
                    j += 1;
                }
                let has_sep = j < chars.len() && matches!(chars[j], ':' | '=');
                if has_sep {
                    j += 1;
                } else if *key != "bearer" {
                    continue;
                }
                while j < chars.len() && matches!(chars[j], '"' | '\'' | ' ') {
                    j += 1;
                }
                // "Authorization: Bearer abc": che luôn phần sau chữ Bearer.
                let rest: String = lower[j..chars.len().min(j + 7)].iter().collect();
                if rest == "bearer " {
                    j += 7;
                }
                let start = j;
                if j < chars.len() && chars[j] == '<' {
                    continue; // đã che từ trước
                }
                while j < chars.len()
                    && !matches!(
                        chars[j],
                        ' ' | '"' | '\'' | ';' | '&' | ',' | '\r' | '\n' | '\t'
                    )
                {
                    j += 1;
                }
                if j == start {
                    continue;
                }
                out.extend(&chars[i..start]);
                out.push_str(SECRET);
                i = j;
                continue 'outer;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Cắt chữ thành "từ" (chuỗi không có khoảng trắng và dấu ngắt) rồi che từ nào giống IP, MAC,
/// GUID, SID, email, hoặc khóa dài ngẫu nhiên.
fn mask_tokens(text: &str) -> String {
    let is_sep = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '<' | '>' | '='
            )
    };
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        if !token.is_empty() {
            out.push_str(&mask_one(token));
            token.clear();
        }
    };
    for c in text.chars() {
        if is_sep(c) {
            flush(&mut token, &mut out);
            out.push(c);
        } else {
            token.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

/// Che một từ. Dấu chấm/hai chấm cuối câu được giữ lại.
fn mask_one(token: &str) -> String {
    let core = token.trim_end_matches(['.', ':', '!', '?']);
    let tail = &token[core.len()..];
    // GUID có thể nằm trong {}.
    let inner = core.trim_start_matches('{').trim_end_matches('}');
    let replaced = if is_mac(core) {
        Some(MAC)
    } else if is_ipv4(core) || is_ipv6(core) {
        Some(IP)
    } else if is_guid(inner) || is_sid(core) {
        Some(ID)
    } else if is_email(core) {
        Some(EMAIL)
    } else if is_random_key(core) {
        Some(SECRET)
    } else {
        None
    };
    match replaced {
        Some(r) => format!("{r}{tail}"),
        None => token.to_string(),
    }
}

fn is_ipv4(s: &str) -> bool {
    // Cho phép cổng hoặc % phía sau: 192.168.1.10:8080
    let host = s.split(':').next().unwrap_or(s);
    if host.len() != s.len() && !s[host.len() + 1..].bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|n| n <= 255)
        })
}

fn is_ipv6(s: &str) -> bool {
    let addr = s.split('%').next().unwrap_or(s);
    let colons = addr.matches(':').count();
    if colons < 2 || addr.len() < 3 {
        return false;
    }
    // Giờ "14:05:33" có 2 dấu hai chấm: chỉ coi là IPv6 khi có "::" hoặc từ 3 dấu trở lên.
    if !addr.contains("::") && colons < 3 {
        return false;
    }
    if addr.matches("::").count() > 1 {
        return false;
    }
    let groups: Vec<&str> = addr.split(':').collect();
    let all_ok = groups.iter().all(|g| {
        g.is_empty() || (g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit())) || is_ipv4(g)
    });
    // Cần ít nhất một nhóm có chữ số/chữ hex thật để "::" đứng một mình không bị che.
    all_ok && groups.iter().any(|g| !g.is_empty())
}

fn is_mac(s: &str) -> bool {
    for sep in [':', '-'] {
        let parts: Vec<&str> = s.split(sep).collect();
        if parts.len() == 6
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return true;
        }
    }
    false
}

fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    parts.len() == 5
        && parts
            .iter()
            .zip(lens)
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_sid(s: &str) -> bool {
    let u = s.to_ascii_uppercase();
    u.starts_with("S-1-")
        && u.len() > 8
        && u[4..]
            .split('-')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && u.matches('-').count() >= 4
}

fn is_email(s: &str) -> bool {
    let Some((name, domain)) = s.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// Khóa API/token: từ 32 ký tự trở lên chỉ gồm chữ, số, `_`, `-`, có cả chữ và số.
/// (Mã băm SHA256 cũng bị che, chấp nhận che dư hơn là sót.)
fn is_random_key(s: &str) -> bool {
    s.len() >= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && s.bytes().any(|b| b.is_ascii_digit())
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> Masker {
        Masker::new(&["zen"], &["DESKTOP-AB12CD"])
    }

    #[test]
    fn user_profile_path_is_masked() {
        let s = m().mask(r"Lỗi ở C:\Users\Minh Loi\AppData\Local\app.exe");
        assert_eq!(s, r"Lỗi ở C:\Users\<người dùng>\AppData\Local\app.exe");
        let s = m().mask("c:/users/abc/Desktop");
        assert_eq!(s, "c:/users/<người dùng>/Desktop");
    }

    #[test]
    fn public_profile_path_is_kept() {
        let s = m().mask(r"C:\Users\Public\Desktop");
        assert_eq!(s, r"C:\Users\Public\Desktop");
    }

    #[test]
    fn known_user_and_machine_names_are_masked_as_whole_words() {
        let s = m().mask("Tài khoản ZEN trên máy desktop-ab12cd; zenith giữ nguyên");
        assert_eq!(
            s,
            "Tài khoản <người dùng> trên máy <tên máy>; zenith giữ nguyên"
        );
    }

    #[test]
    fn ip_addresses_are_masked() {
        let s = m().mask("Kết nối 192.168.1.10:8080 và fe80::1c2d:3e4f%12 thất bại.");
        assert_eq!(s, "Kết nối <IP> và <IP> thất bại.");
        let s = m().mask("IPv6 2001:db8:85a3:0:0:8a2e:370:7334 lỗi");
        assert_eq!(s, "IPv6 <IP> lỗi");
    }

    #[test]
    fn versions_times_and_codes_are_not_mistaken_for_ip() {
        let s = m().mask("Bản 10.0.19045.3693 lúc 14:05:33, mã 0x0000009f, driver 31.0.15.3623");
        assert_eq!(
            s,
            "Bản 10.0.19045.3693 lúc 14:05:33, mã 0x0000009f, driver 31.0.15.3623"
        );
    }

    #[test]
    fn mac_guid_sid_email_are_masked() {
        let s = m().mask(
            "MAC 00-1A-2B-3C-4D-5E, {12345678-90ab-cdef-1234-567890abcdef}, S-1-5-21-1004336348-1177238915-682003330-1001, a.b@example.com",
        );
        assert_eq!(s, "MAC <MAC>, <mã>, <mã>, <email>");
    }

    #[test]
    fn passwords_tokens_and_api_keys_are_masked() {
        let s = m().mask("password=hunter2 user=x; Token: abc.def");
        assert_eq!(s, "password=<đã che> user=x; Token: <đã che>");
        let s = m().mask("Authorization: Bearer eyJhbGciOi");
        assert_eq!(s, "Authorization: Bearer <đã che>");
        let s = m().mask("mật khẩu: 123456");
        assert_eq!(s, "mật khẩu: <đã che>");
        let s = m().mask("key ghp_abcdefghijklmnopqrstuvwxyz0123456789 hết");
        assert_eq!(s, "key <đã che> hết");
    }

    #[test]
    fn words_that_only_start_like_secret_keys_are_kept() {
        let s = m().mask("passport=ok tokenizer: on");
        assert_eq!(s, "passport=ok tokenizer: on");
    }

    #[test]
    fn masking_twice_gives_same_result() {
        let once = m().mask(r"C:\Users\zen\x 192.168.0.1 password=1");
        assert_eq!(m().mask(&once), once);
    }
}
