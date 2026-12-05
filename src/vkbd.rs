//! In-process Wayland virtual keyboard (zwp_virtual_keyboard_v1).
//!
//! Characters are mapped onto the key codes of plain typing keys only (media
//! keys etc. may be swallowed by compositor bindings). The keymap is updated
//! only when a character without a slot is needed, so after a few words it
//! practically never changes. After each burst we do a roundtrip, so the
//! compositor has processed everything before the next physical key is
//! forwarded.

use std::io::Write;
use std::os::fd::AsFd;
use std::time::Instant;

use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

#[derive(Default)]
struct Globals {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwpVirtualKeyboardManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, 1, qh, ()));
                }
                "zwp_virtual_keyboard_manager_v1" => {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                }
                _ => {}
            }
        }
    }
}

delegate_noop!(Globals: ignore wl_seat::WlSeat);
delegate_noop!(Globals: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Globals: ZwpVirtualKeyboardV1);

/// typed (and deleted again) to remove an inline autocomplete suggestion
pub const AUTOCOMPLETE_KILLER: char = '\u{202F}';

/// evdev code used for BackSpace (the real BackSpace key)
const BACKSPACE: u32 = 14;

/// evdev codes of plain typing keys (digit row, letter rows, punctuation).
/// Other codes (media keys, Print, Super, F-keys…) may be bound by the
/// compositor and never reach the application, so they are never used.
const SLOT_CODES: [u32; 46] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, // 1 … =
    16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, // q … ]
    30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, // a … `
    44, 45, 46, 47, 48, 49, 50, 51, 52, 53, // z … /
];

pub struct VirtualKeyboard {
    _conn: Connection,
    queue: EventQueue<Globals>,
    state: Globals,
    kbd: ZwpVirtualKeyboardV1,
    /// character held by each slot of SLOT_CODES
    slots: [Option<char>; SLOT_CODES.len()],
    /// last use of each slot (for LRU replacement)
    used: [u64; SLOT_CODES.len()],
    clock: u64,
    start: Instant,
}

fn keymap(slots: &[Option<char>]) -> String {
    let mut codes = String::new();
    let mut keys = String::new();
    codes.push_str(&format!("<K{BACKSPACE}> = {};\n", BACKSPACE + 8));
    keys.push_str(&format!("key <K{BACKSPACE}> {{ [ BackSpace ] }};\n"));
    for (code, c) in SLOT_CODES.iter().zip(slots) {
        if let Some(c) = c {
            codes.push_str(&format!("<K{code}> = {};\n", code + 8));
            keys.push_str(&format!("key <K{code}> {{ [ U{:04X} ] }};\n", *c as u32));
        }
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"cakey\" {{ minimum = 8; maximum = 255;\n{codes}}};\n\
         xkb_types \"cakey\" {{ include \"complete\" }};\n\
         xkb_compatibility \"cakey\" {{ include \"complete\" }};\n\
         xkb_symbols \"cakey\" {{\n{keys}}};\n\
         }};\n"
    )
}

impl VirtualKeyboard {
    pub fn connect() -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("wayland: {e}"))?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = Globals::default();
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        let seat = state.seat.clone().ok_or("no wl_seat")?;
        let manager = state
            .manager
            .clone()
            .ok_or("compositor does not support zwp_virtual_keyboard_v1")?;
        let kbd = manager.create_virtual_keyboard(&seat, &qh, ());

        let mut vk = VirtualKeyboard {
            _conn: conn,
            queue,
            state,
            kbd,
            slots: [None; SLOT_CODES.len()],
            used: [0; SLOT_CODES.len()],
            clock: 0,
            start: Instant::now(),
        };
        // the most common letters are preloaded so most words need no upload
        let mut common: Vec<char> = "áàảãạâấầậăắằêếềểệíìịóòỏọôốồổộơớờởợúùủụưứừửựýđ".chars().collect();
        common.push(AUTOCOMPLETE_KILLER);
        vk.ensure(&common)?;
        vk.sync()?;
        Ok(vk)
    }

    /// Make sure every char in `chars` has a slot; upload a new keymap if not.
    fn ensure(&mut self, chars: &[char]) -> Result<(), String> {
        let mut changed = false;
        for &c in chars {
            self.clock += 1;
            if let Some(i) = self.slots.iter().position(|s| *s == Some(c)) {
                self.used[i] = self.clock;
                continue;
            }
            // least recently used slot not needed by this text
            let i = (0..SLOT_CODES.len())
                .filter(|&i| self.slots[i].is_none_or(|s| !chars.contains(&s)))
                .min_by_key(|&i| self.used[i])
                .ok_or("text has too many distinct characters")?;
            self.slots[i] = Some(c);
            self.used[i] = self.clock;
            changed = true;
        }
        if changed {
            self.upload()?;
        }
        Ok(())
    }

    fn upload(&mut self) -> Result<(), String> {
        let text = keymap(&self.slots);
        let fd = rustix::fs::memfd_create("cakey-keymap", rustix::fs::MemfdFlags::CLOEXEC)
            .map_err(|e| format!("memfd: {e}"))?;
        let mut file = std::fs::File::from(fd);
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&[0]).map_err(|e| e.to_string())?;
        self.kbd.keymap(1 /* XKB_V1 */, file.as_fd(), text.len() as u32 + 1);
        self.kbd.modifiers(0, 0, 0, 0);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), String> {
        self.queue.roundtrip(&mut self.state).map(|_| ()).map_err(|e| format!("wayland: {e}"))
    }

    fn tap(&self, code: u32) {
        let t = self.start.elapsed().as_millis() as u32;
        self.kbd.key(t, code, 1);
        self.kbd.key(t, code, 0);
    }

    fn tap_char(&mut self, c: char) -> Result<(), String> {
        self.ensure(&[c])?;
        let i = self.slots.iter().position(|s| *s == Some(c)).expect("ensured");
        self.tap(SLOT_CODES[i]);
        Ok(())
    }

    /// Optionally type `first`, then send `backspaces` BackSpaces, then type
    /// `text`. Returns once the compositor has processed it.
    pub fn send(&mut self, first: Option<char>, backspaces: usize, text: &str) -> Result<(), String> {
        if let Some(c) = first {
            self.tap_char(c)?;
        }
        for _ in 0..backspaces {
            self.tap(BACKSPACE);
        }
        // split very long texts so each part fits in the keymap
        let all: Vec<char> = text.chars().collect();
        for part in all.chunks(SLOT_CODES.len()) {
            let mut chars = part.to_vec();
            chars.sort_unstable();
            chars.dedup();
            self.ensure(&chars)?;
            for c in part {
                let i = self.slots.iter().position(|s| s == &Some(*c)).expect("ensured");
                if std::env::var_os("CAKEY_DEBUG").is_some() {
                    eprintln!("[cakey] {c} -> {}", SLOT_CODES[i]);
                }
                self.tap(SLOT_CODES[i]);
            }
        }
        self.sync()
    }
}
