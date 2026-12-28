"""Measure release CLI wall time against a loopback HTTP sink (Unix, Python 3.9+)."""

import argparse
import hashlib
import json
import math
import os
import statistics
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer, ThreadingHTTPServer
from pathlib import Path

MIB = 1024 * 1024
CASES = [
    ("--version", 0, 0, None),
    ("1 × 64 KiB", 1, 65536, None),
    ("1 × 1 MiB", 1, MIB, None),
    ("1 × 8 MiB", 1, 8 * MIB, None),
    ("16 × 64 KiB", 16, 65536, None),
    ("8 MiB HEAD miss", 1, 8 * MIB, "miss"),
    ("8 MiB HEAD hit", 1, 8 * MIB, "hit"),
]


# Label, files, bytes/file, lookup, separate processes, simulated network.
COMPARISONS = [
    ("Local: 16 commands", 16, 65536, None, True, False),
    ("Local: one batch", 16, 65536, None, False, False),
    ("Delayed: 16 commands", 16, 65536, None, True, True),
    ("Delayed: one batch", 16, 65536, None, False, True),
    ("Delayed: direct PUT", 1, MIB, None, False, True),
    ("Delayed: HEAD miss", 1, MIB, "miss", False, True),
    ("Delayed: HEAD hit", 1, MIB, "hit", False, True),
]
RTT_MS = 40
MBPS = 20


class SharedLink(ThreadingHTTPServer):
    request_queue_size = 32

    def __init__(self, *args):
        super().__init__(*args)
        self.lock = threading.Lock()
        self.available = 0
        self.active = self.peak = 0

    def transfer(self, size):
        # Reserve a slot on ONE uplink. RTT overlaps with other transfers.
        with self.lock:
            self.active += 1
            self.peak = max(self.active, self.peak)
            self.available = max(time.monotonic(), self.available) + size * 8 / (MBPS * 1e6)
            reply_at = self.available + RTT_MS / 1000
        time.sleep(max(0, reply_at - time.monotonic()))
        with self.lock:
            self.active -= 1


