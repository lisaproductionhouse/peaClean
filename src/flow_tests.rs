//! Kiểm thử cả luồng không cần GPUI: `Controller` + `effects::perform` + `RealBackend` trên file
//! thật trong thư mục tạm. Việc nặng chạy đồng bộ, đúng thứ tự `AppRoot` sẽ nhận kết quả.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::backend::{Backend, RealBackend};
use crate::controller::{self, Controller};
use crate::effects::{self, Effect};
use crate::engine::drp::fixture;
use crate::events::UiEvent;
use crate::state::{
    AppState, CleanupView, ConvertRun, ExtendEdge, FolderMode, MoveRun, Page, ScanRun,
    TimelineStatus,
};

struct App {
    state: AppState,
    controller: Controller,
    backend: Arc<dyn Backend>,
}

impl App {
    fn new() -> Self {
        let backend: Arc<dyn Backend> = Arc::new(RealBackend::new());
        let mut app = Self {
            state: AppState::new(false),
            controller: Controller::new(backend.clone()),
            backend,
        };
        app.send(UiEvent::DisableAllFilters);
        app.send(UiEvent::SetExtend(ExtendEdge::In, 0.0));
        app.send(UiEvent::SetExtend(ExtendEdge::Out, 0.0));
        app.send(UiEvent::SetSaveNextToSource(true));
        app
    }

    /// Gửi một sự kiện rồi chạy hết mọi việc nền mà nó sinh ra.
    fn send(&mut self, event: UiEvent) {
        let effects = self.controller.handle(&mut self.state, event);
        self.run(effects);
    }

    /// Một nhịp theo dõi file timeline, như vòng lặp trong `app.rs`.
    fn watch(&mut self) {
        let watched = controller::watch_list(&self.state);
        let changed = effects::changed_files(watched, self.backend.as_ref());
        if !changed.is_empty() {
            self.send(UiEvent::FilesChangedOnDisk(changed));
        }
    }

    fn run(&mut self, effects: Vec<Effect>) {
        let mut queue: VecDeque<Effect> = effects.into();
        while let Some(effect) = queue.pop_front() {
            if let Some(event) = effects::perform(effect, self.backend.as_ref()) {
                queue.extend(self.controller.handle(&mut self.state, event));
            }
        }
    }
}

/// Thư mục tạm riêng cho một test, tự xóa khi test kết thúc.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("peaclean_flow_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tạo thư mục tạm");
        Self(dir)
    }

    fn file(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().expect("có thư mục cha")).expect("tạo thư mục con");
        fs::write(&path, content).expect("ghi file thử");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pathurl(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let encoded = text.replace('%', "%25").replace(' ', "%20");
    let slash = if encoded.starts_with('/') { "" } else { "/" };
    format!("file://localhost{slash}{encoded}")
}

/// Timeline FCP7 XML tối giản, 25 fps; mỗi phần tử là (file media, khung vào, khung ra).
fn timeline_xml(clips: &[(&Path, u32, u32)]) -> String {
    let rate = "<rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>";
    let items: String = clips
        .iter()
        .enumerate()
        .map(|(index, (media, frame_in, frame_out))| {
            let name = media.file_name().expect("có tên file").to_string_lossy();
            format!(
                "<clipitem id=\"c{index}\"><name>{name}</name>{rate}\
                 <in>{frame_in}</in><out>{frame_out}</out>\
                 <file id=\"f{index}\"><name>{name}</name>{rate}<duration>250</duration>\
                 <pathurl>{}</pathurl></file></clipitem>",
                pathurl(media)
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE xmeml><xmeml version=\"5\">\
         <sequence>{rate}<media><video><track>{items}</track></video></media></sequence></xmeml>"
    )
}

#[test]
fn two_timelines_become_one_llc_next_to_the_source() {
    let scratch = Scratch::new("convert");
    let media = scratch.file("footage/A 001.mp4", "video");
    let first = scratch.file("a.xml", &timeline_xml(&[(&media, 25, 50)]));
    let second = scratch.file("b.xml", &timeline_xml(&[(&media, 100, 150)]));

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Convert));
    app.send(UiEvent::DropPaths(vec![first, second]));
    assert!(app
        .state
        .timelines
        .iter()
        .all(|entry| entry.status == TimelineStatus::Valid { clip_count: 1 }));

    app.send(UiEvent::StartConvert);

    let ConvertRun::Finished(report) = &app.state.run else {
        panic!("chưa chuyển đổi xong");
    };
    assert_eq!((report.total, report.created, report.warnings), (1, 1, 0));

    let llc = fs::read_to_string(scratch.0.join("footage/A 001-proj.llc")).expect("có file .llc");
    assert!(llc.contains("mediaFileName: 'A 001.mp4',"));
    assert_eq!(llc.matches("start:").count(), 2);
    assert!(llc.contains("start: 1.0,") && llc.contains("end: 2.0,"));
    assert!(llc.contains("start: 4.0,") && llc.contains("end: 6.0,"));
}

