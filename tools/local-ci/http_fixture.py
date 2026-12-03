"""Local HTTP fixture for Rustloader's end-to-end checks.

Serves one file with Range support. Optional: a server-chosen
Content-Disposition name and a per-connection bandwidth cap (MB/s).
With --page, GET /page.html returns an HTML page whose <video> points at the
file, so the URL has to go through yt-dlp.
usage: http_fixture.py FILE PORT [--name NAME] [--cap MBPS] [--page]
"""
import argparse, os, re, time
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler

ap = argparse.ArgumentParser()
ap.add_argument("file"); ap.add_argument("port", type=int)
ap.add_argument("--name"); ap.add_argument("--cap", type=float, default=0.0)
ap.add_argument("--page", action="store_true")
args = ap.parse_args()

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def handle_one_request(self):
        try:
            super().handle_one_request()
        except (BrokenPipeError, ConnectionResetError):
            pass  # clients close probes early
    def do_GET(self):
        if args.page and self.path.startswith("/page.html"):
            body = b'<!doctype html><html><head><title>fixture clip</title></head><body><video src="/clip.mp4"></video></body></html>'
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers(); self.wfile.write(body); return
        size = os.path.getsize(args.file); start, end, code = 0, size - 1, 200
        m = re.match(r"bytes=(\d*)-(\d*)", self.headers.get("Range", ""))
        if m and (m.group(1) or m.group(2)):
            start = int(m.group(1)) if m.group(1) else size - int(m.group(2))
            end = min(int(m.group(2)) if m.group(1) and m.group(2) else size - 1, size - 1)
            code = 206
        self.send_response(code)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Accept-Ranges", "bytes")
        if args.name:
            self.send_header("Content-Disposition", f'attachment; filename="{args.name}"')
        self.send_header("Content-Length", str(end - start + 1))
        if code == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        with open(args.file, "rb") as f:
            f.seek(start); left = end - start + 1; sent = 0; t0 = time.monotonic()
            while left > 0:
                data = f.read(min(65536, left))
                if not data:
                    break
                self.wfile.write(data); left -= len(data); sent += len(data)
                if args.cap > 0:
                    ahead = sent / (args.cap * 1024 * 1024) - (time.monotonic() - t0)
                    if ahead > 0:
                        time.sleep(ahead)

ThreadingHTTPServer.daemon_threads = True
ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()
