use crate::{AppWindow, library::FORMATS};
use anyhow::{Result, ensure};
use slint::{
    ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode,
    winit_030::{
        EventResult, WinitWindowAccessor,
        winit::{
            event::{ElementState, WindowEvent},
            keyboard::{Key, NamedKey},
        },
    },
};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    time::Duration,
};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

pub fn picker(ui: &AppWindow) -> rfd::FileDialog {
    ui.window()
        .with_winit_window(|w| rfd::FileDialog::new().set_parent(w))
        .unwrap_or_default()
}

pub fn app_picker(ui: &AppWindow) -> rfd::FileDialog {
    picker(ui).add_filter("应用程序和快捷方式", FORMATS)
}

pub fn open(path: &Path) -> Result<()> {
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    ensure!(
        path.is_absolute() && path.exists(),
        "找不到文件或目录，请重新选择"
    );
    let file = wide(path);
    let cwd = wide(path.parent().unwrap_or(path));
    // Pass file and working directory as separate, null-terminated arguments.
    let code = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            file.as_ptr(),
            ptr::null(),
            cwd.as_ptr(),
            SW_SHOWNORMAL,
        )
    } as isize;
    ensure!(code > 32, "Windows 无法打开该文件（错误 {code}）");
    Ok(())
}

pub fn icon(path: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let rgba =
        windows_icons::get_icon_by_path_with_size(path, windows_icons::IconSize::Medium).ok()?;
    Some(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}

pub fn install_events(ui: &AppWindow, on_drop: impl Fn(Vec<PathBuf>) + 'static) {
    let weak = ui.as_weak();
    let mut ctrl = false;
    let files = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let timer = Timer::default();
    let on_drop = std::rc::Rc::new(on_drop);
    ui.window().on_winit_window_event(move |_, event| {
        let Some(ui) = weak.upgrade() else {
            return EventResult::Propagate;
        };
        match event {
            WindowEvent::Focused(false) => ui.invoke_cancel_reorder(),
            WindowEvent::HoveredFile(_) if ui.get_dialog() == 0 => ui.set_dragging(true),
            WindowEvent::HoveredFileCancelled => ui.set_dragging(false),
            WindowEvent::DroppedFile(path) => {
                ui.set_dragging(false);
                if ui.get_dialog() == 0 {
                    // Winit sends one event per file for a multi-file drop.
                    files.borrow_mut().push(path.clone());
                    let batch = files.clone();
                    let handler = on_drop.clone();
                    timer.start(
                        TimerMode::SingleShot,
                        Duration::from_millis(100),
                        move || {
                            handler(std::mem::take(&mut *batch.borrow_mut()));
                        },
                    );
                }
            }
            WindowEvent::ModifiersChanged(m) => ctrl = m.state().control_key(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match &event.logical_key {
                    Key::Character(key)
                        if ctrl && key.eq_ignore_ascii_case("k") && ui.get_dialog() == 0 =>
                    {
                        ui.invoke_focus_search();
                        return EventResult::PreventDefault;
                    }
                    Key::Named(NamedKey::Escape) => {
                        if ui.get_holding_card() {
                            ui.invoke_cancel_reorder();
                        } else if ui.get_dialog() != 0 {
                            ui.invoke_dismiss();
                        } else {
                            ui.set_query("".into());
                            ui.invoke_filter();
                        }
                        return EventResult::PreventDefault;
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        EventResult::Propagate
    });
}