#[test]
fn same_named_clips_get_their_own_subfolder_in_the_output_folder() {
    let scratch = Scratch::new("same_name");
    let first = scratch.file("footage/Card1/CLIP/C0001.mp4", "video");
    let second = scratch.file("footage/Card2/CLIP/C0001.mp4", "video");
    let xml = scratch.file(
        "a.xml",
        &timeline_xml(&[(&first, 25, 50), (&second, 100, 150)]),
    );
    let out = scratch.0.join("out");
    fs::create_dir(&out).expect("tạo thư mục xuất");

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Convert));
    app.send(UiEvent::SetSaveNextToSource(false));
    app.send(UiEvent::SetOutputDir(Some(out.clone())));
    app.send(UiEvent::DropPaths(vec![xml]));
    app.send(UiEvent::StartConvert);

    let ConvertRun::Finished(report) = &app.state.run else {
        panic!("chưa chuyển đổi xong");
    };
    assert_eq!((report.total, report.created, report.warnings), (2, 2, 0));
    assert_eq!(report.common_dir.as_deref(), Some(out.as_path()));
    let log: Vec<&str> = report.log.iter().map(|line| line.text.as_str()).collect();
    assert!(log.contains(&"Trùng tên C0001-proj.llc: lưu vào thư mục con Card1, Card2"), "{log:?}");
    assert!(log.contains(&"Đã tạo Card2/C0001-proj.llc"), "{log:?}");

    let one = fs::read_to_string(out.join("Card1/C0001-proj.llc")).expect("có file Card1");
    let two = fs::read_to_string(out.join("Card2/C0001-proj.llc")).expect("có file Card2");
    assert!(one.contains("start: 1.0,") && two.contains("start: 4.0,"));
    assert!(!out.join("C0001-proj.llc").exists());
}

#[test]
fn cancel_finishes_the_current_file_and_stops() {
    let scratch = Scratch::new("cancel");
    let first = scratch.file("footage/A.mp4", "video");
    let second = scratch.file("footage/B.mp4", "video");
    let xml = scratch.file(
        "a.xml",
        &timeline_xml(&[(&first, 0, 25), (&second, 0, 25)]),
    );

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Convert));
    app.send(UiEvent::DropPaths(vec![xml]));

    let mut effects = app
        .controller
        .handle(&mut app.state, UiEvent::StartConvert);
    let in_flight = effects.pop().expect("có việc ghi file đầu tiên");
    app.send(UiEvent::CancelConvert);
    let done = effects::perform(in_flight, app.backend.as_ref()).expect("có kết quả");
    app.send(done);

    let ConvertRun::Finished(report) = &app.state.run else {
        panic!("chưa kết thúc sau khi hủy");
    };
    assert!(report.cancelled);
    assert_eq!(report.created, 1);
    assert!(scratch.0.join("footage/A-proj.llc").exists());
    assert!(!scratch.0.join("footage/B-proj.llc").exists());
}

