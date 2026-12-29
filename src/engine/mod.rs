//! LÕI XỬ LÝ: đọc FCP7 XML và dự án `.drp`, ghi `.llc`, duyệt thư mục và di chuyển file
//! (phần lớn chuyển từ bản egui; bộ đọc `.drp` là phần mới).
//!
//! Rust thuần, không dính GPUI. Các hàm ở đây đụng tới đĩa nên chỉ được gọi qua `RealBackend`
//! từ luồng nền (xem `effects.rs`).

pub mod drp;
pub mod llc;
pub mod locate;
pub mod models;
pub mod mover;
pub mod pathurl;
pub mod scan;
pub mod timeline;
pub mod xml_parser;
