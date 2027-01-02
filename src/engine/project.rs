//! Các loại file dự án nhận được, và những file đi cùng nhau.
//!
//! Chỉ xét tên file, không đụng tới đĩa.

use std::path::{Path, PathBuf};

/// Một dự án CapCut gồm hai file nằm cùng thư mục dự án.
pub const CAPCUT_CONTENT: &str = "draft_content.json";
pub const CAPCUT_META: &str = "draft_meta_info.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectKind {
    CapCut,
    /// DaVinci Resolve (`.drp`).
    Resolve,
    /// Adobe Premiere Pro (`.prproj`).
    Premiere,
    /// FCP7 XML. `.fcpxml` cũng vào đây để báo cần xuất lại dạng FCP7.
    Xml,
    Other,
}

impl ProjectKind {
    pub fn of(path: &Path) -> Self {
        if capcut_content(path).is_some() {
            return Self::CapCut;
        }
        match extension(path).as_str() {
            "drp" => Self::Resolve,
            "prproj" => Self::Premiere,
            "xml" | "fcpxml" => Self::Xml,
            _ => Self::Other,
        }
    }
}

/// Đuôi file viết thường (rỗng nếu không có).
pub fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Nếu `path` là một trong hai file của dự án CapCut: đường dẫn `draft_content.json` cùng thư mục.
/// Nạp file nào cũng quy về một dự án.
pub fn capcut_content(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case(CAPCUT_CONTENT) {
        Some(path.to_path_buf())
    } else if name.eq_ignore_ascii_case(CAPCUT_META) {
        Some(path.with_file_name(CAPCUT_CONTENT))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_the_file_name() {
        for (name, kind) in [
            ("a/draft_content.json", ProjectKind::CapCut),
            ("a/Draft_Meta_Info.JSON", ProjectKind::CapCut),
            ("a/x.DRP", ProjectKind::Resolve),
            ("a/x.prproj", ProjectKind::Premiere),
            ("a/x.xml", ProjectKind::Xml),
            ("a/x.fcpxml", ProjectKind::Xml),
            ("a/other.json", ProjectKind::Other),
            ("a/x", ProjectKind::Other),
        ] {
            assert_eq!(ProjectKind::of(Path::new(name)), kind, "{name}");
        }
    }

    #[test]
    fn either_capcut_file_points_to_the_same_project() {
        let content = PathBuf::from("p/0101/draft_content.json");
        assert_eq!(capcut_content(&content), Some(content.clone()));
        let meta = Path::new("p/0101/draft_meta_info.json");
        assert_eq!(capcut_content(meta), Some(content));
        assert_eq!(capcut_content(Path::new("p/0101/draft_info.json")), None);
    }
}