#[test]
fn unused_files_move_to_holding_with_their_companions() {
    let scratch = Scratch::new("cleanup");
    let used = scratch.file("footage/A.mp4", "video");
    let used_project = scratch.file("footage/A-proj.llc", "{}");
    let unused = scratch.file("footage/day2/B.mp4", "video");
    let sidecar = scratch.file("footage/day2/B.xml", "<meta/>");
    let project = scratch.file("footage/day2/B-proj.llc", "{}");
    let poster = scratch.file("footage/day2/poster.jpg", "ảnh");
    let note = scratch.file("footage/day2/note.txt", "ghi chú");
    // Timeline đang nạp nằm ngay trong thư mục rà soát thì không bị đề xuất.
    let xml = scratch.file("footage/timeline.xml", &timeline_xml(&[(&used, 0, 25)]));
    // Tên file này khớp kiểu "đi kèm" của B.mp4 nhưng là timeline đang nạp nên vẫn ở lại.
    let second = scratch.file("footage/day2/B_cut.xml", &timeline_xml(&[(&used, 25, 50)]));
    let footage = scratch.0.join("footage");

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml.clone(), second.clone()]));
    app.send(UiEvent::AddScanFolders(vec![footage.clone()]));
    app.send(UiEvent::StartScan);

    let ScanRun::Finished(report) = &app.state.scan else {
        panic!("chưa quét xong");
    };
    let names: Vec<&str> = report.unused.iter().map(|clip| clip.name.as_str()).collect();
    assert_eq!(names, ["B.mp4", "note.txt", "poster.jpg"]);
    assert_eq!((report.scanned, report.used, report.media_scanned), (5, 2, 3));
    assert_eq!(report.unused[0].sidecars.len(), 2);
    assert!((report.unused_ratio() - 2.0 / 3.0).abs() < 1e-9);

    app.send(UiEvent::RequestMove);
    app.send(UiEvent::ConfirmMove);

    let MoveRun::Finished(report) = &app.state.move_run else {
        panic!("chưa di chuyển xong");
    };
    assert_eq!((report.moved, report.moved_files, report.failed), (3, 5, 0));
    for name in ["B.mp4", "B.xml", "B-proj.llc", "poster.jpg", "note.txt"] {
        assert!(footage.join("Trash/day2").join(name).exists(), "{name}");
    }
    for gone in [&unused, &sidecar, &project, &poster, &note] {
        assert!(!gone.exists(), "{}", gone.display());
    }
    assert!(used.exists() && used_project.exists() && xml.exists() && second.exists());
}

#[test]
fn every_frame_of_a_used_image_sequence_stays() {
    let scratch = Scratch::new("sequence");
    let range = scratch.0.join("footage/vfx/shot.[0001-0003].exr");
    let first_frame = scratch.file("footage/plate/plate_0001.dpx", "khung");
    for frame in 1..=3 {
        scratch.file(&format!("footage/vfx/shot.{frame:04}.exr"), "khung");
    }
    scratch.file("footage/vfx/shot.0009.exr", "khung");
    scratch.file("footage/plate/plate_0002.dpx", "khung");
    scratch.file("footage/plate/other_0001.dpx", "khung");
    let xml = scratch.file(
        "a.xml",
        &timeline_xml(&[(&range, 0, 3), (&first_frame, 0, 2)]),
    );

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    app.send(UiEvent::AddScanFolders(vec![scratch.0.join("footage")]));
    app.send(UiEvent::StartScan);

    let ScanRun::Finished(report) = &app.state.scan else {
        panic!("chưa quét xong");
    };
    let names: Vec<&str> = report.unused.iter().map(|clip| clip.name.as_str()).collect();
    assert_eq!(names, ["other_0001.dpx", "shot.0009.exr"]);
    assert_eq!((report.scanned, report.used), (7, 5));
}

#[test]
fn unreadable_timelines_say_why_and_conversion_waits_for_reading() {
    let scratch = Scratch::new("errors");
    let drp = scratch.file("project.drp", "");
    let broken = scratch.file("broken.xml", "<xmeml><sequence>");

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Convert));
    let effects = app
        .controller
        .handle(&mut app.state, UiEvent::DropPaths(vec![drp, broken]));

    // Chưa đọc xong thì không cho chuyển đổi.
    assert!(app
        .controller
        .handle(&mut app.state, UiEvent::StartConvert)
        .is_empty());
    assert_eq!(app.state.status.text, "Đang đọc timeline, vui lòng đợi");

    for effect in effects {
        let event = effects::perform(effect, app.backend.as_ref()).expect("có kết quả");
        app.send(event);
    }
    let reasons: Vec<&str> = app
        .state
        .timelines
        .iter()
        .map(|entry| match &entry.status {
            TimelineStatus::Warning { reason } => reason.as_str(),
            _ => "",
        })
        .collect();
    assert_eq!(
        reasons,
        ["Không phải file dự án Resolve", "File XML bị lỗi cú pháp"]
    );
}

