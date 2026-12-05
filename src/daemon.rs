//! Keyboard grabbing, key routing and the main loop.
//!
//! Physical keyboards are grabbed with evdev. Every key is forwarded unchanged
//! to a uinput keyboard, except when a key changes the word being typed: that
//! key is swallowed and the virtual keyboard sends N BackSpaces followed by the
//! corrected text (no preedit, like Unikey).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use evdev::uinput::VirtualDevice;
use ksni::blocking::{Handle, TrayMethods};
use evdev::{AttributeSet, Device, EventType, InputEvent, KeyCode, LedCode};

use crate::config::{self, Config};
use crate::tray::{Cmd, Tray};
use crate::telex::Engine;
use crate::vkbd::{AUTOCOMPLETE_KILLER, VirtualKeyboard};

pub const UINPUT_NAME: &str = "cakey virtual keyboard";
/// minimum gap between a uinput event and virtual-keyboard output
const GAP: Duration = Duration::from_millis(8);
const RESCAN: Duration = Duration::from_secs(2);

const K_LSHIFT: u16 = KeyCode::KEY_LEFTSHIFT.0;
const K_RSHIFT: u16 = KeyCode::KEY_RIGHTSHIFT.0;
const K_LCTRL: u16 = KeyCode::KEY_LEFTCTRL.0;
const K_RCTRL: u16 = KeyCode::KEY_RIGHTCTRL.0;
const K_LALT: u16 = KeyCode::KEY_LEFTALT.0;
const K_RALT: u16 = KeyCode::KEY_RIGHTALT.0;
const K_LMETA: u16 = KeyCode::KEY_LEFTMETA.0;
const K_RMETA: u16 = KeyCode::KEY_RIGHTMETA.0;
const K_CAPS: u16 = KeyCode::KEY_CAPSLOCK.0;
const K_BACKSPACE: u16 = KeyCode::KEY_BACKSPACE.0;
const K_Z: u16 = KeyCode::KEY_Z.0;
const K_DELETE: u16 = KeyCode::KEY_DELETE.0;
const K_LEFT: u16 = KeyCode::KEY_LEFT.0;
const K_RIGHT: u16 = KeyCode::KEY_RIGHT.0;

fn is_shift(c: u16) -> bool {
    c == K_LSHIFT || c == K_RSHIFT
}
fn is_ctrl(c: u16) -> bool {
    c == K_LCTRL || c == K_RCTRL
}
fn is_alt(c: u16) -> bool {
    c == K_LALT || c == K_RALT
}
fn is_meta(c: u16) -> bool {
    c == K_LMETA || c == K_RMETA
}
fn is_modifier(c: u16) -> bool {
    is_shift(c) || is_ctrl(c) || is_alt(c) || is_meta(c) || c == K_CAPS
}

/// US layout letter for an evdev key code
fn letter(code: u16) -> Option<char> {
    const ROWS: [(u16, &str); 3] = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];
    for (start, row) in ROWS {
        if code >= start && ((code - start) as usize) < row.len() {
            return row.chars().nth((code - start) as usize);
        }
    }
    None
}

