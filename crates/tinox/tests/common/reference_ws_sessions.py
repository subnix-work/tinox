"""Independent client for the stateful WebSocket reference service (#827).

usage: reference_ws_sessions.py PROGRAM SESSIONS

Starts PROGRAM (built from examples/reference_ws_sessions with an OS-assigned port), then verifies
with independent raw-socket WebSocket clients:
  * SESSIONS concurrent sessions keep distinct totals (no cross-session state, no lost update);
  * reconnecting to a session resumes its total, two connections on one session share it;
  * a slow client that never reads does not stall the others, and is cleaned up when dropped;
  * an idle session expires after SESSION_TTL_MS and a later join starts again at 0;
  * threads, open file descriptors and RSS return to bounded levels after every client is gone;
  * SIGTERM drains: the service stops, reports its final state and leaves no listener.
Prints one "observation ..." line per measurement; any failed expectation raises.
"""
import concurrent.futures
import os
import random
import signal
import socket
import subprocess
import sys
import time

PROGRAM, SESSIONS = sys.argv[1], int(sys.argv[2])
TTL_MS = 400
THREAD_SLACK = 4          # threads allowed above the idle baseline after cleanup
FD_SLACK = 4              # file descriptors allowed above the idle baseline after cleanup
RSS_SLACK_KB = 64 * 1024  # retained memory allowed above the idle baseline after cleanup


def exact(conn, n):
    data = b''
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise AssertionError(f'connection closed after {len(data)} of {n} bytes')
        data += chunk
    return data


