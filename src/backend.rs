use std::error::Error;

pub type UploadResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub trait Backend: Send + Sync {
    fn upload(&self, file_path: &str) -> UploadResult<String>;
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
) -> Result<&'a str, Box<dyn Error>> {
    match cfg.get(key) {
        None => default
            .ok_or_else(|| format!("后端 `{}` 缺少必需的 `{}` 字段", backend_name, key).into()),
        Some(v) => v.as_str().ok_or_else(|| {
            format!(
                "后端 `{}` 的 `{}` 字段类型错误: 应为字符串",
                backend_name, key
            )
            .into()
        }),
    }
}
