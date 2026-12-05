#!/bin/sh
# Build và cài Cakey (bản Rust) cho người dùng hiện tại
set -e
cd "$(dirname "$0")"

id -nG | grep -qw input || echo "CẢNH BÁO: thêm user vào group input: sudo usermod -aG input $USER (rồi đăng nhập lại)"

cargo build --release
mkdir -p ~/.local/bin ~/.config/cakey ~/.config/systemd/user
# ghi file mới rồi đổi tên, để thay được cả khi cakey đang chạy
install -m755 target/release/cakey ~/.local/bin/.cakey.new
mv -f ~/.local/bin/.cakey.new ~/.local/bin/cakey
[ -f ~/.config/cakey/config.toml ] || cp contrib/config.toml ~/.config/cakey/
cp contrib/cakey.service ~/.config/systemd/user/
systemctl --user daemon-reload 2>/dev/null || true
echo "Đã cài ~/.local/bin/cakey"

# đang chạy bản cũ: khởi động lại bằng bản mới
if pgrep -x cakey >/dev/null; then
    if systemctl --user -q is-active cakey 2>/dev/null; then
        systemctl --user restart cakey
    else
        pkill -x cakey
        while pgrep -x cakey >/dev/null; do sleep 0.1; done
        if [ -n "$HYPRLAND_INSTANCE_SIGNATURE" ]; then
            hyprctl dispatch exec ~/.local/bin/cakey run >/dev/null
        else
            setsid -f ~/.local/bin/cakey run >/dev/null 2>&1
        fi
    fi
    echo "Đã khởi động lại cakey bằng bản mới"
else
    echo "Thêm vào hyprland.conf:  exec-once = ~/.local/bin/cakey run"
fi
