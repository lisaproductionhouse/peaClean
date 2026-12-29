# peaLLC

Công cụ desktop hỗ trợ hậu kỳ dựng phim từ DaVinci Resolve, viết bằng Rust và GPUI Kit.
Hai việc chính, đều dựa trên các file timeline đã nạp:

1. Xuất file `.llc` cho LosslessCut từ những đoạn footage thực sự được dùng.
2. Tìm clip quay thừa và chuyển vào khu vực chờ xóa an toàn (`Trash`).

**Trạng thái:** giao diện GPUI đã nối với lõi xử lý thật (chuyển từ bản egui): đọc FCP7 XML,
ghi `.llc`, duyệt thư mục và chuyển file đều đụng tới đĩa thật, chạy ở luồng nền. Ứng dụng cũng
đọc thẳng file dự án `.drp` của DaVinci Resolve (xem phần "Dự án .drp").

## Chạy thử

```bash
cargo run
cargo test
```

Lần build đầu mất vài phút vì phải biên dịch GPUI. Cần Rust stable mới nhất
(`rustup update`) và công cụ build của hệ điều hành:

- Windows: Visual Studio Build Tools (workload "Desktop development with C++") và Windows SDK.
- macOS: Xcode bản đầy đủ (GPUI cần trình biên dịch Metal).
- Linux: các thư viện hệ thống mà GPUI yêu cầu (xem phần cài đặt trong tài liệu GPUI Kit).

`gpui-kit` được ghim đúng `=0.13.0` trong `Cargo.toml`. Thư viện này chưa 1.0 nên mỗi
bản 0.x có thể đổi API; chỉ nâng phiên bản khi sẵn sàng sửa code theo.

Cửa sổ mặc định 960x640 (nhỏ nhất 900x600); bố cục được căn để vừa vặn với kích thước này.

Ứng dụng mở vào thẳng trang Dọn dẹp clip.

Thử ngay:

1. Trong DaVinci Resolve xuất timeline dạng **FCP 7 XML** (`.xml`), hoặc xuất cả dự án (`.drp`),
   rồi kéo file vào cửa sổ hoặc bấm "Chọn file…". `.fcpxml` hiện chưa đọc được (sẽ báo lý do ngay
   trên dòng file).
2. Sang trang Chuyển đổi LLC, đổi khoảng an toàn, bật vài bộ lọc, chọn thư mục xuất, **đóng ứng
   dụng rồi mở lại**: thiết lập được khôi phục, còn danh sách timeline và thư mục thì bắt đầu trống.
3. Trang Chuyển đổi LLC: tab Xem trước (danh sách ảo hóa), bấm Chuyển đổi. Khi xong có thông báo
   nổi ở góc dưới phải.
4. Trang Dọn dẹp clip: xem thư mục được tìm tự động (hoặc chọn "Tùy chọn" rồi tự thêm), quét, chọn
   lọc ở tab Clip thừa, di chuyển.
5. Thử các phím tắt bên dưới.

## Phím tắt

| Phím             | Việc                                                             |
|------------------|------------------------------------------------------------------|
| Ctrl/Cmd + 1     | trang Dọn dẹp clip                                               |
| Ctrl/Cmd + 2     | trang Chuyển đổi LLC                                             |
| Ctrl/Cmd + O     | thêm file timeline                                               |
| Ctrl/Cmd + Enter | việc chính của trang (Chuyển đổi, Quét, hoặc mở bước Di chuyển)  |
| Esc              | hủy việc đang chạy, đóng hộp thoại chọn lại, hoặc thoát bước xác nhận |

Bước "Xác nhận di chuyển" cố ý không có phím tắt: phải bấm chuột.

## Thiết lập được ghi nhớ

Khoảng an toàn, bật/tắt và giá trị của 4 bộ lọc, tùy chọn lưu cạnh file gốc và thư mục xuất được lưu
vào file chữ `peaLLC/settings.conf` trong thư mục cấu hình của hệ điều hành
(`%APPDATA%` trên Windows, `~/Library/Application Support` trên macOS, `~/.config` trên Linux).
Danh sách timeline và thư mục footage không được lưu. Xóa file này để về mặc định.

## Cấu trúc

