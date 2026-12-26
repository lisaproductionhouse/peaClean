# peaLLC: ghép logic egui vào giao diện GPUI

Cập nhật 2026-12-26. Bản mới nhất được giao trong chat dưới tên `peaLLC-GPUI.zip`.

## Trạng thái

- Đã ghép xong phần logic; `mock.rs` đã bỏ, `AppRoot` dùng `RealBackend`. Không còn egui/rfd.
- Thêm thư viện `roxmltree = "0.20"` (đọc FCP7 XML).
- Đã làm xong 4 quyết định của người dùng (mục dưới).
- 2026-12-26: build Windows trên GitHub Actions báo 4 lỗi E0716 trong `shortcuts.rs`. Đã sửa (viết sẵn
  chuỗi phím, không dùng `format!`), đồng thời thêm `windows_subsystem = "windows"` cho bản release
  như bản egui. **Chưa có xác nhận build lại thành công.**
- 2026-12-26: đã đổi bố cục theo yêu cầu (mục "Bố cục"). **Phần giao diện này chưa được biên dịch với
  `gpui-kit` thật**; mới kiểm tra kích thước bằng bản dựng mô phỏng.
- 56 test đã chạy qua bằng bộ kiểm tra tạm (thư viện XML và GPUI được thay bằng bản rút gọn), chưa
  chạy với thư viện thật.

## Bố cục (yêu cầu của người dùng, 2026-12-26)

- Cột trái từ trên xuống: logo + số phiên bản, hai nút "Chuyển đổi LLC" / "Dọn dẹp clip"
  (`ui/page_bar.rs`), Timeline XML, khung thả file, danh sách, dòng trạng thái ở đáy.
- Không còn thanh đáy toàn cửa sổ; không gian làm việc bên phải cao hết cửa sổ.
- Số phiên bản lấy từ `Cargo.toml`, đặt là `0.0.1` theo số người dùng ghi (bản giao trước đó là `0.6.0`).
- Mình tự chọn (người dùng có thể đổi): chữ trạng thái xuống dòng tối đa 3 dòng; chân cột cao 52px
  cho thẳng hàng với thanh hành động bên phải.

## Lưu ý API `gpui-kit` 0.13.0

- `KeyBinding::new` và `Keystroke::parse` đòi `&'static str`.
- Alias `secondary-` không dùng được với `Keystroke::parse` (chỉ `parse_with_os`).

## Kiến trúc

- `engine/`: xml_parser, timeline, pathurl, llc, scan, mover, models.
- Luồng: `UiEvent` → `AppRoot::dispatch` → `Controller::handle` (trả `Vec<Effect>`) → `effects::perform`
  ở luồng nền → kết quả quay về dạng `UiEvent`.
- Đọc timeline song song; ghi `.llc`, liệt kê thư mục, chuyển clip làm từng cái một.
- Giao diện GPUI giữ nguyên, trừ bố cục ở mục trên, chữ tiến trình quét (tính theo thư mục vì tổng số
  file chỉ biết dần) và cảnh báo tỷ lệ chưa dùng (thêm chữ "media").

## Quyết định của người dùng

1. Không tìm thấy file gốc: giữ như GPUI.
2. Khung thả file `.xml, .fcpxml, .drp`: giữ nguyên chữ.
3. Dọn dẹp đề xuất cả ảnh và file khác, như egui. Khác egui để an toàn (đã làm, người dùng có thể đổi):
   - `.llc` đi theo clip `<tên>-proj.llc`; không có clip bên cạnh thì để yên.
   - File timeline đang nạp không bao giờ bị đề xuất, kể cả khi trùng kiểu tên file đi kèm.
   - Chuỗi ảnh timeline đang dùng được giữ cả chuỗi (`[0001-0100]`, hoặc `.dpx/.exr/.cin/.tga` đánh số).
     Cách Resolve ghi chuỗi ảnh vào XML chưa được kiểm chứng.
   - Tỷ lệ cảnh báo (50%) chỉ tính video, audio, ảnh.
4. Clip trùng tên ghi vào thư mục chung: tách thư mục con theo thư mục gốc (ít cấp nhất đủ phân biệt,
   ví dụ `Card1/`, `Card2/`), tên `.llc` giữ nguyên. File lưu cạnh video không bị dời.

## Quy tắc an toàn file

Không xóa footage; không ghi đè khi chuyển (thêm hậu tố " (2)"); khác ổ đĩa thì sao chép, kiểm tra
dung lượng rồi mới bỏ gốc; clip lỗi giữa chừng được trả về chỗ cũ.

## Khác bản egui (đang theo GPUI)

- Cách gộp clip (theo đường dẫn file), bộ lọc và giá trị mặc định, ngưỡng cảnh báo clip thừa 50%.
- Đích đã tồn tại khi chuyển: thêm hậu tố (egui bỏ qua).
- Thông tin file gốc (có/không, dung lượng) được chụp lúc nạp timeline: cắm ổ xong phải nạp lại.
- Hộp thoại chọn file của GPUI không lọc theo đuôi.
