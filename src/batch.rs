use crate::{
    backend::{Backend, UploadResult},
    file::UploadFile,
};
use std::{path::PathBuf, sync::Mutex, thread};

pub fn upload(
    uploader: &dyn Backend,
    files: &[PathBuf],
    concurrency: usize,
) -> UploadResult<Vec<String>> {
    let upload_one = |path: &PathBuf| {
        UploadFile::read(path)
            .and_then(|file| uploader.upload(file))
            .map_err(|error| format!("上传失败 {}: {error}", path.display()).into())
    };
    let workers = concurrency.min(files.len());
    if workers <= 1 {
        return files.iter().map(upload_one).collect();
    }

    // Claim work and record failures under the same lock. Never hold it across
    // file reads, hashing or network I/O. Each worker owns at most one file.
    struct Batch {
        next: usize,
        result: UploadResult<Vec<String>>,
    }
    let batch = Mutex::new(Batch {
        next: 0,
        result: Ok(vec![String::new(); files.len()]),
    });
    thread::scope(|scope| {
        for _ in 0..workers {
            let worker = || loop {
                let index = {
                    let mut state = batch.lock().unwrap();
                    if state.result.is_err() || state.next == files.len() {
                        break;
                    }
                    let index = state.next;
                    state.next += 1;
                    index
                };
                let result = upload_one(&files[index]);
                let mut state = batch.lock().unwrap();
                // Preserve the first failure while other in-flight uploads finish.
                let Ok(urls) = &mut state.result else { break };
                match result {
                    Ok(url) => urls[index] = url,
                    Err(error) => {
                        state.result = Err(error);
                        break;
                    }
                }
            };
            if let Err(error) = thread::Builder::new().spawn_scoped(scope, worker) {
                let mut state = batch.lock().unwrap();
                if state.result.is_ok() {
                    state.result = Err(error.into());
                }
                break;
            }
        }
    });
    batch.into_inner().unwrap().result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    // Hold each upload until the test explicitly releases it. A free worker
    // must start the third file even while the first one is still blocked.
    struct Controlled(mpsc::Sender<(String, mpsc::Sender<()>)>);

    impl Backend for Controlled {
        fn upload(&self, file: UploadFile) -> UploadResult<String> {
            let (release, wait) = mpsc::channel();
            let extension = file.name.rsplit_once('.').unwrap().1.to_owned();
            self.0.send((extension.clone(), release)).unwrap();
            wait.recv_timeout(Duration::from_secs(10))?;
            Ok(extension)
        }
    }

    #[test]
    fn workers_refill_slots_and_restore_argument_order() {
        let (tx, rx) = mpsc::channel();
        let uploader = Controlled(tx);
        let files = ["Cargo.toml", "Cargo.lock", "README.md"].map(PathBuf::from);
        thread::scope(|scope| {
            let task = scope.spawn(|| upload(&uploader, &files, 2));
            let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut pair = [next(), next()];
            pair.sort_by(|a, b| a.0.cmp(&b.0));
            let [(second, release_second), (first, release_first)] = pair;
            assert_eq!(first, "toml");
            assert_eq!(second, "lock");
            release_second.send(()).unwrap();
            let (third, release_third) = next();
            assert_eq!(third, "md");
            release_third.send(()).unwrap();
            release_first.send(()).unwrap();
            assert_eq!(task.join().unwrap().unwrap(), ["toml", "lock", "md"]);
        });
    }
}