/// US layout character typed by a (non-letter) key: (plain, shifted)
fn symbol(code: u16) -> Option<(char, char)> {
    let (a, b) = match code {
        2..=11 => {
            let i = (code - 2) as usize;
            ("1234567890".chars().nth(i)?, "!@#$%^&*()".chars().nth(i)?)
        }
        12 => ('-', '_'),
        13 => ('=', '+'),
        26 => ('[', '{'),
        27 => (']', '}'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        57 => (' ', ' '),
        _ => return None,
    };
    Some((a, b))
}

/// What Cakey knows about the text around the cursor: everything typed since
/// the last click / focus change / unknown key, with the cursor tracked
/// through Left, Right, BackSpace and Delete. This is what lets you go back to
/// a word typed earlier and change it (Unikey style).
#[derive(Default)]
struct Line {
    text: Vec<char>,
    cur: usize,
}

impl Line {
    const MAX: usize = 512;

    fn clear(&mut self) {
        self.text.clear();
        self.cur = 0;
    }
    fn insert(&mut self, s: &str) {
        for c in s.chars() {
            self.text.insert(self.cur, c);
            self.cur += 1;
        }
        if self.text.len() > Self::MAX {
            let n = self.text.len() - Self::MAX;
            let n = n.min(self.cur);
            self.text.drain(..n);
            self.cur -= n;
        }
    }
    fn backspace(&mut self) {
        // at cur == 0 an unknown character is deleted: nothing to update
        if self.cur > 0 {
            self.cur -= 1;
            self.text.remove(self.cur);
        }
    }
    fn delete(&mut self) {
        if self.cur < self.text.len() {
            self.text.remove(self.cur);
        }
    }
    fn left(&mut self) {
        if self.cur > 0 {
            self.cur -= 1;
        } else {
            self.clear(); // moved into text we have not seen
        }
    }
    fn right(&mut self) {
        if self.cur < self.text.len() {
            self.cur += 1;
        } else {
            self.clear();
        }
    }
    /// letters right before the cursor
    fn word(&self) -> String {
        let n = self.text[..self.cur].iter().rev().take_while(|c| c.is_alphabetic()).count();
        self.text[self.cur - n..self.cur].iter().collect()
    }
}

pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CAKEY_RUNTIME_DIR") {
        return d.into();
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
    base.join("cakey")
}

pub enum Signal {
    Toggle,
    Vi,
    En,
    Quit,
}

pub struct Daemon {
    cfg: Config,
    engine: Engine,
    /// the engine holds the word before the cursor (else: seed it from `line`)
    attached: bool,
    line: Line,
    enabled: bool,
    keyboards: HashMap<RawFd, Device>,
    mice: HashMap<RawFd, Device>,
    known: HashSet<PathBuf>,
    held: HashSet<u16>,
    pressed_at: HashMap<u16, Instant>,
    /// A key held this long may have been repeated by the application: Wayland
    /// clients repeat keys themselves, at the compositor's rate, not the kernel's.
    hold: Duration,
    swallowed: HashSet<u16>,
    capslock: bool,
    combo_armed: bool,
    window_class: String,
    window_addr: String,
    last_forward: Instant,
    uinput: VirtualDevice,
    vk: VirtualKeyboard,
    hypr: Option<UnixStream>,
    hypr_buf: Vec<u8>,
    signals: Vec<(UnixStream, Signal)>,
    tray: Option<Handle<Tray>>,
    /// menu actions from the tray thread; `tray_wake` becomes readable
    tray_rx: Option<(Receiver<Cmd>, UnixStream)>,
}

fn log(msg: impl AsRef<str>) {
    eprintln!("[cakey] {}", msg.as_ref());
}

