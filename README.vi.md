<div align="center">

<img src="crates/web/static/icon.svg" width="88" alt="">

# Hubbub

**Ứng dụng trò chuyện nơi mỗi người mang theo AI của mình.**<br>
Nhắn tin cá nhân và làm việc nhóm trong một, tự đặt trên máy chủ của bạn, viết hoàn toàn bằng Rust.

[![CI](https://github.com/trungvi123-1/hubbub/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/trungvi123-1/hubbub/actions/workflows/ci.yml)
[![Giấy phép: AGPL-3.0-or-later](https://img.shields.io/badge/gi%E1%BA%A5y_ph%C3%A9p-AGPL--3.0--or--later-7b2a2a)](LICENSE)
[![Rust 1.101](https://img.shields.io/badge/rust-1.101-7b2a2a?logo=rust)](rust-toolchain.toml)

[Tính năng](#tính-năng) · [Chạy thử](#chạy-thử) · [Cấu hình](#cấu-hình) · [Cách hoạt động](#cách-hoạt-động) · [Phát triển](#phát-triển) · [Tài liệu](#tài-liệu) · [English](README.md)

</div>

![Một nhóm chat, bên cạnh là câu trả lời riêng từ AI của người đang đọc](docs/images/chat.png)

Hubbub nhanh và gọn như một ứng dụng nhắn tin, lại có nhánh trả lời, kênh và lệnh như một công cụ làm việc nhóm. Có hai điểm khác biệt. Mỗi người gắn AI của riêng mình bằng API key của mình, nên không ai phải trả tiền thay ai. Và ai cũng thêm được tính năng vào cuộc trò chuyện, kể cả khi không biết lập trình.

## Tính năng

| Tính năng | Bạn có gì |
| --- | --- |
| **Trò chuyện** | Tin nhắn riêng, nhóm và kênh, có nhánh trả lời, cảm xúc, nhắc tên, ghim, sửa, chuyển tiếp và tin nhắn thoại |
| **Không gian** | Nhóm lớn, mỗi chủ đề một kênh, xếp theo mục bằng cách kéo thả. Có kênh riêng cho vài người |
| **Tìm kiếm** | Bộ lọc như `tu:@lan co:anh sau:2026-12-01`, và một nơi gom mọi lời nhắc tới bạn |
| **AI của riêng bạn** | Claude, OpenAI, Gemini, DeepSeek, Groq, OpenRouter, Ollama và mọi dịch vụ dùng chuẩn `chat/completions` |
| **Widget** | Cần gì cứ tả ngay trong chat, AI của bạn dựng tại chỗ, cả nhóm dùng chung |
| **Plugin** | Lệnh, nút bấm và thẻ tương tác chạy trong hộp cát WebAssembly. Có sẵn bảy cái |
| **Bot** | Tự trả lời trong nhóm: theo câu bạn viết sẵn, bằng AI của bạn, hoặc đúng giờ bạn hẹn. Không cần biết code |
| **Gọi điện** | Thoại, video và chia sẻ màn hình cho tối đa tám thiết bị, đi thẳng từ máy này sang máy kia, hoặc qua máy chủ của bạn khi mạng chặn đường thẳng |
| **Chat bí mật** | Mã hóa đầu cuối giữa hai thiết bị, tin nhắn có thể tự biến mất |
| **Tệp** | Tới 2 GB mỗi tệp, rớt mạng thì có mạng lại là tải tiếp |
| **Hẹn giờ** | Tin nhắn gửi vào lúc bạn chọn, và lời nhắc cho chính mình |
| **Trên mọi thiết bị** | Cài ngay từ trình duyệt trên điện thoại và máy tính, đóng rồi vẫn đổ chuông |
| **Đăng nhập** | Tên và mật khẩu, hoặc [Google](docs/deploy.md#signing-in-with-google) |
| **Giao diện** | Tiếng Anh và tiếng Việt, tám màu, sáng và tối |

<table>
<tr>
<td width="33%"><img src="docs/images/phone-list.png" alt="Danh sách cuộc trò chuyện trên điện thoại"></td>
<td width="33%"><img src="docs/images/phone-chat.png" alt="Cuộc trò chuyện có tin nhắn thoại"></td>
<td width="33%"><img src="docs/images/phone-secret.png" alt="Chat bí mật màu xanh đậm"></td>
</tr>
<tr>
<td align="center">Danh sách trò chuyện</td>
<td align="center">Tin nhắn thoại</td>
<td align="center">Chat bí mật</td>
</tr>
</table>

### Mọi chuyện của một nhóm nằm trong một không gian

![Một không gian với các kênh bên trái. Trong một kênh, bot trả lời khi có người hỏi bài tập](docs/images/space.png)

Bắt đầu từ mẫu cho bạn bè, lớp học hay đội nhóm, hoặc chuyển một nhóm đang có thành không gian: mọi người vẫn ở đó và không mất tin nào. Ai vào không gian là vào luôn mọi kênh mở.

### Tính năng do người dùng tự thêm

<img src="docs/images/widget.png" width="320" align="right" alt="Vòng quay có tên cả nhóm, làm ngay trong nhóm chat, hỏi trước khi gửi kết quả">

**Widget** nằm trong một tin nhắn. Gõ `/widget vòng quay có tên cả nhóm để chọn người trả tiền`, xem nó hiện dần ra, nhờ sửa bằng lời, ưng rồi mới gửi. Widget đọc được tin nhắn, trả lời, thả cảm xúc, ghim hoặc hỏi AI, và phải xin phép bạn trước. Chưa gắn AI thì có sẵn phiếu bầu, danh sách đăng ký, danh sách việc, đếm ngược và nhiều mẫu khác để điền vào.

**Plugin** thêm một lệnh vào mọi cuộc trò chuyện của bạn. Điền vào mẫu, tả cho AI làm, hoặc tự viết bằng [Rhai](https://rhai.rs) hay Rust. Plugin chỉ có những quyền bạn đã cho.

**Bot** ở trong nhóm như một người. Ghi sẵn “bài tập” thì trả lời trang 42, cho nó chào người mới vào, hoặc để nó chúc cả nhóm buổi sáng lúc bảy giờ. Bot mang theo plugin được nên không ai phải cài, còn lập trình viên có thể đặt chương trình của mình phía sau.

Đọc thêm trong hướng dẫn về [widget](docs/widgets.md), [plugin](docs/plugins.md) và [bot](docs/bots.md) (tiếng Anh).

### Mỗi người một AI

- `/ai câu hỏi` trả lời cho cả nhóm, `/catchup` kể riêng cho bạn những gì đã lỡ, `/suggest` soạn sẵn câu trả lời.
- Hỏi riêng AI về cuộc trò chuyện ở khung bên cạnh. Câu trả lời dẫn tới đúng tin nhắn gốc.
- Sửa lỗi, rút gọn, làm mềm hoặc dịch tin sắp gửi, và dịch tin của người khác.
- Quản trị viên quyết định AI, plugin và widget có được đọc từng cuộc trò chuyện hay không.

<br clear="right">

### Gọi điện và xưởng plugin

<table>
<tr>
<td width="50%"><img src="docs/images/call.png" alt="Cuộc gọi bốn người, một người đang nói"></td>
<td width="50%"><img src="docs/images/studio.png" alt="Xưởng plugin với các mẫu như phiếu bầu, danh sách việc, câu đố"></td>
</tr>
<tr>
<td>Tiếng và hình đi thẳng từ máy này sang máy kia và được mã hóa. Khi hai người gọi nhau, bốn hình nhỏ mà cả hai cùng thấy giúp chắc chắn không ai nghe lén.</td>
<td>Trong xưởng plugin, bạn chọn mẫu mình cần rồi điền vào chỗ trống. Làm xong dùng được ở mọi cuộc trò chuyện, và có thể chia sẻ cho cả máy chủ.</td>
</tr>
</table>

*Người trong ảnh là hư cấu. Câu trả lời ở ảnh đầu đến từ một AI giả.*

## Chạy thử

Bạn cần [Docker](https://docs.docker.com/get-docker/). Lần đầu phải biên dịch mọi thứ nên hơi lâu.

```sh
git clone https://github.com/trungvi123-1/hubbub.git
cd hubbub
cp .env.example .env          # rồi đặt POSTGRES_PASSWORD trong đó
docker compose up --build
```

Mở <http://localhost:8080> và tạo tài khoản. Muốn dùng AI thì gắn ở **Cài đặt › AI của bạn**. Đổi ngôn ngữ ở **Settings › Language**.

Muốn người khác vào được thì đặt Hubbub sau HTTPS, vì trình duyệt chỉ cho dùng micro, camera, thông báo và chat bí mật khi có HTTPS. [docs/deploy.md](docs/deploy.md) hướng dẫn cách làm, cùng với lưu trữ đám mây, gọi điện giữa các mạng khác nhau, đăng nhập bằng Google và sao lưu.

## Cấu hình

Mọi thứ đặt bằng biến môi trường. Dưới đây là những biến hay dùng, [`.env.example`](.env.example) giải thích đầy đủ.

| Biến | Mặc định | Để làm gì |
| --- | --- | --- |
| `HUBBUB_PUBLIC_URL` | `http://localhost:8080` | Địa chỉ mọi người gõ vào trình duyệt |
| `DATABASE_URL` | Docker Compose tự đặt | PostgreSQL 15 trở lên |
| `HUBBUB_SIGNUP_OPEN` | `true` | Người lạ có tự tạo tài khoản được không |
| `HUBBUB_TRUST_PROXY` | `false` | Bật khi Hubbub nằm sau một reverse proxy |
| `HUBBUB_MASTER_KEY` | tự tạo ở lần chạy đầu | Mã hóa API key của mọi người. Nhớ sao lưu |
| `HUBBUB_S3_BUCKET`, … | không có | Để tệp trên Amazon S3, Cloudflare R2, Backblaze B2, MinIO… |
| `HUBBUB_CALLS_THROUGH_SERVER` | `true` | Chuyển tiếp cuộc gọi khi các máy không nối thẳng với nhau được |

## Cách hoạt động

```mermaid
flowchart LR
    app["Ứng dụng web<br>Leptos, WebAssembly"] -- "HTTP" --> server["hubbub-server<br>axum"]
    server -- "WebSocket" --> app
    server --- db[("PostgreSQL")]
    server --- files[("Ổ đĩa hoặc S3")]
    server --- ai["AI của từng người"]
    server --- box["Hộp cát plugin<br>wasmi"]
    app <-. "gọi điện, WebRTC" .-> other["Các thiết bị khác"]
```

- **Một tệp chạy duy nhất** chứa máy chủ, ứng dụng web và hộp cát plugin. Ngoài nó chỉ cần PostgreSQL.
- **Không sót tin.** Mỗi cuộc trò chuyện đánh số các sự kiện, lưu cùng lúc với tin nhắn. Máy vừa mất mạng chỉ việc hỏi những số còn thiếu.
- **Nhiều máy chủ** chạy song song được mà không cần Redis hay hàng đợi, vì PostgreSQL chuyển sự kiện giữa chúng.
- **Nhóm đông.** Khi thử tải trên một máy tính bình thường, một nhóm có 100.000 thành viên với 1.000 thiết bị kết nối cùng lúc. [Số liệu và điều kiện thử](docs/architecture.md#large-groups) có trong tài liệu.

[docs/architecture.md](docs/architecture.md) giải thích những quyết định khó đoán ra từ mã.

## Phát triển

Bạn cần [Rust](https://rustup.rs). Đúng phiên bản sẽ tự cài, và lần chạy đầu tiên tải một bản PostgreSQL riêng để phát triển.

```sh
cargo xtask dev               # mọi thứ ở http://localhost:8080
cargo xtask test              # toàn bộ kiểm thử, với cơ sở dữ liệu riêng
cargo run -p hubbub-mock-llm  # một AI giả, để thử mà không tốn tiền
```

| Thư mục | Bên trong có gì |
| --- | --- |
| [`crates/protocol`](crates/protocol) | Những gì máy chủ và ứng dụng phải thống nhất: tin nhắn, sự kiện, giới hạn, câu chữ |
| [`crates/server`](crates/server) | Máy chủ: axum, PostgreSQL, thời gian thực, lưu trữ, AI, plugin |
| [`crates/web`](crates/web) | Ứng dụng: Leptos biên dịch sang WebAssembly, CSS thuần |
| [`crates/script-runner`](crates/script-runner) | Chạy plugin Rhai bên trong hộp cát |
| [`crates/plugin-sdk`](crates/plugin-sdk) | Để viết plugin bằng Rust, kèm một trò chơi làm [ví dụ](examples/plugin-rust) |
| [`plugins`](plugins) | Các plugin có sẵn |
| [`locales`](locales) | Bản dịch |

Báo lỗi, góp ý và gửi pull request đều được hoan nghênh. Trước khi gửi, bạn chạy `cargo xtask test` giúp nhé.

**Muốn thêm một ngôn ngữ,** chép `locales/vi.json`, dịch vế bên phải rồi thêm ngôn ngữ đó vào `Lang` trong `crates/protocol/src/lang.rs`. Trình biên dịch sẽ chỉ ra chỗ còn thiếu, và một bài kiểm thử tìm những câu chưa dịch.

## Tài liệu

Tài liệu chi tiết viết bằng tiếng Anh.

| Hướng dẫn | Nội dung |
| --- | --- |
| [Triển khai](docs/deploy.md) | HTTPS, Google, lưu trữ đám mây, gọi điện, thông báo, sao lưu |
| [Kiến trúc](docs/architecture.md) | Các phần ghép với nhau thế nào và vì sao |
| [Widget](docs/widgets.md) | Làm công cụ nhỏ ngay trong cuộc trò chuyện |
| [Plugin](docs/plugins.md) | Viết lệnh và thẻ, cùng mọi quyền mà plugin có thể xin |
| [Bot](docs/bots.md) | Tạo bot không cần code, và giao diện cho chương trình |
| [Bảo mật](SECURITY.md) | Hubbub bảo vệ gì, bằng cách nào, và báo lỗi bảo mật ở đâu |

## Cần biết

Hubbub còn non trẻ và chưa có ai bên ngoài đánh giá bảo mật. Chat bí mật dùng [vodozemac](https://github.com/matrix-org/vodozemac), thư viện đã được kiểm định của dự án Matrix, nhưng phần mã xung quanh là của riêng Hubbub.

Chưa có: ứng dụng trên các chợ ứng dụng, chat bí mật cho nhiều hơn hai thiết bị, cuộc gọi nhiều hơn tám thiết bị, và nhãn dán.

## Giấy phép

[AGPL-3.0-or-later](LICENSE). Bạn được dùng, sửa và mở cho người khác dùng. Ai sửa rồi cung cấp qua mạng thì phải chia sẻ phần sửa đó.
