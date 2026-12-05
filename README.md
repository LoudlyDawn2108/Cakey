# Cakey

Bộ gõ tiếng Việt Telex cho Linux/Wayland, hoạt động **giống Unikey trên Windows**:
không có preedit (chữ gạch chân) như fcitx/ibus. Mỗi khi bạn gõ một phím làm thay
đổi chữ, Cakey gửi Backspace xóa phần cũ và gõ lại chữ có dấu ngay lập tức.

```
gõ:  t  i  e  e      n  g  s
màn: t  ti tie tiê   tiên tiêng tiếng
```

## Cách hoạt động

Cakey là một chương trình Rust native (một file nhị phân ~3.5MB, không cần runtime).

1. Cakey chiếm (grab) bàn phím thật qua `evdev`, nên compositor không nhận phím trực tiếp nữa.
2. Phím thường được chuyển nguyên vẹn sang một bàn phím ảo `uinput`.
3. Khi một phím làm đổi chữ (`s f r x j z`, `aa ee oo aw ow uw dd`, `w`…), phím đó bị nuốt.
   Cakey gửi N lần BackSpace rồi gõ đoạn chữ mới qua một bàn phím ảo Wayland
   (`zwp_virtual_keyboard_v1`) giữ sẵn trong process. Không phải chạy tiến trình
   ngoài nào, và keymap hầu như không phải đổi.
4. Nếu kết quả không phải âm tiết tiếng Việt hợp lệ (ví dụ `class`, `windows`, `fix`),
   Cakey trả lại đúng các phím đã gõ.

Mã nguồn:

- `src/telex.rs`: bộ chuyển Telex, kèm test
- `src/daemon.rs`: grab bàn phím, định tuyến phím, vòng lặp chính
- `src/vkbd.rs`: bàn phím ảo Wayland
- `src/config.rs`: đọc/ghi cấu hình
- `src/tray.rs`: biểu tượng khay hệ thống và menu

## Cài đặt (Arch + Hyprland)

```sh
sudo pacman -S rust libnotify
sudo usermod -aG input $USER   # nếu chưa có, rồi đăng nhập lại
./install.sh
```

Thêm vào `~/.config/hypr/hyprland.conf`:

```
exec-once = ~/.local/bin/cakey run
bind = SUPER, Z, exec, ~/.local/bin/cakey toggle   # tùy chọn
```

(Hoặc dùng `systemctl --user enable --now cakey` nếu session của bạn đã export
`WAYLAND_DISPLAY`/`HYPRLAND_INSTANCE_SIGNATURE` cho systemd, ví dụ khi dùng uwsm.)

### Cập nhật

Sau khi sửa code (hoặc `git pull`), chạy lại:

```sh
./install.sh
```

Script build lại, thay file `~/.local/bin/cakey`, và nếu Cakey đang chạy thì tự tắt bản
cũ rồi chạy bản mới. Cấu hình `~/.config/cakey/config.toml` của bạn được giữ nguyên.

## Sử dụng

| Phím | Kết quả | | Phím | Kết quả |
|---|---|---|---|---|
| `s` | sắc á | | `aa` | â |
| `f` | huyền à | | `aw` | ă |
| `r` | hỏi ả | | `ee` | ê |
| `x` | ngã ã | | `oo` | ô |
| `j` | nặng ạ | | `ow` | ơ |
| `z` | xóa dấu | | `uw`, `w` | ư |
| | | | `dd` | đ |

- Gõ lặp phím để hủy: `ass` → `as`, `aaa` → `aa`, `ww` → `w`.
- Có thể bỏ dấu ở cuối từ: `tiengs` → `tiếng`, `nguoiwf` → `người`, `tama` → `tâm`.
- Sửa lại chữ đã gõ: đưa con trỏ về ngay sau chữ đó bằng phím ←/→ hoặc Backspace rồi gõ
  tiếp. Ví dụ gõ `cos gif`, nhấn ← 3 lần rồi gõ `f` → `cò gì`.
- Xóa bớt chữ cái thì dấu tự chuyển về đúng chỗ như Unikey: `khoản` + ⌫ → `khỏa`,
  gõ tiếp `i` sau ⌫ nữa → `khỏi`.
