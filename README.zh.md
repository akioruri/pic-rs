# pic-rs

[English](README.md) · **简体中文** · [下载](https://github.com/akioruri/pic-rs/releases) · [基准测试](benchmarks/README.md) · [MIT](LICENSE)

把本地图片上传到 **GitHub 仓库**或 **S3 兼容存储**，在终端拿到可粘贴到 Markdown 的链接。支持一次传入多个文件，也可以把输出交给脚本处理。

```console
$ pic-rs "封面 图.png" diagram.webp
https://cdn.example.com/images/%E5%B0%81%E9%9D%A2%20%E5%9B%BE-3f9a1c2d.png
https://cdn.example.com/images/diagram-74b2ea10.webp
```

上例使用自定义 CDN。上传成功表示后端已接受写入，或检测到内容相同并跳过写入，读者能否打开链接取决于仓库、存储桶或 CDN 的访问权限。

本文对应源码版本 `0.2.0`。使用旧版时，请先通过 `pic-rs --help` 核对可用选项。

## 安装

[GitHub Releases](https://github.com/akioruri/pic-rs/releases) 的发布工作流为以下平台构建文件。请以所选版本的附件为准。

| 平台 | 下载文件 | 使用方式 |
| --- | --- | --- |
| macOS · Apple Silicon | `pic-rs-macos-arm64.tar.gz` | 解压后将 `pic-rs` 放到 `PATH` 中 |
| Windows · x86_64 | `pic-rs-windows-x86_64.exe` | 重命名为 `pic-rs.exe`，将所在目录加入 `Path` |

也可以用 Rust 1.94.1 或更高版本和 Cargo 从源码安装。后续命令以 POSIX shell 为例。

```sh
git clone https://github.com/akioruri/pic-rs.git
cd pic-rs
cargo install --path . --locked
pic-rs --version
```

如果只想在仓库内运行，执行 `cargo build --release --locked`，然后使用 `./target/release/pic-rs`。

## 首次上传

在用户主目录下新建 `.config/pic-rs/config.toml`。Windows 对应 `%USERPROFILE%\.config\pic-rs\config.toml`。从下面两份配置中选一份，替换示例值。也可以参考 [完整示例](config.example.toml)。

### 用 GitHub 托管图片

准备一个已有分支的仓库和对该仓库内容有读写权限的令牌。需要公开展示图片时，请先确认仓库和图片适合公开。

```toml
default_backend = "github"

[backends.github]
token = "YOUR_GITHUB_TOKEN"
repo = "owner/picture-bed"
branch = "main"
path = "images/"
```

`token` 和 `repo` 必填。`branch` 默认为 `main`。程序通过 Contents API 查询目标分支的文件，查询返回 404 时尝试创建文件。已有文件的 Git blob SHA 与本地内容一致时直接返回链接，不一致时使用远端 SHA 更新。权限不足、限流或查询结果异常时停止上传。返回地址形如 `https://raw.githubusercontent.com/owner/picture-bed/main/images/dot-7edb62f1.svg`。

### 用 S3 或自定义端点

准备已有的存储桶和可写入目标前缀的密钥。以下示例通过自定义端点上传，返回 CDN 链接。

```toml
default_backend = "s3"

[backends.s3]
bucket = "pictures"
region = "us-east-1"
access_key_id = "YOUR_ACCESS_KEY_ID"
secret_access_key = "YOUR_SECRET_ACCESS_KEY"
endpoint_url = "https://storage.example.com"
public_url_base = "https://cdn.example.com"
path = "images/"
skip_existing = false
concurrency = 1
```

请提供桶名、区域和两项凭据。凭据也可通过下文的环境变量设置。`region` 用于 AWS SigV4 签名。使用 AWS S3 时通常可以删除 `endpoint_url`，没有 CDN 时删除 `public_url_base`。

| 配置 | 对象 `images/dot-7edb62f1.svg` 对应的地址 |
| --- | --- |
| 使用示例中的上传端点 | `https://storage.example.com/pictures/images/dot-7edb62f1.svg` |
| 省略上传端点 | `https://pictures.s3.us-east-1.amazonaws.com/images/dot-7edb62f1.svg` |
| 使用示例中的 CDN | `https://cdn.example.com/images/dot-7edb62f1.svg` |

`public_url_base` 只影响输出，程序会直接拼接对象键，不会自动加桶名。省略时返回上传地址。两个地址均可带路径，须使用 HTTP(S)，不能包含凭据、查询参数或片段。远程服务请用 HTTPS。S3 上传不跟随重定向。

### 运行

```sh
pic-rs screenshot.png
pic-rs --config ./work.toml screenshot.png
pic-rs a.png "my photo.jpg" > urls.txt
pic-rs -- -cover.png
```

将单张图片的链接变成 Markdown，上传失败时不生成图片标记。

```sh
url=$(pic-rs diagram.png) && printf '![架构图](%s)\n' "$url"
```

**全部成功后**才按参数顺序向标准输出写入链接，每行一个。配置或上传失败时返回 `1`，错误写入标准错误。命令行参数错误返回 `2`。

### S3 并发上传

```sh
pic-rs -j 4 *.png
pic-rs --concurrency 2 a.png b.jpg c.webp
```

在 `[backends.s3]` 中设置 `concurrency = 4` 可长期启用。命令行参数优先，`-j 1` 可临时恢复串行。取值为 **1–32**，默认 **1**。GitHub 始终串行，不接受此参数。

- 每个并发任务处理一个完整文件，包括读取、计算摘要、可选的 HEAD 和 PUT。单个文件不会拆分上传。多张小图可从 4 路开始，大文件或内存紧张时请调低并发数。
- 发生错误后停止分配新文件，等待已开始的任务结束。已写入的对象会保留，本次不输出任何链接。并发时，参数列表中排在失败文件之后的图片也可能已经上传。
- 重复参数会分别处理。相同对象的并发 HEAD 可能同时未命中，需要严格避免并行写入同一对象时请使用 `-j 1`。

## 配置与文件名

用 `-c` 或 `--config` 可直接指定可信配置。未指定时，程序按顺序读取第一个存在的文件。配置不会合并，解析失败也不会继续查找。

1. `~/.config/pic-rs/config.toml`
2. `./.pic-rs.toml`
3. `./pic-rs.toml`

后两项相对于当前工作目录。可以同时定义两个后端，用顶层的 `default_backend` 选择 `github` 或 `s3`。

**凭据**可以由环境变量提供。使用主目录配置或显式指定的可信配置时，当前后端的环境变量会覆盖相应字段，可以省略被覆盖的密钥。自动发现的工作目录配置不会读取这些变量。仅对可信文件使用 `--config`，以免把凭据发送到错误的端点。

| 环境变量 | 对应字段 |
| --- | --- |
| `PIC_RS_GITHUB_TOKEN` | `token` |
| `PIC_RS_S3_ACCESS_KEY_ID` | `access_key_id` |
| `PIC_RS_S3_SECRET_ACCESS_KEY` | `secret_access_key` |

写入配置文件的密钥以明文保存，请限制读取权限，不要提交真实配置或分享未脱敏的日志。

### 上传行为

- **路径**。两种后端的 `path` 默认都为空。目录前缀请写成 `相册 2026/`，使用相对路径，程序会自动补齐末尾的 `/`。程序保留路径分隔符并编码特殊字符。预先写入的 `%20` 会变成 `%2520`。不接受独立的 `.` 或 `..` 路径段。
- **命名**。仅取本地文件名，在扩展名前追加文件内容 SHA-256 的前 8 位十六进制字符。无扩展名时不会补点。改名会改变远端路径，单纯移动本地目录不会。
- **S3 重复上传**。默认直接 PUT。启用 `skip_existing = true` 后先 HEAD，仅当对象元数据 `x-amz-meta-sha256` 匹配完整摘要时跳过 PUT。对象不存在（404）、摘要缺失或不同都会写入。403 等错误会终止上传。只有写权限时请保留默认值。短哈希可能碰撞，请勿依赖它防止覆盖。
- **资源消耗**。程序整文件读入内存，GitHub 写入还会做 Base64 编码。S3 根据扩展名设置 Content-Type，未知类型使用 `application/octet-stream`。程序不压缩图片，也不会移除照片元数据。

## 常见问题

| 现象 | 先检查什么 |
| --- | --- |
| 修改项目配置后没有生效 | 用户主目录的配置优先级最高，检查其中的 `default_backend` |
| GitHub 上传失败 | 核对 `owner/name`、分支是否存在、令牌权限及分支保护规则 |
| S3 返回重定向或签名错误 | 核对区域、系统时间和最终端点，端点后无需再写桶名 |
| 上传成功但链接打不开 | 检查读取权限及 CDN 到桶根目录的映射，输出链接不带访问签名 |

## 性能

在同一条模拟上行链路上，上传 16 张 64 KiB 图片，**4 路并发比串行少等约 59%**。

| S3 并发数 | 1（默认） | 2 | 4 | 8 |
| --- | ---: | ---: | ---: | ---: |
| 整批中位耗时 | 1,160 ms | 616 ms | 476 ms | 479 ms |

测试使用 Apple M5、本地模拟服务和 Release 构建，每档测量 10 次。所有请求共享 20 Mbps 上行带宽，每次请求额外模拟 40 ms 往返延迟。实际效果取决于文件大小、网络和服务限流。

重传同一张 1 MiB 图片时，另一组模拟测试中 `skip_existing = true` 命中后耗时从 469 ms 降至 50 ms。首传则因额外查询增加到 515 ms。详见[测试方法与原始数据](benchmarks/README.md)。

## 开发与贡献

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 benchmarks/cli.py
python3 benchmarks/cli.py --parallel
```

[后端接口](src/backend.rs) 定义上传行为，[配置加载](src/config.rs) 负责查找配置，[命令行入口](src/main.rs) 负责选择后端与汇总输出。提交改动时请附上复现步骤、相关测试及必要的双语文档更新。欢迎[报告问题](https://github.com/akioruri/pic-rs/issues)，请注明平台、版本和脱敏配置。

<details>
<summary>可选：交叉编译 Windows GNU 版本</summary>

在 macOS 上使用 `brew install mingw-w64`，在 Debian 或 Ubuntu 上使用 `sudo apt-get install gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64` 安装工具链。项目使用 rustls 处理 TLS，无需单独配置 OpenSSL。

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --locked --target x86_64-pc-windows-gnu
# target/x86_64-pc-windows-gnu/release/pic-rs.exe
```

</details>

[持续集成](.github/workflows/ci.yml) 在分支推送和拉取请求时运行格式检查、Clippy，以及 Linux、macOS 和 Windows 测试。Linux 还会在最低支持版本 Rust 1.94.1 上运行测试。测试使用本地模拟服务和虚构凭据。

[发布工作流](.github/workflows/release.yml) 在构建前运行测试，Windows 使用 MSVC 并静态链接 CRT，macOS 使用 ad-hoc 签名。支持手动构建，推送 `v*` 标签时会将产物发布到 GitHub Releases。

## 许可证

[MIT](LICENSE) © Akio Ruri
