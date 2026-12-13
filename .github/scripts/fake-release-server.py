"""Serve a directory laid out like GitHub Releases, for testing install.sh offline.

    fake-release-server.py <root> <tag> <port-file>

<root>/download/<tag>/<asset> is served as-is. GET /latest answers with a 302 to
/tag/<tag>, like https://github.com/<owner>/<repo>/releases/latest does, and
/tag/<anything> answers 200. The chosen port is written to <port-file>.
"""

import http.server
import os
import sys


def main() -> None:
    root, tag, port_file = sys.argv[1:4]

    class Handler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=root, **kwargs)

        def do_GET(self):
            if self.path.rstrip("/") == "/latest":
                self.send_response(302)
                self.send_header("Location", f"/tag/{tag}")
                self.end_headers()
            elif self.path.startswith("/tag/"):
                body = b"release page\n"
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                super().do_GET()

        def log_message(self, format, *args):
            sys.stderr.write("fake-release-server: " + (format % args) + "\n")

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    tmp = port_file + ".tmp"
    with open(tmp, "w", encoding="utf-8") as out:
        out.write(str(server.server_address[1]))
    os.replace(tmp, port_file)
    server.serve_forever()


if __name__ == "__main__":
    main()
