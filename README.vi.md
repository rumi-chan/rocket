[English](README.md) · **Tiếng Việt**

<p align="center"><img src="assets/readme/rocket.webp" width="100%" alt="Rocket — lưới ảnh mùa hè trong phim giới thiệu ứng dụng"></p>

**Rocket** đưa Locket vào khay hệ thống Windows và thanh menu macOS. Bấm biểu tượng tên lửa để xem ảnh mới của bạn bè, thả cảm xúc hoặc nhắn riêng.

[**Tải Rocket v1.0.0**](https://github.com/rumi-chan/rocket/releases/latest) · [Bắt đầu](#bắt-đầu) · [Build từ mã nguồn](#build-từ-mã-nguồn) · [Báo lỗi](https://github.com/rumi-chan/rocket/issues)

> [!IMPORTANT]
> Rocket là ứng dụng độc lập, không liên kết với Locket Labs, Inc.

## Bắt đầu

Bạn cần tài khoản Locket và kết nối Internet. Tải gói ZIP cho máy của bạn và tệp `.sha256` cùng tên từ [Releases](https://github.com/rumi-chan/rocket/releases). Kiểm tra mã SHA-256 trước khi giải nén.

- **Windows x64** · Giải nén [`Rocket-1.0.0-Windows-x64.zip`](https://github.com/rumi-chan/rocket/releases/download/v1.0.0/Rocket-1.0.0-Windows-x64.zip) rồi chạy `rocket.exe`. Nếu chưa thấy tên lửa, hãy mở nhóm biểu tượng ẩn trên thanh tác vụ.
- **macOS 12+** · Giải nén [`Rocket-1.0.0-macOS-universal.zip`](https://github.com/rumi-chan/rocket/releases/download/v1.0.0/Rocket-1.0.0-macOS-universal.zip) rồi kéo `Rocket.app` vào Applications. Bản thử nghiệm cho Intel và Apple Silicon dùng chữ ký ad hoc và chưa được Apple notarize. Gatekeeper có thể chặn ứng dụng.

<details>
<summary>Kiểm tra SHA-256 trong thư mục tải về</summary>

**Windows · PowerShell** — lệnh phải trả về `True`.

```powershell
$zip = 'Rocket-1.0.0-Windows-x64.zip'
(Get-FileHash $zip -Algorithm SHA256).Hash -eq ((Get-Content "$zip.sha256") -split '\s+')[0]
```

**macOS · Terminal** — kết quả phải có chữ `OK`.

```sh
shasum -a 256 -c Rocket-1.0.0-macOS-universal.zip.sha256
```

Nếu mã không khớp, đừng mở tệp. Tải lại cả hai tệp từ cùng một bản phát hành.

</details>

Mở Rocket, nhập email hoặc số điện thoại và mật khẩu Locket. Rocket dùng lại phiên đăng nhập nếu còn hiệu lực. Để đổi ngôn ngữ, vào **Settings → Language → Tiếng Việt**.

**Bấm biểu tượng tên lửa** để mở Feed. Lăn chuột để xem từng ảnh hoặc chuyển sang **Lưới** để tìm bài cũ. Lọc theo bạn bè, chọn ảnh rồi trả lời. Bấm lại biểu tượng để ẩn cửa sổ. Feed vẫn cập nhật khi cửa sổ ẩn. Nhấp chuột phải vào ảnh để lưu hoặc sao chép.

## Chia sẻ ảnh

Chọn ảnh JPG, PNG hoặc WebP tối đa **10 MB**, mỗi chiều tối đa **4096 px**. Cắt ảnh thành hình vuông, thêm chú thích rồi chọn người nhận. Rocket chỉ hỗ trợ trò chuyện riêng và chưa cho phép đăng video.

**Windows và macOS** · Xem Feed và lưới ảnh, lọc theo bạn bè, xem hồ sơ, thả cảm xúc, nhắn riêng và đăng ảnh từ máy.

**Chỉ Windows** · Chụp webcam, phát video trong ứng dụng, widget, thông báo, trả lời nhanh và tự khởi động.

**Trên Windows**, bật **Widget trên desktop** rồi nhấn **Win+D** để xem ảnh ngay trên màn hình nền. Kéo chữ Rocket để di chuyển widget. Nhấp chuột phải vào ảnh để đổi kích thước hoặc chọn người đăng.

Ảnh mới chỉ cập nhật trên Feed, widget và huy hiệu ở khay hệ thống. Windows hiện thông báo khi có tin nhắn, cảm xúc hoặc lời mời kết bạn.

## Quyền riêng tư

Rocket không lưu mật khẩu. Refresh token nằm trong Windows Credential Manager hoặc macOS Keychain. Bật **Xem lén** để không gửi trạng thái đã xem ảnh hoặc đã đọc tin nhắn.

Widget và thông báo Windows mặc định tắt. Khi bật widget, người nhìn thấy desktop cũng thấy ảnh và chú thích. Nếu bật xem trước tin nhắn, nội dung có thể hiện trên màn hình khóa.

Đăng xuất có thể để lại ảnh trong `images/` và hồ sơ chưa mã hóa trong `users-*.json` cạnh `config.toml`. Thoát Rocket trước khi xóa bộ nhớ đệm. Khi [báo lỗi](https://github.com/rumi-chan/rocket/issues), hãy ghi phiên bản, hệ điều hành và cách tái hiện. Đừng đính kèm cấu hình, token, ảnh riêng tư hoặc `log.txt` chưa che thông tin cá nhân.

## Build từ mã nguồn

Dùng Rust 1.100 trở lên và chạy các lệnh từ thư mục gốc của repo. [`rocket`](crates/rocket) chứa giao diện [cpui](https://cpui.io), tác vụ nền và tích hợp hệ điều hành. [`locket-api`](crates/locket-api) xử lý giao tiếp với dịch vụ Locket.

<details>
<summary>Cấu hình Firebase cho người tự build</summary>

Bản trên GitHub Releases đã được cấu hình. Khi tự build, bạn có thể cấp cấu hình Firebase client qua biến môi trường trước khi chạy Cargo hoặc script đóng gói.

| Biến môi trường | Trường trong `config.toml` | Mục đích |
| --- | --- | --- |
| `ROCKET_FIREBASE_API_KEY` | `api_key` | Khóa API của ứng dụng client |
| `ROCKET_FIREBASE_PROJECT_ID` | `project_id` | ID dự án Firebase |
| `ROCKET_FIREBASE_IOS_BUNDLE_ID` | `ios_bundle_id` | Bundle ID nếu khóa yêu cầu |

Nếu thiếu khóa hoặc ID dự án lúc build, Rocket sẽ hướng dẫn bạn điền cấu hình trên máy. Tệp nằm ở `%LOCALAPPDATA%\Rocket\config.toml` trên Windows hoặc `~/Library/Application Support/Rocket/config.toml` trên macOS. Khi cả `api_key` và `project_id` trong tệp đều có giá trị, Rocket dùng toàn bộ cấu hình Firebase trong tệp. Nếu không, ứng dụng dùng bộ giá trị đã nhúng và không ghi chúng ra tệp khi lưu cài đặt.

Trong GitHub Actions, đặt ba biến trên ở **Repository secrets** và chọn **Run workflow → release** cho bản macOS phân phối. Không commit giá trị vào mã nguồn. Người có binary có thể đọc được cấu hình đã nhúng. Chỉ dùng thông tin client, tuyệt đối tránh nhúng khóa riêng, tài khoản dịch vụ hay token đăng nhập.

</details>

<details>
<summary>Windows x64 · MSVC</summary>

Cài Rust toolchain MSVC, Visual Studio Build Tools với C++ và Windows SDK.

```powershell
cargo test --locked --workspace
cargo build --locked --release -p rocket
```

Chạy `target\release\rocket.exe`. Build tự tạo icon từ SVG trong [assets](crates/rocket/assets).

</details>

<details>
<summary>macOS · Universal</summary>

Cài Xcode Command Line Tools, Rust qua rustup và `jq`.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo test --locked --workspace
bash scripts/package-macos.sh
```

[Script đóng gói](scripts/package-macos.sh) tạo ZIP và SHA-256 trong `target/`. [Workflow macOS](.github/workflows/macos.yml) cũng kiểm tra ứng dụng có thể khởi động trên runner.

</details>

### Kiểm tra trước khi push

Chạy `cargo fmt --all -- --check` và `cargo test --locked --workspace`. [Workflow quét thông tin nhạy cảm](.github/workflows/secrets.yml) kiểm tra lịch sử Git khi push hoặc mở và cập nhật pull request. Giữ cấu hình cục bộ và các tệp đã biên dịch ngoài Git.

## Giấy phép

Bản quyền © 2026 rumi.

Rocket áp dụng [GNU Affero General Public License, chỉ phiên bản 3](LICENSE) (`AGPL-3.0-only`). Giấy phép cho phép sử dụng thương mại. Nếu bạn sửa đổi Rocket và có người dùng tương tác từ xa với bản sửa đổi qua mạng, bạn phải thông báo rõ cho họ cách tải miễn phí mã nguồn tương ứng.
