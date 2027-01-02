# peaClean

Dọn source quay sau khi dựng phim, cho nhiều phần mềm dựng. Viết bằng Rust và GPUI Kit.
Hai việc chính, đều dựa trên các file timeline đã nạp:

1. Tìm clip quay không dùng tới và chuyển vào khu vực chờ xóa an toàn (`Trash`).
2. Xuất file `.llc` cho LosslessCut từ những đoạn footage thực sự được dùng.

| Phần mềm dựng      | File nạp vào peaClean                                   | Tình trạng      |
| ------------------ | ------------------------------------------------------- | --------------- |
| CapCut             | `draft_content.json` + `draft_meta_info.json`           | nhận diện, chờ đặc tả để đọc |
| DaVinci Resolve    | File → Export Project (`.drp`), hoặc **FCP 7 XML**      | đọc được        |
| Adobe Premiere Pro | `.prproj`                                               | nhận diện, chờ đặc tả để đọc |
| Adobe Premiere Pro | File → Export → **Final Cut Pro XML** (`.xml`)          | đọc được        |

Với CapCut, thả một trong hai file (hoặc cả thư mục dự án): app tự lấy file còn lại trong cùng
thư mục. Khi còn dự án chưa đọc được nội dung, trang Dọn dẹp vẫn quét để xem trước nhưng không cho
di chuyển file, vì footage của dự án đó sẽ trông như chưa dùng.

**Trạng thái:** giao diện GPUI đã nối với lõi xử lý thật (chuyển từ bản egui): đọc FCP7 XML
và dự án DaVinci Resolve (`.drp`), ghi `.llc`, duyệt thư mục và chuyển file đều đụng tới đĩa thật, chạy ở luồng nền.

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

File chạy là `peaClean` (`peaClean.exe`). Trên Windows, `build.rs` nhúng icon `assets/peaClean.ico`
và thông tin phiên bản vào file chạy. Thiết lập lưu dưới tên cũ (peaLLC) được tự chép sang.

`gpui-kit` được ghim đúng `=0.13.0` trong `Cargo.toml`. Thư viện này chưa 1.0 nên mỗi
bản 0.x có thể đổi API; chỉ nâng phiên bản khi sẵn sàng sửa code theo.

Cửa sổ mặc định 960x640 (nhỏ nhất 900x600); bố cục được căn để vừa vặn với kích thước này.

Ứng dụng mở vào thẳng trang Dọn dẹp clip.

Thử ngay:

1. Xuất timeline từ phần mềm dựng (xem bảng trên), rồi kéo file vào cửa sổ hoặc bấm "Chọn file…".
   `.fcpxml` (Final Cut Pro X) hiện chưa đọc được (sẽ báo lý do ngay trên dòng file).
2. Sang trang Chuyển đổi LLC, đổi khoảng an toàn, bật vài bộ lọc, chọn thư mục xuất, **đóng ứng
   dụng rồi mở lại**: thiết lập được khôi phục, còn danh sách timeline và thư mục thì bắt đầu trống.
3. Trang Chuyển đổi LLC: tab Xem trước (danh sách ảo hóa) cập nhật theo tùy chọn, bấm Chuyển
   đổi. Khi xong có thông báo nổi ở góc dưới phải.
4. Trang Dọn dẹp clip: thư mục được tìm và quét tự động (hoặc chọn "Tùy chọn" rồi tự thêm), chọn
   lọc ở tab Clip thừa, di chuyển.
5. Thử các phím tắt bên dưới.

## Dự án `.drp`

Một file `.drp` chứa mọi timeline của dự án. Mỗi timeline hiện thành một ô chọn dưới tên file,
sắp theo thời điểm tạo. Mặc định chỉ chọn **timeline tạo sau cùng**, bỏ qua timeline rỗng và
timeline đang được lồng trong timeline khác; tick thêm khi cần (luôn phải giữ ít nhất một). Cả hai
tính năng chỉ tính các timeline đang chọn, nên khi có file chỉ nằm ở timeline chưa chọn, trang Dọn
dẹp báo số file đó: chúng sẽ bị coi là chưa dùng.

Cách tính đoạn dùng:

- Gồm cả phần hiện trên màn hình trong lúc chuyển cảnh, làm tròn ra ngoài tới khung của timeline.
  Clip đổi tốc độ, phát ngược tính theo đường cong tốc độ.
- Đường dẫn lấy từ media pool (đường dẫn ghi trên timeline có thể cũ, từ trước khi relink).
- Compound clip, timeline lồng: chưa cắt chính xác, lấy cả file của các clip bên trong (có cảnh
  báo). Đoạn nào không tính được cũng lấy cả file. Không đọc được timeline thì báo lỗi cả file.

Đường XML tính cùng cách cho transition và clip phát ngược: Resolve ghi `<in>` từ đầu transition
nhưng `<out>` chỉ đủ độ dài giữa hai điểm cắt, nên đoạn được kéo dài theo `<transitionitem>`.
Clip đổi tốc độ không có đường cong (kiểu Premiere, chuẩn FCP7) được quy `<in>`/`<out>` từ khung đã
đổi tốc độ về khung gốc; không khớp thì lấy cả file và cảnh báo. Chưa kiểm chứng bằng file xuất từ
Premiere thật.

Định dạng `.drp` không có tài liệu chính thức; bộ đọc (`engine/drp/`) dịch ngược từ dự án của
Resolve 21.2. Chưa kiểm chứng bằng dữ liệu thật: compound clip, multicam, subclip, đường cong tốc
độ uốn mượt, đứng khung, chuỗi ảnh. Sau khi nâng phiên bản Resolve, hoặc khi dùng các kiểu trên,
nên xuất cùng một timeline ra `.xml` và `.drp` rồi chạy:

