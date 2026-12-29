use std::collections::HashMap;
use std::path::Path;

use roxmltree::Node;

use super::models::{ClipInterval, FileInfo};

/// Kết quả phân tích một file Timeline XML: danh sách clip hợp lệ (đã áp dụng
/// padding), các cảnh báo trong quá trình quét, tổng số track video đã quét,
/// danh sách tên các file media có FPS gốc khác FPS dự án (chỉ để thông báo
/// cho người dùng yên tâm là đã được bù trừ đúng, không phải lỗi), và danh
/// sách tên các file media có hiệu ứng Time Remap đã được tự động quy đổi lại
/// điểm cắt theo khung hình nguồn thực tế (xem `find_timeremap`).
#[derive(Debug)]
pub struct ParseOutcome {
    pub clips: Vec<ClipInterval>,
    pub warnings: Vec<String>,
    #[allow(dead_code)]
    pub track_count: usize,
    /// Mọi file media được khai báo ở bất kỳ đâu trong XML (xem `ReferencedFile`).
    pub referenced_files: Vec<ReferencedFile>,
    pub rate_mismatch_files: Vec<String>,
    pub time_remap_files: Vec<String>,
}

/// Một thẻ `<file>` khai báo trong tài liệu, dù nằm ở track video, track audio, timeline lồng
/// hay clip đang tắt. Trang Dọn dẹp dùng danh sách này để không coi nhầm một file đang được
/// dùng (ví dụ nhạc nền) là "chưa dùng". Không tham gia vào việc tạo đoạn cắt `.llc`.
#[derive(Debug, Clone)]
pub struct ReferencedFile {
    pub name: Option<String>,
    pub pathurl: Option<String>,
}

fn collect_referenced_files(doc: &roxmltree::Document<'_>) -> Vec<ReferencedFile> {
    doc.descendants()
        .filter(|n| n.has_tag_name("file"))
        .map(|node| ReferencedFile {
            name: read_text_child(node, "name"),
            pathurl: read_text_child(node, "pathurl"),
        })
        .filter(|file| file.name.is_some() || file.pathurl.is_some())
        .collect()
}

/// Danh sách tên clip "giả" (không phải media thật) cần loại trừ.
/// Đây CHỈ là lớp lọc dự phòng — lớp lọc chính (đáng tin cậy hơn) dựa vào
/// việc file có thẻ `<pathurl>` (đường dẫn thật trên ổ đĩa) hay không.
const NAME_BLACKLIST: &[&str] = &[
    "adjustment clip",
    "slug",
    "cross dissolve",
    "dip to color dissolve",
    "dip to color dissolve (reverse)",
    "dissolve",
    "transition",
    "black video",
    "bars and tone",
    "bars & tone",
    "color matte",
    "solid color",
    "generator",
    "text",
    "text+",
    "timecode",
    "fusion title",
    "fusion generator",
];

fn is_blacklisted_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    lower.is_empty() || NAME_BLACKLIST.contains(&lower.as_str())
}

/// Loại bỏ khai báo `<!DOCTYPE ...>` (nếu có) trước khi phân tích cú pháp.
///
/// DaVinci Resolve xuất Timeline XML với khai báo `<!DOCTYPE xmeml>` ở đầu file.
/// Một số trình phân tích XML (bao gồm `roxmltree` ở chế độ mặc định) từ chối
/// mọi tài liệu có DTD vì lý do an toàn (chống tấn công XXE) và báo lỗi dạng
/// "XML with DTD detected". Vì khai báo DOCTYPE này không mang thông tin cần
/// thiết cho việc đọc timeline, ta loại bỏ nó bằng tiền xử lý chuỗi trước,
/// đồng thời bật `allow_dtd: true` khi gọi `parse_with_options` để phòng hờ kép.
///
/// Xử lý cả trường hợp DOCTYPE có "internal subset" (`<!DOCTYPE root [ ... ]>`,
/// hiếm gặp với XML của Resolve/FCP nhưng có thể xuất hiện) — khi đó điểm kết
/// thúc thật sự là `]>` chứ không phải dấu `>` đầu tiên (có thể nằm giữa các
/// khai báo entity bên trong `[ ]`).
fn strip_doctype(xml_text: &str) -> String {
    let Some(start) = xml_text.find("<!DOCTYPE") else {
        return xml_text.to_string();
    };
    let rest = &xml_text[start..];
    let first_angle = rest.find('>');
    let first_bracket = rest.find('[');

    let end_offset = match (first_bracket, first_angle) {
        (Some(b), Some(a)) if b < a => rest.find("]>").map(|p| p + 2),
        (_, Some(a)) => Some(a + 1),
        _ => None,
    };

    let Some(end_offset) = end_offset else {
        return xml_text.to_string(); // Không tìm thấy điểm kết thúc hợp lệ, giữ nguyên.
    };

    let end = start + end_offset;
    let mut cleaned = String::with_capacity(xml_text.len());
    cleaned.push_str(&xml_text[..start]);
    cleaned.push_str(&xml_text[end..]);
    cleaned
}

/// Đọc nội dung text của thẻ con trực tiếp có tên `tag`, trả về dạng
/// String đã trim. Trả về `None` nếu không tìm thấy thẻ hoặc nội dung rỗng.
fn read_text_child(node: Node<'_, '_>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.has_tag_name(tag))
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Đọc nội dung text của thẻ con và parse thành f64.
fn read_f64_child(node: Node<'_, '_>, tag: &str) -> Option<f64> {
    read_text_child(node, tag).and_then(|t| t.parse::<f64>().ok())
}

/// Tính FPS chuẩn từ thẻ `<rate>` (timebase + ntsc), dùng `default_fps` khi
/// không có thẻ `<rate>` hoặc thiếu `<timebase>`.
///
/// Theo chuẩn NTSC drop-frame: nếu `<ntsc>` là `TRUE` thì fps thật sự
/// KHÔNG phải là timebase nguyên (25/30/60...) mà là `timebase * 1000/1001`
/// (ví dụ timebase=30, ntsc=TRUE => 29.9700... fps — đúng chuẩn "29.97fps").
fn compute_fps_from_rate_node(rate_node: Option<Node<'_, '_>>, default_fps: f64) -> f64 {
    let Some(rate_node) = rate_node else {
        return default_fps;
    };
    let timebase = read_f64_child(rate_node, "timebase").unwrap_or(default_fps);
    let ntsc = read_text_child(rate_node, "ntsc")
        .map(|t| t.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if ntsc && timebase > 0.0 {
        timebase * 1000.0 / 1001.0
    } else {
        timebase
    }
}

/// Tính tổng thời lượng GỐC của file (giây) từ thẻ `<duration>` (đơn vị:
/// frame, tính theo FPS GỐC của chính file đó — khác với `<in>`/`<out>` của
/// clipitem vốn tính theo FPS timeline). Trả về `None` nếu thiếu thẻ hoặc
/// giá trị không hợp lệ (<= 0) — dùng cho bộ lọc "% thời lượng đã dùng",
/// không tham gia vào việc tính điểm cắt.
fn compute_file_duration_seconds(file_node: Node<'_, '_>, native_fps: f64) -> Option<f64> {
    if native_fps <= 0.0 {
        return None;
    }
    let duration_frames = read_f64_child(file_node, "duration")?;
    if duration_frames <= 0.0 {
        return None;
    }
    Some(duration_frames / native_fps)
}

/// Quét TOÀN BỘ thẻ `<file>` xuất hiện trong tài liệu để xây bảng tra
/// `id -> FileInfo`.
///
/// Lý do cần bước này: định dạng XMEML chỉ định nghĩa ĐẦY ĐỦ một `<file>`
/// (gồm `<name>`, `<rate>`, `<pathurl>`...) ở lần xuất hiện ĐẦU TIÊN của nó
/// trong timeline. Các `<clipitem>` dùng lại cùng file nguồn ở những vị trí
/// khác chỉ chứa thẻ `<file id="...">` RỖNG, tham chiếu lại qua thuộc tính
/// `id`. Nếu không xây bảng tra cứu này trước, ta sẽ không lấy được đúng tên
/// file / fps gốc cho những lần xuất hiện sau (ví dụ C7785.MP4 xuất hiện 5
/// lần trong file mẫu, chỉ lần đầu có đầy đủ thông tin).
fn build_file_info_map(doc: &roxmltree::Document<'_>, default_fps: f64) -> HashMap<String, FileInfo> {
    let mut map = HashMap::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("file")) {
        let Some(name_text) = read_text_child(node, "name") else {
            continue;
        };

        let rate_node = node.children().find(|c| c.has_tag_name("rate"));
        let native_fps = compute_fps_from_rate_node(rate_node, default_fps);
        let pathurl = read_text_child(node, "pathurl");
        let duration_seconds = compute_file_duration_seconds(node, native_fps);

        if let Some(id) = node.attribute("id") {
            map.insert(
                id.to_string(),
                FileInfo { name: name_text, native_fps, pathurl, duration_seconds },
            );
        }
    }
    map
}

