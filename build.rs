//! Windows: nhúng icon (`assets/peaClean.ico`) và thông tin phiên bản vào file chạy.
//! Icon là resource số 1: GPUI cũng lấy resource này làm icon cửa sổ và thanh taskbar.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/peaClean.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let var = |name| env::var(name).expect("cargo đặt sẵn");
    let icon = PathBuf::from(var("CARGO_MANIFEST_DIR")).join("assets/peaClean.ico");
    // Trong chuỗi của file .rc, `\` là ký tự thoát: dùng `/`.
    let icon = icon.display().to_string().replace('\\', "/");
    let version = var("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        var("CARGO_PKG_VERSION_MAJOR"),
        var("CARGO_PKG_VERSION_MINOR"),
        var("CARGO_PKG_VERSION_PATCH")
    );
    // Khai báo UTF-8: đường dẫn dự án có thể chứa dấu tiếng Việt.
    let script = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "peaClean"
      VALUE "ProductName", "peaClean"
      VALUE "InternalName", "peaClean"
      VALUE "OriginalFilename", "peaClean.exe"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let rc = PathBuf::from(var("OUT_DIR")).join("peaClean.rc");
    fs::write(&rc, script).expect("ghi file .rc");
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_optional()
        .expect("nhúng icon vào file chạy");
}
