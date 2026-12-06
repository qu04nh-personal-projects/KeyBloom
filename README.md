# KeyBloom (by qu04nh)

Tiện ích Windows để đổi phím, tạo phím tắt toàn hệ thống và điều khiển taskbar. Giao diện mới dùng **C# + WPF**; biểu tượng, menu khay hệ thống và thông báo dùng Windows Forms NotifyIcon.

## Chạy bản WPF

Cần .NET SDK có hỗ trợ Windows Desktop. Chạy từ thư mục dự án:

```powershell
dotnet run --project .\KeyboardManager.Wpf\KeyboardManager.Wpf.csproj
```

Hoặc tạo bản phát hành:

```powershell
dotnet publish .\KeyboardManager.Wpf\KeyboardManager.Wpf.csproj -c Release -r win-x64 --self-contained true
```

`config.toml` nằm cạnh ứng dụng. Đóng cửa sổ sẽ thu nhỏ ứng dụng xuống khay hệ thống; nhấn phải biểu tượng để mở menu. Đóng ứng dụng bằng lệnh **Exit** trong menu để taskbar được khôi phục.

## Cấu hình

- `[[remap]]`: `from` và `to` là tên phím như `CapsLock`, `Esc`, `F5`, `Numpad1`.
- `[[hotkey]]`: `keys` là tổ hợp như `Ctrl+Alt+T`.
- `action`: `toggle_taskbar`, `toggle_autohide`, `reload`, `quit`, hoặc `run:<command>`.

Có thể sửa các mục trong cửa sổ rồi bấm **Save & apply**, hoặc sửa file trực tiếp và chọn **Reload**. Bấm trái biểu tượng khay để mở cài đặt; menu chuột phải có lệnh tạm dừng, taskbar, tải lại cấu hình và thoát.

## Bản Rust cũ

Các tệp `Cargo.toml`, `src/` và `build.rs` là bản Rust trước đó, được giữ lại trong lúc chuyển đổi. Chạy bản cũ bằng `cargo run`.