- Từ không có nguyên âm vẫn giữ `đ` để gõ tắt: `ddc` → `đc`, `ddt` → `đt`.
- Gõ nhầm làm chữ bị trả về dạng phím thô thì Backspace sẽ bỏ phím gõ cuối và hiện lại
  chữ trước đó (giống bàn phím Samsung): `dduowcjd` + ⌫ → `được`,
  `khoogn` + ⌫⌫ → `khô`.
- Mặc định đặt dấu kiểu cũ (`hòa`, `thủy`). Đặt `modern_tone = true` để có `hoà`, `thuỷ`.

Chuyển Việt/Anh: nhấn rồi thả **Ctrl+Shift** (như Unikey), hoặc dùng các lệnh:

```sh
cakey toggle | cakey vi | cakey en | cakey status   # status in ra VI / EN / OFF
```

### Biểu tượng trên khay hệ thống

Cakey hiện biểu tượng **V** (đỏ, tiếng Việt) hoặc **E** (xám, tiếng Anh) trên khay
hệ thống (Caelestia, waybar, ... bar nào hỗ trợ StatusNotifierItem đều được).

- Nhấn trái: chuyển Việt/Anh.
- Nhấn phải: menu cài đặt gồm kiểu đặt dấu, phím chuyển, Backspace trả lại chữ, thông báo,
  bật tiếng Việt khi khởi động, mở/tải lại file cấu hình, thoát.

Thay đổi trong menu có hiệu lực ngay và được lưu vào file cấu hình (giữ nguyên chú thích).
Sửa file bằng tay thì chọn "Tải lại cấu hình". Không muốn có biểu tượng thì đặt `tray = false`.

`$XDG_RUNTIME_DIR/cakey/state` chứa `VI`/`EN`, có thể đưa vào waybar.

Cấu hình nằm ở `~/.config/cakey/config.toml` (xem `contrib/config.toml`).

## Ghi chú

- Cakey nhớ đoạn chữ gõ từ lần click chuột/chuyển cửa sổ/Enter/phím ↑↓ Home End
  gần nhất, theo dõi con trỏ qua ← → Backspace Delete để biết chữ nằm ngay trước
  con trỏ. Sau khi click chuột thì không sửa được chữ đã có sẵn (Unikey cũng vậy).
  Giữ một phím đủ lâu để nó tự lặp (ví dụ giữ Backspace để xóa cả dòng) cũng vậy:
  ứng dụng tự lặp phím nên Cakey không biết đã xóa bao nhiêu chữ, nó bắt đầu lại từ đầu.
- Chạy chung được với input-remapper: Cakey bỏ qua bàn phím gốc và grab thiết bị
  `input-remapper … forwarded`.
- Ô có gợi ý tự động (thanh địa chỉ trình duyệt): giống Unikey, Cakey gõ 1 ký tự
  tạm để xóa phần gợi ý đang bôi đen, rồi mới xóa và gõ lại chữ. Mặc định chỉ bật
  cho trình duyệt (`autocomplete_fix` trong cấu hình).
- Hiện chỉ hỗ trợ layout bàn phím US.
- Compositor phải hỗ trợ `zwp_virtual_keyboard_v1` (Hyprland, Sway và các compositor wlroots đều có).
- Nếu bàn phím "đơ" vì lý do gì đó: tắt Cakey (`pkill -x cakey`) thì kernel tự trả lại bàn phím.

## Phát triển

```sh
cargo test                                  # test bộ Telex
CAKEY_DEBUG=1 cargo run --release           # log từng phím và thời gian gửi chữ
cargo run --release -- type "tiếng Việt"    # gõ thử chữ qua bàn phím ảo
```

`CAKEY_ONLY="<tên thiết bị>"` chỉ grab đúng một thiết bị (để test).
`CAKEY_RUNTIME_DIR` đổi chỗ lưu pid/state.

Chạy thử một loạt chuỗi phím qua đúng đường xử lý phím của daemon (`<` là Backspace),
không cần bàn phím thật:

```sh
printf 'khoanr<<i\ndduowcjd<\n' > /tmp/in.txt
CAKEY_SIM=/tmp/in.txt CAKEY_SIM_OUT=/tmp/out.txt cargo test --release sim -- --ignored
cat /tmp/out.txt   # khỏi / được
```