#[test]
fn a_resolve_project_counts_only_the_newest_timeline_by_default() {
    let scratch = Scratch::new("drp");
    let drp = fixture::project(&scratch.0);
    let footage = scratch.0.join("footage");
    scratch.file("footage/unused.mp4", "video");

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![drp]));
    let id = app.state.timelines[0].id;
    let status = |app: &App| app.state.timelines[0].status.clone();
    let included = |app: &App| -> Vec<String> {
        app.state.timelines[0]
            .included()
            .map(|sequence| sequence.name.clone())
            .collect()
    };
    assert_eq!(included(&app), ["Final"]);
    assert_eq!(status(&app), TimelineStatus::Valid { clip_count: 3 });
    assert_eq!(app.state.summary().valid, 1);
    assert!(app
        .state
        .toasts
        .iter()
        .any(|toast| toast.text.contains("có 3 timeline, đang tính “Final”")));
    // "Assembly" nằm trọn trong "Final": không có gì phải cảnh báo.
    assert_eq!(crate::cleanup::only_in_excluded(&app.state), 0);

    app.send(UiEvent::AddScanFolders(vec![footage.clone()]));
    assert_eq!(unused_names(&app), ["unused.mp4"]);

    // Đổi sang chỉ "Assembly": C.mp4 được báo trước là chỉ nằm ở timeline khác, rồi thành thừa.
    app.send(UiEvent::ToggleSequence(id, 0));
    app.send(UiEvent::ToggleSequence(id, 1));
    assert_eq!(included(&app), ["Assembly"]);
    assert_eq!(status(&app), TimelineStatus::Valid { clip_count: 2 });
    assert_eq!(crate::cleanup::only_in_excluded(&app.state), 1);
    assert_eq!(unused_names(&app), ["C.mp4", "unused.mp4"]);

    // Timeline cuối cùng không bỏ được.
    app.send(UiEvent::ToggleSequence(id, 0));
    assert_eq!(included(&app), ["Assembly"]);

    app.send(UiEvent::StartConvert);
    let ConvertRun::Finished(report) = &app.state.run else {
        panic!("chưa chuyển đổi xong");
    };
    assert_eq!((report.total, report.created), (2, 2));
    let log: Vec<&str> = report.log.iter().map(|line| line.text.as_str()).collect();
    assert!(
        log.contains(&"Không tính 2 timeline chưa chọn: Final, Empty"),
        "{log:?}"
    );
    let a = fs::read_to_string(footage.join("A-proj.llc")).expect("có file A");
    for segment in ["start: 10.0,", "end: 14.4,", "start: 88.0,", "end: 90.0,"] {
        assert!(a.contains(segment), "{segment}: {a}");
    }
    assert!(!footage.join("C-proj.llc").exists());
}

/// Thư mục chế độ Tự động đang chọn, kèm số file video timeline dùng trong đó.
fn auto_folders(app: &App) -> Vec<(PathBuf, usize)> {
    app.state
        .auto
        .folders
        .iter()
        .map(|folder| (folder.path.clone(), folder.clips.unwrap_or(0)))
        .collect()
}