```text
src/
├─ main.rs          khởi động: application, assets, theme, phím tắt, cửa sổ 960x640
├─ app.rs           AppRoot: giữ state, dispatch sự kiện, hộp thoại, chạy việc nền, bố cục
├─ effects.rs       việc nặng chạy nền (Effect) và kết quả trả về (UiEvent)
├─ shortcuts.rs     phím tắt toàn ứng dụng
├─ settings.rs      ghi nhớ thiết lập giữa các lần mở (chỉ thư viện chuẩn)
├─ state.rs         DỮ LIỆU HIỂN THỊ (thuần Rust, không GPUI)
├─ events.rs        SỰ KIỆN TƯƠNG TÁC (UiEvent)
├─ plan.rs          kế hoạch xuất .llc: gộp clip, cộng khoảng an toàn, gộp đoạn, đánh giá bộ lọc
├─ cleanup.rs       logic dọn dẹp: thư mục tự động, lồng nhau, quét, đối chiếu clip đã dùng, di chuyển
├─ paths.rs         so khớp đường dẫn không phụ thuộc hoa/thường và kiểu dấu gạch
├─ controller.rs    xử lý sự kiện: cập nhật state, giao việc nặng
├─ backend/
│  ├─ mod.rs        trait `Backend`
│  └─ real.rs       `RealBackend`: nối trait với `engine/`
├─ engine/          LÕI XỬ LÝ (thuần Rust, chuyển từ bản egui; riêng drp/ là phần mới)
│  ├─ xml_parser.rs đọc FCP7 XML: clipitem, chuyển cảnh, Time Remap, phát ngược, khác FPS
│  ├─ drp/          đọc dự án .drp (mod: ghép; pool: media pool; sequence: track;
│  │                retime: đổi tốc độ; blob: khối dữ liệu nhị phân)
│  ├─ timeline.rs   từ kết quả đọc XML / .drp ra dữ kiện từng file media
│  ├─ pathurl.rs    đổi `pathurl` trong XML ra đường dẫn hệ điều hành
│  ├─ llc.rs        nội dung và ghi file `.llc`
│  ├─ scan.rs       liệt kê mọi file, gắn file đi kèm vào video/audio/ảnh
│  ├─ locate.rs     kiểm tra file footage còn không, tìm lại (relink) trong thư mục được chọn
│  └─ mover.rs      chuyển clip vào `Trash` (không ghi đè, lỗi giữa chừng thì hoàn lại)
├─ theme.rs         bảng màu "Graphite & Pea" + áp vào theme GPUI Kit
└─ ui/              THÀNH PHẦN GIAO DIỆN
   ├─ mod.rs            `send` / `emit`: phát UiEvent từ giao diện
   ├─ source_panel.rs   cột trái: logo + phiên bản, nạp timeline dùng chung, dòng trạng thái
   ├─ workspace.rs      cột phải: định tuyến trang, tiêu đề, hàng tab, dải nguồn, khung cuộn
   ├─ convert/          trang Chuyển đổi LLC (mod, config, preview, result)
   ├─ cleanup/          trang Dọn dẹp clip (mod, folders, relink, review, result)
   ├─ page_bar.rs       hai nút chuyển trang (đầu cột trái)
   ├─ toasts.rs         thông báo nổi
   ├─ widgets.rs        mảnh nhỏ dùng lại (logo, badge, thẻ, tab, chip, tiến trình...)
   └─ icons.rs          icon SVG nhúng sẵn
```

Luồng dữ liệu một chiều:

```text
thao tác (chuột, phím tắt) ─▶ UiEvent ─▶ AppRoot::dispatch ─▶ Controller::handle ─┬▶ AppState
                                ▲                                                 └▶ Effect
                                └──── luồng nền: effects::perform ─▶ Backend ─▶ engine
AppRoot::render đọc AppState ─▶ ui::* dựng giao diện
```

Quy tắc ứng dụng nằm trong Rust thuần:

- `plan.rs`: backend cung cấp `ClipFacts`; kế hoạch xuất được `Controller` tính lại khi timeline
  hoặc cấu hình đổi (`AppState.plan`).
- `cleanup.rs`: backend liệt kê mọi file (video, audio, ảnh và file khác) dưới dạng `MediaFile`.
  Một file được coi là đã dùng nếu trùng đường dẫn HOẶC trùng tên file với một file mà timeline khai
  báo (cố ý thận trọng, thà bỏ sót một clip thừa còn hơn đánh dấu nhầm một clip đang dùng). Chuỗi ảnh
  (`shot.[0001-0100].exr`, hoặc file `.dpx` `.exr` `.cin` `.tga` đánh số) được giữ cả chuỗi. File
  timeline đang nạp không bao giờ bị đề xuất; `.llc` đi theo clip của nó. Mỗi mục được chuyển vào
  `<thư mục rà soát>/Trash/<đường dẫn con ban đầu>` cùng file đi kèm; không bao giờ xóa file.
  Thư mục `Trash` (và `_ChuaSuDung` của bản trước) không được quét.

