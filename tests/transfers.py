"""Exercise the macOS pasteboard bridge and LocalSend v2 on loopback only."""
import base64
import unicodedata
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

root = Path(__file__).resolve().parents[1]
icon = root / "assets/icon.png"
text = "Crème brûlée 👋🏽\nsegunda línea"


class Receiver(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, body=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        info = {"alias": "Test Phone", "version": "2.1", "deviceType": "mobile"}
        self.reply(200 if self.path == "/api/localsend/v2/info" else 404, json.dumps(info).encode())

    def do_POST(self):
        state = self.server
        state.requests += 1
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        url = urlsplit(self.path)
        if url.path == "/api/localsend/v2/cancel":
            state.requests -= 1
            state.cancelled.append(parse_qs(url.query).get("sessionId", [None])[0])
            return self.reply(200)
        if url.path == "/api/localsend/v2/prepare-upload":
            data = json.loads(body)
            state.files = data["files"]
            state.client = hashlib.sha256(self.connection.getpeercert(True)).hexdigest().upper()
            state.claim = data["info"]["fingerprint"]
            if state.mode == "ignored":
                time.sleep(4)
                return
            if state.mode == "slow":
                time.sleep(1.4)
                return self.reply(403)
            if isinstance(state.mode, int):
                return self.reply(state.mode)
            if state.mode == "malformed":
                return self.reply(200, b"<html>")
            tokens = {k: "secret+token&" for k in state.files}
            if state.mode == "partial":
                tokens.popitem()
            if state.mode == "unknown":
                tokens = {"unknown": "token"}
            if state.mode == "empty":
                tokens = {}
            if state.mode == "blank":
                tokens = {k: "" for k in state.files}
            if state.mode == "change":
                (tmp / "mutable.bin").write_bytes(b"modified input")
            response = {"files": tokens}
            if state.mode != "missing":
                response["sessionId"] = "test-session"
            return self.reply(200, json.dumps(response).encode())
        if url.path != "/api/localsend/v2/upload":
            return self.reply(404)
        query = parse_qs(url.query)
        if query.get("token") != ["secret+token&"] or query.get("sessionId") != ["test-session"]:
            return self.reply(401)
        item = state.files[query["fileId"][0]]
        state.received[item["fileName"]] = body
        if state.mode == "uploadError":
            return self.reply(500, b"do not echo secret+token&")
        self.reply(204 if state.mode == "upload204" else 200)


def setup():
    global tmp, server, cert_hash, binary
    tmp = Path(work)
    binary = tmp / "helper"
    subprocess.run(["cargo", "build", "--locked", "--release", "--features", "test-pasteboard",
                    "--target-dir", "target/test"], cwd=root / "rust-helper", check=True)
    shutil.copy2(root / "rust-helper/target/test/release/localsend-helper", binary)
    subprocess.run(["clang", "-fobjc-arc", root / "tests/fixture.m", "-framework", "AppKit",
                    "-o", tmp / "fixture"], check=True)
    subprocess.run(["/usr/bin/openssl", "req", "-x509", "-nodes", "-newkey", "rsa:2048",
                    "-addext", "basicConstraints=critical,CA:FALSE", "-days", "1", "-subj", "/CN=server",
                    "-keyout", "server.key", "-out", "server.crt"],
                   check=True, cwd=tmp, stderr=subprocess.DEVNULL)
    # First use must generate a usable client identity even with an offline device.
    clip = copy("text", text)
    first = helper("send", "--ip", "127.0.0.1", "--port", "1", "--fingerprint", "0"*64,
                   "--revision", str(clip["revision"]))
    assert not first["ok"] and "connect" in first["error"], first
    folder = tmp / ".config/localsend-tinycast"
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(tmp / "server.crt", tmp / "server.key")
    ctx.load_verify_locations(cafile=str(folder / "client.crt"))
    ctx.verify_mode = ssl.CERT_REQUIRED
    cert_hash = hashlib.sha256(ssl.PEM_cert_to_DER_cert((tmp / "server.crt").read_text())).hexdigest()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Receiver)
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()


def helper(*args):
    return json.loads(subprocess.check_output([binary, *args], env=dict(os.environ, HOME=str(tmp)), timeout=12))


def copy(*args):
    subprocess.run([tmp / "fixture", *args], check=True)
    return helper("clipboard")