/// Xác định `FileInfo` tương ứng với thẻ `<file>` của một clipitem:
/// - Nếu thẻ `<file>` được định nghĩa đầy đủ ngay tại chỗ (có `<name>`) thì
///   dùng trực tiếp thông tin đó.
/// - Nếu không (thẻ rỗng, chỉ có thuộc tính `id`) thì tra cứu trong bảng
///   `file_id -> FileInfo` đã xây trước đó từ `build_file_info_map`.
fn resolve_file_info(
    file_node: Node<'_, '_>,
    map: &HashMap<String, FileInfo>,
    default_fps: f64,
) -> Option<FileInfo> {
    if let Some(name_text) = read_text_child(file_node, "name") {
        let rate_node = file_node.children().find(|c| c.has_tag_name("rate"));
        let native_fps = compute_fps_from_rate_node(rate_node, default_fps);
        let pathurl = read_text_child(file_node, "pathurl");
        let duration_seconds = compute_file_duration_seconds(file_node, native_fps);
        Some(FileInfo { name: name_text, native_fps, pathurl, duration_seconds })
    } else {
        let id = file_node.attribute("id")?;
        map.get(id).cloned()
    }
}

/// Đổi tốc độ / phát ngược đọc được từ filter "Time Remap" của một clipitem.
enum Retime {
    /// Không đổi tốc độ: `<in>`/`<out>` là vị trí thật trên file nguồn.
    None,
    /// Có đường cong tốc độ: khoảng nguồn thật sự đã dùng (khung hình theo FPS clipitem).
    Curve(f64, f64),
    /// Phát ngược mà không kèm đường cong (Resolve bỏ `graphdict`): `speed` là tốc độ (1.0 = 100%).
    Reversed { speed: f64 },
}

/// Một `<keyframe>` của đường cong tốc độ.
struct SpeedPoint {
    when: f64,
    value: f64,
    in_anchor: bool,
    out_anchor: bool,
}

/// Giá trị đường cong tại `x` (nội suy thẳng giữa hai keyframe). `points` đã sắp theo `when`,
/// không rỗng.
fn curve_value(points: &[SpeedPoint], x: f64) -> f64 {
    if x <= points[0].when {
        return points[0].value;
    }
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if x <= b.when {
            if b.when <= a.when {
                return b.value;
            }
            return a.value + (b.value - a.value) * (x - a.when) / (b.when - a.when);
        }
    }
    points[points.len() - 1].value
}

fn read_flag_child(node: Node<'_, '_>, tag: &str) -> bool {
    read_text_child(node, tag).is_some_and(|t| t.eq_ignore_ascii_case("true"))
}

