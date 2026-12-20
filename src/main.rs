#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod library;
mod platform;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use library::{BASE_VIEWS, FIRST_GROUP, Store, path_key, supported, title};
use slint::{
    ComponentHandle, Image, Model, ModelExt, ModelRc, SharedString, Timer, TimerMode, VecModel,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

slint::include_modules!();

type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;
enum Update {
    Icon(PathBuf, bool, Option<Pixels>),
    Scan(Arc<AtomicBool>, library::Scan),
}

struct Controller {
    ui: AppWindow,
    store: RefCell<Store>,
    editing: Cell<usize>,
    icons: RefCell<HashMap<PathBuf, (bool, Image)>>,
    visible_rows: RefCell<HashMap<PathBuf, usize>>,
    scan_results: RefCell<ModelRc<Candidate>>,
    icon_queue: mpsc::Sender<PathBuf>,
    updates: mpsc::Sender<Update>,
    scanning: RefCell<Option<Arc<AtomicBool>>>,
    toast_timer: Timer,
    poll_timer: Timer,
}

fn model<T: 'static + Clone>(items: impl Iterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items.collect::<Vec<_>>()))
}

impl Controller {
    fn new(base: &Path) -> Result<Rc<Self>> {
        let store = Store::open(base)?;
        let ui = AppWindow::new()?;
        ui.set_data_folder(store.dir.to_string_lossy().as_ref().into());
        let (updates, incoming) = mpsc::channel();
        let (icon_queue, paths) = mpsc::channel::<PathBuf>();
        let sender = updates.clone();
        thread::spawn(move || {
            for path in paths {
                let exists = path.is_file();
                let pixels = exists.then(|| platform::icon(&path)).flatten();
                if sender.send(Update::Icon(path, exists, pixels)).is_err() {
                    break;
                }
            }
        });
        let controller = Rc::new(Self {
            ui,
            store: RefCell::new(store),
            editing: Cell::default(),
            icons: RefCell::default(),
            visible_rows: RefCell::default(),
            scan_results: RefCell::default(),
            icon_queue,
            updates,
            scanning: RefCell::default(),
            toast_timer: Timer::default(),
            poll_timer: Timer::default(),
        });
        let weak = Rc::downgrade(&controller);
        controller
            .poll_timer
            .start(TimerMode::Repeated, Duration::from_millis(80), move || {
                if let Some(c) = weak.upgrade() {
                    for update in incoming.try_iter().take(100) {
                        match update {
                            Update::Icon(path, exists, pixels) => {
                                if let Some(icon) = c.icons.borrow_mut().get_mut(&path) {
                                    *icon =
                                        (exists, pixels.map(Image::from_rgba8).unwrap_or_default());
                                    if let Some(&row) = c.visible_rows.borrow().get(&path) {
                                        let items = c.ui.get_apps();
                                        if let Some(mut item) = items.row_data(row) {
                                            item.missing = !exists;
                                            item.icon = icon.1.clone();
                                            items.set_row_data(row, item);
                                        }
                                    }
                                }
                            }
                            Update::Scan(token, result) if !token.load(Ordering::Relaxed) => {
                                c.review(result)
                            }
                            _ => {}
                        }
                    }
                }
            });
        controller.bind();
        controller.refresh();
        Ok(controller)
    }

