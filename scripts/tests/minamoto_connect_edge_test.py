"""Exercise the Minamoto Connect ingress with nginx and a loopback Torii stub.

Run `python3 scripts/tests/minamoto_connect_edge_test.py -v` with Python 3.11+
plus nginx on PATH (or NGINX_BIN=/path/to/nginx). Uses ephemeral local ports,
synthetic tokens and a temporary prefix. No public service is contacted.
"""

import base64
import hashlib
import http.client
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


CONFIG = Path(__file__).resolve().parents[2] / 'configs/soranexus/nexus'
ORIGINS = ('https://soraswap.org', 'https://test.soraswap.org', 'https://uranai.app', 'https://minamoto.sora.org')
SESSION = '/v1/connect/session'
INSPECT = '/v1/accounts/inspect'
SID = base64.urlsafe_b64encode(bytes(range(32))).rstrip(b'=').decode()
MANAGEMENT = f'{SESSION}/{SID}'
DISCOVERY = ('/v1/accounts/capabilities', '/v1/explorer/blocks/1')
NGINX = os.environ.get('NGINX_BIN') or shutil.which('nginx')


class ToriiStub(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *args):
        pass

    def handle_request(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        self.server.observed.append((self.command, self.path, self.headers, body))
        if self.headers.get('Upgrade', '').lower() == 'websocket':
            key = self.headers['Sec-WebSocket-Key']
            guid = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
            accept = base64.b64encode(hashlib.sha1((key + guid).encode()).digest()).decode()
            self.send_response(101)
            self.send_header('Upgrade', 'websocket')
            self.send_header('Connection', 'Upgrade')
            self.send_header('Sec-WebSocket-Accept', accept)
            if self.headers['Sec-WebSocket-Protocol']:
                self.send_header('Sec-WebSocket-Protocol', self.headers['Sec-WebSocket-Protocol'])
            self.close_connection = True
        else:
            status = 204 if self.command == 'DELETE' else 200
            self.send_response(422 if body == b'{}' else status)
            # The ingress owns the browser policy even if Torii has its own CORS settings.
            self.send_header('Access-Control-Allow-Origin', '*')
            self.send_header('Access-Control-Allow-Credentials', 'true')
            self.send_header('Content-Length', '0')
        self.end_headers()

    do_GET = do_POST = do_DELETE = do_OPTIONS = handle_request


class MinamotoConnectEdgeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not NGINX:
            raise unittest.SkipTest('nginx is required (set NGINX_BIN to run the ingress smoke)')
        prefix = Path(cls.enterClassContext(tempfile.TemporaryDirectory()))
        (prefix / 'logs').mkdir()
        stub = ThreadingHTTPServer(('127.0.0.1', 0), ToriiStub)
        stub.observed = []
        cls.observed = stub.observed
        worker = threading.Thread(target=stub.serve_forever, daemon=True)
        worker.start()
        cls.addClassCleanup(stub.server_close)
        cls.addClassCleanup(worker.join)
        cls.addClassCleanup(stub.shutdown)
        with socket.socket() as available:
            available.bind(('127.0.0.1', 0))
            cls.port = available.getsockname()[1]
        conf = prefix / 'nginx.conf'
        conf.write_text(f'''daemon off;
master_process off;
pid logs/nginx.pid;
error_log stderr warn;
events {{}}
http {{
    access_log off;
    client_body_temp_path client_body_temp;
    proxy_temp_path proxy_temp;
    fastcgi_temp_path fastcgi_temp;
    uwsgi_temp_path uwsgi_temp;
    scgi_temp_path scgi_temp;
    upstream minamoto_connect_torii {{ server 127.0.0.1:{stub.server_port}; }}
    include "{CONFIG}/minamoto-connect-http.conf";
    server {{
        listen 127.0.0.1:{cls.port};
        server_name minamoto.sora.org;
        include "{CONFIG}/minamoto-connect-server.conf";
        location / {{ return 404; }}
    }}
}}
''')
        command = [NGINX, '-p', str(prefix), '-e', 'stderr', '-c', str(conf)]
        subprocess.run([*command, '-t'], check=True)
        process = subprocess.Popen(command)
        cls.addClassCleanup(process.wait, timeout=5)
        cls.addClassCleanup(process.terminate)
        for _ in range(100):
            if process.poll() is not None:
                raise RuntimeError(f'nginx exited with status {process.returncode}')
            try:
                with socket.create_connection(('127.0.0.1', cls.port), timeout=0.2):
                    return
            except ConnectionRefusedError:
                time.sleep(0.02)
        raise RuntimeError('nginx failed to listen on the loopback port')

    def request(self, method, path, headers=None, body=None):
        self.observed.clear()
        connection = http.client.HTTPConnection('127.0.0.1', self.port, timeout=4)
        self.addCleanup(connection.close)
        connection.request(method, path, headers={'Host': 'minamoto.sora.org', **(headers or {})}, body=body)
        response = connection.getresponse()
        response.read()
        return response

    def assert_origin(self, response, origin):
        self.assertEqual(response.headers.get_all('Access-Control-Allow-Origin'), [origin])
        self.assertNotEqual(response.headers.get('Access-Control-Allow-Credentials'), 'true')
        vary = ','.join(response.headers.get_all('Vary', [])).lower().replace(' ', '').split(',')
        self.assertIn('origin', vary)

    def test_allowed_preflights(self):
        for origin in ORIGINS:
            for path, method, header in ((SESSION, 'POST', 'content-type'), (INSPECT, 'POST', 'content-type'),
                                         (MANAGEMENT, 'DELETE', 'authorization')):
                with self.subTest(origin=origin, path=path):
                    response = self.request('OPTIONS', path, {
                        'Origin': origin, 'Access-Control-Request-Method': method,
                        'Access-Control-Request-Headers': header,
                    })
                    self.assertEqual(response.status, 204)
                    self.assert_origin(response, origin)
                    methods = response.headers['Access-Control-Allow-Methods'].replace(' ', '').split(',')
                    headers = response.headers['Access-Control-Allow-Headers'].lower().replace(' ', '').split(',')
                    self.assertIn(method, methods)
                    self.assertIn(header, headers)
                    self.assertEqual(self.observed, [])

    def test_forwards_browser_requests(self):
        for origin in ORIGINS:
            for method, path in [('POST', SESSION), ('POST', INSPECT), ('DELETE', MANAGEMENT),
                                 *(('GET', path) for path in DISCOVERY)]:
                with self.subTest(origin=origin, path=path):
                    headers = {'Origin': origin}
                    body = None
                    if method == 'POST':
                        headers['Content-Type'] = 'application/json'
                        body = b'{"fixture":true}'
                    if method == 'DELETE':
                        headers['Authorization'] = 'Bearer synthetic-management-token'
                    response = self.request(method, path, headers, body)
                    self.assertEqual(response.status, 204 if method == 'DELETE' else 200)
                    self.assert_origin(response, origin)
                    self.assertEqual(len(self.observed), 1)
                    upstream_method, upstream_path, upstream_headers, upstream_body = self.observed[0]
                    self.assertEqual((upstream_method, upstream_path, upstream_body), (method, path, body or b''))
                    if method == 'DELETE':
                        self.assertEqual(upstream_headers['Authorization'], headers['Authorization'])
                    if method == 'POST':
                        self.assertEqual(upstream_headers['Content-Type'], headers['Content-Type'])

    def test_native_discovery_and_torii_errors(self):
        for path in DISCOVERY:
            with self.subTest(path=path):
                self.assertEqual(self.request('GET', path).status, 200)
                self.assertEqual([(m, p) for m, p, _, _ in self.observed], [('GET', path)])
        response = self.request('POST', INSPECT, {'Origin': ORIGINS[0], 'Content-Type': 'application/json'}, b'{}')
        self.assertEqual(response.status, 422)
        self.assert_origin(response, ORIGINS[0])

    def test_restricts_origins_methods_and_routes(self):
        for origin in ('https://unlisted.example', 'null'):
            for method, path, headers in (
                ('POST', SESSION, {'Content-Type': 'application/json'}),
                ('OPTIONS', SESSION, {'Access-Control-Request-Method': 'POST',
                                      'Access-Control-Request-Headers': 'content-type'}),
                ('GET', f'/v1/connect/ws?sid={SID}&role=app', {'Connection': 'Upgrade', 'Upgrade': 'websocket'}),
            ):
                with self.subTest(origin=origin, method=method):
                    response = self.request(method, path, {'Origin': origin, **headers})
                    self.assertEqual(response.status, 403)
                    self.assertIsNone(response.headers['Access-Control-Allow-Origin'])
                    self.assertEqual(self.observed, [])
        for method, path in [('GET', SESSION), ('POST', MANAGEMENT), ('DELETE', INSPECT),
                             ('POST', DISCOVERY[0])]:
            with self.subTest(method=method, path=path):
                self.assertEqual(self.request(method, path, {'Origin': ORIGINS[0]}).status, 405)
                self.assertEqual(self.observed, [])
                response = self.request('OPTIONS', path, {'Origin': ORIGINS[0], 'Access-Control-Request-Method': method})
                self.assertEqual(response.status, 405)
                self.assertEqual(self.observed, [])
        for method, path in [('POST', '/v1/transactions'), ('GET', '/v1/connect/status/aggregate')]:
            with self.subTest(method=method, path=path):
                response = self.request(method, path, {'Origin': ORIGINS[0]})
                self.assertEqual(response.status, 404)
                self.assertEqual(self.observed, [])

    def test_websocket_upgrade(self):
        key = base64.b64encode(bytes(16)).decode()
        token = 'iroha-connect.token.v1.' + base64.urlsafe_b64encode(b'synthetic-app-token').rstrip(b'=').decode()
        for role, auth in [('app', {'Origin': ORIGINS[0], 'Sec-WebSocket-Protocol': token}),
                           ('wallet', {'Authorization': 'Bearer synthetic-wallet-token'})]:
            with self.subTest(role=role):
                path = f'/v1/connect/ws?sid={SID}&role={role}'
                response = self.request('GET', path, {'Upgrade': 'websocket', 'Connection': 'Upgrade',
                                        'Sec-WebSocket-Version': '13', 'Sec-WebSocket-Key': key, **auth})
                self.assertEqual(response.status, 101)
                self.assertEqual(response.headers['Sec-WebSocket-Accept'], 'ICX+Yqv66kxgM0FcWaLWlFLwTAI=')
                self.assertEqual(response.headers['Sec-WebSocket-Protocol'], auth.get('Sec-WebSocket-Protocol'))
                self.assertEqual(len(self.observed), 1)
                method, upstream_path, headers, _ = self.observed[0]
                self.assertEqual((method, upstream_path), ('GET', path))
                self.assertEqual(headers['Connection'].lower(), 'upgrade')
                self.assertEqual(headers['Upgrade'].lower(), 'websocket')
                for name, value in auth.items():
                    self.assertEqual(headers[name], value)


if __name__ == '__main__':
    unittest.main()
