use super::*;
use crate::library::{Library, scan};
use std::fs;

fn sample(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, []).unwrap();
    path
}

fn names(lib: &Library, view: usize) -> Vec<&str> {
    lib.matches(view, "")
        .into_iter()
        .map(|i| lib.apps[i].name.as_str())
        .collect()
}

#[test]
fn manual_order_persists_and_original_sort_options_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let paths = ["A.exe", "B.exe", "C.exe", "D.exe"].map(|name| sample(dir.path(), name));
    store
        .commit(|lib| {
            lib.add(paths.to_vec(), "");
            lib.reorder(0, "", 0, 2)
        })
        .unwrap();
    drop(store);
    let mut lib = Store::open(dir.path()).unwrap().library;
    assert_eq!(names(&lib, 0), ["C", "B", "D", "A"]);
    lib.cycle_sort();
    assert_eq!(names(&lib, 0), ["D", "C", "B", "A"]);
    lib.cycle_sort();
    assert_eq!(names(&lib, 0), ["A", "B", "C", "D"]);
    lib.cycle_sort();
    assert_eq!(names(&lib, 0), ["C", "B", "D", "A"]);
    lib.apps.remove(1);
    lib.add(vec![sample(dir.path(), "E.exe")], "");
    assert_eq!(names(&lib, 0), ["C", "D", "A", "E"]);
}

#[test]
fn filtered_moves_preserve_hidden_slots_and_recent_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::default();
    lib.set_group(None, "工具").unwrap();
    for name in ["A", "B", "C", "D", "E"] {
        let group = if name == "B" || name == "D" {
            ""
        } else {
            "工具"
        };
        lib.add(vec![sample(dir.path(), &format!("{name}.exe"))], group);
    }
    lib.apps[0].favorite = true;
    lib.apps[2].favorite = true;
    lib.record_launch(4);
    lib.record_launch(1);
    lib.cycle_sort();
    lib.reorder(4, "", 2, 0).unwrap();
    assert_eq!(names(&lib, 0), ["E", "B", "A", "D", "C"]);
    lib.reorder(1, "", 0, 1).unwrap();
    assert_eq!(names(&lib, 0), ["E", "B", "C", "D", "A"]);
    lib.reorder(0, "工具", 0, 2).unwrap();
    assert_eq!(names(&lib, 0), ["C", "B", "A", "D", "E"]);
    assert!(lib.reorder(2, "", 1, 0).is_err());
    assert_eq!(names(&lib, 2), ["B", "E"]);
    assert!(lib.reorder(4, "", 3, 0).is_err());
}

#[test]
fn existing_entries_without_positions_remain_readable() {
    let lib:Library = serde_json::from_str(r#"{"apps":[{"name":"A","path":"A.exe","group":"","favorite":false,"last_used":0}],"alphabetical":true}"#).unwrap();
    assert!(lib.alphabetical && !lib.manual_sort);
    assert_eq!(lib.apps[0].position, None);
}

#[test]
fn add_filters_missing_duplicates_and_invalid_files() {
    let dir = tempfile::tempdir().unwrap();
    let exe = sample(dir.path(), "应用.EXE");
    let mut lib = Library::default();
    assert_eq!(
        lib.add(
            vec![
                exe.clone(),
                exe.with_extension("exe"),
                sample(dir.path(), "说明.txt"),
                dir.path().join("missing.lnk")
            ],
            "开发"
        ),
        1
    );
    assert_eq!(lib.matches(0, " 应用 "), vec![0]);
    assert_eq!(lib.matches(0, ".exe"), vec![0]);
    assert_eq!(lib.matches(0, "开发"), vec![0]);
    assert!(lib.matches(1, "").is_empty());
    assert!(lib.matches(3, "").is_empty());
}

#[test]
fn groups_and_recent_order_survive_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::default();
    lib.set_group(None, "常用").unwrap();
    assert!(lib.set_group(None, "  常用 ").is_err());
    assert!(lib.set_group(None, "全部应用").is_err());
    lib.add(
        vec![sample(dir.path(), "A.cmd"), sample(dir.path(), "B.bat")],
        "常用",
    );
    lib.apps[0].favorite = true;
    lib.record_launch(1);
    lib.record_launch(0);
    lib.set_group(Some(0), "办公").unwrap();
    assert_eq!(lib.matches(2, ""), vec![0, 1]);
    assert_eq!(lib.matches(4, "办公"), vec![1, 0]);
    lib.remove_group(0);
    assert_eq!(lib.matches(3, ""), vec![1, 0]);
    assert_eq!(lib.matches(1, ""), vec![0]);
}

