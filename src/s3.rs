use crate::backend::{Backend, UploadResult, config_get_str, encode_path};
use aws_credential_types::Credentials;
use aws_sigv4::http_request::{
    PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
    UriPathNormalizationMode, sign,
};
use aws_sigv4::sign::v4;
use reqwest::{Url, blocking::Client, redirect::Policy};
use sha2::{Digest, Sha256};
use std::fs;
use std::time::SystemTime;

pub struct S3Uploader {
    access_key_id: String,
    secret_access_key: String,
    region: String,
    bucket: String,
    endpoint_url: Option<Url>,
    path: String,
    public_url_base: Option<Url>,
    client: Client,
}

impl Backend for S3Uploader {
    fn upload(&self, file_path: &str) -> UploadResult<String> {
        let body = fs::read(file_path)?;

        // 内容哈希取前 8 位作为去重后缀
        let content_hash = {
            let mut hasher = Sha256::new();
            hasher.update(&body);
            hex::encode(hasher.finalize())[..8].to_string()
        };

        let path = std::path::Path::new(file_path);
        let file_stem = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or(file_path);
        let extension = path.extension().and_then(|n| n.to_str()).unwrap_or("");

        let key = if extension.is_empty() {
            format!("{}{file_stem}-{content_hash}", self.path)
        } else {
            format!("{}{file_stem}-{content_hash}.{extension}", self.path)
        };

        let key = encode_path(&key)?;
        let url = self.build_put_url(&key)?;
        let mut http_req = http::Request::put(url.as_str()).body(())?;
        let host = http_req.uri().authority().ok_or("上传 URL 缺少 host")?;

        let signable = SignableRequest::new(
            "PUT",
            url.as_str(),
            std::iter::once(("host", host.as_str())),
            SignableBody::Bytes(&body),
        )
        .map_err(|e| format!("构建签名请求失败: {}", e))?;

        let identity = Credentials::new(
            &self.access_key_id,
            &self.secret_access_key,
            None,
            None,
            "pic-rs",
        )
        .into();

        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
        settings.percent_encoding_mode = PercentEncodingMode::Single;

        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name("s3")
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .map_err(|e| format!("签名参数构建失败: {}", e))?
            .into();

        let (instructions, _sig) = sign(signable, &params)
            .map_err(|e| format!("签名失败: {}", e))?
            .into_parts();

        instructions.apply_to_request_http1x(&mut http_req);

        let resp = self
            .client
            .put(url.clone())
            .headers(http_req.into_parts().0.headers)
            .body(body)
            .send()?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().unwrap_or_default();
            return Err(format!("S3 上传失败: HTTP {} {}", status, text).into());
        }

        Ok(self.public_url(&key, url).into())
    }
}

impl S3Uploader {
    pub fn new(backend_name: &str, cfg: &toml::Table) -> Result<Self, Box<dyn std::error::Error>> {
        let access_key_id = config_get_str(backend_name, cfg, "access_key_id", None)?.to_string();
        let secret_access_key =
            config_get_str(backend_name, cfg, "secret_access_key", None)?.to_string();
        let region = config_get_str(backend_name, cfg, "region", None)?.to_string();
        let bucket = config_get_str(backend_name, cfg, "bucket", None)?.to_string();
        let endpoint_url = parse_base_url(
            "endpoint_url",
            config_get_str(backend_name, cfg, "endpoint_url", Some(""))?,
        )?;
        let path = config_get_str(backend_name, cfg, "path", Some(""))?.to_string();
        let public_url_base = parse_base_url(
            "public_url_base",
            config_get_str(backend_name, cfg, "public_url_base", Some(""))?,
        )?;

        Ok(Self {
            access_key_id,
            secret_access_key,
            region,
            bucket,
            endpoint_url,
            path,
            public_url_base,
            client: Client::builder().redirect(Policy::none()).build()?,
        })
    }

    fn build_put_url(&self, key: &str) -> UploadResult<Url> {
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

fn parse_base_url(field: &str, value: &str) -> Result<Option<Url>, Box<dyn std::error::Error>> {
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
        let upload = uploader.build_put_url(&key).unwrap();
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
}