```bash
PEACLEAN_XML=a.xml PEACLEAN_DRP=a.drp cargo test golden -- --ignored --nocapture
```

(PowerShell: `$env:PEACLEAN_XML="a.xml"; $env:PEACLEAN_DRP="a.drp"; cargo test golden -- --ignored --nocapture`.)
Test này kiểm tra hai bộ đọc dùng cùng tập file media và cho cùng các đoạn (chỉ lệch vài khung do
làm tròn).

## Cập nhật theo thời gian thực

Không có nút "tính" nào phải bấm: nút chính của mỗi trang chỉ để thực hiện (Chuyển đổi, Di chuyển).

- Kế hoạch chuyển đổi đổi ngay theo khoảng an toàn, bộ lọc, nơi lưu và timeline. Đổi sau khi đã
  chuyển đổi thì thanh dưới cùng báo rằng file `.llc` trên đĩa chưa khớp.
- Trang Dọn dẹp tự quét khi timeline, thư mục, chế độ, "Gồm thư mục con" hay ô chọn timeline đổi.
  Clip đã bỏ tick vẫn được bỏ tick sau khi quét lại.
- File timeline được ghi đè (xuất lại từ phần mềm dựng) được đọc lại sau vài giây, giữ các timeline bạn đã
  chọn. Bản mới không đọc được thì giữ bản cũ và cảnh báo.
- Quay lại cửa sổ (hoặc F5): kiểm tra lại file media còn đó không, tìm lại footage và quét ngầm;
  danh sách chỉ đổi khi có khác biệt, và không đổi khi đang xác nhận di chuyển.

## Phím tắt

| Phím             | Việc                                                             |
|------------------|------------------------------------------------------------------|
| Ctrl/Cmd + 1     | trang Dọn dẹp clip                                               |
| Ctrl/Cmd + 2     | trang Chuyển đổi LLC                                             |
| Ctrl/Cmd + O     | thêm file timeline                                               |
| Ctrl/Cmd + Enter | thực hiện việc chính của trang (Chuyển đổi, mở bước Di chuyển)   |
| F5               | làm mới: kiểm tra lại file trên đĩa, quét lại                    |
| Esc              | hủy việc đang chạy, đóng hộp thoại chọn lại, hoặc thoát bước xác nhận |

Bước "Xác nhận di chuyển" cố ý không có phím tắt: phải bấm chuột.

## Thiết lập được ghi nhớ

Khoảng an toàn, bật/tắt và giá trị của 4 bộ lọc, tùy chọn lưu cạnh file gốc và thư mục xuất được lưu
vào file chữ `peaClean/settings.conf` trong thư mục cấu hình của hệ điều hành
(`%APPDATA%` trên Windows, `~/Library/Application Support` trên macOS, `~/.config` trên Linux).
Danh sách file timeline và thư mục footage không được lưu. Xóa file này để về mặc định.

## Cấu trúc

```text
assets/             icon (`.ico` cho file chạy Windows, `.svg` cho logo trong app)
build.rs            Windows: nhúng icon và thông tin phiên bản vào peaClean.exe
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
├─ engine/          LÕI XỬ LÝ (thuần Rust, chuyển từ bản egui)
│  ├─ xml_parser.rs đọc FCP7 XML: clipitem, Time Remap, khác FPS
│  ├─ timeline.rs   từ kết quả đọc XML/.drp ra dữ kiện từng timeline, từng file media
│  ├─ drp/          đọc dự án Resolve: ZIP, blob nhị phân, media pool, timeline, đổi tốc độ
│  ├─ pathurl.rs    đổi `pathurl` trong XML ra đường dẫn hệ điều hành
│  ├─ llc.rs        nội dung và ghi file `.llc`
│  ├─ scan.rs       liệt kê mọi file, gắn file đi kèm vào video/audio/ảnh
│  ├─ locate.rs     kiểm tra file footage còn không, tìm lại (relink) trong thư mục được chọn
│  └─ mover.rs      chuyển clip vào `Trash` (không ghi đè, lỗi giữa chừng thì hoàn lại)
├─ theme.rs         bảng màu "Graphite & Pea" + áp vào theme GPUI Kit
└─ ui/              THÀNH PHẦN GIAO DIỆN
   ├─ mod.rs            `send` / `emit`: phát UiEvent từ giao diện
   ├─ source_panel.rs   cột trái: logo + phiên bản, nạp timeline dùng chung, ô chọn timeline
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
- File không còn ở chỗ cũ: phần tìm được vẫn tự quét, kèm dòng nhắc; bấm "Quét lại" hoặc "Chọn
  lại…" thì hộp thoại chọn lại hiện ra. Chọn hoặc thả thư mục đang chứa
  file; file được tìm theo tên (gồm thư mục con), trùng tên thì ưu tiên đường dẫn giống đường dẫn cũ
  nhất. "Bỏ qua và quét" chỉ quét các thư mục đã tìm được. Việc chọn lại chỉ áp dụng cho Dọn dẹp clip.
- **Tùy chọn:** tự thêm thư mục như trước; thư mục con luôn được quét. Thả thư mục vào trang Dọn dẹp
  clip cũng chuyển sang chế độ này.

## Việc nền và an toàn dữ liệu

- Đọc timeline, liệt kê thư mục, ghi `.llc` và chuyển file chạy trên `background_executor`; giao diện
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
8. Đọc dự án `.drp` (xong phần cốt lõi; compound clip mới lấy cả file).
