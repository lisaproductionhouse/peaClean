//! Dựng dự án `.drp` tối giản cho kiểm thử, đúng cách Resolve mã hóa đường dẫn, thời lượng và
//! đường cong tốc độ.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;

/// Thư mục tạm riêng cho một test, tự xóa khi test kết thúc.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("peaclean_drp_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tạo thư mục tạm");
        Self(dir)
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    pub fn file(&self, relative: &str, content: &str) -> PathBuf {
        write_file(&self.0, relative, content)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_file(dir: &Path, relative: &str, content: &str) -> PathBuf {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().expect("có thư mục cha")).expect("tạo thư mục");
    fs::write(&path, content).expect("ghi file");
    path
}

pub fn zip(scratch: &Scratch, name: &str, entries: &[(&str, &str)]) -> PathBuf {
    let path = scratch.path(name);
    write_zip(&path, entries);
    path
}

fn write_zip(path: &Path, entries: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(File::create(path).expect("tạo file zip"));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in entries {
        zip.start_file(*name, options).expect("thêm mục");
        zip.write_all(content.as_bytes()).expect("ghi mục");
    }
    zip.finish().expect("đóng zip");
}

// ---------------------------------------------------------------------------
// Mã hóa
// ---------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn le_hex(value: f64) -> String {
    hex(&value.to_le_bytes())
}

enum Qt<'a> {
    Int(i32),
    Bytes(&'a [u8]),
}

fn qt_map(entries: &[(&str, Qt)]) -> Vec<u8> {
    let mut data = 1u32.to_be_bytes().to_vec();
    data.extend((entries.len() as u32).to_be_bytes());
    for (key, value) in entries {
        let key: Vec<u8> = key.encode_utf16().flat_map(u16::to_be_bytes).collect();
        data.extend((key.len() as u32).to_be_bytes());
        data.extend(key);
        match value {
            Qt::Int(number) => {
                data.extend(2u32.to_be_bytes());
                data.push(0);
                data.extend(number.to_be_bytes());
            }
            Qt::Bytes(bytes) => {
                data.extend(12u32.to_be_bytes());
                data.push(0);
                data.extend((bytes.len() as u32).to_be_bytes());
                data.extend(*bytes);
            }
        }
    }
    data
}

/// Trường protobuf kiểu khối byte (chỉ dùng độ dài dưới 128).
fn pb_bytes(number: u8, bytes: &[u8]) -> Vec<u8> {
    let mut data = vec![number << 3 | 2];
    let mut length = bytes.len();
    while length >= 0x80 {
        data.push(length as u8 | 0x80);
        length >>= 7;
    }
    data.push(length as u8);
    data.extend(bytes);
    data
}

/// Blob đường dẫn của media pool: `00000002`, độ dài, cờ không nén, protobuf.
fn clip_blob(path: &Path) -> String {
    let folder = path.parent().expect("có thư mục cha").to_string_lossy();
    let name = path.file_name().expect("có tên file").to_string_lossy();
    let mut body = vec![0x80];
    body.extend(pb_bytes(1, folder.as_bytes()));
    body.extend(pb_bytes(2, name.as_bytes()));
    let mut data = 2u32.to_be_bytes().to_vec();
    data.extend((body.len() as u32).to_be_bytes());
    data.extend(body);
    hex(&data)
}

/// Đường cong tốc độ thẳng từng đoạn qua các điểm `(x, y)` (giây).
pub fn speed_curve(points: &[(f64, f64)]) -> String {
    let mut keyframes = vec![0x80];
    for (x, y) in points {
        let mut key = vec![1 << 3 | 1];
        key.extend(x.to_le_bytes());
        key.push(2 << 3 | 1);
        key.extend(y.to_le_bytes());
        keyframes.extend(pb_bytes(1, &key));
    }
    hex(&qt_map(&[("KeyframesBA", Qt::Bytes(&keyframes))]))
}

/// Dạng gọn của clip không đổi tốc độ.
fn identity(total_secs: f64) -> String {
    let mut data = vec![2];
    data.extend((total_secs - 0.04).to_be_bytes());
    hex(&data)
}

// ---------------------------------------------------------------------------
// Dự án
// ---------------------------------------------------------------------------

fn video_item(id: &str, path: &Path, fps: f64, secs: f64) -> String {
    let mut rate = fps.to_le_bytes().to_vec();
    rate.extend([0; 8]);
    let time = qt_map(&[
        ("NumFrames", Qt::Int((secs * fps) as i32)),
        ("FrameRate", Qt::Bytes(&rate)),
    ]);
    format!(
        "<Element><Sm2MpVideoClip DbId=\"{id}\"><Name>{id}</Name><Video><BtVideoInfo>\
         <Clip>{}</Clip><Time>{}</Time></BtVideoInfo></Video></Sm2MpVideoClip></Element>",
        clip_blob(path),
        hex(&time)
    )
}

fn timeline_item(id: &str, name: &str, sequence: &str, created: u32) -> String {
    format!(
        "<Element><Sm2MpTimelineClip DbId=\"{id}\"><Name>{name}</Name><Sequence><Sm2Timeline>\
         <Sequence><Sm2Sequence DbId=\"{sequence}\"><FrameRate>{}</FrameRate></Sm2Sequence>\
         </Sequence><CreateTimeInSecs>{created}</CreateTimeInSecs></Sm2Timeline></Sequence>\
         </Sm2MpTimelineClip></Element>",
        le_hex(25.0)
    )
}

