mod support;

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};
use support::with_server;

const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const OK: &str = "200 OK\r\nContent-Length: 0\r\n\r\n";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "pic-rs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.PNG"), b"abc").unwrap();
        fs::write(dir.join("b #.jpg"), b"abc").unwrap();
        Self(dir)
    }

    fn cli(&self, config: &str) -> Command {
        fs::write(self.0.join(".pic-rs.toml"), config).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pic-rs"));
        cmd.current_dir(&self.0)
            .env("HOME", &self.0)
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .env_remove("PIC_RS_GITHUB_TOKEN")
            .env_remove("PIC_RS_S3_ACCESS_KEY_ID")
            .env_remove("PIC_RS_S3_SECRET_ACCESS_KEY")
            .args(["--config", ".pic-rs.toml"]);
        cmd
    }

    fn s3(&self, endpoint: &str, options: &str) -> Command {
        let mut cmd = self.cli(&format!(
            r#"
default_backend = "s3"
[backends.s3]
bucket = "photos"
region = "us-east-1"
access_key_id = "overridden"
endpoint_url = "{endpoint}/s3%20proxy/"
public_url_base = "https://cdn.example.com/files/"
path = "my images"
{options}
"#
        ));
        cmd.env("PIC_RS_S3_ACCESS_KEY_ID", "demo")
            .env("PIC_RS_S3_SECRET_ACCESS_KEY", "fake");
        cmd
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn failure(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn signed_puts_preserve_order_mime_hash_and_encoded_paths() {
    let (out, requests) = with_server(&[OK, OK], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "")
            .args(["a.PNG", "b #.jpg"])
            .output()
            .unwrap()
    });
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "https://cdn.example.com/files/my%20images/a-ba7816bf.PNG\nhttps://cdn.example.com/files/my%20images/b%20%23-ba7816bf.jpg\n"
    );
    assert_eq!(requests.len(), 2);
    for (req, (name, mime)) in requests.iter().zip([
        ("a-ba7816bf.PNG", "image/png"),
        ("b%20%23-ba7816bf.jpg", "image/jpeg"),
    ]) {
        assert_eq!(
            req.line,
            format!("PUT /s3%20proxy/photos/my%20images/{name} HTTP/1.1")
        );
        assert_eq!(req.body, b"abc");
        assert_eq!(req.headers["content-type"], mime);
        assert_eq!(req.headers["x-amz-content-sha256"], SHA);
        assert_eq!(req.headers["x-amz-meta-sha256"], SHA);
        let auth = &req.headers["authorization"];
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=demo/"));
        assert!(auth.contains(
            "SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-meta-sha256"
        ));
    }
}

#[test]
fn optional_lookup_skips_only_matching_full_digest() {
    for (reply, puts) in [
        (format!("200 OK\r\nx-amz-meta-sha256: {SHA}\r\n\r\n"), 0),
        (
            "200 OK\r\nx-amz-meta-sha256: ba7816bf\r\n\r\n".to_string(),
            1,
        ),
        (OK.to_string(), 1),
        ("404 Missing\r\n\r\n".to_string(), 1),
    ] {
        let (out, requests) = with_server(&[&reply, OK], |base| {
            let dir = Fixture::new();
            dir.s3(&base, "skip_existing = true")
                .arg("a.PNG")
                .output()
                .unwrap()
        });
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            out.stdout,
            b"https://cdn.example.com/files/my%20images/a-ba7816bf.PNG\n"
        );
        assert_eq!(requests.len(), 1 + puts);
        assert!(requests[0].line.starts_with("HEAD "));
        assert!(requests[0].headers["authorization"].contains("Credential=demo/"));
        assert_eq!(
            requests[0].headers["x-amz-content-sha256"],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        if puts == 1 {
            assert_eq!(
                requests[1].line,
                requests[0].line.replacen("HEAD", "PUT", 1)
            );
        }
    }
}

#[test]
fn head_denied_never_writes() {
    let (out, requests) = with_server(&["403 Forbidden\r\n\r\n"], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "skip_existing = true")
            .arg("a.PNG")
            .output()
            .unwrap()
    });
    assert!(failure(&out).contains("403"));
    assert_eq!(requests.len(), 1);
    assert!(requests[0].line.starts_with("HEAD "));
}

#[test]
fn batch_stops_at_failure_and_hides_server_body() {
    let (out, requests) = with_server(&[OK, "503 Error\r\n\r\nPRIVATE"], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "")
            .args(["a.PNG", "b #.jpg", "a.PNG"])
            .output()
            .unwrap()
    });
    let err = failure(&out);
    assert!(
        err.contains("503") && err.contains("b #.jpg") && !err.contains("PRIVATE"),
        "{err}"
    );
    assert_eq!(requests.len(), 2);
}

#[test]
fn malformed_config_does_not_echo_the_token() {
    let dir = Fixture::new();
    let output = dir
        .cli("default_backend='github'\n[backends.github]\ntoken='PRIVATE\n")
        .arg("a.PNG")
        .output()
        .unwrap();
    let err = failure(&output);
    assert!(err.contains("第 3 行") && !err.contains("PRIVATE"), "{err}");
}