class Transfers(unittest.TestCase):
    def send(self, clip, mode="ok", ok=True, peer=None):
        server.requests, server.mode, server.received, server.cancelled = 0, mode, {}, []
        result = helper("send", "--ip", "127.0.0.1", "--port", str(server.server_port),
                        "--revision", str(clip["revision"]), "--fingerprint", peer or cert_hash)
        self.assertEqual(result["ok"], ok, result)
        self.assertNotIn("secret+token", json.dumps(result))
        if ok:
            self.assertEqual(server.client, server.claim)
            self.assertEqual(clip["kind"], result["kind"])
            if mode != 204:
                self.assertEqual(len(server.received), len(server.files))
                for meta in server.files.values():
                    data = server.received[meta["fileName"]]
                    self.assertEqual(meta["size"], len(data))
                    self.assertEqual(meta["sha256"], hashlib.sha256(data).hexdigest())
        return result

    def bridge(self, path, method="GET", headers=None):
        """One launchd-style connection: the helper gets the accepted socket as stdin."""
        listener = socket.create_server(("127.0.0.1", 0))
        client = socket.create_connection(listener.getsockname())
        accepted, _ = listener.accept()
        process = subprocess.Popen([binary, "bridge"], stdin=accepted, stdout=accepted, stderr=accepted,
                                   env=dict(os.environ, HOME=str(tmp)))
        accepted.close()
        listener.close()
        self.addCleanup(process.wait, 30)
        fields = {"Host": "127.0.0.1:53427", "X-LocalSend-Clipboard": "1", **(headers or {})}
        lines = [f"{method} {path} HTTP/1.1", *(f"{k}: {v}" for k, v in fields.items() if v), "", ""]
        with client:
            client.settimeout(25)
            client.sendall("\r\n".join(lines).encode())
            response = b"".join(iter(lambda: client.recv(65536), b""))
        head, body = response.split(b"\r\n\r\n", 1)
        return int(head.split()[1]), json.loads(body), process

    def bridge_send(self, revision, mode):
        server.requests, server.mode, server.received, server.cancelled = 0, mode, {}, []
        query = urlencode({"ip": "127.0.0.1", "port": server.server_port, "fingerprint": cert_hash,
                           "alias": "Mac & más", "revision": revision})
        status, reply, process = self.bridge("/send?" + query, "POST")
        self.assertEqual(status, 202, reply)
        return reply["job"], process

    def test_bridge_send(self):
        path = tmp / "private name.txt"
        path.write_text("hello")
        copy("files", path)
        status, clip, _ = self.bridge("/clipboard")
        self.assertEqual((status, set(clip)), (200, {"kind", "summary", "revision"}))
        job, _ = self.bridge_send(clip["revision"], "ok")
        self.assertEqual(self.bridge("/status?job=" + job)[1], {"done": True, "ok": True, "detail": path.name})
        self.assertEqual(server.received[path.name], b"hello")
        # The answer arrives before the person on the other device decides.
        job, _ = self.bridge_send(clip["revision"], "slow")
        result = self.bridge("/status?job=" + job)[1]
        self.assertFalse(result["ok"])
        self.assertIn("Declined", result["error"])

    def test_bridge_stopped_transfer(self):
        clip = copy("text", text)
        job, process = self.bridge_send(clip["revision"], "slow")
        process.kill()
        self.assertEqual(self.bridge("/status?job=" + job)[1]["error"], "Transfer stopped")

    def test_bridge_refuses_others(self):
        clip = copy("text", text)
        for headers in ({"X-LocalSend-Clipboard": None}, {"Origin": "https://example.com"},
                        {"Host": "example.com:53427"}):
            status, reply, _ = self.bridge("/clipboard", headers=headers)
            self.assertEqual((status, reply), (403, {"error": "Forbidden"}))
        self.assertEqual(self.bridge("/send")[0], 404)
        self.assertEqual(self.bridge("/status?job=../client.key")[0], 422)
        query = f"/send?ip=8.8.8.8&fingerprint={cert_hash}&revision={clip['revision']}"
        self.assertEqual(self.bridge(query, "POST")[1], {"error": "Invalid device IP"})

    def test_bridge_devices(self):
        status, found, _ = self.bridge(f"/devices?known=&port={server.server_port}")
        self.assertEqual(status, 200)
        self.assertEqual([d["alias"] for d in found["devices"]], ["Test Phone"])

    def test_text(self):
        for mode in (204, "ok", "upload204"):
            self.send(copy("text", text), mode)
            self.assertEqual(next(iter(server.files.values()))["preview"], text)
            if mode != 204:
                self.assertEqual(server.received["message.txt"], text.encode())

    def test_images_before_caption(self):
        for uti, mime in [("public.png", "png"), ("public.jpeg", "jpeg"), ("public.heic", "heic"),
                          ("com.compuserve.gif", "gif"), ("org.webmproject.webp", "webp"), ("public.tiff", "png")]:
            with self.subTest(uti=uti):
                image = icon
                if mime in ("jpeg", "gif", "heic"):
                    image = tmp / ("image." + mime)
                    subprocess.run(["sips", "-s", "format", mime, icon, "--out", image],
                                   check=True, stdout=subprocess.DEVNULL)
                elif mime == "webp":
                    image = tmp / "dot.webp"
                    image.write_bytes(base64.b64decode("UklGRiIAAABXRUJQVlA4IBYAAAAwAQCdASoBAAEADsD+JaQAA3AAAAAA"))
                clip = copy(uti, image)
                self.assertEqual(clip["mime"], "image/"+mime)
                self.send(clip)
                data = next(iter(server.received.values()))
                if uti == "public.tiff":
                    self.assertTrue(data.startswith(b"\x89PNG"))
                else:
                    self.assertEqual(data, image.read_bytes())

    def test_files_and_media(self):
        types = {"café.mp4": "video/mp4", "a.jpg": "image/jpeg", "b.mp3": "audio/mpeg",
                 "doc.pdf": "application/pdf", "empty.bin": "application/octet-stream"}
        for i, name in enumerate(types):
            (tmp/name).write_bytes(os.urandom(4*1024*1024 if i == 0 else (0 if name == "empty.bin" else 100)))
        clip = copy("files", *(tmp/name for name in types))
        self.send(clip)
        self.assertEqual({unicodedata.normalize("NFC", m["fileName"]): m["fileType"] for m in server.files.values()}, types)
        for name, data in server.received.items():
            self.assertEqual(data, (tmp/name).read_bytes())
        self.send(clip, "partial", False)
        self.assertEqual(len(server.received), len(types)-1)

    def test_folders(self):
        folder = tmp / "Photos"
        nested = folder / "día"
        nested.mkdir(parents=True)
        self.send(copy("files", folder), ok=False)
        (folder/".env").write_bytes(b"private")
        (folder/".DS_Store").touch()
        (folder/"link").symlink_to(icon)
        (nested/"a.png").write_bytes(icon.read_bytes())
        self.send(copy("files", folder))
        self.assertEqual(server.received, {"Photos/día/a.png": icon.read_bytes()})
        self.send(copy("files", folder, icon))
        self.assertEqual(len(server.received), 2)
        self.send(copy("files", folder/"link"), ok=False)
        self.assertEqual(server.requests, 0)

    def test_rejections(self):
        clip = copy("public.png", icon)
        for mode in (204, 401, 403, 409, 429, 500, 307, "malformed", "missing", "unknown", "blank", "empty", "uploadError"):
            with self.subTest(mode=mode):
                self.send(clip, mode, False)
                self.assertEqual(server.requests, 2 if mode == "uploadError" else 1)
        self.send(copy("text", text), "slow", False)
        self.send(copy("text", text), "empty", False)

    def test_script_command(self):
        server.requests, server.mode, server.received, server.cancelled = 0, "ok", {}, []
        (tmp/"assets").mkdir()
        (tmp/"scripts").mkdir()
        # The script has no port option, so a wrapper points it at the test receiver.
        wrapper = tmp/"assets/localsend-helper"
        wrapper.write_text(f'#!/bin/bash\nexec "{binary}" "$@" --port {server.server_port}\n')
        wrapper.chmod(0o755)
        script = shutil.copy2(root/"scripts/send-clipboard.sh", tmp/"scripts")
        copy("text", text)

        def run(*args):
            return subprocess.run(["/bin/bash", script, *args], env=dict(os.environ, HOME=str(tmp)),
                                  capture_output=True, text=True, timeout=12)
        waiting = "Sending text to Test Phone. Accept it there if asked…\n"
        for args in ([], ["phone"]):
            done = run(*args)
            self.assertEqual((done.returncode, done.stdout), (0, waiting + "Sent text to Test Phone\n"), done.stderr)
            self.assertEqual(server.received, {"message.txt": text.encode()})
        for args, mode, error, shown in ((["tablet"], "ok", "Available: Test Phone", ""),
                                         ([], 403, "Declined", waiting)):
            server.mode = mode
            done = run(*args)
            self.assertEqual((done.returncode, done.stdout), (1, shown))
            self.assertIn(error, done.stderr)
        # Running it twice must explain the wait instead of blaming the device.
        server.requests, server.mode = 0, "ignored"
        first = subprocess.Popen(["/bin/bash", script], env=dict(os.environ, HOME=str(tmp)),
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(first.stdout.readline(), waiting)
        done = run()
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertIn("previous send is still waiting", done.stderr)
        self.assertIn("No response", first.communicate(timeout=12)[1])
        self.assertEqual(server.requests, 1)
        server.mode = "ok"
        self.assertEqual(run().returncode, 0)

    def test_get_helper(self):
        project = tmp/"project"
        (project/"assets").mkdir(parents=True)
        for name in ("get-helper.sh", "package.json"):
            shutil.copy2(root/name, project)
        # A stand-in for curl that "downloads" from a local folder.
        release, bin_dir = tmp/"release", tmp/"bin"
        release.mkdir()
        bin_dir.mkdir()
        curl = bin_dir/"curl"
        curl.write_text('#!/bin/bash\nwhile [[ $1 != -o ]]; do shift; done\n'
                        f'cp "{release}/$(basename "$2")" "$2" 2>/dev/null || exit 22\n')
        curl.chmod(0o755)
        installed = project/"assets/localsend-helper"

        def run():
            env = dict(os.environ, PATH=f"{bin_dir}:/usr/bin:/bin")
            return subprocess.run(["/bin/bash", project/"get-helper.sh"], env=env, capture_output=True, text=True)
        missing = run()
        self.assertEqual(missing.returncode, 1, missing)
        self.assertIn("Could not download", missing.stderr)
        digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        (release/"localsend-helper.sha256").write_text(f"{digest}  localsend-helper\n")
        (release/"localsend-helper").write_bytes(b"altered")
        altered = run()
        self.assertEqual(altered.returncode, 1, altered)
        self.assertIn("damaged", altered.stderr)
        self.assertEqual(list((project/"assets").iterdir()), [])
        shutil.copy2(binary, release/"localsend-helper")
        self.assertEqual(run().returncode, 0)
        self.assertEqual(installed.read_bytes(), binary.read_bytes())
        self.assertIn("already installed", run().stdout)

    def test_versions_match(self):
        # get-helper.sh picks the release by package.json and trusts the helper's own answer.
        version = json.loads((root/"package.json").read_text())["version"]
        self.assertEqual(subprocess.check_output([binary, "version"], text=True).strip(), version)
        self.assertIn(f'version = "{version}"', (root/"switchblade/switchblade.toml").read_text())

    def test_unanswered_request_frees_the_device(self):
        clip = copy("text", text)
        self.assertIn("Accept the transfer", self.send(clip, "ignored", False)["error"])
        self.assertEqual(server.cancelled, [None])
        self.send(clip)
        self.assertEqual(server.cancelled, [])

    def test_failed_upload_ends_the_session(self):
        self.send(copy("public.png", icon), "uploadError", False)
        self.assertEqual(server.cancelled, ["test-session"])

    def test_changed_file(self):
        f = tmp / "mutable.bin"
        f.write_bytes(b"original")
        self.send(copy("files", f), "change", False)
        self.assertFalse(server.received)

    def test_wrong_certificate(self):
        self.send(copy("text", text), peer="0"*64, ok=False)
        self.assertEqual(server.requests, 0)

    def test_changed_or_empty_clipboard(self):
        old = copy("text", text)
        copy("text", "replacement")
        for clip in (old, copy("clear")):
            self.send(clip, ok=False)
            self.assertEqual(server.requests, 0)

    def test_private_log(self):
        self.send(copy("text", text))
        log = (tmp/".config/localsend-tinycast/debug.log").read_text()
        for value in (text[:5], "secret+token", "test-session", str(tmp), "message.txt"):
            self.assertNotIn(value, log)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        setup()
        try:
            unittest.main(verbosity=2)
        finally:
            server.shutdown()
            server.server_close()
            copy("clear")
