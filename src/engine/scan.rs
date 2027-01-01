//! Liệt kê file của một thư mục (chuyển từ `cleanup.rs` bản egui): quét đệ quy (hoặc chỉ file
//! nằm ngay trong thư mục), bỏ qua thư mục chờ xóa, file hệ thống và symlink; gắn file đi kèm
//! (sidecar) vào file media của nó.
//!
//! Như bản egui, MỌI file đều được rà soát: video, audio, ảnh và file khác. Một khác biệt: file
//! `.llc` (do chính ứng dụng tạo ra, LosslessCut tự mở cạnh video) đi theo clip `<tên>-proj.llc`
//! của nó; không thấy clip nào bên cạnh thì để yên tại chỗ.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::cleanup::is_holding_dir;
use crate::paths;
use crate::state::{MediaFile, Sidecar};

const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mxf", "avi", "mkv", "m4v", "mts", "m2ts", "wmv", "flv", "webm", "mpg", "mpeg",
    "braw", "r3d", "ari", "arx",
];

const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "aac", "m4a", "flac", "aif", "aiff", "wma"];

const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "tiff", "tif", "psd", "gif", "bmp", "exr", "dpx",
];

/// Định dạng ảnh gần như chỉ dùng làm chuỗi khung hình của một đoạn video.
const FRAME_EXTENSIONS: &[&str] = &["dpx", "exr", "cin", "tga"];

/// Các đuôi file thường là "sidecar" (metadata đi kèm clip), ví dụ `C5560M01.XML` của
/// `C5560.MP4`. Timeline XML không bao giờ tham chiếu trực tiếp tới chúng.
const SIDECAR_EXTENSIONS: &[&str] = &["xml", "thm", "xmp", "cdl", "ccc", "srt", "lrv", "bim"];

/// File dự án của LosslessCut: `<tên clip>-proj.llc`.
const PROJECT_EXTENSIONS: &[&str] = &["llc"];
const PROJECT_SUFFIX: &str = "-proj";

const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

/// Các tên file/thư mục hệ thống cần bỏ qua khi quét (không phải clip thật).
pub(super) fn is_ignorable(file_name: &str) -> bool {
    let lower = file_name.to_lowercase();
    lower.starts_with('.')
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || lower == "$recycle.bin"
        || lower == "system volume information"
}

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.contains(&e.to_lowercase().as_str()))
}

/// Đường dẫn này là chuỗi ảnh ghi bằng một tên, ví dụ `shot.[0001-0100].exr`?
pub(super) fn is_sequence(path: &Path) -> bool {
    let name = paths::file_name_lower(path);
    name.rsplit_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .and_then(|(range, _)| range.split_once('-'))
        .is_some_and(|(first, last)| first.parse::<u64>().is_ok() && last.parse::<u64>().is_ok())
}

/// Footage quay (video hoặc chuỗi ảnh), khác với audio và ảnh tĩnh.
pub fn is_footage(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
        || has_extension(path, FRAME_EXTENSIONS)
        || is_sequence(path)
}

/// `None` nếu không phải media. Số lớn được ưu tiên nhận file đi kèm khi nhiều file trùng tên:
/// metadata máy quay thuộc về video trước, rồi audio, rồi ảnh.
fn media_rank(path: &Path) -> Option<u8> {
    if has_extension(path, VIDEO_EXTENSIONS) {
        Some(2)
    } else if has_extension(path, AUDIO_EXTENSIONS) {
        Some(1)
    } else if has_extension(path, IMAGE_EXTENSIONS) {
        Some(0)
    } else {
        None
    }
}

