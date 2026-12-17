#!/usr/bin/env python3
"""Controlled delayed peers for the client deadline tests (#808), plus independent good servers.

Prints one line of ports: blackhole silent deaf_ws ws_echo http. Runs until stdin closes.
- blackhole: a listener whose accept queue is full, so a connect never completes;
- silent:    accepts and never sends (handshake reads stall);
- deaf_ws:   completes the WebSocket upgrade, then never reads (writes stall once buffers fill);
- ws_echo:   an independent WebSocket echo server (RFC 6455, written against the RFC, not Tinox);
- http:      Python's http.server answering 200 "ok".
"""
import base64
import hashlib
import http.server
import socket
import struct
import sys
import threading
import time

GUID = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def listener(backlog=64):
    s = socket.socket()
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(("127.0.0.1", 0))
    s.listen(backlog)
    return s


def serve(sock, handler):
    def loop():
        while True:
            c, _ = sock.accept()
            threading.Thread(target=handler, args=(c,), daemon=True).start()
    threading.Thread(target=loop, daemon=True).start()


def read_until(c, marker):
    data = b""
    while marker not in data:
        chunk = c.recv(4096)
        if not chunk:
            return None
        data += chunk
    return data


def upgrade(c):
    req = read_until(c, b"\r\n\r\n")
    if req is None:
        return False
    key = [l.split(b":", 1)[1].strip() for l in req.split(b"\r\n") if l.lower().startswith(b"sec-websocket-key:")][0]
    accept = base64.b64encode(hashlib.sha1(key + GUID).digest())
    c.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " + accept + b"\r\n\r\n")
    return True


def recv_exact(c, n):
    data = b""
    while len(data) < n:
        chunk = c.recv(n - len(data))
        if not chunk:
            raise EOFError
        data += chunk
    return data


held = []


def silent(c):
    held.append(c)


def deaf(c):
    c.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
    if upgrade(c):
        held.append(c)


def echo(c):
    try:
        if not upgrade(c):
            return
        while True:
            b0, b1 = recv_exact(c, 2)
            opcode, masked, length = b0 & 0x0F, b1 & 0x80, b1 & 0x7F
            if length == 126:
                length = struct.unpack(">H", recv_exact(c, 2))[0]
            elif length == 127:
                length = struct.unpack(">Q", recv_exact(c, 8))[0]
            mask = recv_exact(c, 4) if masked else b"\0\0\0\0"
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(recv_exact(c, length)))
            if opcode == 8:
                c.sendall(b"\x88\x02" + payload[:2])
                return
            header = bytes([0x80 | opcode]) + (bytes([length]) if length < 126 else b"\x7e" + struct.pack(">H", length))
            c.sendall(header + payload)
    except (EOFError, OSError):
        pass
    finally:
        c.close()


class Ok(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"ok")

    def log_message(self, *args):
        pass


def main():
    blackhole = listener(0)
    fillers = []
    for _ in range(16):
        f = socket.socket()
        f.setblocking(False)
        try:
            f.connect(blackhole.getsockname())
        except BlockingIOError:
            pass
        fillers.append(f)
    time.sleep(0.2)
    servers = {}
    for name, handler in (("silent", silent), ("deaf", deaf), ("echo", echo)):
        servers[name] = listener()
        serve(servers[name], handler)
    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ok)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    print(blackhole.getsockname()[1], servers["silent"].getsockname()[1], servers["deaf"].getsockname()[1],
          servers["echo"].getsockname()[1], httpd.server_address[1], flush=True)
    sys.stdin.read()


if __name__ == "__main__":
    main()
