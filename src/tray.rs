//! System tray icon (StatusNotifierItem): shows VI/EN and has a settings menu.
//!
//! The tray runs on its own thread (ksni). Menu actions are sent to the daemon
//! as `Cmd`s; a byte written to `wake` makes the daemon's poll() pick them up.
//! The daemon pushes its state back with `Handle::update`.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;

use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Icon, MenuItem, ToolTip};

use crate::config::Config;

pub enum Cmd {
    Toggle,
    SetEnabled(bool),
    SetBool(&'static str, bool),
    SetHotkey(String),
    OpenConfig,
    Reload,
    Quit,
}

pub struct Tray {
    pub enabled: bool,
    pub cfg: Config,
    tx: Sender<Cmd>,
    wake: UnixStream,
}

const HOTKEYS: [(&str, &str); 3] = [("ctrl+shift", "Ctrl+Shift"), ("alt+z", "Alt+Z"), ("", "Không dùng")];

impl Tray {
    pub fn new(enabled: bool, cfg: Config, tx: Sender<Cmd>, wake: UnixStream) -> Tray {
        Tray { enabled, cfg, tx, wake }
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
        let _ = (&self.wake).write(&[1]);
    }

    fn check(&self, label: &str, key: &'static str, checked: bool) -> MenuItem<Self> {
        CheckmarkItem {
            label: label.into(),
            checked,
            activate: Box::new(move |t: &mut Self| t.send(Cmd::SetBool(key, !checked))),
            ..Default::default()
        }
        .into()
    }

    fn hotkey_label(&self) -> &'static str {
        HOTKEYS.iter().find(|(k, _)| *k == self.cfg.toggle_hotkey).map_or("", |(_, l)| l)
    }
}

fn radio(labels: &[&str]) -> Vec<RadioItem> {
    labels.iter().map(|l| RadioItem { label: (*l).into(), ..Default::default() }).collect()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "cakey".into()
    }

    fn title(&self) -> String {
        "Cakey".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [16, 22, 24, 32, 48, 64].iter().map(|&s| icon(self.enabled, s)).collect()
    }

    fn tool_tip(&self) -> ToolTip {
        let key = self.hotkey_label();
        ToolTip {
            title: format!("Cakey: {}", if self.enabled { "Tiếng Việt" } else { "English" }),
            description: if key.is_empty() || key == "Không dùng" {
                "Nhấn vào biểu tượng để chuyển Việt/Anh".into()
            } else {
                format!("Nhấn vào biểu tượng hoặc {key} để chuyển Việt/Anh")
            },
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Cmd::Toggle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let hotkey = HOTKEYS.iter().position(|(k, _)| *k == self.cfg.toggle_hotkey).unwrap_or(0);
        vec![
            RadioGroup {
                selected: if self.enabled { 0 } else { 1 },
                select: Box::new(|t: &mut Self, i| t.send(Cmd::SetEnabled(i == 0))),
                options: radio(&["Tiếng Việt (V)", "English (E)"]),
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: "Kiểu đặt dấu".into(),
                submenu: vec![
                    RadioGroup {
                        selected: self.cfg.modern_tone as usize,
                        select: Box::new(|t: &mut Self, i| t.send(Cmd::SetBool("modern_tone", i == 1))),
                        options: radio(&["Kiểu cũ: hòa, thủy", "Kiểu mới: hoà, thuỷ"]),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Phím chuyển Việt/Anh".into(),
                submenu: vec![
                    RadioGroup {
                        selected: hotkey,
                        select: Box::new(|t: &mut Self, i| t.send(Cmd::SetHotkey(HOTKEYS[i].0.into()))),
                        options: radio(&HOTKEYS.map(|(_, l)| l)),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
            self.check("Backspace trả lại chữ trước khi gõ nhầm", "backspace_undo", self.cfg.backspace_undo),
            self.check("Thông báo khi chuyển chế độ", "notify", self.cfg.notify),
            self.check("Bật tiếng Việt khi khởi động", "start_enabled", self.cfg.start_enabled),
            MenuItem::Separator,
            StandardItem {
                label: "Mở file cấu hình…".into(),
                icon_name: "document-edit".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::OpenConfig)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Tải lại cấu hình".into(),
                icon_name: "view-refresh".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Reload)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Thoát Cakey".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

// ---------- icon ----------

type Pt = (f32, f32);

/// distance from p to the segment a-b
fn seg_dist(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (x, y) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
    (x * x + y * y).sqrt()
}

/// inside a rounded square covering [m, 1-m]
fn in_badge(p: Pt) -> bool {
    let (m, r) = (0.03, 0.24);
    let cx = p.0.clamp(m + r, 1.0 - m - r);
    let cy = p.1.clamp(m + r, 1.0 - m - r);
    (p.0 - cx).powi(2) + (p.1 - cy).powi(2) <= r * r
}

fn in_letter(vi: bool, p: Pt) -> bool {
    let w = 0.075; // half stroke width
    let segs: &[(Pt, Pt)] = if vi {
        &[((0.29, 0.24), (0.5, 0.76)), ((0.71, 0.24), (0.5, 0.76))]
    } else {
        &[
            ((0.34, 0.25), (0.34, 0.75)),
            ((0.34, 0.25), (0.67, 0.25)),
            ((0.34, 0.5), (0.62, 0.5)),
            ((0.34, 0.75), (0.67, 0.75)),
        ]
    };
    segs.iter().any(|&(a, b)| seg_dist(p, a, b) <= w)
}

/// A rounded badge with a white "V" (red, Vietnamese) or "E" (grey, English).
pub fn icon(vi: bool, size: i32) -> Icon {
    let bg: [f32; 3] = if vi { [211.0, 47.0, 47.0] } else { [96.0, 110.0, 120.0] };
    const SS: usize = 4; // supersampling per axis
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut badge, mut letter) = (0usize, 0usize);
            for sy in 0..SS {
                for sx in 0..SS {
                    let p = (
                        (x as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32,
                        (y as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32,
                    );
                    if in_badge(p) {
                        badge += 1;
                        if in_letter(vi, p) {
                            letter += 1;
                        }
                    }
                }
            }
            let n = (SS * SS) as f32;
            let a = badge as f32 / n;
            let f = if badge > 0 { letter as f32 / badge as f32 } else { 0.0 };
            let c = |i: usize| (bg[i] * (1.0 - f) + 255.0 * f).round() as u8;
            data.extend_from_slice(&[(a * 255.0).round() as u8, c(0), c(1), c(2)]);
        }
    }
    Icon { width: size, height: size, data }
}
