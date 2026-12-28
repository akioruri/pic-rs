# pic-rs

**English** · [简体中文](README.zh.md) · [Downloads](https://github.com/akioruri/pic-rs/releases) · [Benchmarks](benchmarks/README.md) · [MIT](LICENSE)

Upload local images to a **GitHub repository** or **S3-compatible storage** and get URLs you can paste into Markdown. Pass multiple paths in one command or pipe the links into another tool.

```console
$ pic-rs "cover art.png" diagram.webp
https://cdn.example.com/images/cover%20art-3f9a1c2d.png
https://cdn.example.com/images/diagram-74b2ea10.webp
```

This example uses a custom CDN. Success means the backend accepted the write or matching content was already present. Your repository, bucket or CDN controls who can open the link.

This guide covers source version `0.2.0`. For older binaries, check available options with `pic-rs --help`.

## Install

The [GitHub Releases](https://github.com/akioruri/pic-rs/releases) workflow builds the following artifacts. Check the assets for your chosen release.

| Platform | Download | Setup |
| --- | --- | --- |
| macOS · Apple Silicon | `pic-rs-macos-arm64.tar.gz` | Extract `pic-rs` into a directory on your `PATH` |
| Windows · x86_64 | `pic-rs-windows-x86_64.exe` | Rename to `pic-rs.exe` and add its directory to `Path` |

To install from source, use Rust 1.94.1 or later and Cargo. Shell examples use a POSIX shell.

```sh
git clone https://github.com/akioruri/pic-rs.git
cd pic-rs
cargo install --path . --locked
pic-rs --version
```

To run from the checkout, use `cargo build --release --locked` and invoke `./target/release/pic-rs`.

## First upload

Create `.config/pic-rs/config.toml` in your home directory (`%USERPROFILE%\.config\pic-rs\config.toml` on Windows). Pick one configuration below and replace the example values. A [combined template](config.example.toml) is also available.

### GitHub

Choose a repository with an existing branch and a token with read and write access to its contents. If you want publicly accessible links, check that the repository and images are safe to share.

```toml
default_backend = "github"

[backends.github]
token = "YOUR_GITHUB_TOKEN"
repo = "owner/picture-bed"
branch = "main"
path = "images/"
```

Both `token` and `repo` are required. The optional `branch` defaults to `main`. The Contents API lookup targets this branch. A 404 triggers a create request. If the Git blob SHA matches the local content, the CLI returns the link immediately. Otherwise it updates the file using the remote SHA. Permission errors, rate limits and invalid lookup responses stop the upload. Example output is `https://raw.githubusercontent.com/owner/picture-bed/main/images/dot-7edb62f1.svg`.

### S3 and custom endpoints

Use an existing bucket and credentials that allow writes to the destination prefix. This example uploads through a custom endpoint and prints CDN links.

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

Supply a bucket, region and both credentials. The credentials can also come from the environment as described below. AWS Signature V4 uses `region` for signing. For standard AWS S3, omit `endpoint_url`. Without a CDN, omit `public_url_base`.

| Setting | URL for the key `images/dot-7edb62f1.svg` |
| --- | --- |
| Upload with the example endpoint | `https://storage.example.com/pictures/images/dot-7edb62f1.svg` |
| Upload without an endpoint | `https://pictures.s3.us-east-1.amazonaws.com/images/dot-7edb62f1.svg` |
| Output with the example CDN | `https://cdn.example.com/images/dot-7edb62f1.svg` |

`public_url_base` only changes the printed URL. The CLI appends the key directly, without inserting the bucket name. If omitted, the CLI prints the upload URL. Both base URLs accept HTTP(S) with an optional path and reject credentials, query strings and fragments. Use HTTPS for remote services. S3 uploads do not follow redirects.

### Run

```sh
pic-rs screenshot.png
pic-rs --config ./work.toml screenshot.png
pic-rs a.png "my photo.jpg" > urls.txt
pic-rs -- -cover.png
```

To print Markdown only when the upload succeeds, capture the URL first.

```sh
url=$(pic-rs diagram.png) && printf '![Architecture](%s)\n' "$url"
```

**Only after every upload succeeds** does the CLI print one URL per line to stdout in argument order. Configuration and upload errors go to stderr with exit code `1`. Invalid arguments return `2`.

### Concurrent S3 uploads

```sh
pic-rs -j 4 *.png
pic-rs --concurrency 2 a.png b.jpg c.webp
```

Set `concurrency = 4` in `[backends.s3]` to make it persistent. The command line takes precedence. Use `-j 1` to switch back to serial uploads for one command. Allowed values are **1–32**, default **1**. GitHub stays serial and rejects this option.

- Each slot handles one whole file, including reading, hashing, optional HEAD and PUT. A single file is never split across workers. Try four slots for small images and lower the limit for large files or tight memory budgets.
- On failure, the CLI stops assigning new files and waits for in-flight work. Completed writes remain on the server and stdout stays empty. With concurrency enabled, even files listed after the failed one may already have uploaded.
- Repeated arguments are processed separately. Concurrent HEAD requests for the same key can both miss. Use `-j 1` to prevent simultaneous writes to the same key within a batch.

## Configuration and file names

Use `-c` or `--config` to select a trusted file explicitly. Otherwise, the first existing file below wins. Configurations never merge, and a parse error stops the search.

1. `~/.config/pic-rs/config.toml`
2. `./.pic-rs.toml`
3. `./pic-rs.toml`

The last two paths are relative to the working directory. You can define both backends and set the top-level `default_backend` to `github` or `s3`.

**Credentials** can come from the environment. With the home configuration or an explicitly selected file, variables for the active backend override the fields below. You can omit the corresponding secrets from TOML. Auto-discovered working-directory configurations ignore these variables. Only pass trusted files to `--config` to avoid sending credentials to an unintended endpoint.

| Variable | Field |
| --- | --- |
| `PIC_RS_GITHUB_TOKEN` | `token` |
| `PIC_RS_S3_ACCESS_KEY_ID` | `access_key_id` |
| `PIC_RS_S3_SECRET_ACCESS_KEY` | `secret_access_key` |

Credentials in TOML are plaintext. Restrict read access and keep real configurations and unredacted logs out of commits and issue reports.

### Upload behavior

- **Prefixes** — Both backends default to an empty `path`. Use a relative directory such as `summer trip/`. A missing trailing slash is added automatically. The CLI preserves separators and percent-encodes special characters. A literal `%20` becomes `%2520`. Standalone `.` and `..` segments are rejected.
- **Names** — The CLI takes the local basename and inserts the first eight hexadecimal digits of the content's SHA-256 before the extension. Extensionless files keep no trailing dot. Renaming a file changes its key. Moving it between local directories keeps the key.
- **Repeated S3 uploads** — By default, each upload sends a PUT. With `skip_existing = true`, the CLI first sends HEAD and skips PUT only if the full digest matches the object’s `x-amz-meta-sha256` metadata. A 404, missing metadata or a mismatch triggers PUT. Other errors such as 403 stop the upload. Leave this off with write-only credentials. The short hash can collide and cannot guarantee overwrite protection.
- **Memory and privacy** — Each file is read into memory. GitHub writes also require Base64 encoding. S3 infers Content-Type from the extension and falls back to `application/octet-stream`. Images retain their original bytes, including embedded metadata.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| Local changes seem ignored | The home configuration takes priority. Check its `default_backend` |
| GitHub rejects an upload | Verify `owner/name`, branch existence, token access and branch protection |
| S3 redirects or rejects the signature | Check the region, system clock and final endpoint. Leave the bucket out of the endpoint |
| A returned link fails to load | Check read access and the CDN mapping to the bucket root. Output URLs carry no access signature |

## Performance

For 16 images of 64 KiB each on one simulated uplink, **four concurrent S3 uploads cut median wait time by 59%** compared with serial uploads.

| S3 concurrency | 1 (default) | 2 | 4 | 8 |
| --- | ---: | ---: | ---: | ---: |
| Median batch time | 1,160 ms | 616 ms | 476 ms | 479 ms |

Ten measured rounds per setting on an Apple M5 with a release build and a local server. All requests shared a simulated 20 Mbps uplink with 40 ms of additional round-trip delay per request. Actual results depend on file sizes, network conditions and service limits.

In a separate simulation, a matching `skip_existing = true` lookup cut a repeat 1 MiB upload from 469 ms to 50 ms. A miss raised the first upload to 515 ms. See [methodology and raw samples](benchmarks/README.md).

## Development and contributions

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 benchmarks/cli.py
python3 benchmarks/cli.py --parallel
```

The [backend trait](src/backend.rs) defines the upload interface. The [configuration loader](src/config.rs) finds settings and the [CLI](src/main.rs) selects the backend and collects URLs. Please include reproduction steps, relevant tests and any changes to both language versions with your pull request. [Bug reports](https://github.com/akioruri/pic-rs/issues) should include the platform, version and a redacted configuration.

<details>
<summary>Optional Windows GNU cross-build</summary>

Install the toolchain with `brew install mingw-w64` on macOS or `sudo apt-get install gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64` on Debian or Ubuntu. TLS uses rustls, so no separate OpenSSL setup is required.

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --locked --target x86_64-pc-windows-gnu
# target/x86_64-pc-windows-gnu/release/pic-rs.exe
```

</details>

[CI](.github/workflows/ci.yml) runs formatting checks, Clippy and tests on branch pushes and pull requests. Tests use local HTTP servers and dummy credentials on Linux, macOS and Windows. Linux also tests the minimum supported Rust version, 1.94.1.

The [release workflow](.github/workflows/release.yml) runs tests before building, links the Windows MSVC CRT statically and ad-hoc signs the macOS binary. It also supports manual builds. Pushing a `v*` tag publishes binaries to GitHub Releases.

## License

[MIT](LICENSE) © Akio Ruri
