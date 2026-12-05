"""Cakey daemon: Unikey-style Vietnamese input for Linux/Wayland.

Physical keyboards are grabbed with evdev.  Every key is forwarded unchanged to
a uinput virtual keyboard, except when a key changes the word being typed:
then that key is swallowed and `wtype` sends N BackSpaces followed by the
corrected text (no preedit, like Unikey on Windows).
"""

import os
import select
import signal
import socket
import subprocess
import sys
import time
import tomllib

import evdev
from evdev import ecodes as E

from .telex import Engine

NAME = "cakey virtual keyboard"
RUNTIME = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "cakey")
PIDFILE = os.path.join(RUNTIME, "pid")
STATEFILE = os.path.join(RUNTIME, "state")
CONFIG = os.path.join(os.environ.get("XDG_CONFIG_HOME",
                                     os.path.expanduser("~/.config")),
                      "cakey", "config.toml")

DEFAULTS = {
    "start_enabled": True,
    "modern_tone": False,          # True: hoà, thuỷ   False: hòa, thủy
    "toggle_hotkey": "ctrl+shift",  # "ctrl+shift", "alt+z" or "" (disabled)
    "notify": True,
    "exclude_classes": [],          # Hyprland window classes to stay English
}

LETTERS = {getattr(E, f"KEY_{c.upper()}"): c for c in "abcdefghijklmnopqrstuvwxyz"}
SHIFT = {E.KEY_LEFTSHIFT, E.KEY_RIGHTSHIFT}
CTRL = {E.KEY_LEFTCTRL, E.KEY_RIGHTCTRL}
ALT = {E.KEY_LEFTALT, E.KEY_RIGHTALT}
META = {E.KEY_LEFTMETA, E.KEY_RIGHTMETA}
# keys that never end the current word
NEUTRAL = SHIFT | {E.KEY_CAPSLOCK}

GAP = 0.008  # seconds between uinput and wtype output

# uinput key codes: everything except mouse/joystick button ranges
UINPUT_KEYS = [c for c in range(1, 0x2c0) if not 0x100 <= c < 0x160]


def log(*a):
    print("[cakey]", *a, file=sys.stderr, flush=True)


def load_config():
    cfg = dict(DEFAULTS)
    try:
        with open(CONFIG, "rb") as f:
            cfg.update(tomllib.load(f))
    except FileNotFoundError:
        pass
    except Exception as ex:  # bad config should not kill the keyboard
        log("config error:", ex)
    return cfg


