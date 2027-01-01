//! Tìm file footage mà timeline dùng: còn ở chỗ cũ không, và tìm lại (relink) trong thư mục
//! người dùng chọn. Chỉ đọc đĩa; chạy ở luồng nền.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::scan::{is_ignorable, is_sequence};
use crate::cleanup::is_holding_dir;
use crate::paths;
use crate::state::UsedSet;

/// File (hoặc chuỗi ảnh `tên.[0001-0100].exr`) còn ở đúng chỗ không?
pub fn exists(path: &Path) -> bool {
    // Đường dẫn không tuyệt đối thì không tra đĩa (tránh khớp nhầm file trong thư mục đang chạy).
    if !path.is_absolute() {
        return false;
    }
    if path.is_file() {
        return true;
    }
    if !is_sequence(path) {
        return false;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    let mut frames = UsedSet::default();
    frames.insert(path);
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| frames.contains(&entry.path()))
    })
}

/// Ứng viên tốt nhất cho một file đang tìm; so sánh theo thứ tự các trường.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    /// Số thành phần cuối KHÁC đường dẫn cũ, đổi dấu để đuôi trùng dài hơn thì đứng trước.
    mismatch: std::cmp::Reverse<usize>,
    depth: usize,
    key: String,
    path: PathBuf,
}

/// Số thành phần cuối giống nhau của hai đường dẫn đã chuẩn hóa.
fn common_tail(a: &str, b: &str) -> usize {
    a.rsplit('/')
        .zip(b.rsplit('/'))
        .take_while(|(a, b)| a == b)
        .count()
}

struct Search<'a> {
    wanted: &'a [PathBuf],
    /// Tên file viết thường -> các mục đang tìm có tên đó.
    names: HashMap<String, Vec<usize>>,
    /// Các mục là chuỗi ảnh, khớp theo từng khung hình.
    sequences: Vec<(usize, UsedSet)>,
    best: Vec<Option<Candidate>>,
}

impl Search<'_> {
    fn consider(&mut self, index: usize, path: PathBuf) {
        let key = paths::normalize(&path);
        let old = paths::normalize(&self.wanted[index]);
        let candidate = Candidate {
            mismatch: std::cmp::Reverse(common_tail(&old, &key)),
            depth: key.split('/').count(),
            key,
            path,
        };
        if self.best[index]
            .as_ref()
            .is_none_or(|best| candidate < *best)
        {
            self.best[index] = Some(candidate);
        }
    }

    fn file(&mut self, path: PathBuf) {
        if let Some(indices) = self.names.get(&paths::file_name_lower(&path)).cloned() {
            for index in indices {
                self.consider(index, path.clone());
            }
        }
        let matched: Vec<usize> = self
            .sequences
            .iter()
            .filter(|(_, frames)| frames.contains(&path))
            .map(|(index, _)| *index)
            .collect();
        for index in matched {
            // Chuỗi ảnh được ghi lại bằng tên chung của nó, trong thư mục mới.
            if let (Some(dir), Some(name)) = (path.parent(), self.wanted[index].file_name()) {
                let sequence = dir.join(name);
                self.consider(index, sequence);
            }
        }
    }

    fn walk(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_ignorable(&name) || is_holding_dir(&name) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                self.walk(&entry.path());
            } else if kind.is_file() {
                self.file(entry.path());
            }
        }
    }
}

/// Tìm trong `roots` (gồm thư mục con, trừ thư mục chờ xóa) file cùng tên với từng mục của
/// `wanted`, không phân biệt hoa thường. Nhiều ứng viên thì lấy đường dẫn có phần đuôi trùng dài
/// nhất với đường dẫn cũ. Trả về các cặp (đường dẫn cũ, đường dẫn tìm thấy).
pub fn search(roots: &[PathBuf], wanted: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut search = Search {
        wanted,
        names: HashMap::new(),
        sequences: Vec::new(),
        best: wanted.iter().map(|_| None).collect(),
    };
    for (index, path) in wanted.iter().enumerate() {
        // Đường dẫn trong XML có thể dùng `\` hoặc `/`: chuẩn hóa trước khi lấy tên file.
        let name = paths::file_name_lower(Path::new(&paths::normalize(path)));
        search.names.entry(name).or_default().push(index);
        if is_sequence(path) {
            let mut frames = UsedSet::default();
            frames.insert(path);
            search.sequences.push((index, frames));
        }
    }
    for root in roots {
        search.walk(root);
    }

    wanted
        .iter()
        .zip(search.best)
        .filter_map(|(old, best)| Some((old.clone(), best?.path)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("peaclean_locate_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn create(root: &Path, relative: &str) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        path
    }

    #[test]
    fn prefers_the_candidate_whose_folders_match_the_old_path() {
        let root = temp_dir("tail");
        create(&root, "backup/C0001.mp4");
        let card1 = create(&root, "moved/Card1/C0001.mp4");
        let card2 = create(&root, "moved/Card2/C0001.mp4");
        create(&root, "moved/Trash/C0002.mp4");
        let frame = create(&root, "vfx/shot.0002.exr");

        let wanted = [
            PathBuf::from("D:/old/Card1/c0001.MP4"),
            PathBuf::from("D:/old/Card2/C0001.mp4"),
            PathBuf::from("D:/old/Card1/C0002.mp4"),
            PathBuf::from("D:/old/vfx/shot.[0001-0003].exr"),
        ];
        let found = search(std::slice::from_ref(&root), &wanted);

        let sequence = frame.with_file_name("shot.[0001-0003].exr");
        assert_eq!(
            found,
            [
                (wanted[0].clone(), card1),
                (wanted[1].clone(), card2),
                // File trong thư mục chờ xóa không được tính là tìm thấy.
                (wanted[3].clone(), sequence.clone()),
            ]
        );
        assert!(exists(&sequence));
        assert!(!exists(&frame.with_file_name("shot.[0005-0009].exr")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