class Sink(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_HEAD(self):
        self.server.lookups.append((self.path, self.headers))
        if self.server.delayed:
            time.sleep(RTT_MS / 1000)
        self.send_response(200 if self.server.hit else 404)
        if self.server.hit:
            self.send_header("x-amz-meta-sha256", self.server.hit)
        self.end_headers()

    def do_PUT(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.received.append((self.path, self.headers, body))
        if isinstance(self.server, SharedLink):
            self.server.transfer(len(body))
        elif self.server.delayed:
            time.sleep(RTT_MS / 1000 + len(body) * 8 / (MBPS * 1e6))
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


def measure(binary, home, server, lookup, count, size, warmups, runs, separate=False, delayed=False, jobs=None):
    payload = bytes(range(256)) * (size // 256)
    digest = hashlib.sha256(payload).hexdigest()
    names = [f"photo-{i}.png" for i in range(count)]
    for name in names:
        (home / name).write_bytes(payload)
    keys = [f"images/photo-{i}-{digest[:8]}.png" for i in range(count)]
    expected = "".join(f"https://cdn.example.com/{key}\n" for key in keys)
    commands = [[binary, name] for name in names] if separate else [[binary, *(names or ["--version"])]]
    if jobs:
        commands = [[binary, "-j", str(jobs), *names]]
    server.delayed = delayed
    env = {"HOME": str(home), "NO_PROXY": "*"}
    server.hit = digest if lookup == "hit" else None
    config = home / ".pic-rs.toml"
    config.write_text(server.config + f"skip_existing = {str(bool(lookup)).lower()}\n")
    samples = []
    for i in range(warmups + runs):
        server.received = []
        server.lookups = []
        start = time.perf_counter_ns()
        completed = [
            subprocess.run(command, cwd=home, env=env, capture_output=True, timeout=60)
            for command in commands
        ]
        elapsed = (time.perf_counter_ns() - start) / 1e6
        for result in completed:
            if result.returncode or result.stderr:
                raise RuntimeError(f"exit {result.returncode}: {result.stderr.decode(errors='replace')}")
        output = b"".join(result.stdout for result in completed).decode()
        valid = output == expected if count else output.startswith("pic-rs ")
        if not valid:
            raise RuntimeError(f"unexpected stdout: {output!r}")
        expected_heads = [f"/bench/{k}" for k in keys] if lookup else []
        if [path for path, _ in server.lookups] != expected_heads:
            raise RuntimeError("unexpected HEAD sequence")
        for _, headers in server.lookups:
            if not headers.get("Authorization", "").startswith("AWS4-HMAC-SHA256 Credential=benchmark/"):
                raise RuntimeError("missing HEAD signature")
        puts = 0 if server.hit else count
        if len(server.received) != puts:
            raise RuntimeError(f"expected {puts} PUTs, got {len(server.received)}")
        if jobs:
            server.received.sort(key=lambda request: request[0])
        for key, (path, headers, body) in zip(sorted(keys) if jobs else keys, server.received):
            if path != f"/bench/{key}" or body != payload:
                raise RuntimeError(f"unexpected path or payload for {key}")
            if headers.get("x-amz-meta-sha256") != digest or headers.get("Content-Type") != "image/png":
                raise RuntimeError(f"unexpected object metadata for {key}")
            if headers.get("x-amz-content-sha256") != digest or not headers.get(
                "Authorization", ""
            ).startswith("AWS4-HMAC-SHA256 Credential=benchmark/"):
                raise RuntimeError(f"unexpected signing headers for {key}")
        if i >= warmups:
            samples.append(elapsed)
    return samples


def report(results):
    print("| Case | Median (ms) | p95 (ms) | MiB/s |")
    print("| --- | ---: | ---: | ---: |")
    for label, count, size, lookup in CASES:
        samples = results[label]
        median = statistics.median(samples)
        p95 = sorted(samples)[math.ceil(0.95 * len(samples)) - 1]
        uploaded = count * size if lookup != "hit" else 0
        speed = f"{uploaded / MIB * 1000 / median:.1f}" if uploaded else "—"
        print(f"| {label} | {median:.2f} | {p95:.2f} | {speed} |")


def compare(binary, home, server, warmups, runs):
    results = {case[0]: [] for case in COMPARISONS}
    # Alternate order to distribute changes in background load.
    print(f"Simulated link: {MBPS} Mbps, {RTT_MS} ms/request. All traffic stays local.", flush=True)
    for i in range(warmups + runs):
        cases = reversed(COMPARISONS) if i % 2 else COMPARISONS
        for label, count, size, lookup, separate, delayed in cases:
            sample = measure(binary, home, server, lookup, count, size, 0, 1, separate, delayed)
            if i >= warmups:
                results[label].extend(sample)
        if i >= warmups:
            print(f"Completed round {i - warmups + 1}/{runs}", flush=True)
    print("Median elapsed time")
    for label, samples in results.items():
        print(f"{label}: {statistics.median(samples):.2f} ms")
    return results


def parallel(binary, home, server, warmups, runs):
    levels = (1, 2, 4, 8)
    results = {str(n): [] for n in levels}
    peaks = {str(n): [] for n in levels}
    print(f"16 × 64 KiB, shared {MBPS} Mbps, {RTT_MS} ms per request", flush=True)
    for i in range(warmups + runs):
        for n in reversed(levels) if i % 2 else levels:
            server.peak = 0
            sample = measure(binary, home, server, None, 16, 65536, 0, 1, jobs=n)
            if not 1 <= server.peak <= n:
                raise RuntimeError(f"observed {server.peak} simultaneous requests with -j {n}")
            if i >= warmups:
                results[str(n)].extend(sample)
                peaks[str(n)].append(server.peak)
    for n, samples in results.items():
        print(f"-j {n}: {statistics.median(samples):.2f} ms (median)")
    return results, peaks


def summarize(paths):
    pooled = {case[0]: [] for case in CASES}
    fingerprints = set()
    for path in paths:
        data = json.loads(path.read_text())
        fingerprints.add(data["binary_sha256"])
        for label in pooled:
            pooled[label].extend(data["samples_ms"][label])
    if len(fingerprints) != 1:
        raise ValueError("cannot pool results from different binaries")
    report(pooled)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="use a specific pic-rs executable")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--parallel", action="store_true", help="compare S3 concurrency levels")
    modes.add_argument("--compare", action="store_true", help="compare batch and repeat uploads")
    parser.add_argument("--runs", type=int, help="measured rounds (100, or 10 with --compare or --parallel)")
    parser.add_argument("--warmups", type=int, help="discarded rounds (10, or 1 with --compare or --parallel)")
    parser.add_argument("--json", type=Path, help="save elapsed milliseconds per case and round")
    parser.add_argument("--summarize", nargs="+", type=Path, help="pool saved runs without benchmarking")
    args = parser.parse_args()
    if args.runs is None:
        args.runs = 10 if args.compare or args.parallel else 100
    if args.warmups is None:
        args.warmups = 1 if args.compare or args.parallel else 10
    if args.summarize:
        if args.compare or args.parallel:
            parser.error("--summarize only supports the standard suite")
        summarize(args.summarize)
        return
    if os.name != "posix":
        parser.error("requires Unix HOME isolation")
    if args.runs < 1 or args.warmups < 0:
        parser.error("runs must be positive and warmups nonnegative")
    binary = args.binary or Path(__file__).resolve().parents[1] / "target/release/pic-rs"
    binary = binary.resolve()
    if not binary.is_file():
        parser.error("run cargo build --release --locked first")
    fingerprint = hashlib.sha256(binary.read_bytes()).hexdigest()
    version = subprocess.check_output([binary, "--version"], text=True).strip()
    print(version)
    results = {}
    server_type = SharedLink if args.parallel else HTTPServer
    with tempfile.TemporaryDirectory() as temp, server_type(("127.0.0.1", 0), Sink) as server:
        home = Path(temp)
        server.config = f"""default_backend = "s3"
[backends.s3]
bucket = "bench"
region = "us-east-1"
access_key_id = "benchmark"
secret_access_key = "benchmark"
endpoint_url = "http://127.0.0.1:{server.server_port}"
path = "images/"
public_url_base = "https://cdn.example.com"
"""
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            if args.parallel:
                results, peaks = parallel(binary, home, server, args.warmups, args.runs)
            elif args.compare:
                results = compare(binary, home, server, args.warmups, args.runs)
            else:
                for label, count, size, lookup in CASES:
                    results[label] = measure(
                        binary, home, server, lookup, count, size, args.warmups, args.runs
                    )
                report(results)
        finally:
            server.shutdown()
            thread.join()
    if hashlib.sha256(binary.read_bytes()).hexdigest() != fingerprint:
        raise RuntimeError("binary changed during measurement")
    if args.json:
        data = dict(version=version, binary_sha256=fingerprint, warmups=args.warmups, samples_ms=results)
        if args.compare or args.parallel:
            data.update(simulated_rtt_ms=RTT_MS, simulated_upload_mbps=MBPS)
        if args.parallel:
            data.update(peak_concurrency=peaks, files=16, bytes_per_file=65536)
        args.json.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()