/// Tên các clip chưa dùng của lần quét vừa xong, xếp theo tên.
fn unused_names(app: &App) -> Vec<String> {
    let ScanRun::Finished(report) = &app.state.scan else {
        panic!("chưa quét xong: {}", app.state.status.text);
    };
    let mut names: Vec<String> = report.unused.iter().map(|clip| clip.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn auto_mode_scans_the_folders_that_hold_the_footage() {
    let scratch = Scratch::new("auto");
    let first = scratch.file("project/card1/A.mp4", "video");
    let second = scratch.file("project/card2/B.mp4", "video");
    let music = scratch.file("library/music/song.wav", "audio");
    let logo = scratch.file("library/graphics/logo.png", "ảnh");
    scratch.file("project/card1/extra.mp4", "video");
    scratch.file("project/card1/sub/deep.mp4", "video");
    scratch.file("library/music/other.wav", "audio");
    scratch.file("library/graphics/other.png", "ảnh");
    let xml = scratch.file(
        "project/a.xml",
        &timeline_xml(&[
            (&first, 0, 25),
            (&second, 0, 25),
            (&music, 0, 25),
            (&logo, 0, 25),
        ]),
    );
    let card1 = scratch.0.join("project/card1");
    let card2 = scratch.0.join("project/card2");

    let mut app = App::new();
    assert_eq!(app.state.folder_mode, FolderMode::Auto);
    app.send(UiEvent::DropPaths(vec![xml]));
    // Đọc xong timeline là có danh sách ngay; thư mục chỉ có nhạc, ảnh thì không lấy.
    assert_eq!(auto_folders(&app), [(card1.clone(), 1), (card2.clone(), 1)]);
    assert!(app.state.auto.missing.is_empty());

    // Không cần bấm gì: có thư mục là quét, đổi cách quét là quét lại.
    assert_eq!(unused_names(&app), ["extra.mp4"]);

    app.send(UiEvent::SetScanSubfolders(true));
    assert_eq!(unused_names(&app), ["deep.mp4", "extra.mp4"]);

    // Bỏ một thư mục thì không quét nó nữa; khôi phục thì có lại.
    let id = app.state.auto.folders[0].id;
    app.send(UiEvent::ExcludeAutoFolder(id));
    assert_eq!(auto_folders(&app), [(card2.clone(), 1)]);
    app.send(UiEvent::StartScan);
    assert_eq!(unused_names(&app), Vec::<String>::new());
    app.send(UiEvent::RestoreAutoFolders);
    assert_eq!(auto_folders(&app), [(card1.clone(), 1), (card2, 1)]);

    app.send(UiEvent::StartScan);
    app.send(UiEvent::RequestMove);
    app.send(UiEvent::ConfirmMove);
    assert!(card1.join("Trash/extra.mp4").exists());
    assert!(card1.join("Trash/sub/deep.mp4").exists());
    assert!(first.exists());
}

#[test]
fn missing_footage_is_relinked_before_scanning() {
    let scratch = Scratch::new("relink");
    // Timeline ghi đường dẫn cũ; footage đã được chuyển sang `moved/`.
    let old_a = scratch.0.join("old/card1/C0001.mp4");
    let old_b = scratch.0.join("old/card2/C0001.mp4");
    let new_a = scratch.file("moved/card1/C0001.mp4", "video");
    let new_b = scratch.file("moved/card2/C0001.mp4", "video");
    scratch.file("moved/card2/C0002.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&old_a, 0, 25), (&old_b, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Cleanup));
    app.send(UiEvent::DropPaths(vec![xml]));
    assert_eq!(app.state.auto.missing, [old_a, old_b]);
    assert!(!app.state.auto.relinking, "chưa bấm quét thì chưa hỏi");

    app.send(UiEvent::StartScan);
    assert!(app.state.auto.relinking);
    assert!(matches!(app.state.scan, ScanRun::Idle));

    // Thả thư mục vào cửa sổ khi đang hỏi thì đó là nơi để tìm.
    app.send(UiEvent::DropPaths(vec![scratch.0.join("moved")]));
    assert!(!app.state.auto.relinking);
    assert!(app.state.auto.missing.is_empty());
    assert_eq!(app.state.folder_mode, FolderMode::Auto);
    assert!(app.state.folders.is_empty());
    assert_eq!(unused_names(&app), ["C0002.mp4"]);
    assert!(new_a.exists() && new_b.exists());
}

#[test]
fn missing_footage_can_be_skipped_or_the_scan_dropped() {
    let scratch = Scratch::new("skip");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("footage/B.mp4", "video");
    let gone = scratch.0.join("gone/C.mp4");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25), (&gone, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::SelectPage(Page::Cleanup));
    app.send(UiEvent::DropPaths(vec![xml]));
    // Tự quét phần tìm được mà không hỏi; "Quét lại" thì mới hỏi về file thiếu.
    assert!(!app.state.auto.relinking);
    assert_eq!(unused_names(&app), ["B.mp4"]);
    app.send(UiEvent::StartScan);
    assert!(app.state.auto.relinking);
    app.send(UiEvent::CancelRelink);
    assert!(!app.state.auto.relinking && !app.state.auto.scan_after);
    assert_eq!(unused_names(&app), ["B.mp4"]);

    app.send(UiEvent::StartScan);
    app.send(UiEvent::RelinkFolders(vec![scratch.0.join("footage")]));
    assert!(app.state.auto.relinking, "không có C.mp4 thì vẫn hỏi");
    assert_eq!(
        app.state.status.text,
        "Không tìm thấy file cần tìm trong thư mục vừa chọn"
    );
    app.send(UiEvent::SkipMissing);
    assert!(!app.state.auto.relinking);
    assert_eq!(unused_names(&app), ["B.mp4"]);
}

#[test]
fn adding_a_folder_by_hand_switches_to_manual_mode() {
    let scratch = Scratch::new("modes");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("other/B.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    app.send(UiEvent::AddScanFolders(vec![scratch.0.join("other")]));
    assert_eq!(app.state.folder_mode, FolderMode::Manual);
    app.send(UiEvent::StartScan);
    assert_eq!(unused_names(&app), ["B.mp4"]);

    app.send(UiEvent::SetFolderMode(FolderMode::Auto));
    assert_eq!(auto_folders(&app), [(scratch.0.join("footage"), 1)]);
    assert_eq!(unused_names(&app), Vec::<String>::new());
    // Danh sách tự thêm vẫn còn khi quay lại.
    app.send(UiEvent::SetFolderMode(FolderMode::Manual));
    assert_eq!(app.state.folders.len(), 1);

    app.send(UiEvent::SetFolderMode(FolderMode::Auto));
    app.send(UiEvent::ClearTimelines);
    assert!(app.state.auto.folders.is_empty());
}

#[test]
fn nothing_can_move_while_a_rescan_is_still_locating_footage() {
    let scratch = Scratch::new("rescan");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("footage/B.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    app.send(UiEvent::StartScan);
    assert_eq!(unused_names(&app), ["B.mp4"]);

    // Bấm quét lại nhưng chưa chạy việc nền: danh sách cũ chưa được dùng để chuyển file.
    let pending = app.controller.handle(&mut app.state, UiEvent::StartScan);
    assert_eq!(pending.len(), 1);
    app.send(UiEvent::RequestMove);
    assert!(!app.state.review.confirming);
    assert_eq!(app.state.status.text, "Đang tìm file footage…");

    // Footage bị chuyển đi trong lúc đó: hỏi chọn lại, không quét theo danh sách cũ.
    fs::rename(&used, scratch.0.join("footage/A-renamed.mp4")).expect("đổi tên");
    for effect in pending {
        let event = effects::perform(effect, app.backend.as_ref()).expect("có kết quả");
        app.send(event);
    }
    assert!(app.state.auto.relinking);
    assert!(matches!(app.state.scan, ScanRun::Idle));
}

// ---------------------------------------------------------------------------
// Theo thời gian thực
// ---------------------------------------------------------------------------

/// Clip thừa đang không được chọn để di chuyển.
fn unticked(app: &App) -> Vec<String> {
    let ScanRun::Finished(report) = &app.state.scan else {
        panic!("chưa quét xong");
    };
    let pairs = report.unused.iter().zip(&app.state.review.selected);
    pairs
        .filter(|(_, selected)| !**selected)
        .map(|(clip, _)| clip.name.clone())
        .collect()
}

#[test]
fn results_follow_the_disk_and_keep_what_was_unticked() {
    let scratch = Scratch::new("live");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("footage/B.mp4", "video");
    scratch.file("footage/C.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    assert_eq!(unused_names(&app), ["B.mp4", "C.mp4"]);
    let ScanRun::Finished(report) = &app.state.scan else {
        unreachable!()
    };
    let b = report
        .unused
        .iter()
        .position(|c| c.name == "B.mp4")
        .unwrap();
    app.send(UiEvent::ToggleUnused(b, false));
    app.send(UiEvent::SetCleanupView(CleanupView::Review));

    // Chép thêm file rồi quay lại cửa sổ: tự thấy, không đổi tab, B vẫn không được chọn.
    scratch.file("footage/D.mp4", "video");
    app.send(UiEvent::Refresh);
    assert_eq!(unused_names(&app), ["B.mp4", "C.mp4", "D.mp4"]);
    assert_eq!(app.state.cleanup_view, CleanupView::Review);
    assert_eq!(unticked(&app), ["B.mp4"]);

    // Quét lại vì đổi cách quét cũng giữ lựa chọn.
    app.send(UiEvent::SetScanSubfolders(true));
    assert_eq!(unticked(&app), ["B.mp4"]);

    // Đang xác nhận di chuyển thì danh sách không đổi dưới tay người dùng.
    app.send(UiEvent::RequestMove);
    scratch.file("footage/E.mp4", "video");
    app.send(UiEvent::Refresh);
    assert!(app.state.review.confirming);
    assert_eq!(unused_names(&app).len(), 3);
}

#[test]
fn a_rewritten_timeline_is_read_again() {
    let scratch = Scratch::new("reload");
    let a = scratch.file("footage/A.mp4", "video");
    let b = scratch.file("footage/B.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&a, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml.clone()]));
    assert_eq!(unused_names(&app), ["B.mp4"]);

    // Xuất lại timeline có thêm B: thấy cùng một dấu hai lần mới đọc lại.
    fs::write(&xml, timeline_xml(&[(&a, 0, 25), (&b, 0, 25)])).unwrap();
    app.watch();
    assert_eq!(unused_names(&app), ["B.mp4"]);
    app.watch();
    assert_eq!(unused_names(&app), Vec::<String>::new());

    // Bản mới bị hỏng: giữ bản đã đọc trước.
    fs::write(&xml, "<xmeml").unwrap();
    app.watch();
    app.watch();
    assert_eq!(unused_names(&app), Vec::<String>::new());
    assert_eq!(
        app.state.timelines[0].status,
        TimelineStatus::Valid { clip_count: 2 }
    );
    let toasts = &app.state.toasts;
    assert!(toasts
        .iter()
        .any(|toast| toast.text.contains("đang dùng bản đã đọc trước")));
    let watched = controller::watch_list(&app.state);
    assert!(effects::changed_files(watched, app.backend.as_ref()).is_empty());
}

#[test]
fn reloading_a_project_keeps_the_chosen_timelines() {
    let scratch = Scratch::new("drpreload");
    let drp = fixture::project(&scratch.0);
    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![drp.clone()]));
    let id = app.state.timelines[0].id;
    app.send(UiEvent::ToggleSequence(id, 0));
    let chosen = |app: &App| -> Vec<String> {
        let included = app.state.timelines[0].included();
        included.map(|sequence| sequence.name.clone()).collect()
    };
    assert_eq!(chosen(&app), ["Assembly", "Final"]);

    // Ghi lại file, như khi xuất lại dự án.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    let file = fs::File::options().write(true).open(&drp).unwrap();
    file.set_modified(later).unwrap();
    drop(file);
    app.watch();
    app.watch();
    assert_eq!(chosen(&app), ["Assembly", "Final"]);
    assert_eq!(app.state.timelines[0].stamp.unwrap().modified, Some(later));
}

#[test]
fn editing_folders_during_a_scan_restarts_it() {
    let scratch = Scratch::new("restart");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("x/B.mp4", "video");
    scratch.file("y/C.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    // Giữ việc nền lại để lượt quét vẫn đang chạy khi thêm thư mục tiếp theo.
    let add = |app: &mut App, name: &str| {
        let folders = vec![scratch.0.join(name)];
        app.controller
            .handle(&mut app.state, UiEvent::AddScanFolders(folders))
    };
    let first = add(&mut app, "x");
    assert!(app.state.scan.is_running());
    let second = add(&mut app, "y");
    app.run(first);
    app.run(second);
    assert_eq!(unused_names(&app), ["B.mp4", "C.mp4"]);
}

#[test]
fn a_finished_conversion_is_flagged_once_things_change() {
    let scratch = Scratch::new("outdated");
    let a = scratch.file("A.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&a, 0, 25)]));

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml]));
    app.send(UiEvent::StartConvert);
    assert!(matches!(app.state.run, ConvertRun::Finished(_)));
    assert!(!app.state.convert_outdated);

    app.send(UiEvent::SetExtend(ExtendEdge::In, 1.0));
    assert!(app.state.convert_outdated);
    app.send(UiEvent::StartConvert);
    assert!(!app.state.convert_outdated);

    // File media biến mất (rút ổ đĩa): quay lại cửa sổ là thấy.
    fs::remove_file(&a).unwrap();
    app.send(UiEvent::Refresh);
    assert!(!app.state.timelines[0].sequences[0].clips[0].source_found);
    assert!(app.state.convert_outdated);
}

// ---------------------------------------------------------------------------
// Dự án CapCut, Premiere
// ---------------------------------------------------------------------------

/// Thư mục dự án CapCut `capcut/0101` với các file được nêu.
fn capcut_project(scratch: &Scratch, files: &[&str]) -> PathBuf {
    for name in files {
        scratch.file(&format!("capcut/0101/{name}"), "{}");
    }
    scratch.0.join("capcut/0101")
}

fn part_names_found(app: &App) -> Vec<(&'static str, bool)> {
    let parts = app.state.timelines[0].parts.iter();
    parts.map(|part| (part.name, part.found)).collect()
}

#[test]
fn either_capcut_file_brings_in_the_whole_project() {
    let scratch = Scratch::new("capcut");
    let dir = capcut_project(&scratch, &["draft_content.json", "draft_meta_info.json"]);
    let content = dir.join("draft_content.json");
    let meta = dir.join("draft_meta_info.json");
    let both = [("draft_content.json", true), ("draft_meta_info.json", true)];

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![meta.clone()]));
    assert_eq!(app.state.timelines.len(), 1);
    let entry = &app.state.timelines[0];
    assert_eq!(
        (entry.path.clone(), entry.file_name.as_str()),
        (content.clone(), "0101")
    );
    assert_eq!(entry.status, TimelineStatus::Unread);
    assert_eq!(part_names_found(&app), both);

    // File còn lại là cùng một dự án.
    app.send(UiEvent::DropPaths(vec![content.clone()]));
    assert_eq!(app.state.timelines.len(), 1);

    // Thả cả hai một lúc cũng chỉ một dự án.
    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![content, meta]));
    assert_eq!(app.state.timelines.len(), 1);

    // Thả cả thư mục dự án ở trang Dọn dẹp: là dự án, không phải thư mục footage.
    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![dir]));
    assert_eq!(app.state.timelines[0].file_name, "0101");
    assert!(app.state.folders.is_empty());
}

