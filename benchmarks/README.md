# pic-rs CLI benchmarks

[English guide](../README.md) · [中文说明](../README.zh.md) · [Harness](cli.py)

How long does a shell command take from launch to the last URL? These measurements run the optimized executable against a local HTTP server. They cover process startup, argument and configuration parsing, file reads, hashing, SigV4 request preparation, HTTP over loopback and output capture. The `--version` case measures startup and argument handling separately.

## Run locally

Use macOS or Linux with Python 3.9+ (standard library only) and a Rust toolchain suitable for this checkout. Run from the repository root with the default Cargo target directory.

```sh
cargo build --release --locked
python3 benchmarks/cli.py --warmups 10 --runs 100 --json target/run-1.json
```

For a quick correctness check use `python3 benchmarks/cli.py --warmups 0 --runs 1`. To repeat the full protocol, run the command above twice more with filenames `target/run-2.json` and `target/run-3.json`. Keep the same binary and minimize competing workloads. To regenerate the published table from the included data, run:

```sh
python3 benchmarks/cli.py --summarize benchmarks/0.2.0/run-*.json
```

## Concurrent S3 uploads

```sh
python3 benchmarks/cli.py --parallel --json target/parallel.json
```

One command sends 16 × 64 KiB with `skip_existing = false`. The threaded HTTP server serializes payload transfer time on **one shared 20 Mbps uplink**. After reading each PUT it reserves the next available transmission slot (26.2144 ms for 64 KiB), then adds a 40 ms response delay that can overlap with other transfers. This models a shared bandwidth ceiling without simulating TCP, TLS or provider throttling. The harness checks all bodies, keys and ordered stdout independently of arrival order.

| Option | Peak requests observed | Median batch time |
| --- | ---: | ---: |
| `-j 1` | 1 | 1,159.75 ms |
| `-j 2` | 2 | 616.24 ms |
| `-j 4` | 4 | 475.58 ms |
| `-j 8` | 8 | 478.65 ms |

[Raw concurrency samples](0.2.0/parallel.json) include observed peaks for every round. One warmup and ten measured rounds alternate the order of the four settings. All three suites used the same 0.2.0 release binary.

## Batch and repeat uploads

```sh
python3 benchmarks/cli.py --compare --json target/comparison.json
```

This runs the same executable against the same server with one warmup and ten timed rounds, reversing case order every round. The batch comparison uses identical files and validates the same 16 PUTs and URLs in both modes. Separate commands run sequentially. Timings cover the whole group.

The delayed cases add 40 ms per HEAD or PUT plus 8 × payload bytes / 20,000,000 seconds per PUT after reading the body. This models the cost of a round trip and uploading at 20 Mbps. It does not simulate TCP handshakes, TLS, congestion or packet loss. The HEAD hit supplies the expected digest and verifies that no PUT follows. The miss returns 404 and requires a PUT. Both scenarios reuse the same direct PUT baseline.

| Case | Median (ms) |
| --- | ---: |
| Local: 16 commands | 52.66 |
| Local: one batch | 7.17 |
| Delayed: 16 commands | 1198.78 |
| Delayed: one batch | 1140.09 |
| Delayed: direct PUT | 469.33 |
| Delayed: HEAD miss | 514.78 |
| Delayed: HEAD hit | 49.58 |

[Raw comparison samples](0.2.0/comparison.json) · Same host and binary as the loopback suite below. Run with `--compare --runs 1 --warmups 0` for a quick demonstration.

## Results for 0.2.0

Apple M5, 16 GiB RAM, macOS 27.4 arm64, rustc 1.100.1, Python 3.9.6, Cargo release profile, 2026-12-28. Three runs with 10 warmups and 100 timed invocations per case per run. The table pools all 300 measured samples per case, retaining outliers.

| Case | Median (ms) | p95 (ms) | MiB/s |
| --- | ---: | ---: | ---: |
| --version | 2.61 | 3.79 | — |
| 1 × 64 KiB | 3.50 | 5.05 | 17.9 |
| 1 × 1 MiB | 4.57 | 5.05 | 218.9 |
| 1 × 8 MiB | 10.75 | 13.56 | 744.0 |
| 16 × 64 KiB | 6.64 | 9.31 | 150.5 |
| 8 MiB HEAD miss | 11.20 | 14.69 | 714.4 |
| 8 MiB HEAD hit | 7.43 | 10.44 | — |

[Run 1](0.2.0/run-1.json) · [Run 2](0.2.0/run-2.json) · [Run 3](0.2.0/run-3.json)

A matching HEAD avoided sending the entire 8 MiB body. The CLI still needed to read and hash the file. A miss added a round trip before the PUT.

## Protocol and limitations

- Each invocation gets a fresh process with a temporary home and working directory, fake keys and a random port on `127.0.0.1`. A single Python HTTP/1.1 server handles requests in memory. No external account is required.
- Fixtures repeat bytes 0 through 255 with distinct file names. Files are created before timing and reused with a warm filesystem cache. The uploader treats them as bytes. No decoding or image conversion is involved.
- The timer uses `perf_counter_ns` around the subprocess call, including capture of stdout and stderr. The server reads the full PUT body before acknowledging it. Checks after timing verify exit status, exact ordered URLs, paths, bodies, MIME type, hashes and the presence of SigV4 headers. The server does not authenticate signatures.
- Default uploads send one PUT per file. With `skip_existing = true`, the miss case returns 404 to HEAD and expects PUT. The hit case supplies matching SHA-256 metadata and expects no PUT.
- p95 uses the nearest rank. Throughput divides total PUT payload in MiB by unrounded median seconds per command. A dash means no payload was sent. The startup baseline is included in command times and is never subtracted.
- Real-world latency depends on TLS, network distance, provider processing and storage. This harness does not measure GitHub, AWS service performance, public readability or durable writes.

### Earlier measurements

[0.1.1 samples](0.1.1/) cover the first five cases on the original `4528330` code with formatting and test placement changes. The earlier harness omitted the new metadata and HEAD checks. System load varied substantially, especially in the first run (batch p95 reached 2,037.51 ms). These samples are retained separately for transparency. They cannot establish a speedup across releases.
