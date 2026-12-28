use crate::backend::UploadResult;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub struct UploadFile {
    pub name: String,
    pub body: Vec<u8>,
    pub sha256: String,
    pub content_type: &'static str,
}

impl UploadFile {
    pub fn read(path: &Path) -> UploadResult<Self> {
        Self::new(path, fs::read(path)?)
    }

    pub(crate) fn new(path: &Path, body: Vec<u8>) -> UploadResult<Self> {
        let filename = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("文件名必须是有效的 UTF-8")?;
        let filename = Path::new(filename);
        let stem = filename
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("无效的文件名")?;
        let ext = filename
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let sha256 = hex::encode(Sha256::digest(&body));
        let mut name = format!("{stem}-{}", &sha256[..8]);
        if !ext.is_empty() {
            name.push('.');
            name.push_str(ext);
        }
        let content_type = match ext.to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "avif" => "image/avif",
            "bmp" => "image/bmp",
            "ico" => "image/vnd.microsoft.icon",
            "tif" | "tiff" => "image/tiff",
            "heic" => "image/heic",
            "heif" => "image/heif",
            "apng" => "image/apng",
            "jxl" => "image/jxl",
            _ => "application/octet-stream",
        };
        Ok(Self {
            name,
            body,
            sha256,
            content_type,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_names_and_infers_image_type_case_insensitively() {
        for (path, expected, mime) in [
            ("dir/图 片.2.JPG", "图 片.2-ba7816bf.JPG", "image/jpeg"),
            ("file", "file-ba7816bf", "application/octet-stream"),
            (".cover", ".cover-ba7816bf", "application/octet-stream"),
            ("photo.webp", "photo-ba7816bf.webp", "image/webp"),
            (
                "a.unknown",
                "a-ba7816bf.unknown",
                "application/octet-stream",
            ),
        ] {
            let file = UploadFile::new(Path::new(path), b"abc".to_vec()).unwrap();
            assert_eq!(file.name, expected);
            assert_eq!(file.content_type, mime);
        }
    }
}