Hai danh sách dài (Xem trước, Clip thừa) dùng `uniform_list`: chỉ vẽ dòng đang nhìn thấy, mỗi dòng
phải cao đúng `ROW_HEIGHT`.

## Thư mục rà soát

Trang Dọn dẹp clip có hai chế độ, mặc định là Tự động:

- **Tự động:** quét các thư mục chứa file video mà timeline dùng (theo đường dẫn trong timeline). Audio và
  ảnh tĩnh không tính khi tìm thư mục. Gốc ổ đĩa, thư mục người dùng và thư mục chung (Desktop,
  Documents, Downloads, Movies, Music, Pictures, Videos) không được quét tự động. Thư mục con chỉ được
  quét khi bật "Gồm thư mục con". Có thể bỏ từng thư mục khỏi lần quét.
- File không còn ở chỗ cũ: bấm quét thì hộp thoại chọn lại hiện ra. Chọn hoặc thả thư mục đang chứa
  file; file được tìm theo tên (gồm thư mục con), trùng tên thì ưu tiên đường dẫn giống đường dẫn cũ
  nhất. "Bỏ qua và quét" chỉ quét các thư mục đã tìm được. Việc chọn lại chỉ áp dụng cho Dọn dẹp clip.
- **Tùy chọn:** tự thêm thư mục như trước; thư mục con luôn được quét. Thả thư mục vào trang Dọn dẹp
  clip cũng chuyển sang chế độ này.

## Dự án .drp

File `.drp` (Resolve: Project Manager ▸ Export Project) là một file ZIP chứa mọi timeline của dự án.
Định dạng này không có tài liệu chính thức; bộ đọc đã được đối chiếu với FCP7 XML xuất từ cùng
timeline bằng Resolve 21. Chỉ đọc, không ghi gì vào file dự án.

- Mỗi timeline là một mục ở cột trái (tên timeline, kèm tên file dự án). Không cần timeline nào thì
  bấm `x`. Dọn dẹp clip giữ mọi file mà các mục còn trong danh sách dùng tới.
- Nạp lại cùng file `.drp` sẽ đọc lại và liệt kê đủ timeline (kể cả mục đã bỏ), không bị trùng. File
  lỗi ở lần nạp lại thì giữ nội dung cũ.
- Đoạn cắt tính từ clip trên mọi track video, gồm cả phần chuyển cảnh, đổi tốc độ và phát ngược.
  File audio, file trong composition Fusion và timeline lồng được tính là đang dùng.
- Chưa tính đoạn cắt **bên trong** clip lồng (timeline, compound, multicam): file bên trong vẫn được
  giữ khi dọn dẹp, nhưng `.llc` không có đoạn của chúng. Nhật ký chuyển đổi có cảnh báo.
- Đổi tốc độ dạng mượt (ease) chỉ tính gần đúng; nhật ký ghi tên clip cần kiểm tra.
- Có clip không đọc được nội dung thì ứng dụng báo trước khi quét, vì file bên trong clip đó có thể
  bị coi là chưa dùng.

## Việc nền và an toàn dữ liệu

- Đọc timeline (XML, `.drp`), liệt kê thư mục, ghi `.llc` và chuyển file chạy trên `background_executor`; giao diện
  chỉ nhận kết quả qua `UiEvent`. Ghi `.llc` và chuyển file làm lần lượt từng file/clip; bấm Hủy thì
  việc đang dở vẫn làm xong, phần còn lại dừng.
- Không bao giờ xóa footage và không ghi đè khi chuyển: đích đã có thì thêm hậu tố ` (2)`. Khác ổ
  đĩa thì sao chép, kiểm tra đủ dung lượng rồi mới bỏ bản gốc. Một clip lỗi giữa chừng được trả lại
  chỗ cũ.
- File `.llc` đã có sẽ được ghi đè (nhật ký báo rõ).
- Nhiều clip trùng tên cùng ghi vào thư mục xuất chung được tách vào thư mục con đặt theo thư mục
  gốc (ví dụ `Card1/`, `Card2/`), tên file `.llc` giữ nguyên. File lưu cạnh video thì không đổi.

## Lộ trình

1. Nền tảng và nguồn Timeline XML (xong).
2. Chuyển đổi LLC, cấu hình (xong).
3. Chuyển đổi LLC, xem trước và kết quả (xong).
4. Dọn dẹp clip, chọn thư mục và quét (xong).
5. Dọn dẹp clip, xem trước và di chuyển (xong).
6. Hoàn thiện (xong): ghi nhớ thiết lập, thông báo nổi, phím tắt, danh sách xem trước ảo hóa, sửa bố
   cục, khung sườn backend thật.
7. Nối lõi xử lý của bản egui (xong).
8. Đọc dự án `.drp` (xong).