#[test]
fn portable_store_moves_and_failed_edits_do_not_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    let mut store = Store::open(&old).unwrap();
    assert!(Store::open(&old).is_err());
    let app = sample(&old, "示例.exe");
    let other = sample(dir.path(), "外部.lnk");
    store
        .commit(|lib| {
            lib.add(vec![app, other.clone()], "");
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .commit(|lib| {
                lib.apps.clear();
                anyhow::bail!("cancel")
            })
            .is_err()
    );
    assert_eq!(store.library.apps.len(), 2);
    drop(store);
    fs::rename(&old, &new).unwrap();
    let store = Store::open(&new).unwrap();
    assert_eq!(store.library.apps[0].path, new.join("示例.exe"));
    assert_eq!(store.library.apps[1].path, other);
}

#[test]
fn corrupt_data_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let file = store.dir.join("library.json");
    drop(store);
    fs::write(&file, "invalid").unwrap();
    assert!(Store::open(dir.path()).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "invalid");
}

#[test]
fn recursive_scan_deduplicates_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("子目录");
    fs::create_dir(&nested).unwrap();
    let duplicate = sample(dir.path(), "dup.exe");
    let app = sample(&nested, "sample.lnk");
    sample(&nested, "readme.md");
    let files = vec![dir.path().to_owned(), nested];
    let result = scan(
        files.clone(),
        HashSet::from([path_key(&duplicate)]),
        &AtomicBool::new(false),
    );
    assert_eq!(result.paths, vec![app]);
    assert!(
        scan(files, HashSet::new(), &AtomicBool::new(true))
            .paths
            .is_empty()
    );
}

#[test]
fn relink_checks_target_and_keeps_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::default();
    let a = sample(dir.path(), "A.exe");
    let b = sample(dir.path(), "B.exe");
    lib.add(vec![a.clone(), b.clone()], "");
    lib.record_launch(0);
    fs::remove_file(a).unwrap();
    assert!(lib.edit(0, "new", b, "".into()).is_err());
    let c = sample(dir.path(), "C.exe");
    lib.edit(0, "New", c.clone(), "".into()).unwrap();
    assert_eq!(lib.apps[0].last_used, 1);
    assert_eq!(lib.apps[0].path, c);
}

#[test]
#[ignore = "opens a native window and writes render previews under target"]
fn ui_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let c = Controller::new(dir.path()).unwrap();
    let ui = &c.ui;
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let files = [
        "notepad.exe",
        "calc.exe",
        "mspaint.exe",
        "cmd.exe",
        "charmap.exe",
        "taskmgr.exe",
        "snippingtool.exe",
        "mstsc.exe",
        "regedit.exe",
    ]
    .iter()
    .map(|f| system.join(f))
    .filter(|p| p.is_file())
    .collect::<Vec<_>>();
    assert!(files.len() >= 3);
    let snapshot = |name: &str| {
        let buf = ui.window().take_snapshot().unwrap();
        image::save_buffer(
            format!("target/{name}.png"),
            buf.as_bytes(),
            buf.width(),
            buf.height(),
            image::ColorType::Rgba8,
        )
        .unwrap();
    };
    ui.show().unwrap();
    let click = |x, y| {
        use slint::platform::{PointerEventButton, WindowEvent};
        let button = PointerEventButton::Left;
        let position = slint::LogicalPosition::new(x, y);
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    ui.window().set_size(slint::LogicalSize::new(1080., 700.));
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::Resized {
            size: slint::LogicalSize::new(1080., 700.),
        });
    snapshot("empty");
    click(173., 350.);
    assert_eq!(ui.get_dialog(), 2);
    ui.set_draft_name("系统工具".into());
    ui.invoke_confirm();
    assert_eq!(ui.get_view(), 4);
    c.review(library::Scan {
        paths: files.clone(),
        ..Default::default()
    });
    click(260., 190.);
    assert_eq!(ui.get_selected_count(), 1);
    snapshot("scan");
    ui.set_scan_query("calc.exe".into());
    ui.invoke_filter_candidates();
    assert_eq!(ui.get_candidates().row_count(), 1);
    ui.invoke_select_all();
    assert_eq!(ui.get_selected_count(), 2);
    ui.set_scan_query("".into());
    ui.invoke_filter_candidates();
    ui.invoke_select_all();
    ui.invoke_confirm();
    assert_eq!(ui.get_apps().row_count(), files.len());
    for file in files {
        if let Some(icon) = platform::icon(&file) {
            c.icons
                .borrow_mut()
                .insert(file, (true, Image::from_rgba8(icon)));
        }
    }
    ui.invoke_star(0);
    ui.invoke_navigate(0);
    ui.set_toast("".into());
    snapshot("cards");
    ui.invoke_edit(0);
    snapshot("edit");
    ui.invoke_dismiss();
    ui.invoke_toggle_list(true);
    snapshot("list");
    ui.invoke_show_dialog(6);
    snapshot("settings");
    ui.invoke_dismiss();
    ui.invoke_edit(0);
    ui.set_dialog(4);
    ui.invoke_confirm();
    assert_eq!(ui.get_counts().row_data(1), Some(0));
    verify_launch(&c, dir.path());
    verify_reorder(&c, dir.path(), snapshot);
    ui.hide().unwrap();
}

