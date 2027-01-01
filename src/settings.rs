//! GHI NHỚ THIẾT LẬP giữa các lần mở ứng dụng (mục 5 của spec).
//!
//! Được lưu: khoảng an toàn (Extension In/Out), bật/tắt và giá trị của 4 bộ lọc, tùy chọn lưu cạnh
//! file gốc và thư mục xuất. KHÔNG lưu danh sách file XML và thư mục footage: hai thứ này thuộc về
//! từng dự án nên luôn làm mới mỗi lần mở ứng dụng.
//!
//! Định dạng là một file chữ thuần, mỗi dòng `khóa=giá trị`, dễ đọc và dễ sửa tay. Dòng lạ hoặc giá
//! trị hỏng bị bỏ qua (dùng mặc định), giá trị số luôn được kẹp vào giới hạn của `NumberSpec`.
//! Chỉ dùng thư viện chuẩn, không cần thêm crate nào.
//!
//! App từng tên là peaLLC: lần đầu chạy dưới tên mới thì thiết lập cũ được chép sang.

use std::path::{Path, PathBuf};

use crate::state::{ConvertSettings, FilterKind, EXTEND_SPEC};

const APP_DIR: &str = "peaClean";
const OLD_APP_DIR: &str = "peaLLC";
const FILE_NAME: &str = "settings.conf";

/// Nơi lưu file thiết lập: thư mục cấu hình chuẩn của hệ điều hành, hoặc `None` nếu không xác định
/// được (khi đó ứng dụng vẫn chạy bình thường, chỉ không ghi nhớ được).
pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(APP_DIR).join(FILE_NAME))
}

#[cfg(target_os = "windows")]
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

/// Nạp thiết lập đã lưu. Trả về thiết lập (mặc định nếu chưa có file) và cho biết có nạp được file
/// đã lưu hay không.
pub fn load() -> (ConvertSettings, bool) {
    match config_dir() {
        Some(config) => load_from(&config),
        None => (ConvertSettings::new(), false),
    }
}

fn load_from(config: &Path) -> (ConvertSettings, bool) {
    let path = config.join(APP_DIR).join(FILE_NAME);
    if let Ok(text) = std::fs::read_to_string(&path) {
        return (decode(&text), true);
    }
    match std::fs::read_to_string(config.join(OLD_APP_DIR).join(FILE_NAME)) {
        Ok(text) => {
            let settings = decode(&text);
            save_to(&path, &encode(&settings));
            (settings, true)
        }
        Err(_) => (ConvertSettings::new(), false),
    }
}

/// Ghi thiết lập ra đĩa. Lỗi ghi chỉ được báo ra stderr: mất khả năng ghi nhớ không đáng làm
/// phiền người dùng.
pub fn save(text: &str) {
    if let Some(path) = settings_path() {
        save_to(&path, text);
    }
}

fn save_to(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(dir) {
            eprintln!("peaClean: không tạo được thư mục thiết lập {}: {error}", dir.display());
            return;
        }
    }
    if let Err(error) = std::fs::write(path, text) {
        eprintln!("peaClean: không ghi được thiết lập {}: {error}", path.display());
    }
}

/// Đổi thiết lập thành chữ để lưu.
pub fn encode(settings: &ConvertSettings) -> String {
    let mut text = String::from("# peaClean: thiết lập tự động lưu, có thể sửa tay\n");
    text.push_str(&format!("extend_in={:.2}\n", settings.extend_in));
    text.push_str(&format!("extend_out={:.2}\n", settings.extend_out));

    for kind in FilterKind::ALL {
        let filter = settings.filter(kind);
        match kind.spec() {
            Some(spec) => text.push_str(&format!(
                "filter.{}={},{}\n",
                kind.key(),
                filter.enabled,
                spec.format(filter.value)
            )),
            None => text.push_str(&format!("filter.{}={}\n", kind.key(), filter.enabled)),
        }
    }

    text.push_str(&format!("save_next_to_source={}\n", settings.save_next_to_source));
    if let Some(dir) = &settings.fallback_dir {
        text.push_str(&format!("output_dir={}\n", dir.display()));
    }
    text
}

/// Đọc thiết lập từ chữ; thứ gì không hiểu thì bỏ qua và giữ giá trị mặc định.
pub fn decode(text: &str) -> ConvertSettings {
    let mut settings = ConvertSettings::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());

        match key {
            "extend_in" => {
                if let Some(number) = parse_number(value) {
                    settings.extend_in = EXTEND_SPEC.clamp(number);
                }
            }
            "extend_out" => {
                if let Some(number) = parse_number(value) {
                    settings.extend_out = EXTEND_SPEC.clamp(number);
                }
            }
            "save_next_to_source" => {
                if let Some(flag) = parse_bool(value) {
                    settings.save_next_to_source = flag;
                }
            }
            "output_dir" => {
                if !value.is_empty() {
                    settings.fallback_dir = Some(PathBuf::from(value));
                }
            }
            _ => {
                if let Some(name) = key.strip_prefix("filter.") {
                    if let Some(kind) = FilterKind::ALL.into_iter().find(|kind| kind.key() == name) {
                        decode_filter(&mut settings, kind, value);
                    }
                }
            }
        }
    }

    settings
}

/// Giá trị của một bộ lọc có dạng `bật` hoặc `bật,số`.
fn decode_filter(settings: &mut ConvertSettings, kind: FilterKind, value: &str) {
    let (enabled_text, number_text) = match value.split_once(',') {
        Some((enabled, number)) => (enabled.trim(), Some(number.trim())),
        None => (value, None),
    };

    let filter = settings.filter_mut(kind);
    if let Some(enabled) = parse_bool(enabled_text) {
        filter.enabled = enabled;
    }
    if let (Some(spec), Some(number)) = (kind.spec(), number_text.and_then(parse_number)) {
        filter.value = spec.clamp(number);
    }
}

fn parse_bool(text: &str) -> Option<bool> {
    match text {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_number(text: &str) -> Option<f64> {
    let value = text.trim().replace(',', ".").parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_saved_under_the_old_name_are_carried_over() {
        let config = std::env::temp_dir().join(format!("peaclean_settings_{}", std::process::id()));
        let old = config.join(OLD_APP_DIR).join(FILE_NAME);
        save_to(&old, "extend_in=1.50\n");

        let (settings, restored) = load_from(&config);
        assert!(restored);
        assert_eq!(settings.extend_in, 1.5);
        assert!(config.join(APP_DIR).join(FILE_NAME).is_file());

        // Đã có file mới thì không đọc lại file cũ.
        save_to(&old, "extend_in=3.00\n");
        assert_eq!(load_from(&config).0.extend_in, 1.5);
        let _ = std::fs::remove_dir_all(&config);
    }
}
