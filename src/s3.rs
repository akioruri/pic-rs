use crate::backend::{
    Backend, UploadResult, client, config_get_str, directory, encode_path, http_error, send,
};
use crate::file::UploadFile;
use aws_credential_types::Credentials;
use aws_sigv4::http_request::{
    PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
    UriPathNormalizationMode, sign,
};
use aws_sigv4::sign::v4;
use reqwest::{Method, StatusCode, Url, blocking::Client};
use std::time::SystemTime;

const META_SHA: &str = "x-amz-meta-sha256";

pub struct S3Uploader {
    credentials: Credentials,
    region: String,
    bucket: String,
    endpoint_url: Option<Url>,
    path: String,
    public_url_base: Option<Url>,
    client: Client,
    skip_existing: bool,
}

impl Backend for S3Uploader {
    fn upload(&self, file: UploadFile) -> UploadResult<String> {
        let key = format!("{}{}", self.path, encode_path(&file.name)?);
        let url = self.object_url(&key)?;
        if self.skip_existing {
            let head = self.signed_request(&url, None, SystemTime::now())?;
            let response = send(head, "S3 查询对象")?;
            match response.status() {
                StatusCode::OK => {
                    if response
                        .headers()
                        .get(META_SHA)
                        .is_some_and(|v| v == file.sha256.as_str())
                    {
                        return Ok(self.public_url(&key, url).into());
                    }
                }
                StatusCode::NOT_FOUND => {}
                status => return Err(http_error("S3 查询对象", status)),
            }
        }
        let put = self
            .signed_request(&url, Some(&file), SystemTime::now())?
            .body(file.body);
        let response = send(put, "S3 上传")?;
        if !response.status().is_success() {
            return Err(http_error("S3 上传", response.status()));
        }
        Ok(self.public_url(&key, url).into())
    }
}

impl S3Uploader {
    fn signed_request(
        &self,
        url: &Url,
        file: Option<&UploadFile>,
        time: SystemTime,
    ) -> UploadResult<reqwest::blocking::RequestBuilder> {
        let method = if file.is_some() {
            Method::PUT
        } else {
            Method::HEAD
        };
        let mut http_req = http::Request::builder()
            .method(method.clone())
            .uri(url.as_str())
            .body(())?;
        let host = http_req
            .uri()
            .authority()
            .ok_or("上传 URL 缺少 host")?
            .clone();
        let mut headers = vec![("host", host.as_str())];
        let body = if let Some(file) = file {
            headers.push(("content-type", file.content_type));
            headers.push((META_SHA, file.sha256.as_str()));
            SignableBody::Precomputed(file.sha256.clone())
        } else {
            SignableBody::Bytes(&[])
        };
        let signable =
            SignableRequest::new(method.as_str(), url.as_str(), headers.iter().copied(), body)
                .map_err(|_| "构建 S3 签名请求失败")?;

        let identity = self.credentials.clone().into();

        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
        settings.percent_encoding_mode = PercentEncodingMode::Single;

        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name("s3")
            .time(time)
            .settings(settings)
            .build()
            .map_err(|e| format!("签名参数构建失败: {}", e))?
            .into();

        let (instructions, _sig) = sign(signable, &params)
            .map_err(|e| format!("签名失败: {}", e))?
            .into_parts();

        for (name, value) in headers.into_iter().skip(1) {
            http_req.headers_mut().insert(name, value.parse()?);
        }
        instructions.apply_to_request_http1x(&mut http_req);
        Ok(self
            .client
            .request(method, url.clone())
            .headers(http_req.into_parts().0.headers))
    }

    pub fn new(backend_name: &str, cfg: &toml::Table) -> UploadResult<Self> {
        let access_key_id = config_get_str(backend_name, cfg, "access_key_id", None)?.to_string();
        let secret_access_key =
            config_get_str(backend_name, cfg, "secret_access_key", None)?.to_string();
        let region = config_get_str(backend_name, cfg, "region", None)?.to_string();
        let bucket = config_get_str(backend_name, cfg, "bucket", None)?.to_string();
        let endpoint_url = parse_base_url(
            "endpoint_url",
            config_get_str(backend_name, cfg, "endpoint_url", Some(""))?,
        )?;
        let path = directory(backend_name, cfg)?;
        if bucket.split('.').any(str::is_empty)
            || !bucket
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || !region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("S3 bucket 或 region 格式无效".into());
        }
        let skip_existing = match cfg.get("skip_existing") {
            None => false,
            Some(value) => value.as_bool().ok_or("skip_existing 必须为布尔值")?,
        };
        let public_url_base = parse_base_url(
            "public_url_base",
            config_get_str(backend_name, cfg, "public_url_base", Some(""))?,
        )?;