fn folder(items: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><Sm2MpFolder><ListMgt::LmVersionTable/>\
         <MediaVec>{items}</MediaVec></Sm2MpFolder>"
    )
}

/// Một item trên timeline; `extra` là các thẻ còn lại.
fn item(tag: &str, start: u32, duration: u32, extra: &str) -> String {
    format!(
        "<Element><{tag}><Start>{start}</Start><Duration>{duration}</Duration>{extra}</{tag}>\
         </Element>"
    )
}

fn media(media_ref: &str, path: &Path, fps: f64, source_in: &str, time_map: &str) -> String {
    format!(
        "<Name>{media_ref}</Name><MediaRef>{media_ref}</MediaRef>\
         <MediaFilePath>{}</MediaFilePath><MediaFrameRate>{}0000000000000000</MediaFrameRate>\
         <In>{source_in}</In><MediaTimemapBA>{time_map}</MediaTimemapBA>",
        path.display(),
        le_hex(fps)
    )
}

fn container(sequence: &str, video: &str, audio: &str) -> String {
    let track = |items: &str| {
        format!(
            "<Element><Sm2TiTrack><Sequence>{sequence}</Sequence><Items>{items}</Items>\
             </Sm2TiTrack></Element>"
        )
    };
    format!(
        "<?xml version=\"1.0\"?><Sm2SequenceContainer><VideoTrackVec>{}</VideoTrackVec>\
         <AudioTrackVec>{}</AudioTrackVec></Sm2SequenceContainer>",
        track(video),
        track(audio)
    )
}

/// Ghi `project.drp` cùng các file media vào `dir`.
///
/// - Timeline "Assembly" (tạo trước): `A.mp4` (250..350) và `B.mp4` (500,5..550,5) nối bằng
///   transition 20 khung, `A.mp4` phát ngược (250..300), một generator, một adjustment clip, và
///   nhạc đã relink.
/// - Timeline "Final" (tạo sau): `C.mp4` (0..25) và "Assembly" lồng bên trong.
/// - Timeline "Empty" (tạo sau cùng): không có gì.
pub fn project(dir: &Path) -> PathBuf {
    let a = write_file(dir, "footage/A.mp4", "video a");
    let b = write_file(dir, "footage/B.mp4", "video b");
    let c = write_file(dir, "footage/C.mp4", "video c");
    let music = write_file(dir, "music/song.mp3", "music");
    let old_music = dir.join("old/song.mp3");

    let audio = format!(
        "<Element><Sm2MpAudioClip DbId=\"song\"><Name>song.mp3</Name><EmbeddedAudioVec><Element>\
         <Sm2MpEmbeddedAudio><Clip>{}</Clip></Sm2MpEmbeddedAudio></Element></EmbeddedAudioVec>\
         </Sm2MpAudioClip></Element>",
        clip_blob(&music)
    );
    // Thứ tự trong media pool khác thứ tự tạo.
    let root = folder(&format!(
        "{}{}{}<Element><Sm2MpGenerator DbId=\"solid\"><Name>Solid</Name></Sm2MpGenerator></Element>",
        timeline_item("final", "Final", "seq-final", 300),
        timeline_item("assembly", "Assembly", "seq-assembly", 100),
        timeline_item("empty", "Empty", "seq-empty", 400),
    ));
    let clips = folder(&format!(
        "{}{}{}{audio}",
        video_item("a", &a, 25.0, 100.0),
        video_item("b", &b, 50.0, 100.0),
        video_item("c", &c, 25.0, 100.0),
    ));

    // Phần lẻ 0,5 khung của `In` ghi sau dấu `|`.
    let half = format!("500|{}", le_hex(0.5));
    let reverse = speed_curve(&[(0.0, 100.0), (100.0, 0.0)]);
    let cut = [
        item(
            "Sm2TiVideoClip",
            90000,
            100,
            &media("a", &a, 25.0, "250", &identity(100.0)),
        ),
        item("Sm2TiTransition", 90090, 20, "<Name>Cross Dissolve</Name>"),
        item(
            "Sm2TiVideoClip",
            90100,
            50,
            &media("b", &b, 50.0, &half, &identity(100.0)),
        ),
        item(
            "Sm2TiVideoClip",
            90150,
            50,
            &media("a", &a, 25.0, "250", &reverse),
        ),
        item(
            "Sm2TiVideoClip",
            90200,
            10,
            "<Name>Solid</Name><MediaRef>solid</MediaRef>",
        ),
        item("Sm2TiVideoClip", 90210, 10, "<Name>Adjustment Clip</Name>"),
    ]
    .concat();
    let song = item(
        "Sm2TiAudioClip",
        90000,
        200,
        &media("song", &old_music, 25.0, "", ""),
    );
    let finale = [
        item("Sm2TiVideoClip", 90000, 25, &media("c", &c, 25.0, "", "")),
        item(
            "Sm2TiVideoClip",
            90025,
            200,
            "<Name>Assembly</Name><MediaRef>assembly</MediaRef>",
        ),
    ]
    .concat();

    let path = dir.join("project.drp");
    write_zip(
        &path,
        &[
            ("project.xml", "<SM_Project/>"),
            ("MediaPool/Master/MpFolder.xml", &root),
            ("MediaPool/Master/000_Clips/MpFolder.xml", &clips),
            (
                "SeqContainer/1.xml",
                &container("seq-assembly", &cut, &song),
            ),
            ("SeqContainer/2.xml", &container("seq-final", &finale, "")),
            ("SeqContainer/3.xml", &container("seq-empty", "", "")),
        ],
    );
    path
}
