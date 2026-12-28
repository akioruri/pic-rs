use crate::file::UploadFile;
use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use std::{error::Error, time::Duration};

pub type UploadResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub trait Backend: Send + Sync {
    fn upload(&self, file: UploadFile) -> UploadResult<String>;
}

pub(crate) fn encode_path(path: &str) -> UploadResult<String> {
    let mut encoded = String::with_capacity(path.len());
    for (index, segment) in path.split('/').enumerate() {
        // URL parsers resolve these segments before sending the request.
        if matches!(segment, "." | "..") {
            return Err("URL 路径不能包含 . 或 .. 路径段".into());
        }
        if index > 0 {
            encoded.push('/');
        }
        for byte in segment.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    encoded.push(char::from(byte));
                }
                _ => encoded.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    Ok(encoded)
}

pub(crate) fn config_get_str<'a>(
    backend_name: &str,
    cfg: &'a toml::Table,
    key: &str,
    default: Option<&'static str>,
) -> UploadResult<&'a str> {
    let value = match cfg.get(key) {
        None => default.ok_or_else(|| format!("后端 {backend_name} 缺少必需的 {key} 字段"))?,
        Some(v) => v
            .as_str()
            .ok_or_else(|| format!("后端 {backend_name} 的 {key} 应为字符串"))?,
    };
    if default != Some("") && value.trim().is_empty() {
        return Err(format!("后端 {backend_name} 的 {key} 不能为空").into());
    }
    Ok(value)
}

pub fn directory(backend: &str, cfg: &toml::Table) -> UploadResult<String> {
    let path = config_get_str(backend, cfg, "path", Some(""))?;
    if path.starts_with('/') || path.contains('\\') || path.contains(char::is_control) {
        return Err("path 必须使用相对目录和 / 分隔符".into());
    }
    let mut prefix = encode_path(path)?;
    if !prefix.is_empty() && !prefix.ends_with('/') {
        prefix.push('/');
    }
    Ok(prefix)
}

pub fn client() -> UploadResult<Client> {
    let builder = Client::builder();
    #[cfg(test)]
    let builder = builder.no_proxy();
    Ok(builder
        .user_agent(concat!("pic-rs/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .redirect(Policy::none())
        .build()?)
}

pub fn send(
    request: reqwest::blocking::RequestBuilder,
    operation: &str,
) -> UploadResult<reqwest::blocking::Response> {
    request.send().map_err(|err| {
        let reason = if err.is_timeout() {
            "请求超时"
        } else if err.is_connect() {
            "连接失败，请检查地址、网络和 TLS"
        } else if err.is_builder() {
            "请求参数无效，请检查配置和凭据格式"
        } else {
            "请求失败"
        };
        format!("{operation}: {reason}").into()
    })
}

// Keep arbitrary server response bodies out of CLI logs.
pub fn http_error(operation: &str, status: StatusCode) -> Box<dyn Error + Send + Sync> {
    let hint = match status.as_u16() {
        301..=399 => "请检查最终端点或仓库地址",
        401 | 403 => "请检查凭据、读写权限或 API 配额",
        404 => "请检查仓库、分支或存储桶是否存在",
        409 => "远端内容已变化，请重新执行",
        422 => "请检查分支、文件路径和请求参数",
        429 => "请求过于频繁，请稍后重试",
        500..=599 => "服务端异常，请稍后重试",
        _ => "请检查后端配置与请求参数",
    };
    format!("{operation}: HTTP {status}，{hint}").into()
}
