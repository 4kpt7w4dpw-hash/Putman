<div align="center">

<a href="https://4kpt7w4dpw-hash.github.io/Putman/"><img src="docs/img/hero-vi.jpg" alt="Kiểm thử API ngay trên máy. Gửi request, xem phản hồi và chạy collection ngay trên máy tính của bạn. Không cần đăng nhập."></a>

# PutMan

**Ứng dụng gọi và kiểm thử HTTP API, nhanh và gọn. Không cần tài khoản, dữ liệu nằm trên máy bạn.**

Lấy cảm hứng từ Postman. Viết bằng Rust.

[**Tải về**](https://4kpt7w4dpw-hash.github.io/Putman/) · [Tính năng](#tính-năng) · [Server riêng cho nhóm](#server-riêng-cho-nhóm) · [Dòng lệnh](#dòng-lệnh) · [English](README.md)

</div>

## Tải về

| Hệ máy | File |
|---|---|
| macOS, Apple Silicon | [PutMan-macos-arm64.dmg](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/PutMan-macos-arm64.dmg) |
| macOS, Intel | [PutMan-macos-x86_64.dmg](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/PutMan-macos-x86_64.dmg) |
| Windows, x86_64 | [putman-windows-x86_64.zip](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/putman-windows-x86_64.zip) |
| Linux, x86_64 | [putman-linux-x86_64.tar.gz](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/putman-linux-x86_64.tar.gz) |

**Mở lần đầu.** PutMan chưa có chứng chỉ nhà phát triển trả phí nên hệ điều hành có thể cảnh báo.

- **macOS:** kéo PutMan vào Applications, rồi chạy `xattr -cr /Applications/PutMan.app` trong Terminal.
- **Windows:** ở cửa sổ SmartScreen, chọn **More info**, rồi **Run anyway**.
- **Linux:** cài thư viện trước. Trên Ubuntu hoặc Debian: `sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2`

## Tính năng

**Request**
- Đủ các method thông dụng, kèm query param, path variable và header
- Body dạng JSON, text, form-data, URL-encoded, file nhị phân và GraphQL
- Xác thực Bearer, Basic, API key, Digest, OAuth 1.0, OAuth 2.0, JWT và AWS Signature
- Phản hồi được định dạng dễ đọc, kèm status, thời gian, dung lượng, header và cookie
- Sinh code mẫu cho cURL, JavaScript, Python, Go, Java, C# và Rust

**Collection và biến**
- Collection có thư mục lồng nhau, tìm kiếm và kéo thả để sắp xếp
- Biến theo environment, collection và global, viết dạng `{{ten_bien}}`
- Vault giữ khoá và token, tách khỏi collection

**Kiểm thử**
- Script JavaScript trước và sau request, dùng API `pm.*` quen thuộc
- Collection Runner chạy nhiều lượt, nhận file dữ liệu, xuất báo cáo JSON, JUnit và HTML

**Mang dữ liệu cũ sang**
- Nhập từ Postman, OpenAPI 3, HAR, Bruno và cURL
- Xuất ra Postman v2.1 và OpenAPI 3

## Server riêng cho nhóm

PutMan chạy độc lập trên máy bạn. Khi cần làm việc chung, bạn cài **putman-server** lên máy chủ của mình. Collection của nhóm được lưu ở đó, không nằm trên dịch vụ của bên khác.

- Workspace chung cho collection và environment, tự động đồng bộ
- Phân quyền Owner, Editor, Viewer và mời người mới bằng mã
- Nhật ký hoạt động cho biết ai đã sửa gì
- Vault và environment "Local" không bao giờ được tải lên

Bạn cần Docker và một tên miền trỏ về máy chủ. HTTPS được cài tự động.

```bash
git clone https://github.com/4kpt7w4dpw-hash/Putman.git
cd Putman/putman-server
cp .env.example .env            # đặt PUTMAN_DOMAIN là tên miền của bạn
docker compose up -d --build
docker compose logs putman      # hiện mã để tạo tài khoản đầu tiên
```

Trong PutMan, bấm nút tài khoản ở góc trên bên phải, chọn **Create account** rồi nhập địa chỉ server. Xem thêm [hướng dẫn server](putman-server/README.md) về sao lưu, cấu hình và cách chạy không cần Docker.

## Dòng lệnh

```bash
putman run collection.json --env staging.json
putman run collection.json --reporter junit --out report.xml
```

Lệnh trả về mã lỗi khi có test không đạt, nên dùng được trong CI.

## Giấy phép

[MIT](LICENSE). PutMan phát triển tiếp từ mã nguồn MIT của h3ma209.

PutMan là dự án độc lập, không liên kết với Postman, Inc. và không được công ty này bảo trợ.