fn stem_lower(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn size_mb(path: &Path) -> f64 {
    std::fs::metadata(path).map_or(0.0, |meta| meta.len() as f64 / BYTES_PER_MB)
}

fn entry(path: PathBuf) -> MediaFile {
    MediaFile {
        size_mb: size_mb(&path),
        media: media_rank(&path).is_some(),
        path,
        sidecars: Vec::new(),
    }
}

/// Mọi file trong `root` (kể cả thư mục con nếu `recursive`, trừ các thư mục trong `skip` đã
/// chuẩn hóa), trừ file đi kèm đã gắn vào media, sắp theo đường dẫn. Thư mục không đọc được thì
/// bỏ qua: file không được liệt kê thì không bao giờ bị di chuyển.
pub fn list_media(root: &Path, recursive: bool, skip: &HashSet<String>) -> Vec<MediaFile> {
    let mut found = Vec::new();
    walk(root, recursive, skip, &mut found);
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn walk(dir: &Path, recursive: bool, skip: &HashSet<String>, found: &mut Vec<MediaFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    let mut files = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_ignorable(&name) || is_holding_dir(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue; // tránh vòng lặp vô hạn nếu symlink trỏ ngược lên thư mục cha
        } else if kind.is_dir() {
            let path = entry.path();
            if recursive && !skip.contains(&paths::normalize(&path)) {
                walk(&path, recursive, skip, found);
            }
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    attach(files, found);
}

/// Chia file của MỘT thư mục thành các mục, gắn file đi kèm vào media của nó:
/// - sidecar: tên (bỏ đuôi) bắt đầu bằng tên media (bỏ đuôi), không phân biệt hoa/thường; khớp
///   nhiều file thì chọn tên dài nhất. Không khớp file nào thì là một mục riêng.
/// - `.llc`: chỉ khớp đúng `<tên media>-proj`. Không khớp thì không liệt kê.
fn attach(mut files: Vec<PathBuf>, found: &mut Vec<MediaFile>) {
    files.sort();
    let first = found.len();
    let mut companions = Vec::new();

    for path in files {
        if has_extension(&path, SIDECAR_EXTENSIONS) || has_extension(&path, PROJECT_EXTENSIONS) {
            companions.push(path);
        } else {
            found.push(entry(path));
        }
    }

    for companion in companions {
        let project = has_extension(&companion, PROJECT_EXTENSIONS);
        let stem = stem_lower(&companion);
        let owner = found[first..]
            .iter_mut()
            .filter_map(|file| {
                let rank = media_rank(&file.path)?;
                let primary = stem_lower(&file.path);
                let matches = if project {
                    stem.strip_suffix(PROJECT_SUFFIX) == Some(primary.as_str())
                } else {
                    !primary.is_empty() && stem.starts_with(&primary)
                };
                matches.then_some(((primary.len(), rank), file))
            })
            .max_by_key(|(key, _)| *key);

        match owner {
            Some((_, file)) => {
                if let Some(name) = companion.file_name() {
                    file.sidecars.push(Sidecar {
                        name: name.to_string_lossy().into_owned(),
                        size_mb: size_mb(&companion),
                    });
                }
            }
            None if project => {}
            None => found.push(entry(companion)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(root: &Path) -> Vec<MediaFile> {
        list_media(root, true, &HashSet::new())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("peaclean_scan_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn create(dir: &Path, names: &[&str]) {
        for name in names {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
    }

    fn names(files: &[MediaFile]) -> Vec<String> {
        files
            .iter()
            .map(|file| file.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn sidecar_names<'a>(files: &'a [MediaFile], owner: &str) -> Vec<&'a str> {
        let file = files.iter().find(|f| f.path.ends_with(owner)).unwrap();
        file.sidecars.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn scans_nested_directories_recursively() {
        let root = temp_dir("nested");
        std::fs::create_dir_all(root.join("sub1/sub2")).unwrap();
        std::fs::write(root.join("a.mp4"), b"x").unwrap();
        std::fs::write(root.join("sub1/b.MOV"), b"x").unwrap();
        std::fs::write(root.join("sub1/sub2/c.wav"), b"x").unwrap();

        assert_eq!(all(&root).len(), 3);
        // Không quét thư mục con thì chỉ còn file nằm ngay trong thư mục.
        assert_eq!(names(&list_media(&root, false, &HashSet::new())), ["a.mp4"]);
        // Thư mục con bị loại ra thì không quét, kể cả bên trong nó.
        let skip = HashSet::from([paths::normalize(&root.join("sub1"))]);
        assert_eq!(names(&list_media(&root, true, &skip)), ["a.mp4"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_images_and_other_files_but_not_system_files_or_the_holding_folder() {
        let root = temp_dir("ignored");
        // Thư mục chờ xóa, cả tên mới lẫn tên của bản trước.
        for holding in ["Trash", "_ChuaSuDung"] {
            std::fs::create_dir_all(root.join(holding)).unwrap();
            std::fs::write(root.join(holding).join("old.mp4"), b"x").unwrap();
        }
        create(
            &root,
            &["real.mp4", "Thumbs.db", ".hidden.mp4", "poster.jpg", "notes.txt"],
        );

        let files = all(&root);
        assert_eq!(names(&files), ["notes.txt", "poster.jpg", "real.mp4"]);
        let media: Vec<bool> = files.iter().map(|file| file.media).collect();
        assert_eq!(media, [false, true, true]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attaches_sidecars_to_the_longest_matching_clip() {
        let root = temp_dir("sidecar");
        create(&root, &["C556.MP4", "C5560.MP4", "C5560M01.XML", "Orphan01.XML"]);

        let files = all(&root);
        assert_eq!(names(&files), ["C556.MP4", "C5560.MP4", "Orphan01.XML"]);
        assert!(sidecar_names(&files, "C556.MP4").is_empty());
        assert_eq!(sidecar_names(&files, "C5560.MP4"), ["C5560M01.XML"]);
        assert!(!files[2].media);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prefers_video_over_audio_and_images_for_a_shared_sidecar() {
        let root = temp_dir("video_first");
        create(&root, &["C1.JPG", "C1.MP4", "C1.WAV", "C1M01.XML", "P1.jpg", "P1.xmp"]);

        let files = all(&root);
        assert_eq!(sidecar_names(&files, "C1.MP4"), ["C1M01.XML"]);
        assert_eq!(sidecar_names(&files, "P1.jpg"), ["P1.xmp"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn llc_follows_its_own_clip_and_stays_put_without_one() {
        let root = temp_dir("llc");
        create(
            &root,
            &["C1.MP4", "C1-proj.llc", "C10.MP4", "C2-proj.llc", "other.llc"],
        );

        let files = all(&root);
        assert_eq!(names(&files), ["C1.MP4", "C10.MP4"]);
        assert_eq!(sidecar_names(&files, "C1.MP4"), ["C1-proj.llc"]);
        assert!(sidecar_names(&files, "C10.MP4").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