#[test]
fn invalid_options_fail_before_any_upload() {
    let dir = Fixture::new();
    for option in ["skip_existing='true'", "skip_existing=1"] {
        let out = dir
            .s3("https://example.invalid", option)
            .arg("missing.png")
            .output()
            .unwrap();
        assert!(failure(&out).contains("skip_existing"));
    }
    for (repo, path) in [
        ("foo/bar", "a/../b"),
        ("foo/bar", "/images"),
        ("foo/bar", "a/./b"),
        ("../foo", ""),
        ("owner/repo?ref=other", ""),
    ] {
        let config =
            format!("default_backend='github'\n[backends.github]\nrepo='{repo}'\npath='{path}'");
        let out = dir
            .cli(&config)
            .env("PIC_RS_GITHUB_TOKEN", "demo")
            .arg("missing.png")
            .output()
            .unwrap();
        let err = failure(&out);
        assert!(
            !err.contains("token") && !err.contains("missing.png"),
            "{err}"
        );
    }
}

#[cfg(unix)]
#[test]
fn only_home_or_explicit_config_can_use_environment_credentials() {
    let dir = Fixture::new();
    let config = "default_backend='github'\n[backends.github]\nrepo='owner/name'";
    fs::write(dir.0.join(".pic-rs.toml"), config).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_pic-rs"));
    command
        .current_dir(&dir.0)
        .env("HOME", &dir.0)
        .env("PIC_RS_GITHUB_TOKEN", "demo")
        .arg("missing.png");
    assert!(failure(&command.output().unwrap()).contains("token"));
    let home = dir.0.join(".config/pic-rs");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), config).unwrap();
    assert!(failure(&command.output().unwrap()).contains("missing.png"));
}

#[test]
fn redirects_do_not_forward_signed_uploads() {
    let (out, requests) = with_server(&["307 Redirect\r\nLocation: /elsewhere\r\n\r\n"], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "").arg("a.PNG").output().unwrap()
    });
    assert!(failure(&out).contains("307"));
    assert_eq!(requests.len(), 1);
}

#[test]
fn example_config_loads_for_both_backends() {
    let dir = Fixture::new();
    for backend in ["github", "s3"] {
        let config = include_str!("../config.example.toml").replace(
            "default_backend = \"github\"",
            &format!("default_backend = \"{backend}\""),
        );
        let out = dir.cli(&config).arg("missing.png").output().unwrap();
        assert!(failure(&out).contains("missing.png"));
    }
}

#[test]
fn empty_environment_credential_does_not_fall_back_to_file() {
    let dir = Fixture::new();
    let output = dir
        .cli(include_str!("../config.example.toml"))
        .env("PIC_RS_GITHUB_TOKEN", " ")
        .arg("missing.png")
        .output()
        .unwrap();
    let error = failure(&output);
    assert!(error.contains("PIC_RS_GITHUB_TOKEN"));
    assert!(!error.contains("YOUR_GITHUB_TOKEN"));
}

#[test]
fn concurrency_requires_s3_and_a_bounded_integer() {
    let dir = Fixture::new();
    for invalid in ["0", "-1", "33", "1.5", "'4'", "true"] {
        let output = dir
            .s3("http://127.0.0.1:1", &format!("concurrency = {invalid}"))
            .arg("missing.png")
            .output()
            .unwrap();
        assert!(failure(&output).contains("concurrency"));
    }
    for invalid in ["0", "33", "abc"] {
        let output = dir
            .s3("http://127.0.0.1:1", "")
            .args(["-j", invalid, "missing.png"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    let output = dir
        .cli(include_str!("../config.example.toml"))
        .args(["--concurrency", "2", "missing.png"])
        .output()
        .unwrap();
    assert!(failure(&output).contains("仅适用于 S3"));
}

#[test]
fn parallel_failure_stops_the_queue_without_printing_urls() {
    let (out, requests) = with_server(&["503 Error\r\n\r\n", "503 Error\r\n\r\n"], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "concurrency = 2")
            .args(["a.PNG", "b #.jpg", "a.PNG", "b #.jpg"])
            .output()
            .unwrap()
    });
    assert!(failure(&out).contains("503"));
    assert!((1..=2).contains(&requests.len()));

    let (out, requests) = with_server(&["503 Error\r\n\r\n"], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "concurrency = 8")
            .args(["-j", "1", "a.PNG", "b #.jpg"])
            .output()
            .unwrap()
    });
    assert!(failure(&out).contains("503"));
    assert_eq!(requests.len(), 1);
}

#[test]
fn parallel_head_hits_keep_input_order_and_duplicate_urls() {
    let hit = format!("200 OK\r\nx-amz-meta-sha256: {SHA}\r\n\r\n");
    let (out, requests) = with_server(&[&hit, &hit, &hit], |base| {
        let dir = Fixture::new();
        dir.s3(&base, "skip_existing = true")
            .args(["-j", "32", "a.PNG", "b #.jpg", "a.PNG"])
            .output()
            .unwrap()
    });
    assert!(out.status.success(), "{out:?}");
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|req| req.line.starts_with("HEAD ")));
    let a = "https://cdn.example.com/files/my%20images/a-ba7816bf.PNG";
    let b = "https://cdn.example.com/files/my%20images/b%20%23-ba7816bf.jpg";
    assert_eq!(out.stdout, format!("{a}\n{b}\n{a}\n").as_bytes());
}
