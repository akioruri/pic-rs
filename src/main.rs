use clap::Parser;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

mod backend;
mod batch;
mod config;
mod file;
mod github;
mod s3;

use backend::UploadResult;
use config::Config;
use github::GitHubUploader;
use s3::S3Uploader;

#[derive(Parser)]
#[command(author, version, about = "图片上传工具")]
struct Args {
    /// 指定可信配置文件，允许从环境变量读取凭据
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// S3 并发上传文件数（1–32，覆盖配置中的 concurrency）
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u8).range(1..=32))]
    concurrency: Option<u8>,
    #[arg(required = true)]
    files: Vec<PathBuf>,
}

fn s3_concurrency(cli: Option<u8>, backend: &toml::Table) -> UploadResult<u8> {
    if let Some(workers) = cli {
        return Ok(workers);
    }
    let Some(value) = backend.get("concurrency") else {
        return Ok(1);
    };
    match value.as_integer() {
        Some(n @ 1..=32) => Ok(n as u8),
        _ => Err("S3 concurrency 必须是 1 到 32 的整数".into()),
    }
}

fn run(args: Args) -> UploadResult<()> {
    let config = Config::load(args.config)?;
    let name = config.default_backend.as_str();
    let backend = config.backend()?;
    let urls = match name {
        "github" => {
            if args.concurrency.is_some() {
                return Err("--concurrency 仅适用于 S3 后端".into());
            }
            batch::upload(&GitHubUploader::new(name, backend)?, &args.files, 1)?
        }
        "s3" => {
            let workers = s3_concurrency(args.concurrency, backend)?;
            batch::upload(
                &S3Uploader::new(name, backend)?,
                &args.files,
                usize::from(workers),
            )?
        }
        _ => return Err("不支持的后端，请选择 github 或 s3".into()),
    };

    let mut stdout = io::stdout().lock();
    for url in urls {
        writeln!(stdout, "{url}")?;
    }
    stdout.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;