#[test]
fn a_missing_capcut_file_is_shown_and_picked_up_later() {
    let scratch = Scratch::new("capcut_half");
    let dir = capcut_project(&scratch, &["draft_content.json"]);
    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![dir.join("draft_content.json")]));
    assert_eq!(app.state.timelines[0].status, TimelineStatus::Unread);
    assert_eq!(part_names_found(&app)[1], ("draft_meta_info.json", false));

    // Chép file còn thiếu vào: app tự thấy.
    capcut_project(&scratch, &["draft_meta_info.json"]);
    app.watch();
    app.watch();
    assert_eq!(part_names_found(&app)[1], ("draft_meta_info.json", true));

    // Chỉ có meta thì chưa đủ để đọc dự án.
    let scratch = Scratch::new("capcut_meta");
    let dir = capcut_project(&scratch, &["draft_meta_info.json"]);
    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![dir.join("draft_meta_info.json")]));
    assert_eq!(
        app.state.timelines[0].status,
        TimelineStatus::Warning {
            reason: "Thiếu draft_content.json trong thư mục dự án".to_string()
        }
    );
}

#[test]
fn unread_projects_block_moving_until_removed() {
    let scratch = Scratch::new("unread");
    let used = scratch.file("footage/A.mp4", "video");
    scratch.file("footage/B.mp4", "video");
    let xml = scratch.file("a.xml", &timeline_xml(&[(&used, 0, 25)]));
    let premiere = scratch.file("film.prproj", "dự án Premiere");
    let other = scratch.file("settings.json", "{}");

    let mut app = App::new();
    app.send(UiEvent::DropPaths(vec![xml, premiere, other]));
    assert_eq!(app.state.timelines[1].status, TimelineStatus::Unread);
    assert_eq!(
        app.state.timelines[2].status,
        TimelineStatus::Warning {
            reason: "Không phải file dự án CapCut (cần draft_content.json)".to_string()
        }
    );

    // Vẫn quét để xem trước, nhưng không cho di chuyển khi còn dự án chưa đọc được.
    assert_eq!(unused_names(&app), ["B.mp4"]);
    assert_eq!(crate::cleanup::unread_projects(&app.state), 1);
    assert!(crate::cleanup::move_blocker(&app.state).is_some());
    app.send(UiEvent::RequestMove);
    assert!(!app.state.review.confirming);

    let premiere_id = app.state.timelines[1].id;
    app.send(UiEvent::RemoveTimeline(premiere_id));
    assert_eq!(crate::cleanup::move_blocker(&app.state), None);
}
