<p align="center"><img src="crates/web/static/icon.svg" width="96" alt=""></p>

<h1 align="center">Hubbub</h1>

<p align="center">Ứng dụng trò chuyện viết bằng Rust, nơi mỗi người mang theo AI của mình.<br><a href="README.md">English</a></p>

Hubbub là máy chủ và ứng dụng web mã nguồn mở. Nó nhanh và gọn như Telegram, có nhánh trả lời, kênh và lệnh như Slack. Điểm khác biệt: mỗi người tự gắn AI của mình bằng API key riêng, và ai cũng thêm được tính năng bằng plugin, kể cả khi không biết lập trình.

![Một nhóm chat với câu trả lời riêng của AI ở bên cạnh](docs/images/chat.png)

<img src="docs/images/widget.png" width="560" alt="Vòng quay làm ngay trong nhóm chat, hỏi trước khi gửi kết quả">

![Xưởng plugin với một plugin đang chạy thử](docs/images/studio.png)

Người trong ảnh là hư cấu, câu trả lời bên phải đến từ AI giả dùng để kiểm thử.

## Làm được gì

**Trò chuyện.** Tin nhắn riêng, nhóm và kênh. Nhánh trả lời, trích dẫn, thả cảm xúc, nhắc tên, ghim, sửa, chuyển tiếp, tin nháp theo từng cuộc trò chuyện, tin nhắn thoại, dấu đã xem, đang gõ và trạng thái trực tuyến. Viết bây giờ rồi hẹn giờ gửi, hoặc để lại lời nhắc cho chính mình. Tệp tới 2 GB, rớt mạng giữa chừng thì có mạng lại là tải tiếp. Tìm kiếm có bộ lọc như `tu:@lan co:anh sau:2026-12-01`. Một nơi gom mọi lời nhắc tới bạn. Các thiết bị luôn khớp nhau, máy mất mạng khi vào lại sẽ bù đủ tin. Đăng nhập bằng tên và mật khẩu, hoặc [bằng Google](docs/deploy.md#signing-in-with-google).

**Gọi điện.** Gọi thoại và gọi video tối đa tám thiết bị, chia sẻ màn hình, vừa gọi vừa nhắn tin. Tiếng và hình đi thẳng từ máy này sang máy kia. Khi hai người gọi nhau, bốn hình nhỏ giúp chắc chắn không ai nghe lén.

**Chat bí mật.** Mã hoá đầu cuối giữa hai thiết bị, tin nhắn và tệp có thể tự biến mất sau khi đọc. Máy chủ chỉ chuyển giúp thứ mà nó không mở được, xong là quên.

**Trên mọi thiết bị.** Cài Hubbub ngay từ trình duyệt là dùng như một ứng dụng bình thường trên điện thoại và máy tính. Đóng ứng dụng rồi vẫn đổ chuông và báo tin mới.

**AI của riêng bạn.** Gắn Claude, OpenAI, Gemini, Groq, OpenRouter hoặc máy chủ nào nói cùng ngôn ngữ đó, chẳng hạn Ollama. Ai dùng key của người nấy, không ai phải trả tiền thay ai.

- `/ai câu hỏi` trả lời cho cả nhóm, `/catchup` kể riêng cho bạn những gì đã lỡ, `/suggest` soạn sẵn câu trả lời.
- Hỏi riêng AI về cuộc trò chuyện ở khung bên cạnh. Câu trả lời dẫn tới đúng tin nhắn gốc.
- Sửa lỗi, rút gọn, làm mềm hoặc dịch tin sắp gửi. Dịch tin của người khác.
- Quản trị viên quyết định AI, plugin và widget có được đọc cuộc trò chuyện hay không.

**Widget.** Cần gì cứ tả ngay trong chat, chẳng hạn `/widget vòng quay có tên cả nhóm để chọn người trả tiền`, AI của bạn sẽ dựng nó tại chỗ. Bạn thấy widget hiện dần ra, nhờ sửa bằng lời, ưng rồi mới gửi. Cả nhóm dùng chung một widget và thấy thay đổi ngay, không ai phải cài gì. Widget làm việc được với cả tin nhắn: đọc, trả lời, thả cảm xúc, ghim, gửi hình, hỏi AI, và phải xin phép bạn trước. Chưa gắn AI thì có sẵn phiếu bầu, danh sách đăng ký, danh sách việc, gom món, đếm ngược, bảng điểm, đố vui để điền vào. Tin nhắn nào cũng biến thành widget được: “Phở, bún hay cơm tấm?” thành phiếu bầu có ba lựa chọn.

**Plugin.** Mỗi plugin là một tệp nhỏ, thêm lệnh, nút bấm và thẻ tương tác. Có sẵn bảy cái: bình chọn, danh sách việc, chia tiền, xúc xắc, cờ ca-rô, điểm danh sự kiện và dịch nhanh. Muốn có cái của mình thì mở xưởng plugin rồi điền vào mẫu có sẵn, tả điều bạn muốn cho AI làm, hoặc tự viết bằng [Rhai](https://rhai.rs) hay Rust. Plugin chạy trong hộp cát WebAssembly và chỉ có những quyền bạn đã cho.

**Tệp trên đám mây.** Ảnh và tệp lưu ở bất kỳ kho nào tương thích S3: Amazon S3, Cloudflare R2, Backblaze B2, MinIO. Không có kho thì tệp nằm trên ổ đĩa của máy chủ.

**Ngôn ngữ và giao diện.** Hiện có tiếng Anh và tiếng Việt, tám màu, sáng và tối, bong bóng hoặc dòng gọn.

## Chạy thử

Bạn cần [Docker](https://docs.docker.com/get-docker/).

```sh
cp .env.example .env       # rồi đặt POSTGRES_PASSWORD trong đó
docker compose up --build
```

Mở <http://localhost:8080> và tạo tài khoản. Sau đó gắn AI ở **Settings › Your AI**. Đổi sang tiếng Việt ở **Settings › Language**.

[docs/deploy.md](docs/deploy.md) hướng dẫn đưa lên máy chủ thật với HTTPS, lưu trữ đám mây, gọi điện giữa các mạng khác nhau và sao lưu.

## Phát triển

Bạn cần [Rust](https://rustup.rs). Đúng phiên bản sẽ tự cài, và lần chạy đầu tiên tải một bản PostgreSQL riêng để phát triển. Muốn thử AI mà không tốn tiền thì chạy thêm `cargo run -p hubbub-mock-llm`, một AI giả.

```sh
cargo xtask dev            # mọi thứ ở http://localhost:8080
cargo xtask test           # toàn bộ kiểm thử, với cơ sở dữ liệu riêng
cargo xtask web            # đóng gói ứng dụng web vào dist/ cho bản phát hành
```

[docs/architecture.md](docs/architecture.md) giải thích các phần ghép với nhau thế nào và vì sao. [docs/widgets.md](docs/widgets.md) là hướng dẫn làm widget, [docs/plugins.md](docs/plugins.md) là hướng dẫn viết plugin.

## Chưa có

Ứng dụng trên các chợ ứng dụng, chat bí mật cho nhiều hơn hai thiết bị, cuộc gọi nhiều hơn tám thiết bị, nhãn dán, và bình chọn hay widget trong chat bí mật.

## Giấy phép

[AGPL-3.0-or-later](LICENSE). Bạn được dùng, sửa và mở cho người khác dùng. Ai sửa rồi cung cấp qua mạng thì phải chia sẻ phần sửa đó.