impl Daemon {
    pub fn new(cfg: Config, signals: Vec<(UnixStream, Signal)>) -> Result<Self, String> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for c in (1u16..0x2c0).filter(|c| !(0x100..0x160).contains(c)) {
            keys.insert(KeyCode(c));
        }
        let uinput = VirtualDevice::builder()
            .and_then(|b| b.name(UINPUT_NAME).with_keys(&keys))
            .and_then(|b| b.build())
            .map_err(|e| format!("uinput: {e} (is the user in the 'input' group?)"))?;
        let vk = VirtualKeyboard::connect()?;
        let mut tray = None;
        let mut tray_rx = None;
        if cfg.tray {
            let (tx, rx) = mpsc::channel();
            let (wake_rx, wake_tx) = UnixStream::pair().map_err(|e| e.to_string())?;
            wake_rx.set_nonblocking(true).ok();
            wake_tx.set_nonblocking(true).ok();
            // the bar may start after us: register whenever a tray host appears
            match Tray::new(cfg.start_enabled, cfg.clone(), tx, wake_tx).assume_sni_available(true).spawn() {
                Ok(h) => {
                    tray = Some(h);
                    tray_rx = Some((rx, wake_rx));
                }
                Err(e) => log(format!("tray: {e}")),
            }
        }
        Ok(Daemon {
            engine: Engine::new(cfg.modern_tone),
            attached: false,
            line: Line::default(),
            enabled: cfg.start_enabled,
            cfg,
            keyboards: HashMap::new(),
            mice: HashMap::new(),
            known: HashSet::new(),
            held: HashSet::new(),
            pressed_at: HashMap::new(),
            hold: {
                let h = hold_time();
                if std::env::var_os("CAKEY_DEBUG").is_some() {
                    log(format!("key hold threshold {h:?}"));
                }
                h
            },
            swallowed: HashSet::new(),
            capslock: false,
            combo_armed: false,
            window_class: String::new(),
            window_addr: String::new(),
            last_forward: Instant::now(),
            uinput,
            vk,
            hypr: connect_hyprland(),
            hypr_buf: Vec::new(),
            signals,
            tray,
            tray_rx,
        })
    }

    // ---------- devices ----------

    fn scan(&mut self) {
        let Ok(dir) = std::fs::read_dir("/dev/input") else { return };
        let paths: HashSet<PathBuf> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event")))
            .collect();
        self.known.retain(|p| paths.contains(p));
        let new: Vec<PathBuf> = paths.iter().filter(|p| !self.known.contains(*p)).cloned().collect();
        if new.is_empty() {
            return;
        }
        let names: HashSet<String> = paths
            .iter()
            .filter_map(|p| Device::open(p).ok())
            .filter_map(|d| d.name().map(str::to_owned))
            .collect();
        let only = std::env::var("CAKEY_ONLY").ok(); // debug: grab one device
        for path in new {
            self.known.insert(path.clone());
            let Ok(dev) = Device::open(&path) else { continue };
            let name = dev.name().unwrap_or("").to_owned();
            let skip = match only.as_deref() {
                Some(o) => o != name,
                None => name == UINPUT_NAME || name.starts_with("ydotoold"),
            };
            if skip {
                continue;
            }
            let keys = dev.supported_keys();
            let has = |k: KeyCode| keys.is_some_and(|s| s.contains(k));
            let is_kbd = has(KeyCode::KEY_A) && has(KeyCode::KEY_Z) && has(KeyCode::KEY_SPACE);
            let ev = dev.supported_events();
            let pointer = ev.contains(EventType::RELATIVE) || ev.contains(EventType::ABSOLUTE);
            if is_kbd && !pointer {
                // input-remapper already owns this device: use its output instead
                if names.contains(&format!("input-remapper {name} forwarded")) {
                    continue;
                }
                self.grab(dev, &path, &name);
            } else if pointer && (has(KeyCode::BTN_LEFT) || has(KeyCode::BTN_TOUCH)) {
                self.mice.insert(dev.as_raw_fd(), dev);
            }
        }
    }

    fn grab(&mut self, mut dev: Device, path: &std::path::Path, name: &str) {
        // wait until no key is held, otherwise the compositor sees it stuck
        for _ in 0..100 {
            match dev.get_key_state() {
                Ok(s) if s.iter().next().is_none() => break,
                Ok(_) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return,
            }
        }
        if let Err(e) = dev.grab() {
            log(format!("cannot grab {} ({name}): {e}", path.display()));
            return;
        }
        log(format!("grabbed {} ({name})", path.display()));
        set_led(&mut dev, self.capslock);
        self.keyboards.insert(dev.as_raw_fd(), dev);
    }

    fn drop_device(&mut self, fd: RawFd) {
        if let Some(d) = self.keyboards.remove(&fd).or_else(|| self.mice.remove(&fd)) {
            log(format!("removed {}", d.name().unwrap_or("?")));
            // forget it so it is picked up again if it comes back
            self.known.clear();
        }
    }

    // ---------- Hyprland focus tracking ----------

    fn hypr_event(&mut self) {
        let mut buf = [0u8; 4096];
        let n = match self.hypr.as_mut().map(|s| s.read(&mut buf)) {
            Some(Ok(0)) | Some(Err(_)) | None => {
                self.hypr = None;
                return;
            }
            Some(Ok(n)) => n,
        };
        self.hypr_buf.extend_from_slice(&buf[..n]);
        while let Some(pos) = self.hypr_buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.hypr_buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]);
            if std::env::var_os("CAKEY_DEBUG").is_some() && line.starts_with("activewindow") {
                log(format!("hypr {line}"));
            }
            // activewindow is also sent when only the title changes (a page
            // finished loading…): forget the text only when the window changes
            if let Some(arg) = line.strip_prefix("activewindow>>") {
                self.window_class = arg.split(',').next().unwrap_or("").to_owned();
            } else if let Some(addr) = line.strip_prefix("activewindowv2>>")
                && addr != self.window_addr
            {
                self.window_addr = addr.to_owned();
                self.forget();
            }
        }
    }

    // ---------- output ----------

    fn forward(&mut self, code: u16, value: i32) {
        let ev = InputEvent::new(EventType::KEY.0, code, value);
        if let Err(e) = self.uinput.emit(&[ev]) {
            log(format!("uinput: {e}"));
        }
        self.last_forward = Instant::now();
    }

    fn autocomplete_fix(&self) -> bool {
        let class = self.window_class.to_lowercase();
        self.cfg.autocomplete_fix.iter().any(|p| p == "*" || (!p.is_empty() && class.contains(&p.to_lowercase())))
    }

    fn emit(&mut self, backspaces: usize, text: &str) {
        for _ in 0..backspaces {
            self.line.backspace();
        }
        self.line.insert(text);
        // An inline suggestion (browser address bar…) may be selected after
        // the cursor; BackSpace would only delete it. Typing a character
        // first replaces the selection, then one more BackSpace removes it.
        let (first, backspaces) = if backspaces > 0 && self.autocomplete_fix() {
            (Some(AUTOCOMPLETE_KILLER), backspaces + 1)
        } else {
            (None, backspaces)
        };
        // A key still held on the uinput keyboard (fast typing with rollover)
        // confuses the compositor when the other keyboard types. Release it
        // now and swallow its physical release later.
        let held: Vec<u16> = self
            .held
            .iter()
            .copied()
            .filter(|c| !is_modifier(*c) && !self.swallowed.contains(c))
            .collect();
        for c in held {
            self.forward(c, 0);
            self.swallowed.insert(c);
        }
        // let the compositor consume what went through uinput first
        let dt = self.last_forward.elapsed();
        if dt < GAP {
            std::thread::sleep(GAP - dt);
        }
        let t = Instant::now();
        let res = self.vk.send(first, backspaces, text);
        if std::env::var_os("CAKEY_DEBUG").is_some() {
            log(format!("emit {backspaces} bs + {text:?} in {:?}", t.elapsed()));
        }
        if let Err(e) = res {
            log(e);
            // the compositor went away; reconnect next time
            if let Ok(vk) = VirtualKeyboard::connect() {
                self.vk = vk;
            }
        }
    }

    // ---------- state ----------

    fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.forget();
        self.sync_tray();
        let state = if on { "VI" } else { "EN" };
        log(format!("mode {state}"));
        let _ = std::fs::write(runtime_dir().join("state"), format!("{state}\n"));
        if self.cfg.notify {
            self.notify(if on { "Tiếng Việt" } else { "English" });
        }
    }

    fn sync_tray(&self) {
        if let Some(h) = &self.tray {
            let (on, cfg) = (self.enabled, self.cfg.clone());
            h.update(move |t| {
                t.enabled = on;
                t.cfg = cfg;
            });
        }
    }

    /// Use the settings in `self.cfg` from now on.
    fn apply_config(&mut self) {
        self.engine = Engine::new(self.cfg.modern_tone);
        self.combo_armed = false;
        self.forget();
        self.sync_tray();
    }

    fn save(&self, key: &str, value: impl Into<toml_edit::Value>) {
        if let Err(e) = config::set(key, value) {
            log(&e);
            self.notify(&format!("Không lưu được cấu hình: {e}"));
        }
    }

    fn notify(&self, text: &str) {
        let _ = Command::new("notify-send")
            .args(["-a", "Cakey", "-t", "800", "-h", "string:x-canonical-private-synchronous:cakey"])
            .arg(text)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    /// Handle menu actions from the tray. Returns false to quit.
    fn tray_cmds(&mut self) -> bool {
        let Some((rx, wake)) = &self.tray_rx else { return true };
        let _ = (&*wake).read(&mut [0u8; 64]);
        let cmds: Vec<Cmd> = rx.try_iter().collect();
        for cmd in cmds {
            match cmd {
                Cmd::Toggle => self.set_enabled(!self.enabled),
                Cmd::SetEnabled(on) => self.set_enabled(on),
                Cmd::SetBool(key, v) => {
                    match key {
                        "modern_tone" => self.cfg.modern_tone = v,
                        "backspace_undo" => self.cfg.backspace_undo = v,
                        "notify" => self.cfg.notify = v,
                        "start_enabled" => self.cfg.start_enabled = v,
                        _ => continue,
                    }
                    self.save(key, v);
                    self.apply_config();
                }
                Cmd::SetHotkey(k) => {
                    self.save("toggle_hotkey", k.as_str());
                    self.cfg.toggle_hotkey = k;
                    self.apply_config();
                }
                Cmd::OpenConfig => {
                    let p = config::ensure_file();
                    let _ = Command::new("xdg-open").arg(p).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                }
                Cmd::Reload => {
                    self.cfg = config::load();
                    self.apply_config();
                    self.notify("Đã tải lại cấu hình");
                }
                Cmd::Quit => return false,
            }
        }
        true
    }

    fn active(&self) -> bool {
        self.enabled && !self.cfg.exclude_classes.contains(&self.window_class)
    }

    // ---------- key handling ----------

    fn held_any(&self, f: fn(u16) -> bool) -> bool {
        self.held.iter().any(|&c| f(c))
    }

    /// Returns true when the key was consumed by the hotkey.
    fn hotkey_press(&mut self, code: u16) -> bool {
        match self.cfg.toggle_hotkey.as_str() {
            "ctrl+shift" => {
                if is_ctrl(code) || is_shift(code) {
                    let only_mods = self.held.iter().all(|&c| is_ctrl(c) || is_shift(c));
                    if self.held_any(is_ctrl) && self.held_any(is_shift) && only_mods {
                        self.combo_armed = true;
                    }
                } else {
                    self.combo_armed = false;
                }
                false
            }
            "alt+z" => {
                let only = self.held.iter().all(|&c| is_alt(c) || c == K_Z);
                if code == K_Z && self.held_any(is_alt) && only {
                    self.set_enabled(!self.enabled);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// The text around the cursor is unknown from now on.
    fn forget(&mut self) {
        self.line.clear();
        self.attached = false;
    }

    /// Update `line` for a key that was forwarded unchanged.
    fn track(&mut self, code: u16) {
        self.attached = false;
        let chord = self.held_any(is_ctrl) || self.held_any(is_alt) || self.held_any(is_meta);
        let shift = self.held_any(is_shift);
        if chord {
            self.line.clear();
        } else if let Some(c) = letter(code) {
            let c = if shift != self.capslock { c.to_ascii_uppercase() } else { c };
            self.line.insert(c.encode_utf8(&mut [0; 4]));
        } else if let Some((a, b)) = symbol(code) {
            self.line.insert((if shift { b } else { a }).encode_utf8(&mut [0; 4]));
        } else if shift {
            self.line.clear(); // selection etc.
        } else {
            match code {
                K_BACKSPACE => self.line.backspace(),
                K_DELETE => self.line.delete(),
                K_LEFT => self.line.left(),
                K_RIGHT => self.line.right(),
                _ => self.line.clear(),
            }
        }
    }

    fn on_key(&mut self, code: u16, value: i32) {
        if std::env::var_os("CAKEY_DEBUG").is_some() {
            log(format!("key {code} {value}"));
        }
        match value {
            0 => {
                self.held.remove(&code);
                let long = self.pressed_at.remove(&code).is_some_and(|t| t.elapsed() >= self.hold);
                if !self.swallowed.remove(&code) {
                    self.forward(code, 0);
                    // how many times the application repeated it is unknown
                    // (holding BackSpace to clear a field): forget the text
                    if long && !is_modifier(code) {
                        self.forget();
                    }
                }
                if self.combo_armed && (is_ctrl(code) || is_shift(code)) {
                    self.combo_armed = false;
                    self.set_enabled(!self.enabled);
                }
            }
            2 => {
                // kernel autorepeat
                if !self.swallowed.contains(&code) {
                    self.forward(code, 2);
                    if !is_modifier(code) {
                        self.forget();
                    }
                }
            }
            _ => {
                self.held.insert(code);
                self.pressed_at.insert(code, Instant::now());
                if self.hotkey_press(code) {
                    self.swallowed.insert(code);
                    return;
                }
                let chord = self.held_any(is_ctrl) || self.held_any(is_alt) || self.held_any(is_meta);
                if let Some(c) = letter(code).filter(|_| !chord && self.active()) {
                    let ch = if self.held_any(is_shift) != self.capslock { c.to_ascii_uppercase() } else { c };
                    if !self.attached {
                        self.engine.seed(&self.line.word());
                        self.attached = true;
                    }
                    let (bs, text) = self.engine.feed(ch);
                    if bs == 0 && text.len() == 1 && text.starts_with(ch) {
                        self.forward(code, 1);
                        self.line.insert(&text);
                    } else {
                        self.swallowed.insert(code);
                        self.emit(bs, &text);
                    }
                    return;
                }
                if code == K_BACKSPACE && !chord && !self.held_any(is_shift) && self.active() {
                    if !self.attached {
                        self.engine.seed(&self.line.word());
                        self.attached = true;
                    }
                    let undo = if self.cfg.backspace_undo { self.engine.undo() } else { None };
                    if let Some((bs, text)) = undo.or_else(|| self.engine.backspace()) {
                        self.swallowed.insert(code);
                        self.emit(bs, &text);
                        return;
                    }
                }
                self.forward(code, 1);
                if code == K_CAPS {
                    self.capslock = !self.capslock;
                    let on = self.capslock;
                    for d in self.keyboards.values_mut() {
                        set_led(d, on);
                    }
                } else if !is_modifier(code) {
                    self.track(code);
                }
            }
        }
    }

    // ---------- main loop ----------

    pub fn run(&mut self) {
        let _ = std::fs::write(runtime_dir().join("state"), "");
        self.set_enabled(self.enabled);
        self.scan();
        let mut last_scan = Instant::now();
        loop {
            let mut fds: Vec<libc::pollfd> = Vec::new();
            let mut push = |fd: RawFd| fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            for &fd in self.keyboards.keys().chain(self.mice.keys()) {
                push(fd);
            }
            if let Some(h) = &self.hypr {
                push(h.as_raw_fd());
            }
            for (s, _) in &self.signals {
                push(s.as_raw_fd());
            }
            if let Some((_, w)) = &self.tray_rx {
                push(w.as_raw_fd());
            }
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, RESCAN.as_millis() as i32) };
            if n < 0 {
                continue; // EINTR
            }
            for p in fds.iter().filter(|p| p.revents != 0) {
                let fd = p.fd;
                if let Some(i) = self.signals.iter().position(|(s, _)| s.as_raw_fd() == fd) {
                    let mut b = [0u8; 16];
                    let _ = (&self.signals[i].0).read(&mut b);
                    match self.signals[i].1 {
                        Signal::Toggle => self.set_enabled(!self.enabled),
                        Signal::Vi => self.set_enabled(true),
                        Signal::En => self.set_enabled(false),
                        Signal::Quit => return,
                    }
                } else if self.tray_rx.as_ref().is_some_and(|(_, w)| w.as_raw_fd() == fd) {
                    if !self.tray_cmds() {
                        return;
                    }
                } else if self.hypr.as_ref().is_some_and(|h| h.as_raw_fd() == fd) {
                    self.hypr_event();
                } else if self.keyboards.contains_key(&fd) {
                    let events: Result<Vec<InputEvent>, _> =
                        self.keyboards.get_mut(&fd).unwrap().fetch_events().map(|it| it.collect());
                    match events {
                        Ok(evs) => {
                            for ev in evs.iter().filter(|e| e.event_type() == EventType::KEY) {
                                self.on_key(ev.code(), ev.value());
                            }
                        }
                        Err(_) => self.drop_device(fd),
                    }
                } else if self.mice.contains_key(&fd) {
                    let click = self.mice.get_mut(&fd).unwrap().fetch_events().map(|it| {
                        it.into_iter().any(|e| e.event_type() == EventType::KEY && e.value() == 1)
                    });
                    match click {
                        Ok(true) => self.forget(),
                        Ok(false) => {}
                        Err(_) => self.drop_device(fd),
                    }
                }
            }
            if last_scan.elapsed() >= RESCAN {
                last_scan = Instant::now();
                self.scan();
            }
        }
    }
}

fn set_led(dev: &mut Device, on: bool) {
    let _ = dev.send_events(&[InputEvent::new(EventType::LED.0, LedCode::LED_CAPSL.0, on as i32)]);
}

/// Hyprland's key repeat delay, a little early to be safe (250ms if unknown).
fn hold_time() -> Duration {
    let ms = (|| {
        use std::io::Write;
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
        let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
        let mut s = UnixStream::connect(base.join("hypr").join(sig).join(".socket.sock")).ok()?;
        s.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
        s.write_all(b"j/getoption input:repeat_delay").ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        let v = out.split("\"int\":").nth(1)?;
        v.trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok()
    })()
    .unwrap_or(250);
    Duration::from_millis(ms.saturating_sub(30).max(100))
}

fn connect_hyprland() -> Option<UnixStream> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
    let s = UnixStream::connect(base.join("hypr").join(sig).join(".socket2.sock")).ok()?;
    s.set_nonblocking(true).ok()?;
    Some(s)
}

/// Replays key sequences through `Line` + `Engine` the way `on_key` does, so the
/// result can be compared with other engines. '<' is BackSpace.
#[cfg(test)]
pub mod sim {
    use super::Line;
    use crate::telex::Engine;

    pub fn run(keys: &str, modern: bool, undo: bool) -> String {
        let mut line = Line::default();
        let mut eng = Engine::new(modern);
        let mut attached = false;
        let mut apply = |line: &mut Line, (bs, text): (usize, String)| {
            for _ in 0..bs {
                line.backspace();
            }
            line.insert(&text);
        };
        for k in keys.chars() {
            if k == '<' {
                if !attached {
                    eng.seed(&line.word());
                    attached = true;
                }
                if let Some(r) = if undo { eng.undo() } else { None }.or_else(|| eng.backspace()) {
                    apply(&mut line, r);
                    continue;
                }
                line.backspace();
                attached = false;
            } else if k.is_ascii_alphabetic() {
                if !attached {
                    eng.seed(&line.word());
                    attached = true;
                }
                let r = eng.feed(k);
                apply(&mut line, r);
            } else {
                line.insert(k.encode_utf8(&mut [0; 4]));
                attached = false;
            }
        }
        line.text.iter().collect()
    }

    /// CAKEY_SIM=<file>: one key sequence per line, prints one result per line.
    #[test]
    #[ignore]
    fn from_file() {
        let Some(path) = std::env::var_os("CAKEY_SIM") else { return };
        let undo = std::env::var_os("CAKEY_SIM_NOUNDO").is_none();
        let out: Vec<String> =
            std::fs::read_to_string(path).unwrap().lines().map(|l| run(l, false, undo)).collect();
        std::fs::write(std::env::var("CAKEY_SIM_OUT").unwrap(), out.join("\n") + "\n").unwrap();
    }
}