fn verify_reorder(c: &Controller, base: &Path, snapshot: impl Fn(&str)) {
    use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
    let ui = &c.ui;
    let launches = Rc::new(Cell::new(0));
    let counter = launches.clone();
    ui.on_launch(move |_| counter.set(counter.get() + 1));
    ui.invoke_navigate(0);
    ui.invoke_toggle_list(false);
    ui.set_toast("".into());
    let ids = || ui.get_apps().iter().map(|app| app.id).collect::<Vec<_>>();
    let button = PointerEventButton::Left;
    let pos = slint::LogicalPosition::new;
    let press = |position| {
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button })
    };
    let motion = |position| {
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position })
    };
    let release = |position| {
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button })
    };
    let hold = |position| {
        press(position);
        assert!(ui.get_holding_card());
        update_timers_and_animations();
        thread::sleep(Duration::from_millis(420));
        update_timers_and_animations();
        assert!(ui.get_reordering());
    };
    let first = pos(282., 211.);
    let third = pos(835., 211.);
    let initial = ids();
    snapshot("before-drag");
    press(first);
    release(first);
    assert_eq!(launches.get(), 1);
    hold(first);
    release(first);
    assert_eq!(launches.get(), 1);
    hold(first);
    motion(third);
    snapshot("drag");
    release(third);
    let mut expected = initial.clone();
    expected[..3].rotate_left(1);
    assert_eq!(ids(), expected);
    assert!(ui.get_manual_sort());
    hold(third);
    motion(first);
    ui.invoke_cancel_reorder();
    release(third);
    assert_eq!(ids(), expected);
    hold(first);
    motion(pos(110., 230.));
    release(pos(110., 230.));
    assert_eq!(ids(), expected);
    ui.invoke_toggle_list(true);
    snapshot("before-list-drag");
    hold(pos(280., 366.));
    motion(pos(280., 198.));
    release(pos(280., 198.));
    assert_eq!(ids(), initial);
    assert_eq!(launches.get(), 1);
    assert!(!ui.get_holding_card());

    c.receive(
        (0..14)
            .map(|i| sample(base, &format!("scroll-{i}.exe")))
            .collect(),
    )
    .unwrap();
    let before_scroll = ids();
    hold(pos(280., 198.));
    let bottom = pos(280., 675.);
    motion(bottom);
    for _ in 0..22 {
        update_timers_and_animations();
        thread::sleep(Duration::from_millis(20));
    }
    release(bottom);
    let after_scroll = ids();
    let dropped = after_scroll
        .iter()
        .position(|id| *id == before_scroll[0])
        .unwrap();
    assert!(
        dropped > 6,
        "automatic scrolling should reach past the first screen, got {dropped}"
    );
    assert_eq!(launches.get(), 1);
}

// Exercise a real ShellExecuteW launch without starting any user applications.
fn verify_launch(c: &Controller, base: &Path) {
    let dir = base.join("中文 工具");
    fs::create_dir(&dir).unwrap();
    let src = dir.join("fixture.rs");
    let exe = dir.join("demo tool.exe");
    fs::write(
        &src,
        r#"#![windows_subsystem = "windows"]
        fn main() {
            let cwd = std::env::current_dir().unwrap();
            if cwd.join("fixture.rs").exists() {
                std::fs::write(cwd.join("launched"), b"ok").unwrap();
            }
        }"#,
    )
    .unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(src)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    c.receive(vec![exe]).unwrap();
    c.ui.set_query("demo tool".into());
    c.ui.invoke_filter();
    assert_eq!(c.ui.get_apps().row_count(), 1);
    let id = c.ui.get_apps().row_data(0).unwrap().id;
    c.ui.invoke_launch(id);
    for _ in 0..100 {
        if dir.join("launched").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(dir.join("launched").exists());
    assert_eq!(c.ui.get_counts().row_data(2), Some(1));
}
