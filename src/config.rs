use crate::backend::UploadResult;
use serde::Deserialize;
use std::{env, fs, path::PathBuf};

#[derive(Deserialize)]
pub struct Config {
    pub default_backend: String,
    backends: toml::Table,
}

impl Config {
    pub fn load(explicit: Option<PathBuf>) -> UploadResult<Self> {
        let (path, trusted) = match explicit {
            Some(path) => (path, true),
            None => Self::config_path()?,
        };
        let content = fs::read_to_string(&path)
            .map_err(|err| format!("无法读取配置 {}: {err}", path.display()))?;
        // TOML errors include the original source line, which can contain secrets.
        let mut config: Self = toml::from_str(&content).map_err(|err: toml::de::Error| {
            let line = err
                .span()
                .map(|span| {
                    let n = content.as_bytes()[..span.start]
                        .iter()
                        .filter(|&&c| c == b'\n')
                        .count()
                        + 1;
                    format!(" 第 {n} 行")
                })
                .unwrap_or_default();
            format!(
                "配置文件 {}{line} 解析失败，请检查 TOML 语法、default_backend 和 backends",
                path.display()
            )
        })?;
        // Never forward ambient credentials to an endpoint selected by an arbitrary
        // working directory. Use --config to opt in for a project file.
        if trusted {
            config.apply_credentials()?;
        }
        Ok(config)
    }

    fn config_path() -> UploadResult<(PathBuf, bool)> {
        if let Some(home) = dirs::home_dir() {
            let path = home.join(".config/pic-rs/config.toml");
            if path.try_exists()? {
                return Ok((path, true));
            }
        }
        for name in [".pic-rs.toml", "pic-rs.toml"] {
            let path = PathBuf::from(name);
            if path.try_exists()? {
                return Ok((path, false));
            }
        }
        Err("未找到配置文件，请创建 .pic-rs.toml 或使用 --config 指定路径".into())
    }

    fn apply_credentials(&mut self) -> UploadResult<()> {
        let fields: &[(&str, &str)] = match self.default_backend.as_str() {
            "github" => &[("token", "PIC_RS_GITHUB_TOKEN")],
            "s3" => &[
                ("access_key_id", "PIC_RS_S3_ACCESS_KEY_ID"),
                ("secret_access_key", "PIC_RS_S3_SECRET_ACCESS_KEY"),
            ],
            _ => return Ok(()),
        };
        if let Some(table) = self
            .backends
            .get_mut(&self.default_backend)
            .and_then(toml::Value::as_table_mut)
        {
            for &(key, variable) in fields {
                match env::var(variable) {
                    Ok(value) if !value.trim().is_empty() => {
                        table.insert(key.to_owned(), toml::Value::String(value));
                    }
                    Err(env::VarError::NotPresent) => {}
                    _ => return Err(format!("{variable} 需要非空 UTF-8 值").into()),
                }
            }
        }
        Ok(())
    }

    pub fn backend(&self) -> UploadResult<&toml::Table> {
        self.backends
            .get(&self.default_backend)
            .and_then(toml::Value::as_table)
            .ok_or_else(|| "未找到 default_backend 对应的后端配置表".into())
    }
}