    fn toast(&self, msg: impl Into<SharedString>) {
        self.ui.set_toast(msg.into());
        let weak = self.ui.as_weak();
        self.toast_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(3200),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_toast("".into());
                }
            },
        );
    }

    fn report(&self, result: Result<()>) {
        if let Err(err) = result {
            self.toast(format!("{err:#}"));
        }
    }

    fn refresh(&self) {
        let store = self.store.borrow();
        let lib = &store.library;
        let names = BASE_VIEWS
            .into_iter()
            .chain(lib.groups.iter().map(String::as_str))
            .collect::<Vec<_>>();
        self.ui
            .set_views(model(names.iter().map(|s| SharedString::from(*s))));
        self.ui
            .set_group_options(model(names[3..].iter().map(|s| SharedString::from(*s))));
        let mut counts = vec![0; names.len()];
        counts[0] = lib.apps.len() as i32;
        for app in &lib.apps {
            counts[1] += i32::from(app.favorite);
            counts[2] += i32::from(app.last_used > 0);
            let group = lib
                .groups
                .iter()
                .position(|g| g == &app.group)
                .map_or(3, |g| g + FIRST_GROUP);
            counts[group] += 1;
        }
        self.ui.set_counts(model(counts.into_iter()));
        self.ui.set_list_mode(lib.list_view);
        self.ui.set_alphabetical(lib.alphabetical);
        self.ui.set_manual_sort(lib.manual_sort);
        self.refresh_apps();
    }

    fn refresh_apps(&self) {
        self.ui.invoke_cancel_reorder();
        let store = self.store.borrow();
        let lib = &store.library;
        let mut icons = self.icons.borrow_mut();
        let ids = lib.matches(self.ui.get_view() as usize, &self.ui.get_query());
        let mut rows = self.visible_rows.borrow_mut();
        rows.clear();
        self.ui
            .set_apps(model(ids.into_iter().enumerate().map(|(row, id)| {
                let e = &lib.apps[id];
                rows.insert(e.path.clone(), row);
                let (exists, icon) = icons.entry(e.path.clone()).or_insert_with(|| {
                    let _ = self.icon_queue.send(e.path.clone());
                    (true, Image::default())
                });
                AppItem {
                    id: id as i32,
                    name: e.name.as_str().into(),
                    path: e.path.to_string_lossy().as_ref().into(),
                    group: if e.group.is_empty() {
                        "未分组"
                    } else {
                        &e.group
                    }
                    .into(),
                    favorite: e.favorite,
                    missing: !*exists,
                    icon: icon.clone(),
                }
            })));
    }

    fn navigate(&self, view: i32) {
        self.ui.set_view(view);
        self.ui.set_query("".into());
        self.ui.invoke_reset_scroll();
        self.refresh();
    }

    fn dismiss(&self) {
        if let Some(stop) = self.scanning.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.ui.set_dialog(0);
        self.ui.set_candidates(ModelRc::default());
        self.scan_results.take();
        self.ui.set_toast("".into());
    }

    fn show(&self, kind: i32) {
        let store = self.store.borrow();
        let lib = &store.library;
        self.ui.set_toast("".into());
        self.ui.set_minimize(lib.minimize);
        if kind == 1 {
            let app = &lib.apps[self.editing.get()];
            self.ui.set_draft_name(app.name.as_str().into());
            self.ui
                .set_draft_path(app.path.to_string_lossy().as_ref().into());
            let group = lib
                .groups
                .iter()
                .position(|g| g == &app.group)
                .map_or(0, |i| i + 1);
            self.ui.set_draft_group(group as i32);
        } else {
            self.ui.set_draft_group((self.ui.get_view() - 3).max(0));
            let name = if kind == 3 {
                lib.group(self.ui.get_view() as usize)
            } else {
                ""
            };
            self.ui.set_draft_name(name.into());
        }
        self.ui.set_dialog(kind);
        if matches!(kind, 1..=3) {
            self.ui.invoke_focus_name();
        }
    }

    fn confirm(&self) -> Result<()> {
        let kind = self.ui.get_dialog();
        let view = self.ui.get_view() as usize;
        let index = self.editing.get();
        let name = self.ui.get_draft_name();
        let target = self.ui.get_draft_group() as usize + 3;
        if kind == 8 {
            let paths = self
                .scan_results
                .borrow()
                .iter()
                .filter(|c| c.selected)
                .map(|c| PathBuf::from(c.path.as_str()))
                .collect();
            return self.add(paths, target);
        }
        let mut next = view;
        self.store.borrow_mut().commit(|lib| {
            match kind {
                1 => {
                    let path = PathBuf::from(self.ui.get_draft_path().trim().trim_matches('"'));
                    lib.edit(index, &name, path, lib.group(target).to_owned())?;
                    if view >= 3 {
                        next = target;
                    }
                }
                2 => {
                    lib.set_group(None, &name)?;
                    next = FIRST_GROUP + lib.groups.len() - 1;
                }
                3 => lib.set_group(Some(view - FIRST_GROUP), &name)?,
                4 => {
                    lib.apps.remove(index);
                }
                5 => {
                    lib.remove_group(view - FIRST_GROUP);
                    next = 3;
                }
                6 => lib.minimize = self.ui.get_minimize(),
                _ => {}
            }
            Ok(())
        })?;
        if matches!(kind, 1 | 4) {
            let store = self.store.borrow();
            let paths = store
                .library
                .apps
                .iter()
                .map(|e| &e.path)
                .collect::<HashSet<_>>();
            self.icons.borrow_mut().retain(|p, _| paths.contains(p));
            if kind == 1 {
                self.icons
                    .borrow_mut()
                    .remove(&store.library.apps[index].path);
            }
        }
        self.dismiss();
        if next != view {
            self.navigate(next as i32);
        } else {
            self.refresh();
        }
        Ok(())
    }

    fn add(&self, paths: Vec<PathBuf>, target: usize) -> Result<()> {
        let total = paths.len();
        let mut count = 0;
        self.store.borrow_mut().commit(|lib| {
            let group = lib.group(target).to_owned();
            count = lib.add(paths, &group);
            ensure!(count > 0, "没有新增应用，文件已存在、失效或格式不支持");
            Ok(())
        })?;
        self.dismiss();
        self.navigate(if target == 3 && self.ui.get_view() != 3 {
            0
        } else {
            target as i32
        });
        self.toast(if count == total {
            format!("已添加 {count} 个应用")
        } else {
            format!(
                "已添加 {count} 个应用，跳过 {} 个重复或无效文件",
                total - count
            )
        });
        Ok(())
    }

    fn receive(&self, files: Vec<PathBuf>) -> Result<()> {
        if self.ui.get_dialog() != 0 {
            return Ok(());
        }
        if files.iter().any(|p| p.is_dir()) {
            let mut known: HashSet<_> = self
                .store
                .borrow()
                .library
                .apps
                .iter()
                .map(|a| path_key(&a.path))
                .collect();
            known.insert(path_key(&std::env::current_exe()?));
            let token = Arc::new(AtomicBool::new(false));
            self.scanning.replace(Some(token.clone()));
            self.show(7);
            let tx = self.updates.clone();
            thread::spawn(move || {
                let result = library::scan(files, known, &token);
                let _ = tx.send(Update::Scan(token, result));
            });
        } else {
            self.add(files, self.ui.get_view().max(3) as usize)?;
        }
        Ok(())
    }

    fn review(&self, result: library::Scan) {
        self.scanning.take();
        if result.paths.is_empty() {
            self.dismiss();
            self.toast(if result.skipped > 0 {
                "没有新应用，部分位置无法访问"
            } else {
                "没有找到尚未添加的应用"
            });
            return;
        }
        let mut info = format!("找到 {} 个新应用", result.paths.len());
        if result.limited {
            info.push_str("（已达上限，请分目录扫描）");
        }
        if result.skipped > 0 {
            info.push_str(&format!("，跳过 {} 个无法读取的位置", result.skipped));
        }
        self.ui.set_scan_info(info.into());
        self.scan_results
            .replace(model(result.paths.iter().map(|p| Candidate {
                name: title(p).into(),
                path: p.to_string_lossy().as_ref().into(),
                selected: false,
            })));
        self.ui.set_scan_query("".into());
        self.filter_candidates();
        self.show(8);
    }

    fn filter_candidates(&self) {
        let query = self.ui.get_scan_query().trim().to_lowercase();
        let candidates = self
            .scan_results
            .borrow()
            .clone()
            .filter(move |row| query.is_empty() || row.path.to_lowercase().contains(&query));
        self.ui.set_candidates(ModelRc::new(candidates));
        self.update_selection();
    }

    fn update_selection(&self) {
        let count = self
            .scan_results
            .borrow()
            .iter()
            .filter(|c| c.selected)
            .count();
        self.ui.set_selected_count(count as i32);
        let visible = self.ui.get_candidates();
        self.ui
            .set_all_visible(visible.row_count() > 0 && visible.iter().all(|c| c.selected));
    }

    fn launch(&self, i: usize) -> Result<()> {
        let path = self.store.borrow().library.apps[i].path.clone();
        if !path.is_file() || !supported(&path) {
            self.icons
                .borrow_mut()
                .insert(path, (false, Image::default()));
            self.refresh_apps();
            self.editing.set(i);
            self.show(1);
            self.toast("找不到有效的启动文件，请重新选择文件路径");
            return Ok(());
        }
        platform::open(&path)?;
        self.store
            .borrow_mut()
            .commit(|lib| {
                lib.record_launch(i);
                Ok(())
            })
            .context("已启动，但未能保存最近使用记录")?;
        if self.store.borrow().library.minimize {
            self.ui.window().set_minimized(true);
        }
        self.refresh();
        Ok(())
    }

    fn bind(self: &Rc<Self>) {
        // The window owns its callbacks. Only weak references point back to this controller.
        macro_rules! bind {
            ($event:ident, |$c:ident $(,$arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                self.ui.$event(move |$($arg),*| {
                    if let Some($c) = weak.upgrade() { $body }
                });
            }};
        }
        bind!(on_navigate, |c, view| c.navigate(view));
        bind!(on_filter, |c| {
            c.ui.invoke_reset_scroll();
            c.refresh_apps();
        });
        bind!(on_edit, |c, id| {
            c.editing.set(id as usize);
            c.show(1);
        });
        bind!(on_show_dialog, |c, id| c.show(id));
        bind!(on_dismiss, |c| c.dismiss());
        bind!(on_confirm, |c| c.report(c.confirm()));
        bind!(on_launch, |c, id| c.report(c.launch(id as usize)));
        bind!(on_star, |c, id| {
            c.report(c.store.borrow_mut().commit(|lib| {
                lib.apps[id as usize].favorite ^= true;
                Ok(())
            }));
            c.refresh();
        });
        bind!(on_sort, |c| {
            c.report(c.store.borrow_mut().commit(|lib| {
                lib.cycle_sort();
                Ok(())
            }));
            c.ui.invoke_reset_scroll();
            c.refresh();
        });
        bind!(on_reorder, |c, from, to| {
            let view = c.ui.get_view() as usize;
            let query = c.ui.get_query();
            let result = c
                .store
                .borrow_mut()
                .commit(|lib| lib.reorder(view, &query, from as usize, to as usize));
            c.report(result);
            c.refresh();
        });
        bind!(on_recent_hint, |c| c
            .toast("最近使用按启动时间排列，请在其他视图中拖动排序"));
        bind!(on_toggle_list, |c, list| {
            c.report(c.store.borrow_mut().commit(|lib| {
                lib.list_view = list;
                Ok(())
            }));
            c.ui.invoke_reset_scroll();
            c.refresh();
        });
        bind!(on_open_file, |c| {
            if let Some(files) = platform::app_picker(&c.ui)
                .set_title("添加应用（可多选）")
                .pick_files()
            {
                c.report(c.receive(files));
            }
        });
        bind!(on_scan_folder, |c| {
            if let Some(dir) = platform::picker(&c.ui)
                .set_title("选择便携应用所在的文件夹")
                .pick_folder()
            {
                c.report(c.receive(vec![dir]));
            }
        });
        bind!(on_browse, |c| {
            if let Some(file) = platform::app_picker(&c.ui)
                .set_title("选择新的启动文件")
                .pick_file()
            {
                c.ui.set_draft_path(file.to_string_lossy().as_ref().into());
            }
        });
        bind!(on_reveal, |c| {
            let path = if c.ui.get_dialog() == 6 {
                c.store.borrow().dir.clone()
            } else {
                PathBuf::from(c.ui.get_draft_path().as_str())
                    .parent()
                    .unwrap_or(Path::new(""))
                    .to_owned()
            };
            c.report(if path.is_dir() {
                platform::open(&path)
            } else {
                Err(anyhow::anyhow!("目录不存在"))
            });
        });
        bind!(on_filter_candidates, |c| c.filter_candidates());
        bind!(on_select_candidate, |c, id| {
            let items = c.ui.get_candidates();
            if let Some(mut row) = items.row_data(id as usize) {
                row.selected ^= true;
                items.set_row_data(id as usize, row);
                c.update_selection();
            }
        });
        bind!(on_select_all, |c| {
            let items = c.ui.get_candidates();
            let selected = !c.ui.get_all_visible();
            for (i, row) in items.iter().enumerate() {
                if row.selected != selected {
                    items.set_row_data(i, Candidate { selected, ..row });
                }
            }
            c.update_selection();
        });
        let weak = Rc::downgrade(self);
        platform::install_events(&self.ui, move |files| {
            if let Some(c) = weak.upgrade() {
                c.report(c.receive(files));
            }
        });
    }
}

fn run() -> Result<()> {
    let exe = std::env::current_exe()?;
    let controller = Controller::new(exe.parent().context("找不到 Toolbox 目录")?)?;
    controller.ui.run()?;
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        rfd::MessageDialog::new()
            .set_title("Toolbox")
            .set_level(rfd::MessageLevel::Error)
            .set_description(format!("{err:#}"))
            .show();
    }
}
