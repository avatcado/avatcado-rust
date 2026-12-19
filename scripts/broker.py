"""A local-only HTTP regression check for the installed package and its test runner."""

import json
import socket
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class LocalServer(ThreadingHTTPServer):
    request_queue_size = 100


def exercise(directory: Path, executables: Path, fixture: Path):
    contract = json.loads(fixture.read_bytes())
    (directory / "contract.json").write_bytes(fixture.read_bytes())
    by_id = {
        sample["request"]["headers"]["x-request-id"]: sample
        for sample in contract["cases"]
    }
    if len(by_id) != 53:
        raise RuntimeError("The gateway contract is incomplete")
    guard = threading.Lock()
    seen = set()
    probes = set()
    release = threading.Event()
    cancelled = threading.Event()
    unexpected = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def handle_op(self):
            if self.headers.get("authorization") != "Bearer avat_test_sdk_fixture":
                unexpected.set()
                return
            trace = self.headers.get("x-request-id")
            if self.path == "/__sdk/callbacks":
                if not release.is_set() or self.command != "GET":
                    unexpected.set()
                    return
                self.respond(
                    200,
                    {},
                    [
                        c
                        for sample in contract["cases"]
                        for c in sample.get("callbacks", [])
                    ],
                )
            elif self.path == "/unexpected":
                unexpected.set()
                self.respond(403, {}, {})
            elif trace == "cancel":
                self.connection.settimeout(4)
                try:
                    if self.connection.recv(1) == b"":
                        cancelled.set()
                except ConnectionResetError:
                    cancelled.set()
                except socket.timeout:
                    unexpected.set()
            elif trace in {"truncated", "repeated", "oversize"}:
                with guard:
                    if trace in probes:
                        unexpected.set()
                    probes.add(trace)
                body = b'{"error":{"code":"burst_limit_exceeded","message":"wait"},"meta":{"request_id":"trace"}}'
                if trace == "repeated":
                    self.send_response(429)
                    self.send_header("Retry-After", "3600")
                    self.send_header("Retry-After", "0")
                    self.send_header("Content-Length", str(len(body)))
                elif trace == "oversize":
                    self.send_response(200)
                    self.send_header("Content-Length", str(8 * 1024 * 1024))
                else:
                    self.send_response(401)
                    self.send_header("Content-Length", str(len(body) + 1))
                self.end_headers()
                self.wfile.write(body)
                self.close_connection = True
            elif trace == "redirect":
                self.respond(307, {"Location": "/unexpected"}, {})
            else:
                sample = by_id.get(trace)
                body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if (
                    not sample
                    or sample["request"]["path"] != self.path
                    or sample["request"]["method"] != self.command
                ):
                    unexpected.set()
                    return
                if sample["request"].get("body") != (
                    json.loads(body) if body else None
                ):
                    unexpected.set()
                    return
                with guard:
                    if trace in seen:
                        unexpected.set()
                        return
                    seen.add(trace)
                    if len(seen) == len(by_id):
                        release.set()
                if not release.wait(15):
                    unexpected.set()
                    return
                response = sample["response"]
                self.respond(response["status"], response["headers"], response["body"])

        do_PUT = do_GET = do_POST = do_DELETE = handle_op

        def respond(self, status, headers, payload):
            body = json.dumps(payload).encode()
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def invoke(name, url, expected):
        result = subprocess.run(
            [executables / name],
            cwd=directory,
            capture_output=True,
            text=True,
            env=({"AVATCADO_BASE_URL": url} if url else {}),
            timeout=30,
        )
        if expected is None:
            if (
                result.returncode != 1
                or result.stderr.strip() != "Rust gateway checks failed"
            ):
                raise RuntimeError("An invalid gateway origin must fail closed")
        elif result.returncode or result.stdout.strip() != expected:
            raise RuntimeError(f"{name} failed after {len(seen)} requests")

    for bad in [
        None,
        "http://127.0.0.1:0",
        "http://127.0.0.1:1/path",
        "https://example.invalid",
    ]:
        invoke("gateway-check", bad, None)
    with LocalServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}"
            invoke("gateway-check", url, "Rust gateway checks passed")
            invoke("transport-check", url, "Rust transport checks passed")
            if probes != {"truncated", "repeated", "oversize"}:
                raise RuntimeError("Missing HTTP failure cases")
            if unexpected.is_set() or not cancelled.wait(4) or seen != set(by_id):
                raise RuntimeError(
                    "Unexpected gateway request, redirect or missing cancellation"
                )
        finally:
            server.shutdown()
            thread.join()
