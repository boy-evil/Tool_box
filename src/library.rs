use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

pub const FORMATS: &[&str] = &["exe", "lnk", "bat", "cmd", "com"];
pub const BASE_VIEWS: [&str; 4] = ["全部应用", "我的收藏", "最近使用", "未分组"];
pub const FIRST_GROUP: usize = BASE_VIEWS.len();
const SCAN_LIMIT: usize = 1000;

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub group: String,
    pub favorite: bool,
    pub last_used: u64,
}

#[derive(Default, Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Library {
    pub apps: Vec<Entry>,
    pub groups: Vec<String>,
    pub list_view: bool,
    pub alphabetical: bool,
    pub minimize: bool,
}

pub struct Store {
    pub dir: PathBuf,
    _lock: File,
    pub library: Library,
}

impl Store {
    pub fn open(base: &Path) -> Result<Self> {
        let dir = base.join("data");
        fs::create_dir_all(&dir).context("请把工具盒子放在可写入的文件夹中")?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("library.lock"))?;
        lock.try_lock()
            .context("无法锁定清单，请检查是否已打开工具盒子")?;
        let file = dir.join("library.json");
        let mut library: Library = if file.try_exists()? {
            serde_json::from_slice(&fs::read(&file)?)
                .with_context(|| format!("无法读取 {}，原文件已保留", file.display()))?
        } else {
            Library::default()
        };
        for app in &mut library.apps {
            app.path = base.join(&app.path);
        }
        Ok(Self {
            dir,
            _lock: lock,
            library,
        })
    }

    // Only publish an edit in memory after its replacement file is safely written.
    pub fn commit(&mut self, change: impl FnOnce(&mut Library) -> Result<()>) -> Result<()> {
        let mut updated = self.library.clone();
        change(&mut updated)?;
        let mut portable = updated.clone();
        for app in &mut portable.apps {
            if let Ok(relative) = app.path.strip_prefix(self.dir.parent().unwrap()) {
                app.path = relative.to_owned();
            }
        }
        let tmp = NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer_pretty(tmp.as_file(), &portable)?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.dir.join("library.json"))
            .context("保存应用清单失败")?;
        self.library = updated;
        Ok(())
    }
}

pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| FORMATS.iter().any(|f| ext.eq_ignore_ascii_case(f)))
}

pub fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Library {
    pub fn group(&self, view: usize) -> &str {
        view.checked_sub(FIRST_GROUP)
            .and_then(|i| self.groups.get(i))
            .map(String::as_str)
            .unwrap_or_default()
    }

    pub fn matches(&self, view: usize, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let mut indices: Vec<_> = self
            .apps
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, app)| {
                let member = match view {
                    0 => true,
                    1 => app.favorite,
                    2 => app.last_used > 0,
                    _ => app.group == self.group(view),
                };
                member
                    && (query.is_empty()
                        || app.name.to_lowercase().contains(&query)
                        || app.group.to_lowercase().contains(&query)
                        || app.path.to_string_lossy().to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        if view == 2 {
            indices.sort_by_key(|&i| std::cmp::Reverse(self.apps[i].last_used));
        } else if self.alphabetical {
            indices.sort_by_cached_key(|&i| self.apps[i].name.to_lowercase());
        }
        indices
    }

    pub fn add(&mut self, paths: Vec<PathBuf>, group: &str) -> usize {
        let mut known: HashSet<_> = self.apps.iter().map(|a| path_key(&a.path)).collect();
        let before = self.apps.len();
        for path in paths {
            if supported(&path) && path.is_file() && known.insert(path_key(&path)) {
                self.apps.push(Entry {
                    name: title(&path),
                    path,
                    group: group.to_owned(),
                    favorite: false,
                    last_used: 0,
                });
            }
        }
        self.apps.len() - before
    }

    pub fn edit(&mut self, index: usize, name: &str, path: PathBuf, group: String) -> Result<()> {
        let name = name.trim();
        ensure!(!name.is_empty(), "请输入应用名称");
        if path != self.apps[index].path {
            ensure!(
                path.is_absolute() && path.is_file() && supported(&path),
                "请选择有效的应用文件"
            );
            ensure!(
                !self
                    .apps
                    .iter()
                    .any(|e| path_key(&e.path) == path_key(&path)),
                "这个文件已在应用库中"
            );
        }
        let app = &mut self.apps[index];
        app.name = name.to_owned();
        app.path = path;
        app.group = group;
        Ok(())
    }

    pub fn set_group(&mut self, old: Option<usize>, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 24,
            "请输入 1 至 24 个字符的分组名称"
        );
        ensure!(
            !BASE_VIEWS.contains(&name)
                && !self
                    .groups
                    .iter()
                    .enumerate()
                    .any(|(i, g)| Some(i) != old && g.to_lowercase() == name.to_lowercase()),
            "该分组名称已存在"
        );
        if let Some(i) = old {
            self.regroup(i, name);
            self.groups[i] = name.to_owned();
        } else {
            self.groups.push(name.to_owned());
        }
        Ok(())
    }

    fn regroup(&mut self, i: usize, name: &str) {
        for app in self.apps.iter_mut().filter(|a| a.group == self.groups[i]) {
            app.group = name.to_owned();
        }
    }

    pub fn remove_group(&mut self, i: usize) {
        self.regroup(i, "");
        self.groups.remove(i);
    }

    pub fn record_launch(&mut self, index: usize) {
        let last = self
            .apps
            .iter()
            .map(|a| a.last_used)
            .max()
            .unwrap_or_default();
        self.apps[index].last_used = last.saturating_add(1);
    }
}

#[derive(Default)]
pub struct Scan {
    pub paths: Vec<PathBuf>,
    pub skipped: usize,
    pub limited: bool,
}

pub fn scan(roots: Vec<PathBuf>, mut known: HashSet<String>, cancel: &AtomicBool) -> Scan {
    let mut result = Scan::default();
    for root in roots {
        for item in WalkDir::new(root).follow_links(false) {
            if cancel.load(Ordering::Relaxed) {
                return Scan::default();
            }
            let Ok(file) = item else {
                result.skipped += 1;
                continue;
            };
            if file.file_type().is_file()
                && supported(file.path())
                && known.insert(path_key(file.path()))
            {
                if result.paths.len() == SCAN_LIMIT {
                    result.limited = true;
                    return result;
                }
                result.paths.push(file.into_path());
            }
        }
    }
    result.paths.sort_by_cached_key(|p| title(p).to_lowercase());
    result
}