/// Đọc hiệu ứng "Time Remap" (đổi tốc độ / slow-motion / tua nhanh / freeze frame / phát ngược)
/// của một `<clipitem>`. `shown` là khoảng trên trục đường cong mà clip thật sự chạy qua khi nó
/// nối chuyển cảnh (rộng hơn `<in>`..`<out>`); `None` nếu clip không nối chuyển cảnh.
///
/// ## LỖI NGHIÊM TRỌNG đã phát hiện — vì sao cần hàm riêng này
///
/// Khi một `<clipitem>` có filter Time Remap, `<in>`/`<out>` ở cấp
/// `<clipitem>` KHÔNG còn là vị trí thật trên file nguồn — chúng là vị trí
/// trên "trục đường cong tốc độ" nội bộ (cùng trục với `<when>` của từng
/// `<keyframe>` bên dưới), có thể LỚN HƠN NHIỀU so với tổng số khung hình
/// thật của file (ví dụ clip chạy chậm còn 50% tốc độ thì `<in>`/`<out>` bị
/// giãn gấp đôi giá trị thật; clip "freeze frame" — giữ đứng một khung hình
/// — thậm chí có `<in>`/`<out>` lớn hơn HÀNG TRĂM LẦN tổng thời lượng file).
/// Bằng chứng thực tế: đối chiếu với các file `.llc` bị lỗi người dùng gửi
/// (ví dụ C5693.MP4) cho thấy `start`/`end` tính trực tiếp từ `<in>`/`<out>`
/// VƯỢT QUÁ tổng thời lượng gốc của chính file media đó (16.76s–19.22s
/// trong khi file chỉ dài 11.52s) — LosslessCut không thể tải một đoạn cắt
/// nằm ngoài file, đúng như hiện tượng "chứa phân đoạn không hợp lệ".
///
/// Vị trí THẬT trên file nguồn phải lấy từ `<graphdict>` (tham số bên trong
/// `<filter><effect effectid="timeremap">`): mỗi `<keyframe>` có cặp
/// `<when>`/`<value>`, trong đó 2 keyframe được đánh dấu
/// `<speedkfin>TRUE</speedkfin>` và `<speedkfout>TRUE</speedkfout>` là hai
/// điểm neo của đoạn giữa hai điểm cắt. `<value>` cùng ĐƠN VỊ khung hình với
/// `<when>` — tức FPS của chính clipitem, KHÔNG PHẢI FPS gốc của file (đã
/// kiểm chứng bằng cách đối chiếu `valuemax` của graphdict với tổng thời
/// lượng thật của file trên nhiều clip có FPS file khác FPS dự án — chỉ khớp
/// khi chia theo FPS clipitem). Công thức: `giây_thật = value / clip_fps`.
///
/// Khoảng nguồn đã dùng là giá trị nhỏ nhất và lớn nhất của đường cong trên
/// đoạn clip chạy qua: hai điểm neo, các keyframe nằm giữa (đường cong có thể
/// tua tới rồi lùi) và, khi nối chuyển cảnh, hai đầu `shown`.
///
/// Trả về `Retime::None` khi: không có filter Time Remap, filter bị tắt
/// (`<enabled>FALSE</enabled>`), hoặc không đọc đủ hai điểm neo — khi đó
/// `extract_clip` dùng `<in>`/`<out>` gốc thay vì đoán.
fn find_timeremap(clip_node: Node<'_, '_>, shown: Option<(f64, f64)>) -> Retime {
    for filter_node in clip_node.children().filter(|c| c.has_tag_name("filter")) {
        // Filter bị tắt => hiệu ứng Time Remap không áp dụng cho clip này.
        let filter_enabled = read_text_child(filter_node, "enabled")
            .map(|t| t.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        if !filter_enabled {
            continue;
        }

        let Some(effect_node) = filter_node.children().find(|c| c.has_tag_name("effect")) else {
            continue;
        };
        let effect_id = read_text_child(effect_node, "effectid").unwrap_or_default();
        let effect_name = read_text_child(effect_node, "name").unwrap_or_default();
        let is_timeremap = effect_id.eq_ignore_ascii_case("timeremap")
            || effect_name.eq_ignore_ascii_case("time remap");
        if !is_timeremap {
            continue;
        }

        let mut graphdict_node = None;
        let mut reverse = false;
        let mut speed = 100.0;
        for param in effect_node.children().filter(|c| c.has_tag_name("parameter")) {
            let param_id = read_text_child(param, "parameterid").unwrap_or_default();
            if param_id.eq_ignore_ascii_case("graphdict") {
                graphdict_node = Some(param);
            } else if param_id.eq_ignore_ascii_case("reverse") {
                reverse = read_flag_child(param, "value");
            } else if param_id.eq_ignore_ascii_case("speed") {
                speed = read_f64_child(param, "value").unwrap_or(100.0);
            }
        }
        let Some(graphdict_node) = graphdict_node else {
            if !reverse {
                return Retime::None;
            }
            let speed = speed.abs() / 100.0;
            return Retime::Reversed {
                speed: if speed > 0.0 { speed } else { 1.0 },
            };
        };

        let mut points: Vec<SpeedPoint> = graphdict_node
            .children()
            .filter(|c| c.has_tag_name("keyframe"))
            .filter_map(|kf| {
                Some(SpeedPoint {
                    when: read_f64_child(kf, "when")?,
                    value: read_f64_child(kf, "value")?,
                    in_anchor: read_flag_child(kf, "speedkfin"),
                    out_anchor: read_flag_child(kf, "speedkfout"),
                })
            })
            .collect();
        points.sort_by(|a, b| a.when.total_cmp(&b.when));
        let (Some(first), Some(last)) = (
            points.iter().find(|p| p.in_anchor),
            points.iter().find(|p| p.out_anchor),
        ) else {
            return Retime::None;
        };

        let mut from = first.when.min(last.when);
        let mut to = first.when.max(last.when);
        let mut low = first.value.min(last.value);
        let mut high = first.value.max(last.value);
        if let Some((shown_from, shown_to)) = shown {
            from = from.min(shown_from);
            to = to.max(shown_to);
            for value in [curve_value(&points, from), curve_value(&points, to)] {
                low = low.min(value);
                high = high.max(value);
            }
        }
        for point in points.iter().filter(|p| p.when > from && p.when < to) {
            low = low.min(point.value);
            high = high.max(point.value);
        }
        return Retime::Curve(low, high);
    }
    Retime::None
}

/// Độ dài (khung hình timeline) mà một clipitem thật sự hiện trên timeline khi nó nối chuyển cảnh.
///
/// Phía nối chuyển cảnh, Resolve ghi `<start>`/`<end>` = -1 còn `<out>` chỉ tính tới điểm cắt, nên
/// đoạn dùng bị hụt đúng bằng phần nằm trong chuyển cảnh. Mép thật là mép ngoài của
/// `<transitionitem>` kề bên; `<in>` thì Resolve đã ghi theo đúng mép ngoài đó (đã đối chiếu với
/// file `.drp` của cùng timeline). Trả về `None` nếu clip không nối chuyển cảnh hoặc thiếu dữ liệu.
fn transition_span(items: &[Node<'_, '_>], index: usize) -> Option<f64> {
    let clip = items[index];
    let start = read_f64_child(clip, "start")?;
    let end = read_f64_child(clip, "end")?;
    if start >= 0.0 && end >= 0.0 {
        return None;
    }
    let edge = |neighbour: Option<&Node<'_, '_>>, tag: &str| {
        neighbour
            .filter(|node| node.has_tag_name("transitionitem"))
            .and_then(|node| read_f64_child(*node, tag))
    };
    let start = if start < 0.0 {
        edge(index.checked_sub(1).and_then(|i| items.get(i)), "start")?
    } else {
        start
    };
    let end = if end < 0.0 {
        edge(items.get(index + 1), "end")?
    } else {
        end
    };
    (end > start).then_some(end - start)
}

/// Tên các file cần ghi chú sau khi đọc xong.
#[derive(Default)]
struct Noted {
    rate_mismatch: Vec<String>,
    time_remap: Vec<String>,
    /// Clip phát ngược mà đoạn cắt tính ra cần người dùng kiểm tra lại.
    check_reverse: Vec<String>,
}

/// Trích xuất một `ClipInterval` từ một thẻ `<clipitem>`, áp dụng padding.
///
/// ## Về việc chọn FPS để quy đổi `<in>`/`<out>` sang giây — RẤT QUAN TRỌNG
///
/// `<in>` và `<out>` của một `<clipitem>` được DaVinci Resolve ghi theo CÙNG
/// đơn vị khung hình với `<start>`/`<end>` của chính clipitem đó — tức là
/// theo FPS của **clipitem** (thường trùng FPS dự án/timeline) — KHÔNG PHẢI
/// theo FPS gốc của file vật lý trong `<file><rate>`. Đây là kết luận được
/// kiểm chứng bằng cách đối chiếu `(out - in)` với `(end - start)` trên toàn
/// bộ clip của một file Timeline XML thật: hai hiệu số này khớp CHÍNH XÁC
/// (không chỉ gần đúng) ở TẤT CẢ clip, kể cả các clip có file nguồn quay ở
/// FPS khác hẳn FPS dự án (ví dụ file 29.97fps/50fps được dùng trong dự án
/// 25fps). Nếu dùng nhầm FPS gốc của file để chia `<in>`/`<out>`, kết quả sẽ
/// lệch hàng giây so với điểm cắt thật — càng lệch nhiều khi chênh lệch FPS
/// giữa file và dự án càng lớn.
///
/// Vì vậy: LUÔN dùng `<rate>` của chính `<clipitem>` (tham số `clip_fps`),
/// KHÔNG dùng `<file><rate>`. FPS gốc của file (`info.native_fps`) chỉ được
/// dùng để phát hiện & thông báo cho người dùng biết khi có chênh lệch,
/// không tham gia vào phép tính.
///
/// ## NGOẠI LỆ: Time Remap, phát ngược và chuyển cảnh
///
/// Quy tắc trên chỉ đúng khi clip KHÔNG bị đổi tốc độ. Nếu clip có filter
/// Time Remap, `<in>`/`<out>` không còn là vị trí thật trên file nguồn nữa —
/// xem `find_timeremap`. Clip nối chuyển cảnh thì hiện lâu hơn `out - in`
/// (`span_frames`, xem `transition_span`).
///
/// Trả về `Ok(None)` khi clip cần được bỏ qua một cách "im lặng" (không phải
/// lỗi — ví dụ generator/slug/adjustment layer, hoặc tên nằm trong danh sách
/// loại trừ). Trả về `Err` khi cấu trúc clip bất thường / thiếu dữ liệu cần
/// thiết (sẽ được ghi nhận thành cảnh báo, không làm dừng toàn bộ tiến trình).
fn extract_clip(
    clip_node: Node<'_, '_>,
    span_frames: Option<f64>,
    file_info_map: &HashMap<String, FileInfo>,
    pad_in: f64,
    pad_out: f64,
    sequence_fps: f64,
    noted: &mut Noted,
) -> Result<Option<ClipInterval>, String> {
    let clip_label = read_text_child(clip_node, "name").unwrap_or_else(|| "(không tên)".to_string());

    let file_node = match clip_node.children().find(|c| c.has_tag_name("file")) {
        Some(n) => n,
        None => return Ok(None), // Không có thẻ <file> => không phải clip media, bỏ qua.
    };

    let Some(info) = resolve_file_info(file_node, file_info_map, sequence_fps) else {
        return Err(format!(
            "Không xác định được thông tin file nguồn cho clip '{}'.",
            clip_label
        ));
    };

    let effective_name = info.name.trim().to_string();

    // Lớp lọc chính: chỉ giữ lại clip tham chiếu tới media thật (có pathurl)
    // và tên không nằm trong danh sách loại trừ (Adjustment Clip, Slug...).
    if effective_name.is_empty() || info.pathurl.is_none() || is_blacklisted_name(&effective_name) {
        return Ok(None);
    }

    // FPS dùng để quy đổi in/out = FPS của CHÍNH clipitem (xem giải thích ở
    // trên), KHÔNG phải FPS gốc của file. Fallback về sequence_fps nếu
    // clipitem thiếu thẻ <rate> (hiếm khi xảy ra).
    let clip_rate_node = clip_node.children().find(|c| c.has_tag_name("rate"));
    let clip_fps = compute_fps_from_rate_node(clip_rate_node, sequence_fps);

    if clip_fps <= 0.0 {
        return Err(format!("FPS clipitem không hợp lệ (<= 0) cho '{}'.", effective_name));
    }

    // Chỉ để THÔNG BÁO cho người dùng biết — không ảnh hưởng phép tính.
    if info.native_fps > 0.0 && (info.native_fps - clip_fps).abs() > 0.01 {
        noted.rate_mismatch.push(effective_name.clone());
    }

    let in_frames = read_f64_child(clip_node, "in");
    let out_frames = read_f64_child(clip_node, "out");

    let (Some(in_frames), Some(out_frames)) = (in_frames, out_frames) else {
        return Err(format!(
            "Thiếu hoặc sai định dạng thẻ <in>/<out> cho clip '{}'.",
            effective_name
        ));
    };

    if in_frames < 0.0 || out_frames < 0.0 || out_frames < in_frames {
        return Err(format!(
            "Giá trị <in>/<out> không hợp lệ cho clip '{}'.",
            effective_name
        ));
    }

    // Nối chuyển cảnh thì clip hiện trên timeline lâu hơn `out - in` (xem `transition_span`).
    let cut_frames = out_frames - in_frames;
    let shown_frames = span_frames
        .map(|span| span * clip_fps / sequence_fps)
        .filter(|&shown| shown > cut_frames);
    let axis_end = in_frames + shown_frames.unwrap_or(cut_frames);

    // seconds = frames / fps (fps của clipitem, xem giải thích ở trên).
    // NGOẠI LỆ: clip có Time Remap -> lấy khoảng nguồn từ đường cong tốc độ (xem `find_timeremap`);
    // clip phát ngược không có đường cong -> tính từ cuối file trở lại.
    let (raw_start, raw_end) = match find_timeremap(clip_node, shown_frames.map(|_| (in_frames, axis_end))) {
        Retime::Curve(low, high) => {
            noted.time_remap.push(effective_name.clone());
            let start = low / clip_fps;
            let mut end = high / clip_fps;
            // "Freeze frame" (giữ đứng 1 khung hình, speed=0%): 2 điểm neo
            // trùng giá trị -> khoảng rộng bằng 0. Nới thêm đúng 1 khung
            // hình GỐC (ưu tiên FPS thật của file, vì đây là ranh giới khung
            // hình thật trên file) để LosslessCut có một đoạn cắt hợp lệ
            // (khác rỗng) chứa đúng khung hình đó, thay vì bị loại bỏ.
            if end <= start {
                let frame_quantum = if info.native_fps > 0.0 {
                    1.0 / info.native_fps
                } else {
                    1.0 / clip_fps
                };
                end = start + frame_quantum;
            }
            (start, end)
        }
        Retime::Reversed { speed } => {
            noted.time_remap.push(effective_name.clone());
            match info.duration_seconds {
                // Khung thứ n trên trục phát ngược là khung thứ (tổng - 1 - n) của file.
                Some(total) => {
                    if (speed - 1.0).abs() > 0.02 {
                        noted.check_reverse.push(effective_name.clone());
                    }
                    let start = total - (axis_end * speed + 1.0) / clip_fps;
                    let end = total - in_frames * speed / clip_fps;
                    (start.max(0.0), end)
                }
                None => {
                    noted.check_reverse.push(effective_name.clone());
                    (in_frames / clip_fps, axis_end / clip_fps)
                }
            }
        }
        Retime::None => (in_frames / clip_fps, axis_end / clip_fps),
    };

    // Áp dụng padding (Extension In/Out), giới hạn start tối thiểu là 0.0.
    let start = (raw_start - pad_in).max(0.0);
    let end = raw_end + pad_out;

    if end <= start {
        return Err(format!(
            "Khoảng thời gian không hợp lệ sau khi áp dụng padding cho clip '{}'.",
            effective_name
        ));
    }

    Ok(Some(ClipInterval {
        file_name: effective_name,
        start,
        end,
        source_path: info.pathurl,
        file_duration_seconds: info.duration_seconds,
    }))
}

/// Phân tích file Timeline XML, trả về danh sách clip (đã áp dụng padding)
/// cùng các cảnh báo phát sinh trong quá trình quét.
///
/// Chỉ quét các track bên trong `<sequence><media><video>` — KHÔNG động tới
/// `<audio>` (tránh việc tạo cutSegments trùng lặp từ clip audio được link,
/// hoặc từ nhạc nền không phải footage nguồn).
pub fn parse_timeline(xml_path: &Path, pad_in: f64, pad_out: f64) -> Result<ParseOutcome, String> {
    let raw_text = std::fs::read_to_string(xml_path)
        .map_err(|e| format!("Không thể đọc file XML: {}", e))?;
    parse_timeline_str(&raw_text, pad_in, pad_out)
}

/// Lõi xử lý thực sự, tách riêng khỏi việc đọc file để có thể viết unit test
/// trực tiếp trên chuỗi XML mẫu (xem module `tests` phía dưới) mà không cần
/// tạo file tạm trên đĩa.
pub fn parse_timeline_str(raw_text: &str, pad_in: f64, pad_out: f64) -> Result<ParseOutcome, String> {
    // Loại bỏ BOM (nếu có) và khai báo DOCTYPE trước khi phân tích.
    let raw_text = raw_text.trim_start_matches('\u{FEFF}');
    let cleaned_text = strip_doctype(raw_text);

    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(&cleaned_text, opts)
        .map_err(|e| format!("Lỗi phân tích cú pháp XML (file có thể bị lỗi): {}", e))?;

    let root_tag = doc.root_element().tag_name().name();
    if root_tag == "fcpxml" {
        return Err(
            "File này là định dạng FCPXML hiện đại của Final Cut Pro X (thẻ gốc \
             <fcpxml>), KHÔNG PHẢI chuẩn FCP7 XML/XMEML mà DaVinci Resolve xuất ra \
             (thẻ gốc <xmeml>). Vui lòng ở DaVinci Resolve chọn xuất Timeline theo \
             'Final Cut Pro 7 XML (.xml)', không phải 'Final Cut Pro X XML'."
                .to_string(),
        );
    }

    let sequence = doc
        .descendants()
        .find(|n| n.has_tag_name("sequence"))
        .ok_or_else(|| {
            format!(
                "Không tìm thấy thẻ <sequence> trong file XML (thẻ gốc đọc được: \
                 <{}>). File có thể không phải Timeline XML chuẩn FCP7/XMEML.",
                root_tag
            )
        })?;

    // FPS của dự án/timeline, đọc từ <sequence><rate>. Dùng làm giá trị mặc
    // định/dự phòng khi một clipitem hoặc file nào đó thiếu thẻ <rate>.
    let sequence_rate_node = sequence.children().find(|c| c.has_tag_name("rate"));
    let sequence_fps = compute_fps_from_rate_node(sequence_rate_node, 25.0);

    let file_info_map = build_file_info_map(&doc, sequence_fps);

    let media = sequence
        .children()
        .find(|c| c.has_tag_name("media"))
        .ok_or_else(|| "Không tìm thấy thẻ <media> trong <sequence>.".to_string())?;
    let video = media
        .children()
        .find(|c| c.has_tag_name("video"))
        .ok_or_else(|| "Không tìm thấy thẻ <video> trong <media>.".to_string())?;

    // Quét TOÀN BỘ track video, không bỏ sót layer nào (kể cả layer đang
    // <enabled>FALSE</enabled> / bị tắt trong timeline).
    let tracks: Vec<_> = video.children().filter(|c| c.has_tag_name("track")).collect();
    if tracks.is_empty() {
        return Err("Không tìm thấy track video nào trong <video>.".to_string());
    }

    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    let mut noted = Noted::default();

    for (track_idx, track) in tracks.iter().enumerate() {
        let items: Vec<_> = track
            .children()
            .filter(|c| c.has_tag_name("clipitem") || c.has_tag_name("transitionitem"))
            .collect();
        for (index, &clip_node) in items.iter().enumerate() {
            if !clip_node.has_tag_name("clipitem") {
                continue;
            }
            match extract_clip(
                clip_node,
                transition_span(&items, index),
                &file_info_map,
                pad_in,
                pad_out,
                sequence_fps,
                &mut noted,
            ) {
                Ok(Some(clip)) => clips.push(clip),
                Ok(None) => {}
                Err(e) => warnings.push(format!("[Track {}] {}", track_idx + 1, e)),
            }
        }
    }

    for names in [
        &mut noted.rate_mismatch,
        &mut noted.time_remap,
        &mut noted.check_reverse,
    ] {
        names.sort();
        names.dedup();
    }
    if !noted.check_reverse.is_empty() {
        warnings.push(format!(
            "Clip phát ngược, hãy kiểm tra lại đoạn cắt: {}",
            noted.check_reverse.join(", ")
        ));
    }

    Ok(ParseOutcome {
        clips,
        warnings,
        track_count: tracks.len(),
        referenced_files: collect_referenced_files(&doc),
        rate_mismatch_files: noted.rate_mismatch,
        time_remap_files: noted.time_remap,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// XML tối giản nhưng đủ cấu trúc thật: có DOCTYPE (kiểm tra không lỗi
    /// DTD), 1 clip thật (C0001.MP4, fps clipitem = fps file = 25, không
    /// lệch), 1 Adjustment Clip (phải bị loại), và C0002.MP4 xuất hiện 2 lần
    /// với lần thứ 2 dùng `<file id="..."/>` RỖNG (kiểm tra tra cứu qua id).
    const BASIC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xmeml>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media>
            <video>
                <track>
                    <clipitem id="C0001.MP4 0">
                        <name>C0001.MP4</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>54</in>
                        <out>83</out>
                        <file id="C0001.MP4 f">
                            <name>C0001.MP4</name>
                            <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                            <pathurl>file://localhost/C0001.MP4</pathurl>
                        </file>
                    </clipitem>
                    <clipitem id="Adjustment Clip 0">
                        <name>Adjustment Clip</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>0</in>
                        <out>100</out>
                        <file id="Adjustment Clip f">
                            <name>Slug</name>
                            <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        </file>
                    </clipitem>
                    <clipitem id="C0002.MP4 0">
                        <name>C0002.MP4</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>10</in>
                        <out>20</out>
                        <file id="C0002.MP4 f">
                            <name>C0002.MP4</name>
                            <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                            <pathurl>file://localhost/C0002.MP4</pathurl>
                        </file>
                    </clipitem>
                </track>
                <track>
                    <clipitem id="C0002.MP4 1">
                        <name>C0002.MP4</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>18</in>
                        <out>30</out>
                        <file id="C0002.MP4 f"/>
                    </clipitem>
                </track>
            </video>
        </media>
    </sequence>
</xmeml>"#;

    #[test]
    fn parses_xml_with_doctype_without_error() {
        // Day la phep thu quan trong nhat: dam bao khong con loi
        // "XML with DTD detected" tung gap truoc day.
        let result = parse_timeline_str(BASIC_XML, 0.0, 0.0);
        assert!(result.is_ok(), "phải phân tích được XML có DOCTYPE: {:?}", result.err());
    }

    #[test]
    fn computes_correct_seconds_from_frames_and_fps() {
        let outcome = parse_timeline_str(BASIC_XML, 0.0, 0.0).unwrap();
        let c1 = outcome.clips.iter().find(|c| c.file_name == "C0001.MP4").unwrap();
        // 54/25 = 2.16, 83/25 = 3.32 - khop CHINH XAC voi C7646-proj.llc mau.
        assert!((c1.start - 2.16).abs() < 1e-9);
        assert!((c1.end - 3.32).abs() < 1e-9);
    }

    #[test]
    fn skips_adjustment_clip_and_slug() {
        let outcome = parse_timeline_str(BASIC_XML, 0.0, 0.0).unwrap();
        assert!(
            !outcome.clips.iter().any(|c| c.file_name == "Adjustment Clip" || c.file_name == "Slug"),
            "Adjustment Clip / Slug phải bị loại khỏi kết quả"
        );
    }

    #[test]
    fn resolves_repeated_file_reference_by_id() {
        // C0002.MP4 xuat hien 2 lan, lan 2 chi co <file id="C0002.MP4 f"/>
        // (rong) - phai tra cuu dung ten/fps qua bang id da xay o lan dau.
        let outcome = parse_timeline_str(BASIC_XML, 0.0, 0.0).unwrap();
        let count = outcome.clips.iter().filter(|c| c.file_name == "C0002.MP4").count();
        assert_eq!(count, 2, "phải nhận diện đúng cả 2 lần xuất hiện của C0002.MP4");
    }

    #[test]
    fn applies_padding_correctly() {
        let outcome = parse_timeline_str(BASIC_XML, 0.5, 0.3).unwrap();
        let c1 = outcome.clips.iter().find(|c| c.file_name == "C0001.MP4").unwrap();
        assert!((c1.start - (2.16 - 0.5)).abs() < 1e-9);
        assert!((c1.end - (3.32 + 0.3)).abs() < 1e-9);
    }

    #[test]
    fn clamps_padded_start_to_zero_minimum() {
        // in=54 -> raw_start=2.16s; pad_in=10.0 se am -> phai bi cham ve 0.0.
        let outcome = parse_timeline_str(BASIC_XML, 10.0, 0.0).unwrap();
        let c1 = outcome.clips.iter().find(|c| c.file_name == "C0001.MP4").unwrap();
        assert_eq!(c1.start, 0.0);
    }

    /// XML mô phỏng ĐÚNG kịch bản người dùng cảnh báo: dự án 25fps nhưng
    /// clip nguồn quay 50fps. `<in>`/`<out>` PHẢI được quy đổi theo FPS của
    /// clipitem (25), KHÔNG PHẢI FPS của file (50) — nếu dùng nhầm sẽ lệch
    /// đúng 2 lần (vì 50/25 = 2).
    const FPS_MISMATCH_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xmeml>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media>
            <video>
                <track>
                    <clipitem id="Hi50fps.mov 0">
                        <name>Hi50fps.mov</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>54</in>
                        <out>83</out>
                        <file id="Hi50fps.mov f">
                            <name>Hi50fps.mov</name>
                            <rate><timebase>50</timebase><ntsc>FALSE</ntsc></rate>
                            <pathurl>file://localhost/Hi50fps.mov</pathurl>
                        </file>
                    </clipitem>
                </track>
            </video>
        </media>
    </sequence>
</xmeml>"#;

    #[test]
    fn uses_clipitem_fps_not_source_file_fps_for_conversion() {
        let outcome = parse_timeline_str(FPS_MISMATCH_XML, 0.0, 0.0).unwrap();
        assert_eq!(outcome.clips.len(), 1);
        let clip = &outcome.clips[0];
        // DUNG (fps clipitem = 25): 54/25=2.16, 83/25=3.32
        assert!((clip.start - 2.16).abs() < 1e-9, "start phải dùng fps clipitem, không phải fps file");
        assert!((clip.end - 3.32).abs() < 1e-9, "end phải dùng fps clipitem, không phải fps file");
        // SAI (fps file = 50) se cho 54/50=1.08, 83/50=1.66 - xac nhan KHONG phai gia tri nay.
        assert!((clip.start - 1.08).abs() > 1e-6, "không được dùng nhầm fps của file nguồn");
    }

    #[test]
    fn reports_rate_mismatch_for_informational_warning() {
        let outcome = parse_timeline_str(FPS_MISMATCH_XML, 0.0, 0.0).unwrap();
        assert_eq!(outcome.rate_mismatch_files, vec!["Hi50fps.mov".to_string()]);
    }

    /// XML với file NTSC thật (timebase=30, ntsc=TRUE => 29.97fps) để kiểm
    /// tra công thức bù NTSC không bị áp dụng nhầm khi ntsc=FALSE.
    const NTSC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media>
            <video>
                <track>
                    <clipitem id="ntsc.mov 0">
                        <name>ntsc.mov</name>
                        <rate><timebase>30</timebase><ntsc>TRUE</ntsc></rate>
                        <in>300</in>
                        <out>600</out>
                        <file id="ntsc.mov f">
                            <name>ntsc.mov</name>
                            <rate><timebase>30</timebase><ntsc>TRUE</ntsc></rate>
                            <pathurl>file://localhost/ntsc.mov</pathurl>
                        </file>
                    </clipitem>
                </track>
            </video>
        </media>
    </sequence>
</xmeml>"#;

    #[test]
    fn applies_ntsc_drop_frame_correction() {
        let outcome = parse_timeline_str(NTSC_XML, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        let expected_fps = 30.0 * 1000.0 / 1001.0;
        assert!((clip.start - 300.0 / expected_fps).abs() < 1e-9);
        assert!((clip.end - 600.0 / expected_fps).abs() < 1e-9);
    }

    /// XML với `<file><duration>` khác timebase với timeline, dùng để kiểm
    /// tra `file_duration_seconds` được tính đúng theo FPS GỐC của FILE
    /// (khác với `<in>`/`<out>` vốn tính theo FPS của clipitem).
    const FILE_DURATION_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media>
            <video>
                <track>
                    <clipitem id="dur.mp4 0">
                        <name>dur.mp4</name>
                        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                        <in>50</in>
                        <out>100</out>
                        <file id="dur.mp4 f">
                            <name>dur.mp4</name>
                            <duration>3000</duration>
                            <rate><timebase>30</timebase><ntsc>TRUE</ntsc></rate>
                            <pathurl>file://localhost/dur.mp4</pathurl>
                        </file>
                    </clipitem>
                </track>
            </video>
        </media>
    </sequence>
</xmeml>"#;

    #[test]
    fn computes_file_duration_using_native_file_fps_not_clipitem_fps() {
        let outcome = parse_timeline_str(FILE_DURATION_XML, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        // duration=3000 frame @ fps GOC cua file (30*1000/1001 = 29.97...),
        // KHONG PHAI theo fps clipitem (25).
        let expected_native_fps = 30.0 * 1000.0 / 1001.0;
        let expected_duration = 3000.0 / expected_native_fps;
        let actual = clip.file_duration_seconds.expect("phải tính được file_duration_seconds");
        assert!(
            (actual - expected_duration).abs() < 1e-6,
            "file_duration_seconds phải dùng fps gốc của file (~{:.3}s), nhưng ra {:.3}s",
            expected_duration,
            actual
        );
        // Xac nhan KHONG phai tinh nham theo fps clipitem (se ra 3000/25=120s).
        assert!((actual - 120.0).abs() > 1.0, "không được dùng nhầm fps của clipitem để tính duration");
    }

    #[test]
    fn file_duration_is_none_when_duration_tag_missing() {
        // BASIC_XML khong co the <duration> trong <file> -> phai la None,
        // khong panic va khong suy doan gia tri sai.
        let outcome = parse_timeline_str(BASIC_XML, 0.0, 0.0).unwrap();
        let c1 = outcome.clips.iter().find(|c| c.file_name == "C0001.MP4").unwrap();
        assert!(c1.file_duration_seconds.is_none());
    }

    #[test]
    fn rejects_modern_fcpx_xml_with_helpful_message() {
        let fcpxml = r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE fcpxml><fcpxml version="1.9"></fcpxml>"#;
        let result = parse_timeline_str(fcpxml, 0.0, 0.0);
        assert!(result.is_err());
        let msg = result.unwrap_err();
        assert!(msg.contains("Final Cut Pro X"), "thông báo lỗi phải nêu rõ đây là FCPXML hiện đại: {msg}");
    }

    #[test]
    fn rejects_completely_unrelated_xml_gracefully() {
        let random_xml = r#"<?xml version="1.0"?><root><item>hello</item></root>"#;
        let result = parse_timeline_str(random_xml, 0.0, 0.0);
        assert!(result.is_err(), "XML không liên quan phải báo lỗi rõ ràng, không panic");
    }

    #[test]
    fn returns_error_for_malformed_xml_instead_of_panicking() {
        let broken = "<xmeml><sequence><media><video><track><clipitem>";
        let result = parse_timeline_str(broken, 0.0, 0.0);
        assert!(result.is_err());
    }

    #[test]
    fn strips_doctype_with_internal_subset_correctly() {
        // DOCTYPE co internal subset (dau ngoac vuong [ ]) chua dau '>' o
        // giua - phai tim dung "]>" lam diem ket thuc, khong cat nham.
        let xml_with_subset = r#"<?xml version="1.0"?>
<!DOCTYPE xmeml [ <!ENTITY foo "bar"> ]>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media><video><track></track></video></media>
    </sequence>
</xmeml>"#;
        let cleaned = strip_doctype(xml_with_subset);
        assert!(!cleaned.contains("<!DOCTYPE"), "DOCTYPE phải được loại bỏ hoàn toàn");
        assert!(cleaned.contains("<xmeml version=\"5\">"), "phần còn lại của tài liệu phải nguyên vẹn");
    }

    // ---------------------------------------------------------------
    // Time Remap (đổi tốc độ / slow motion / freeze frame) — bug thật
    // người dùng báo cáo: file .llc xuất ra có start/end VƯỢT QUÁ tổng
    // thời lượng file gốc, LosslessCut không tải được đoạn cắt.
    // ---------------------------------------------------------------

    /// Dựng sẵn một `<clipitem>` có filter Time Remap, cho phép tuỳ biến
    /// từng phần để viết nhiều test case gọn gàng (constant/variable speed,
    /// filter bị tắt, thiếu keyframe neo...).
    fn timeremap_xml(
        clip_fps_timebase: u32,
        in_frames: i64,
        out_frames: i64,
        filter_enabled: &str,
        graphdict_keyframes: &str,
        file_duration_frames: Option<u32>,
        file_timebase: u32,
    ) -> String {
        let file_duration_tag = file_duration_frames
            .map(|d| format!("<duration>{d}</duration>"))
            .unwrap_or_default();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xmeml version="5">
    <sequence>
        <rate><timebase>{clip_fps_timebase}</timebase><ntsc>FALSE</ntsc></rate>
        <media>
            <video>
                <track>
                    <clipitem id="Clip.MP4 0">
                        <name>Clip.MP4</name>
                        <rate><timebase>{clip_fps_timebase}</timebase><ntsc>FALSE</ntsc></rate>
                        <in>{in_frames}</in>
                        <out>{out_frames}</out>
                        <file id="Clip.MP4 2">
                            <name>Clip.MP4</name>
                            {file_duration_tag}
                            <rate><timebase>{file_timebase}</timebase><ntsc>FALSE</ntsc></rate>
                            <pathurl>file://localhost/Clip.MP4</pathurl>
                        </file>
                        <filter>
                            <enabled>{filter_enabled}</enabled>
                            <start>-1</start>
                            <end>-1</end>
                            <effect>
                                <name>Time Remap</name>
                                <effectid>timeremap</effectid>
                                <parameter>
                                    <name>graphdict</name>
                                    <parameterid>graphdict</parameterid>
                                    {graphdict_keyframes}
                                </parameter>
                            </effect>
                        </filter>
                    </clipitem>
                </track>
            </video>
        </media>
    </sequence>
</xmeml>"#
        )
    }

    fn keyframe(when: i64, value: &str, flag: Option<&str>) -> String {
        let flag_tag = flag.map(|f| format!("<{f}>TRUE</{f}>")).unwrap_or_default();
        format!("<keyframe><when>{when}</when><value>{value}</value>{flag_tag}</keyframe>")
    }

    #[test]
    fn uses_timeremap_anchor_instead_of_raw_in_out_for_constant_speed() {
        // So lieu THAT tu C5693.MP4 (du an that cua nguoi dung, 50fps, chay
        // cham con 50% toc do): in=838/out=961, neo that trong graphdict la
        // value=419 (in) / value=480.5 (out). File goc chi dai 576 khung
        // hinh (11.52s @ 50fps) - neu dung nham in/out goc (838/961 -> 16.76s
        // /19.22s) se VUOT QUA ca do dai file, giai thich dung hien tuong
        // LosslessCut khong tai duoc doan cat.
        let kfs = format!(
            "{}{}{}",
            keyframe(0, "0", Some("speedkfstart")),
            keyframe(838, "419", Some("speedkfin")),
            keyframe(961, "480.5", Some("speedkfout")),
        );
        let xml = timeremap_xml(50, 838, 961, "TRUE", &kfs, Some(576), 50);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        assert_eq!(outcome.clips.len(), 1);
        let clip = &outcome.clips[0];
        assert!((clip.start - 8.38).abs() < 1e-9, "start phải lấy từ graphdict, ra {}", clip.start);
        assert!((clip.end - 9.61).abs() < 1e-9, "end phải lấy từ graphdict, ra {}", clip.end);
        // Xac nhan KHONG con la gia tri sai (bug cu): 838/50=16.76, 961/50=19.22.
        assert!((clip.start - 16.76).abs() > 1e-6, "không được dùng nhầm <in>/<out> gốc khi có Time Remap");
        assert!((clip.end - 19.22).abs() > 1e-6, "không được dùng nhầm <in>/<out> gốc khi có Time Remap");
        // Va gia tri dung phai nam TRONG do dai file goc (11.52s).
        assert!(clip.end < 11.52, "kết quả đúng phải nằm trong độ dài file gốc");
    }

    #[test]
    fn uses_timeremap_anchor_for_variable_speed_ramp_ignoring_middle_curve_shape() {
        // Toc do tang/giam dan (variable speed): co them cac keyframe
        // KHONG duoc danh dau speedkfin/speedkfout o giua (mo ta hinh dang
        // duong cong) - phai bi BO QUA hoan toan, chi 2 diem neo la quan
        // trong. Mo phong theo C5583.MP4 trong du an that.
        let kfs = format!(
            "{}{}{}{}{}",
            keyframe(0, "0", Some("speedkfstart")),
            keyframe(351, "351", Some("speedkfin")),
            keyframe(427, "427.103", None), // điểm giữa, KHÔNG phải neo
            keyframe(501, "1018.28", Some("speedkfout")),
            keyframe(1343, "2376", Some("speedkfend")),
        );
        let xml = timeremap_xml(50, 351, 501, "TRUE", &kfs, Some(2400), 50);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        assert!((clip.start - 351.0 / 50.0).abs() < 1e-9);
        assert!((clip.end - 1018.28 / 50.0).abs() < 1e-9);
    }

    #[test]
    fn falls_back_to_raw_in_out_when_timeremap_filter_disabled() {
        // Filter Time Remap co mat nhung dang TAT (<enabled>FALSE</enabled>)
        // -> hieu ung khong ap dung -> phai dung <in>/<out> goc nhu binh
        // thuong (khong duoc coi la co Time Remap).
        let kfs = format!(
            "{}{}",
            keyframe(100, "50", Some("speedkfin")),
            keyframe(200, "100", Some("speedkfout")),
        );
        let xml = timeremap_xml(50, 100, 200, "FALSE", &kfs, Some(500), 50);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        assert!((clip.start - 100.0 / 50.0).abs() < 1e-9, "filter tắt -> phải dùng <in> gốc");
        assert!((clip.end - 200.0 / 50.0).abs() < 1e-9, "filter tắt -> phải dùng <out> gốc");
        assert!(outcome.time_remap_files.is_empty(), "filter tắt thì không được tính là đã sửa Time Remap");
    }

    #[test]
    fn falls_back_to_raw_in_out_when_speed_anchor_keyframes_missing() {
        // Co filter Time Remap, BAT, nhung graphdict khong co keyframe nao
        // duoc danh dau speedkfin/speedkfout (du lieu bat thuong) -> phai
        // quay ve dung <in>/<out> goc mot cach AN TOAN, khong panic/loi.
        let kfs = keyframe(0, "0", Some("speedkfstart"));
        let xml = timeremap_xml(50, 100, 200, "TRUE", &kfs, Some(500), 50);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        assert!((clip.start - 100.0 / 50.0).abs() < 1e-9);
        assert!((clip.end - 200.0 / 50.0).abs() < 1e-9);
    }

    #[test]
    fn extends_zero_width_freeze_frame_to_one_native_frame() {
        // Freeze frame (speed=0%, giu dung 1 khung hinh): value tai ca 2
        // diem neo TRUNG NHAU (263) -> khoang rong bang 0 -> phai duoc noi
        // rong dung 1 khung hinh GOC cua file (uu tien native_fps=30, khac
        // voi clip_fps=50) de LosslessCut co doan cat hop le (khac rong).
        let kfs = format!(
            "{}{}",
            keyframe(180000, "263", Some("speedkfin")),
            keyframe(180140, "263", Some("speedkfout")),
        );
        let xml = timeremap_xml(50, 180000, 180140, "TRUE", &kfs, Some(267), 30);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        let clip = &outcome.clips[0];
        assert!((clip.start - 263.0 / 50.0).abs() < 1e-9);
        let expected_end = 263.0 / 50.0 + 1.0 / 30.0; // 1 khung hinh @ native_fps=30
        assert!(
            (clip.end - expected_end).abs() < 1e-9,
            "end phải là start + đúng 1 khung hình gốc (native_fps), ra {}",
            clip.end
        );
        assert!(clip.end > clip.start, "đoạn cắt phải có độ dài khác 0");
    }

    #[test]
    fn records_time_remap_file_names_in_parse_outcome() {
        let kfs = format!(
            "{}{}",
            keyframe(838, "419", Some("speedkfin")),
            keyframe(961, "480.5", Some("speedkfout")),
        );
        let xml = timeremap_xml(50, 838, 961, "TRUE", &kfs, Some(576), 50);
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        assert_eq!(outcome.time_remap_files, vec!["Clip.MP4".to_string()]);
    }

    // ---------------------------------------------------------------
    // Chuyển cảnh và phát ngược (số liệu lấy từ timeline thật, đã đối
    // chiếu với file .drp của cùng timeline).
    // ---------------------------------------------------------------

    /// Một track video 25fps; `items` là các `<clipitem>`/`<transitionitem>` theo thứ tự.
    fn track_xml(items: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xmeml version="5">
    <sequence>
        <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
        <media><video><track>{items}</track></video></media>
    </sequence>
</xmeml>"#
        )
    }

    fn clip_item(name: &str, start: i64, end: i64, inn: i64, out: i64, extra: &str) -> String {
        format!(
            r#"<clipitem id="{name}">
                <name>{name}</name><rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                <start>{start}</start><end>{end}</end><in>{inn}</in><out>{out}</out>
                <file id="{name} f">
                    <name>{name}</name><duration>3000</duration>
                    <rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
                    <pathurl>file://localhost/{name}</pathurl>
                </file>
                {extra}
            </clipitem>"#
        )
    }

    fn transition(start: i64, end: i64, alignment: &str) -> String {
        format!(
            "<transitionitem><start>{start}</start><end>{end}</end>\
             <alignment>{alignment}</alignment></transitionitem>"
        )
    }

    fn range_of(outcome: &ParseOutcome, name: &str) -> (f64, f64) {
        let clip = outcome.clips.iter().find(|c| c.file_name == name).unwrap();
        (clip.start, clip.end)
    }

    fn close(actual: (f64, f64), expected: (f64, f64)) -> bool {
        (actual.0 - expected.0).abs() < 0.001 && (actual.1 - expected.1).abs() < 0.001
    }

    #[test]
    fn keeps_the_part_of_a_clip_that_plays_inside_a_transition() {
        let xml = track_xml(&[
            clip_item("A.mp4", 0, -1, 0, 57, ""),
            transition(44, 69, "center"),
            clip_item("B.mp4", -1, -1, 347, 566, ""),
            transition(252, 299, "center"),
            clip_item("C.mp4", -1, 380, 35, 139, ""),
        ]
        .concat());
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        // Mép thật của A là cuối chuyển cảnh (69), không phải điểm cắt (57).
        assert!(close(range_of(&outcome, "A.mp4"), (0.0, 69.0 / 25.0)));
        assert!(close(range_of(&outcome, "B.mp4"), (347.0 / 25.0, (347.0 + 255.0) / 25.0)));
        assert!(close(range_of(&outcome, "C.mp4"), (35.0 / 25.0, (35.0 + 128.0) / 25.0)));
    }

    #[test]
    fn a_fade_to_black_is_already_included_in_out() {
        let xml = track_xml(&[
            clip_item("A.mp4", 4684, -1, 150, 243, ""),
            transition(4752, 4777, "end-black"),
        ]
        .concat());
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        assert!(close(range_of(&outcome, "A.mp4"), (150.0 / 25.0, 243.0 / 25.0)));
    }

    #[test]
    fn a_retimed_clip_next_to_transitions_follows_its_speed_curve_further() {
        let curve: String = [
            keyframe(0, "0", Some("speedkfstart")),
            keyframe(359, "1406.4", Some("speedkfin")),
            keyframe(395, "1549.8", None),
            keyframe(578, "2546.16", Some("speedkfout")),
            keyframe(803, "2772", Some("speedkfend")),
        ]
        .concat();
        let filter = format!(
            "<filter><enabled>TRUE</enabled><effect><name>Time Remap</name>\
             <effectid>timeremap</effectid><parameter><parameterid>graphdict</parameterid>\
             {curve}</parameter></effect></filter>"
        );
        let xml = track_xml(&[
            transition(44, 69, "center"),
            clip_item("B.mp4", -1, -1, 347, 566, &filter),
            transition(252, 299, "center"),
        ]
        .concat());
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        // Đường cong tại 347 và 347 + 255 = 602, không phải tại hai điểm neo 359 và 578.
        let start = 347.0 * 1406.4 / 359.0 / 25.0;
        let end = (2546.16 + 24.0 * (2772.0 - 2546.16) / 225.0) / 25.0;
        assert!(close(range_of(&outcome, "B.mp4"), (start, end)));
    }

    fn reverse_filter(speed: &str) -> String {
        format!(
            "<filter><enabled>TRUE</enabled><effect><name>Time Remap</name>\
             <effectid>timeremap</effectid>\
             <parameter><parameterid>speed</parameterid><value>{speed}</value></parameter>\
             <parameter><parameterid>reverse</parameterid><value>TRUE</value></parameter>\
             </effect></filter>"
        )
    }

    #[test]
    fn a_reversed_clip_is_measured_from_the_end_of_its_file() {
        // C6981: file 26,88 s (50fps), in=202 out=246 trên timeline 25fps.
        let xml = track_xml(&clip_item("R.mp4", 1151, 1195, 202, 246, &reverse_filter("100.01")))
            .replace("<duration>3000</duration>", "<duration>672</duration>");
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        let (start, end) = range_of(&outcome, "R.mp4");
        assert!((start - 17.0).abs() < 0.01, "start {start}");
        assert!((end - 18.8).abs() < 0.01, "end {end}");
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn a_reversed_clip_without_a_file_duration_asks_to_be_checked() {
        let xml = track_xml(&clip_item("R.mp4", 0, 44, 202, 246, &reverse_filter("100")))
            .replace("<duration>3000</duration>", "");
        let outcome = parse_timeline_str(&xml, 0.0, 0.0).unwrap();
        assert!(close(range_of(&outcome, "R.mp4"), (202.0 / 25.0, 246.0 / 25.0)));
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn does_not_apply_padding_twice_on_top_of_timeremap_anchor() {
        // Padding (Extension In/Out) van phai ap dung BINH THUONG len ket
        // qua Time Remap da tinh dung, khong bi bo qua hay ap dung sai.
        let kfs = format!(
            "{}{}",
            keyframe(838, "419", Some("speedkfin")),
            keyframe(961, "480.5", Some("speedkfout")),
        );
        let xml = timeremap_xml(50, 838, 961, "TRUE", &kfs, Some(576), 50);
        let outcome = parse_timeline_str(&xml, 0.5, 0.3).unwrap();
        let clip = &outcome.clips[0];
        assert!((clip.start - (8.38 - 0.5)).abs() < 1e-9);
        assert!((clip.end - (9.61 + 0.3)).abs() < 1e-9);
    }
}
