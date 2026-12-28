//! `.drp` là một file ZIP chứa nhiều file XML.

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufReader, Read as _};
use std::path::Path;

use zip::ZipArchive;

/// Giới hạn dung lượng sau giải nén của một mục, phòng file hỏng làm phình bộ nhớ.
const MAX_ENTRY: u64 = 512 * 1024 * 1024;
const NOT_A_PROJECT: &str = "Không phải file dự án Resolve";

pub struct Archive(ZipArchive<BufReader<File>>);

impl Archive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|_| "Không đọc được file".to_string())?;
        ZipArchive::new(BufReader::new(file))
            .map(Self)
            .map_err(|_| NOT_A_PROJECT.to_string())
    }

    /// Tên các mục nằm trong `folder` và kết thúc bằng `suffix`, sắp theo tên.
    pub fn entries(&self, folder: &str, suffix: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .0
            .file_names()
            .filter_map(Result::ok)
            .filter(|name| name.starts_with(folder) && name.ends_with(suffix))
            .map(Cow::into_owned)
            .collect();
        names.sort();
        names
    }

    /// Nội dung XML của một mục, đã sửa cho `roxmltree` đọc được.
    pub fn xml(&mut self, name: &str) -> Result<String, String> {
        let damaged = || "File dự án bị hỏng".to_string();
        let entry = self.0.by_name(name).map_err(|_| damaged())?;
        let mut text = String::new();
        entry
            .take(MAX_ENTRY + 1)
            .read_to_string(&mut text)
            .map_err(|_| damaged())?;
        if text.len() as u64 > MAX_ENTRY {
            return Err("File dự án quá lớn".to_string());
        }
        if let Some(rest) = text.strip_prefix('\u{feff}') {
            text = rest.to_string();
        }
        Ok(sanitize_tags(text))
    }
}

/// Resolve đặt tên thẻ kiểu `ListMgt::LmVersion`, không phải XML hợp lệ: đổi `::` trong TÊN THẺ
/// thành `__`. Phần chữ và thuộc tính giữ nguyên.
pub fn sanitize_tags(xml: String) -> String {
    if !xml.contains("::") {
        return xml;
    }
    let mut output = String::with_capacity(xml.len());
    let mut rest = xml.as_str();
    while let Some(open) = rest.find('<') {
        let (before, mut tag) = rest.split_at(open + 1);
        output.push_str(before);
        if let Some(closing) = tag.strip_prefix('/') {
            output.push('/');
            tag = closing;
        }
        if tag.starts_with(['!', '?']) {
            rest = tag;
            continue;
        }
        let end = tag
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(tag.len());
        output.push_str(&tag[..end].replace("::", "__"));
        rest = &tag[end..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_colons_are_replaced_in_tag_names_only() {
        let xml = "<?xml version=\"1.0\"?><!--a::b--><A::B id=\"x::y\">C::D<E::F/></A::B>";
        let fixed = sanitize_tags(xml.to_string());
        assert_eq!(
            fixed,
            "<?xml version=\"1.0\"?><!--a::b--><A__B id=\"x::y\">C::D<E__F/></A__B>"
        );
        assert!(roxmltree::Document::parse(&fixed).is_ok());
    }
}
