"""Minimal HTTP/1.1 file server with Range support and an optional
per-connection bandwidth cap, for reproducible download benchmarks."""
import os, sys, time, re
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
ROOT, PORT, CAP = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])  # CAP in MB/s per connection, 0 = unlimited
class H(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def _serve(self, body):
        path = os.path.join(ROOT, os.path.basename(self.path.split('?')[0]))
        if not os.path.isfile(path): self.send_error(404); return
        size = os.path.getsize(path); start, end = 0, size - 1; code = 200
        m = re.match(r'bytes=(\d*)-(\d*)', self.headers.get('Range', ''))
        if m and (m.group(1) or m.group(2)):
            start = int(m.group(1)) if m.group(1) else size - int(m.group(2))
            end = int(m.group(2)) if m.group(1) and m.group(2) else size - 1
            end = min(end, size - 1); code = 206
        self.send_response(code)
        self.send_header('Content-Type', 'application/octet-stream')
        self.send_header('Accept-Ranges', 'bytes')
        self.send_header('Content-Length', str(end - start + 1))
        if code == 206: self.send_header('Content-Range', f'bytes {start}-{end}/{size}')
        self.end_headers()
        if not body: return
        with open(path, 'rb') as f:
            f.seek(start); left = end - start + 1; chunk = 64 * 1024; t0 = time.monotonic(); sent = 0
            while left > 0:
                data = f.read(min(chunk, left))
                if not data: break
                try: self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError): return
                left -= len(data); sent += len(data)
                if CAP > 0:  # pace this connection to CAP MB/s
                    ahead = sent / (CAP * 1024 * 1024) - (time.monotonic() - t0)
                    if ahead > 0: time.sleep(ahead)
    def do_GET(self): self._serve(True)
    def do_HEAD(self): self._serve(False)
ThreadingHTTPServer.daemon_threads = True
# With the default queue of 5, one of 16 connections opened at once fails in
# about one run in five; the client then waits its 2 s retry, and that is what
# gets timed.
ThreadingHTTPServer.request_queue_size = 128
ThreadingHTTPServer(('127.0.0.1', PORT), H).serve_forever()