class Daemon:
    def __init__(self, cfg):
        self.cfg = cfg
        self.engine = Engine(modern=cfg["modern_tone"])
        self.enabled = cfg["start_enabled"]
        self.keyboards = {}   # fd -> InputDevice (grabbed)
        self.mice = {}        # fd -> InputDevice (read only, click = reset)
        self.known = set()    # device paths already examined
        self.held = set()     # keys held (as seen on our side)
        self.swallowed = set()
        self.capslock = False
        self.combo_armed = False
        self.window_class = ""
        self.last_forward = 0.0
        self.last_emit = 0.0
        self.toggle_requested = False
        self.ui = evdev.UInput(
            {E.EV_KEY: UINPUT_KEYS,
             E.EV_LED: [E.LED_NUML, E.LED_CAPSL, E.LED_SCROLLL]},
            name=NAME)
        self.hypr = self._connect_hyprland()

    # ---------- devices ----------

    def scan(self):
        paths = set(evdev.list_devices())
        new = paths - self.known
        if not new:
            self.known &= paths
            return
        devs = []
        for p in new:
            try:
                devs.append(evdev.InputDevice(p))
            except OSError:
                pass
        all_names = set()
        for p in paths:
            try:
                all_names.add(evdev.InputDevice(p).name)
            except OSError:
                pass
        for d in devs:
            self.known.add(d.path)
            caps = d.capabilities()
            keys = set(caps.get(E.EV_KEY, []))
            only = os.environ.get("CAKEY_ONLY")  # debug: grab one device
            if d.name == NAME or d.name.startswith("ydotoold") \
                    or (only and d.name != only):
                d.close()
                continue
            is_kbd = {E.KEY_A, E.KEY_Z, E.KEY_SPACE} <= keys
            pointer = E.EV_REL in caps or E.EV_ABS in caps
            if is_kbd and not pointer:
                # input-remapper already owns this device: use its output
                if f"input-remapper {d.name} forwarded" in all_names:
                    d.close()
                    continue
                self._grab(d)
            elif pointer and (E.BTN_LEFT in keys or E.BTN_TOUCH in keys):
                self.mice[d.fd] = d
            else:
                d.close()
        self.known &= paths

    def _grab(self, d):
        # wait until no key is held, otherwise the compositor sees it stuck
        for _ in range(100):
            try:
                if not d.active_keys():
                    break
            except OSError:
                return
            time.sleep(0.05)
        try:
            d.grab()
        except OSError as ex:
            log(f"cannot grab {d.path} ({d.name}): {ex}")
            d.close()
            return
        log(f"grabbed {d.path} ({d.name})")
        self.keyboards[d.fd] = d

    def _drop(self, fd):
        d = self.keyboards.pop(fd, None) or self.mice.pop(fd, None)
        if d:
            log(f"removed {d.path}")
            self.known.discard(d.path)
            try:
                d.close()
            except OSError:
                pass

    # ---------- Hyprland focus tracking ----------

    def _connect_hyprland(self):
        sig = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE")
        if not sig:
            return None
        path = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"),
                            "hypr", sig, ".socket2.sock")
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.connect(path)
            s.setblocking(False)
            self._hypr_buf = b""
            return s
        except OSError as ex:
            log("hyprland socket:", ex)
            return None

    def _hypr_event(self):
        try:
            data = self.hypr.recv(65536)
        except BlockingIOError:
            return
        if not data:
            self.hypr.close()
            self.hypr = None
            return
        self._hypr_buf += data
        *lines, self._hypr_buf = self._hypr_buf.split(b"\n")
        for line in lines:
            ev, _, arg = line.decode(errors="replace").partition(">>")
            if ev == "activewindow":
                self.window_class = arg.split(",", 1)[0]
                self.engine.reset()

    # ---------- output ----------

    def forward(self, code, value):
        # wtype's virtual keyboard and uinput are separate paths into the
        # compositor; leave a small gap so their events cannot overtake
        dt = time.monotonic() - self.last_emit
        if dt < GAP:
            time.sleep(GAP - dt)
        self.ui.write(E.EV_KEY, code, value)
        self.ui.syn()
        self.last_forward = time.monotonic()

    def emit(self, backspaces, text):
        # let the compositor consume what went through uinput first
        dt = time.monotonic() - self.last_forward
        if dt < GAP:
            time.sleep(GAP - dt)
        cmd = ["wtype"]
        for _ in range(backspaces):
            cmd += ["-k", "BackSpace"]
        if text:
            cmd.append(text)
        if len(cmd) > 1:
            subprocess.run(cmd, check=False)
            self.last_emit = time.monotonic()

    # ---------- state ----------

    def set_enabled(self, on):
        self.enabled = on
        self.engine.reset()
        state = "VI" if on else "EN"
        log("mode", state)
        try:
            with open(STATEFILE, "w") as f:
                f.write(state + "\n")
        except OSError:
            pass
        if self.cfg["notify"]:
            subprocess.Popen(
                ["notify-send", "-a", "Cakey", "-t", "800",
                 "-h", "string:x-canonical-private-synchronous:cakey",
                 "Tiếng Việt" if on else "English"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def active(self):
        return self.enabled and self.window_class not in self.cfg["exclude_classes"]

    # ---------- key handling ----------

    def _mods(self, group):
        return bool(self.held & group)

    def _hotkey_check_press(self, code):
        hk = self.cfg["toggle_hotkey"]
        if hk == "ctrl+shift":
            if code in CTRL | SHIFT:
                if self._mods(CTRL) and self._mods(SHIFT) \
                        and not (self.held - CTRL - SHIFT):
                    self.combo_armed = True
            else:
                self.combo_armed = False
        elif hk == "alt+z":
            if code == E.KEY_Z and self._mods(ALT) \
                    and not (self.held - ALT - {E.KEY_Z}):
                self.set_enabled(not self.enabled)
                return True
        return False

    def on_key(self, code, value):
        if value == 1:
            self.held.add(code)
            if self._hotkey_check_press(code):
                self.swallowed.add(code)
                return
        elif value == 0:
            self.held.discard(code)

        if value == 0:
            if code in self.swallowed:
                self.swallowed.discard(code)
            else:
                self.forward(code, 0)
            if self.combo_armed and code in CTRL | SHIFT:
                self.combo_armed = False
                self.set_enabled(not self.enabled)
            return

        if value == 2:  # kernel autorepeat
            if code not in self.swallowed:
                self.forward(code, 2)
                if code not in NEUTRAL and code not in CTRL | ALT | META:
                    self.engine.reset()
            return

        # key press
        chord = self._mods(CTRL) or self._mods(ALT) or self._mods(META)
        if code in LETTERS and not chord and self.active():
            ch = LETTERS[code]
            if self._mods(SHIFT) != self.capslock:
                ch = ch.upper()
            bs, text = self.engine.feed(ch)
            if bs == 0 and text == ch:
                self.forward(code, 1)
            else:
                self.swallowed.add(code)
                self.emit(bs, text)
            return

        self.forward(code, 1)
        if code == E.KEY_BACKSPACE and not chord:
            self.engine.backspace()
        elif code not in NEUTRAL and code not in CTRL | ALT | META:
            self.engine.reset()

    def _read_leds(self):
        # the compositor sets LEDs on our virtual keyboard; mirror them on the
        # physical ones and track Caps Lock
        try:
            for ev in self.ui.read():
                if ev.type == E.EV_LED:
                    if ev.code == E.LED_CAPSL:
                        self.capslock = bool(ev.value)
                    for d in self.keyboards.values():
                        try:
                            d.set_led(ev.code, ev.value)
                        except OSError:
                            pass
        except (BlockingIOError, OSError):
            pass

    # ---------- main loop ----------

    def run(self):
        self.set_enabled(self.enabled)
        self.scan()
        last_scan = time.monotonic()
        while True:
            if self.toggle_requested:
                self.toggle_requested = False
                self.set_enabled(not self.enabled)
            fds = list(self.keyboards) + list(self.mice) + [self.ui.fd]
            if self.hypr:
                fds.append(self.hypr)
            try:
                ready, _, _ = select.select(fds, [], [], 1.0)
            except InterruptedError:
                continue
            for fd in ready:
                if fd is self.hypr:
                    self._hypr_event()
                elif fd == self.ui.fd:
                    self._read_leds()
                elif fd in self.keyboards:
                    try:
                        for ev in self.keyboards[fd].read():
                            if ev.type == E.EV_KEY:
                                self.on_key(ev.code, ev.value)
                    except OSError:
                        self._drop(fd)
                elif fd in self.mice:
                    try:
                        for ev in self.mice[fd].read():
                            if ev.type == E.EV_KEY and ev.value == 1:
                                self.engine.reset()
                    except OSError:
                        self._drop(fd)
            now = time.monotonic()
            if now - last_scan > 2.0:
                last_scan = now
                self.scan()

    def close(self):
        for d in list(self.keyboards.values()):
            try:
                d.ungrab()
            except OSError:
                pass
        self.ui.close()


def _read_pid():
    try:
        with open(PIDFILE) as f:
            pid = int(f.read())
        os.kill(pid, 0)
        return pid
    except (OSError, ValueError):
        return None


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    cmd = argv[0] if argv else "run"
    os.makedirs(RUNTIME, exist_ok=True)

    if cmd in ("toggle", "vi", "en"):
        pid = _read_pid()
        if not pid:
            print("cakey is not running", file=sys.stderr)
            return 1
        sig = {"toggle": signal.SIGUSR1, "vi": signal.SIGUSR2,
               "en": signal.SIGHUP}[cmd]
        os.kill(pid, sig)
        return 0
    if cmd == "status":
        try:
            print(open(STATEFILE).read().strip() if _read_pid() else "OFF")
        except OSError:
            print("OFF")
        return 0
    if cmd != "run":
        print("usage: cakey [run|toggle|vi|en|status]", file=sys.stderr)
        return 2

    if _read_pid():
        print("cakey is already running", file=sys.stderr)
        return 1
    with open(PIDFILE, "w") as f:
        f.write(str(os.getpid()))

    d = Daemon(load_config())

    def on_toggle(*_):
        d.toggle_requested = True

    def on_vi(*_):
        d.enabled = False
        d.toggle_requested = True

    def on_en(*_):
        d.enabled = True
        d.toggle_requested = True

    def on_term(*_):
        raise SystemExit(0)

    signal.signal(signal.SIGUSR1, on_toggle)
    signal.signal(signal.SIGUSR2, on_vi)
    signal.signal(signal.SIGHUP, on_en)
    signal.signal(signal.SIGTERM, on_term)
    signal.signal(signal.SIGINT, on_term)
    try:
        d.run()
    finally:
        d.close()
        for p in (PIDFILE, STATEFILE):
            try:
                os.remove(p)
            except OSError:
                pass
    return 0