class Client:
    def __init__(self, port, rcvbuf=None):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        if rcvbuf:  # before connect, so the advertised window stays small
            self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, rcvbuf)
        self.sock.settimeout(10)
        self.sock.connect(('127.0.0.1', port))
        self.sock.sendall(b'GET /sessions HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n'
                          b'Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n'
                          b'Sec-WebSocket-Version: 13\r\n\r\n')
        head = b''
        while not head.endswith(b'\r\n\r\n'):
            head += exact(self.sock, 1)
        assert head.startswith(b'HTTP/1.1 101'), head

    def send(self, text):
        payload = text.encode()
        assert len(payload) < 126
        mask = os.urandom(4)
        self.sock.sendall(bytes([0x81, 0x80 | len(payload)]) + mask +
                          bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def recv(self):
        first, second = exact(self.sock, 2)
        assert first == 0x81, f'unexpected frame {first:#x}'
        n = second & 0x7f
        if n == 126:
            n = int.from_bytes(exact(self.sock, 2), 'big')
        return exact(self.sock, n).decode()

    def ask(self, text):
        self.send(text)
        return self.recv()

    def close(self):
        try:
            mask = os.urandom(4)
            self.sock.sendall(bytes([0x88, 0x82]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(b'\x03\xe8')))
        except OSError:
            pass
        self.sock.close()


def resources(pid):
    threads = len(os.listdir(f'/proc/{pid}/task'))
    fds = len(os.listdir(f'/proc/{pid}/fd'))
    rss = next(int(l.split()[1]) for l in open(f'/proc/{pid}/status') if l.startswith('VmRSS:'))
    return threads, fds, rss


def stats(port):
    c = Client(port)
    try:
        return dict(kv.split('=') for kv in c.ask('stats').split())
    finally:
        c.close()


def settle(pid, port, baseline, what):
    """Waits until threads/fds are back near the baseline; returns the final sample."""
    deadline = time.time() + 10
    while True:
        sample = resources(pid)
        if sample[0] <= baseline[0] + THREAD_SLACK and sample[1] <= baseline[1] + FD_SLACK:
            break
        if time.time() > deadline:
            raise AssertionError(f'{what}: resources not released: threads/fds/rss {sample}, baseline {baseline}')
        time.sleep(0.05)
    assert sample[2] <= baseline[2] + RSS_SLACK_KB, f'{what}: retained memory {sample[2]} kB, baseline {baseline[2]} kB'
    print(f'observation {what}: threads={sample[0]} fds={sample[1]} rss_kb={sample[2]} '
          f'(baseline threads={baseline[0]} fds={baseline[1]} rss_kb={baseline[2]})', flush=True)
    return sample


def session_worker(port, index):
    """One independent client: joins its own session, adds known amounts, reconnects, checks the total."""
    sid = f's{index}'
    expected = 0
    c = Client(port)
    assert c.ask(f'join {sid}') == f'joined {sid} 0'
    rng = random.Random(index)
    for _ in range(20):
        amount = rng.randint(1, 9)
        expected += amount
        reply = c.ask(f'add {amount}')
        assert reply == f'total {sid} {expected}', (sid, reply, expected)
    c.close()
    again = Client(port)
    assert again.ask(f'join {sid}') == f'joined {sid} {expected}', 'reconnect must resume the session'
    assert again.ask('get') == f'total {sid} {expected}'
    again.close()
    return expected


def main():
    process = subprocess.Popen([PROGRAM], cwd=os.path.dirname(PROGRAM), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               text=True, env={**os.environ, 'SESSION_TTL_MS': str(TTL_MS)})
    try:
        line = process.stdout.readline()
        while line and not line.startswith('listening '):
            line = process.stdout.readline()
        assert line, f'service exited before listening: {process.stderr.read()}'
        port = int(line.split()[1])
        time.sleep(0.2)
        baseline = resources(process.pid)

        # Protocol errors are answered, not fatal.
        c = Client(port)
        assert c.ask('get') == 'error not joined'
        assert c.ask('bogus') == 'error unknown command'
        c.close()

        # Concurrent independent sessions: distinct totals, no lost update, reconnect resumes.
        started = time.time()
        with concurrent.futures.ThreadPoolExecutor(SESSIONS) as pool:
            totals = list(pool.map(lambda i: session_worker(port, i), range(SESSIONS)))
        print(f'observation sessions={SESSIONS} messages={SESSIONS * 23} seconds={time.time() - started:.2f}', flush=True)
        for i, total in enumerate(totals):
            c = Client(port)
            assert c.ask(f'join s{i}') == f'joined s{i} {total}', f'session s{i} changed after its client left'
            c.close()

        # Two connections on one session share it.
        a, b = Client(port), Client(port)
        assert a.ask('join shared') == 'joined shared 0'
        assert b.ask('join shared') == 'joined shared 0'
        assert a.ask('add 5') == 'total shared 5'
        assert b.ask('add 2') == 'total shared 7'
        assert a.ask('get') == 'total shared 7'
        a.close()
        b.close()

        # A slow client that never reads its replies must not stall the others.
        slow = Client(port, rcvbuf=4096)
        slow_id = 'slow-' + 'x' * 100  # long id: every reply is ~120 bytes
        slow.ask(f'join {slow_id}')
        # Flood until our own send blocks: then the server's worker for this connection is itself
        # blocked writing replies nobody reads.
        slow.sock.settimeout(0.5)
        flooded = 0
        while flooded < 200000:
            try:
                slow.send('add 1')
                flooded += 1
            except OSError:
                break
        assert flooded < 200000, 'the slow client never filled its buffers'
        print(f'observation slow-client: blocked after {flooded} unread requests', flush=True)
        quick = Client(port)
        t0 = time.time()
        assert quick.ask('join quick') == 'joined quick 0'
        assert quick.ask('add 1') == 'total quick 1'
        quick.close()
        print(f'observation slow-client: other client answered in {time.time() - t0:.3f}s', flush=True)
        assert time.time() - t0 < 2, 'a slow client stalled another session'
        # The slow client catches up: every request it sent is answered, in order, none lost.
        slow.sock.settimeout(10)
        for n in range(1, flooded + 1):
            reply = slow.recv()
            assert reply == f'total {slow_id} {n}', f'slow client reply {n}: {reply}'
        assert slow.ask('get') == f'total {slow_id} {flooded}'
        slow.close()
        # A client that disconnects while the server is blocked writing to it releases its worker.
        dropped = Client(port, rcvbuf=4096)
        dropped.ask(f'join {slow_id}')
        dropped.sock.settimeout(0.5)
        try:
            while True:
                dropped.send('add 1')
        except OSError:
            pass
        dropped.sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b'\x01\x00\x00\x00\x00\x00\x00\x00')
        dropped.sock.close()  # RST with unread replies

        settle(process.pid, port, baseline, 'after-clients')

        # Expiration: every session above is idle now; after the TTL they expire.
        time.sleep(TTL_MS / 1000 * 2)
        s = stats(port)
        print(f'observation after-expiry: {s}', flush=True)
        assert s['sessions'] == '0' and s['connected'] == '0' and int(s['expired']) >= SESSIONS + 3, s
        c = Client(port)
        assert c.ask('join s0') == 'joined s0 0', 'an expired session must start again at 0'
        c.close()
        settle(process.pid, port, baseline, 'after-expiry')

        # Graceful shutdown with a connected client.
        held = Client(port)
        assert held.ask('join held') == 'joined held 0'
        process.send_signal(signal.SIGTERM)
        out, err = process.communicate(timeout=15)
        held.sock.close()
        assert process.returncode == 0, f'exit {process.returncode}\n{out}\n{err}'
        stopped = [l for l in out.splitlines() if l.startswith('stopped ')]
        assert stopped, f'no @OnStop report\n{out}\n{err}'
        print(f'observation shutdown: {stopped[-1]}', flush=True)
        assert ' connected=0 ' in stopped[-1], f'connection still attached at disposal: {stopped[-1]}'
        try:
            socket.create_connection(('127.0.0.1', port), timeout=1).close()
            raise AssertionError('listener still open after shutdown')
        except ConnectionRefusedError:
            pass
        print('reference-ws-sessions: ok', flush=True)
    finally:
        if process.poll() is None:
            process.kill()
            out, err = process.communicate()
            sys.stderr.write(f'--- service stdout\n{out}\n--- service stderr\n{err}\n')


if __name__ == '__main__':
    main()