        Ok(Self {
            credentials: Credentials::new(access_key_id, secret_access_key, None, None, "pic-rs"),
            region,
            bucket,
            endpoint_url,
            path,
            public_url_base,
            client: client()?,
            skip_existing,
        })
    }

    fn object_url(&self, key: &str) -> UploadResult<Url> {
        if let Some(endpoint) = &self.endpoint_url {
            Ok(append_path(endpoint, &format!("{}/{key}", self.bucket)))
        } else {
            Ok(Url::parse(&format!(
                "https://{}.s3.{}.amazonaws.com/{}",
                self.bucket, self.region, key
            ))?)
        }
    }

    fn public_url(&self, key: &str, upload_url: Url) -> Url {
        if let Some(base) = &self.public_url_base {
            append_path(base, key)
        } else {
            upload_url
        }
    }
}

fn parse_base_url(field: &str, value: &str) -> UploadResult<Option<Url>> {
    if value.is_empty() {
        return Ok(None);
    }
    let url = Url::parse(value).map_err(|err| format!("{field} 无效: {err}"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("{field} 必须为不含凭据、查询参数或片段的 HTTP(S) 地址").into());
    }
    Ok(Some(url))
}

fn append_path(base: &Url, encoded_path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(&format!(
        "{}/{encoded_path}",
        base.path().trim_end_matches('/')
    ));
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_upload_and_public_urls_with_the_same_object_path() {
        let config = toml::from_str(
            r#"
            access_key_id = "test"
            secret_access_key = "test"
            region = "us-east-1"
            bucket = "pictures"
            endpoint_url = "http://localhost:9000/s3%20proxy/"
            public_url_base = "https://cdn.example.com/assets/"
            "#,
        )
        .unwrap();
        let uploader = S3Uploader::new("s3", &config).unwrap();
        let key = encode_path("中文 #?%//photo-12345678.png").unwrap();
        let upload = uploader.object_url(&key).unwrap();
        assert_eq!(
            upload.as_str(),
            "http://localhost:9000/s3%20proxy/pictures/%E4%B8%AD%E6%96%87%20%23%3F%25//photo-12345678.png"
        );
        assert_eq!(
            uploader.public_url(&key, upload).as_str(),
            "https://cdn.example.com/assets/%E4%B8%AD%E6%96%87%20%23%3F%25//photo-12345678.png"
        );
    }

    #[test]
    fn rejects_paths_that_url_parsing_would_reinterpret() {
        assert!(encode_path("images/../photo.png").is_err());
        assert!(encode_path("images/./photo.png").is_err());
        assert!(parse_base_url("endpoint_url", "https://example.com/#s3").is_err());
        assert!(parse_base_url("public_url_base", "https://example.com/?s3").is_err());
    }

    #[test]
    fn signs_encoded_s3_paths_with_known_head_and_put_signatures() {
        // Independent Python hashlib/hmac reference, 2024-01-01 00:00:00 UTC.
        let config = toml::from_str(
            r#"
            access_key_id = "demo"
            secret_access_key = "fake"
            region = "us-east-1"
            bucket = "photos"
            endpoint_url = "http://localhost:9000"
        "#,
        )
        .unwrap();
        let uploader = S3Uploader::new("s3", &config).unwrap();
        let file = UploadFile::new(std::path::Path::new("a.png"), b"abc".to_vec()).unwrap();
        let url = uploader
            .object_url("my%20images//%23/a-ba7816bf.png")
            .unwrap();
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1704067200);
        for (body, expected) in [
            (
                None,
                "ac217b39b1ad913e0c034d4b29ecae08fb935980400934d9166ae7f89bc63381",
            ),
            (
                Some(&file),
                "06876f84a48089df1638efef8c15c5e95d438c09b3b2b764ecd8309372d8f6e0",
            ),
        ] {
            let request = uploader
                .signed_request(&url, body, time)
                .unwrap()
                .build()
                .unwrap();
            let auth = request.headers()["authorization"].to_str().unwrap();
            assert_eq!(auth.split_once("Signature=").unwrap().1, expected);
        }
    }
}
