// Scripted loopback HTTP server for the blocking clients. Capture unexpected
// requests as well, so tests can verify that an error never causes a write.
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

pub struct Request {
    pub line: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub fn with_server<T>(replies: &[&str], run: impl FnOnce(String) -> T) -> (T, Vec<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = mpsc::channel::<()>();
    thread::scope(move |scope| {
        let server = scope.spawn(move || {
            let mut requests = Vec::new();
            loop {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        match done.recv_timeout(Duration::from_millis(2)) {
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            _ => break,
                        }
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut input = BufReader::new(&stream);
                let mut lines = input.by_ref().lines().map(Result::unwrap);
                let line = lines.next().unwrap();
                let headers: HashMap<_, _> = lines
                    .take_while(|line| !line.is_empty())
                    .map(|line| {
                        let (key, value) = line.split_once(':').unwrap();
                        (key.to_ascii_lowercase(), value.trim().to_owned())
                    })
                    .collect();
                let len = headers
                    .get("content-length")
                    .map_or(0, |s| s.parse().unwrap());
                let mut body = vec![0; len];
                input.read_exact(&mut body).unwrap();
                let reply = replies
                    .get(requests.len())
                    .copied()
                    .unwrap_or("500 Unexpected\r\n\r\n");
                requests.push(Request {
                    line,
                    headers,
                    body,
                });
                // This server handles exactly one request per socket. Advertising
                // keep-alive would let a fast client reuse a closing connection.
                let (status, rest) = reply.split_once("\r\n").unwrap();
                write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n{rest}").unwrap();
            }
            requests
        });
        let result = run(url);
        drop(stop);
        (result, server.join().unwrap())
    })
}
