use crate::backend::{
    Backend, UploadResult, client, config_get_str, directory, encode_path, http_error, send,
};
use crate::file::UploadFile;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use reqwest::{StatusCode, blocking::Client};
use sha1::{Digest, Sha1};

pub struct GitHubUploader {
    token: String,
    repo: String,
    branch: String,
    path: String,
    client: Client,
    api_base: String,
}

#[derive(serde::Deserialize)]
struct RemoteFile {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(serde::Serialize)]
struct Request<'a> {
    message: String,
    content: String,
    branch: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<String>,
}

impl Backend for GitHubUploader {
    fn upload(&self, file: UploadFile) -> UploadResult<String> {
        let (url, raw_url) = self.urls(&file.name)?;
        let lookup = self
            .client
            .get(&url)
            .header("Accept", "application/vnd.github.object+json")
            .bearer_auth(&self.token)
            .query(&[("ref", &self.branch)]);
        let response = send(lookup, "GitHub 查询文件")?;
        let sha = match response.status() {
            StatusCode::NOT_FOUND => None,
            StatusCode::OK => {
                let remote: RemoteFile = response
                    .json()
                    .map_err(|_| "GitHub 查询结果缺少有效的文件信息")?;
                if remote.kind != "file"
                    || remote.sha.len() != 40
                    || !remote.sha.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err("GitHub 目标不是普通文件或 blob SHA 无效".into());
                }
                // Git object IDs include a type and byte length before the payload.
                let mut blob = Sha1::new();
                blob.update(format!("blob {}\0", file.body.len()));
                blob.update(&file.body);
                if remote
                    .sha
                    .eq_ignore_ascii_case(&hex::encode(blob.finalize()))
                {
                    return Ok(raw_url);
                }
                Some(remote.sha)
            }
            status => return Err(http_error("GitHub 查询文件", status)),
        };
        let req = Request {
            message: format!("Upload {}", file.name),
            content: BASE64.encode(file.body),
            branch: &self.branch,
            sha,
        };
        let put = self.client.put(url).bearer_auth(&self.token).json(&req);
        let response = send(put, "GitHub 写入文件")?;
        if !response.status().is_success() {
            return Err(http_error("GitHub 写入文件", response.status()));
        }
        Ok(raw_url)
    }
}

impl GitHubUploader {
    pub fn new(backend_name: &str, cfg: &toml::Table) -> UploadResult<Self> {
        let token = config_get_str(backend_name, cfg, "token", None)?.to_owned();
        let repo = config_get_str(backend_name, cfg, "repo", None)?.to_owned();
        if repo.split('/').count() != 2
            || repo.split('/').any(|part| {
                matches!(part, "" | "." | "..")
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
        {
            return Err("repo 必须为 owner/name".into());
        }
        let branch = config_get_str(backend_name, cfg, "branch", Some("main"))?.to_owned();
        if branch.split('/').any(str::is_empty)
            || branch.contains(char::is_whitespace)
            || branch.contains("..")
            || branch.contains('\\')
        {
            return Err("branch 无效".into());
        }
        encode_path(&branch)?;
        Ok(Self {
            token,
            repo,
            branch,
            path: directory(backend_name, cfg)?,
            client: client()?,
            api_base: "https://api.github.com".into(),
        })
    }

    fn urls(&self, file_name: &str) -> UploadResult<(String, String)> {
        let path = format!("{}{}", self.path, encode_path(file_name)?);
        let branch = encode_path(&self.branch)?;
        Ok((
            format!("{}/repos/{}/contents/{path}", self.api_base, self.repo),
            format!(
                "https://raw.githubusercontent.com/{}/{branch}/{path}",
                self.repo
            ),
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_object_path_and_raw_branch() {
        let config = toml::from_str(
            r#"
            token = "test"
            repo = "owner/pictures"
            branch = "album/2026#12"
            path = "相册/100% #?/"
            "#,
        )
        .unwrap();
        let uploader = GitHubUploader::new("github", &config).unwrap();
        let (api, raw) = uploader.urls("封面 #?%2F-12345678.png").unwrap();
        let path =
            "%E7%9B%B8%E5%86%8C/100%25%20%23%3F/%E5%B0%81%E9%9D%A2%20%23%3F%252F-12345678.png";
        assert_eq!(
            api,
            format!("https://api.github.com/repos/owner/pictures/contents/{path}")
        );
        assert_eq!(
            raw,
            format!("https://raw.githubusercontent.com/owner/pictures/album/2026%2312/{path}")
        );
    }
    use crate::support::{Request, with_server};

    fn upload(replies: &[&str]) -> (UploadResult<String>, Vec<Request>) {
        let config = toml::from_str(
            r#"
            token = "test"
            repo = "owner/pictures"
            branch = "album/2026#12"
            path = "my images"
        "#,
        )
        .unwrap();
        let mut uploader = GitHubUploader::new("github", &config).unwrap();
        with_server(replies, |base| {
            uploader.api_base = base;
            uploader
                .upload(UploadFile::new(std::path::Path::new("a.png"), b"abc".to_vec()).unwrap())
        })
    }

    #[test]
    fn creates_only_on_missing_file_and_targets_configured_branch() {
        let (result, requests) = upload(&["404 Missing\r\n\r\n", "201 Created\r\n\r\n"]);
        assert_eq!(
            result.unwrap(),
            "https://raw.githubusercontent.com/owner/pictures/album/2026%2312/my%20images/a-ba7816bf.png"
        );
        assert_eq!(requests.len(), 2);
        let path = "/repos/owner/pictures/contents/my%20images/a-ba7816bf.png";
        assert_eq!(
            requests[0].line,
            format!("GET {path}?ref=album%2F2026%2312 HTTP/1.1")
        );
        assert_eq!(requests[1].line, format!("PUT {path} HTTP/1.1"));
        assert_eq!(
            requests[0].headers["accept"],
            "application/vnd.github.object+json"
        );
        for request in &requests {
            assert_eq!(request.headers["authorization"], "Bearer test");
        }
        let payload: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert_eq!(payload["branch"], "album/2026#12");
        assert_eq!(payload["content"], "YWJj");
        assert!(payload.get("sha").is_none());
    }

    #[test]
    fn identical_git_blob_skips_write() {
        let (result, requests) = upload(&[
            "200 OK\r\n\r\n{\"type\":\"file\",\"sha\":\"f2ba8f84ab5c1bce84a7b441cb1959cfc7093b7f\"}",
        ]);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn changed_blob_uses_remote_sha_and_reports_write_conflict() {
        let (result, requests) = upload(&[
            "200 OK\r\n\r\n{\"type\":\"file\",\"sha\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}",
            "409 Conflict\r\n\r\nsecret",
        ]);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("409") && !error.contains("secret"));
        assert_eq!(requests.len(), 2);
        let payload: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert_eq!(payload["sha"], "a".repeat(40));
    }

    #[test]
    fn failed_or_malformed_lookups_never_write() {
        for reply in [
            "302 Found\r\nLocation: /other",
            "401 Unauthorized",
            "403 Forbidden",
            "429 Rate Limited",
            "500 Error",
            "200 OK\r\n\r\n{}",
            "200 OK\r\n\r\n{\"type\":\"file\",\"sha\":\"bad\"}",
            "200 OK\r\n\r\ninvalid",
        ] {
            let (result, requests) = upload(&[&format!("{reply}\r\n\r\n")]);
            assert!(result.is_err());
            assert_eq!(requests.len(), 1);
            if !reply.starts_with("200") {
                assert!(result.unwrap_err().to_string().contains(&reply[..3]));
            }
        }
    }
}
