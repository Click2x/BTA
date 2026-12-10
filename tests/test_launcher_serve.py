"""launcher/serve.py: who may ask, what is served, and the background picture (no browser, no internet, no game data).

    python -I tests/test_launcher_serve.py -v
"""
import functools
import http.client
import http.server
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location("leonida_launcher_serve", ROOT / "launcher" / "serve.py")
serve = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(serve)

PNG = b"\x89PNG\r\n\x1a\n" + b"\0" * 24
JPEG = b"\xff\xd8\xff\xe0" + b"\0" * 24
WEBP = b"RIFF\x10\0\0\0WEBPVP8 " + b"\0" * 16


class QuietFiles(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        pass


class PictureTests(unittest.TestCase):
    def test_kinds_by_their_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            def put(name, data):
                path = os.path.join(tmp, name)
                Path(path).write_bytes(data)
                return path
            self.assertEqual(serve.picture_type(put("a.png", PNG)), "image/png")
            self.assertEqual(serve.picture_type(put("b.jpg", JPEG)), "image/jpeg")
            self.assertEqual(serve.picture_type(put("c.webp", WEBP)), "image/webp")
            self.assertEqual(serve.picture_type(put("d.jpg", PNG)), "image/png")      # by its bytes
            self.assertIsNone(serve.picture_type(put("e.png", b"not a picture at all")))
            self.assertIsNone(serve.picture_type(put("f.txt", PNG)))                    # not a picture's name
            self.assertIsNone(serve.picture_type(os.path.join(tmp, "missing.png")))

    def test_which_background(self):
        with tempfile.TemporaryDirectory() as tmp:
            old, new = os.path.join(tmp, "background.webp"), os.path.join(tmp, "background.jpg")
            Path(old).write_bytes(WEBP)
            Path(new).write_bytes(JPEG)
            os.utime(old, (1000, 1000))
            os.utime(new, (2000, 2000))
            self.assertEqual(serve.background_picture({"background": ""}, tmp), new)    # the newest one
            chosen = os.path.join(tmp, "mine.png")
            Path(chosen).write_bytes(PNG)
            self.assertEqual(serve.background_picture({"background": chosen}, tmp), chosen)
            self.assertEqual(serve.background_picture({"background": os.path.join(tmp, "no.png")}, tmp), "")
            os.remove(old)
            os.remove(new)
            self.assertEqual(serve.background_picture({"background": ""}, tmp), "")


class FetchTests(unittest.TestCase):
    def files_at(self, folder):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(QuietFiles, directory=folder))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_address[1]}/"

    def test_kept_by_what_came_back(self):
        with tempfile.TemporaryDirectory() as src, tempfile.TemporaryDirectory() as dst:
            Path(src, "art.jpg").write_bytes(WEBP)
            path = serve.fetch_art(dst, self.files_at(src) + "art.jpg")
            self.assertEqual(path, os.path.join(dst, "background.webp"))
            self.assertEqual(Path(path).read_bytes(), WEBP)
            self.assertEqual(serve.background_picture({"background": ""}, dst), path)

    def test_anything_else_is_not_kept(self):
        with tempfile.TemporaryDirectory() as src, tempfile.TemporaryDirectory() as dst:
            Path(src, "page.html").write_bytes(b"<html>not a picture</html>")
            url = self.files_at(src)
            with self.assertRaises(ValueError):
                serve.fetch_art(dst, url + "page.html")
            with self.assertRaises(OSError):
                serve.fetch_art(dst, url + "missing.jpg")
            self.assertEqual(os.listdir(dst), [])


class ServerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.picture = os.path.join(cls.tmp.name, "mine.png")
        Path(cls.picture).write_bytes(PNG)
        settings = os.path.join(cls.tmp.name, "launcher.json")
        Path(settings).write_text(json.dumps({"data_dir": cls.tmp.name, "mods_dir": cls.tmp.name,
                                              "background": cls.picture}), encoding="utf-8")
        cls.launcher = serve.Launcher(settings_path=settings, can_run=False)
        cls.token = "t" * 32
        handler = type("Handler", (serve.Handler,), {"launcher": cls.launcher, "token": cls.token})
        cls.server = serve.Server(("127.0.0.1", 0), handler)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.tmp.cleanup()

    def ask(self, method, path, headers=None, body=None):
        connection = http.client.HTTPConnection("127.0.0.1", self.server.server_address[1], timeout=20)
        connection.request(method, path, body=body, headers=headers or {})
        response = connection.getresponse()
        data = response.read()
        connection.close()
        return response.status, data

    def test_the_page_carries_the_token(self):
        status, data = self.ask("GET", "/")
        self.assertEqual(status, 200)
        self.assertIn(f'content="{self.token}"'.encode(), data)

    def test_the_api_needs_the_token(self):
        self.assertEqual(self.ask("GET", "/api/state")[0], 403)
        self.assertEqual(self.ask("GET", "/api/state", {"X-Leonida-Token": "wrong"})[0], 403)
        status, data = self.ask("GET", "/api/state", {"X-Leonida-Token": self.token})
        self.assertEqual(status, 200)
        state = json.loads(data)
        self.assertEqual(state["background"], self.picture)
        self.assertEqual(state["hero"]["kind"], "picture")

    def test_other_hosts_and_pages_are_refused(self):
        token = {"X-Leonida-Token": self.token}
        self.assertEqual(self.ask("GET", "/api/state", dict(token, Host="example.com"))[0], 403)
        self.assertEqual(self.ask("POST", "/api/play", dict(token, Origin="http://example.com"), b"{}")[0], 403)

    def test_pictures_need_the_cookie(self):
        self.assertEqual(self.ask("GET", "/media/background")[0], 403)
        self.assertEqual(self.ask("GET", "/media/background", {"Cookie": f"leonida={self.token}"}), (200, PNG))

    def test_preview_starts_nothing(self):
        status, data = self.ask("POST", "/api/tool", {"X-Leonida-Token": self.token}, json.dumps({"name": "build"}))
        self.assertEqual(status, 200)
        self.assertTrue(json.loads(data)["message"])
        self.assertIsNone(self.launcher.process)

    def test_no_fetch_with_a_picture(self):
        calls = []
        original = serve.fetch_art
        serve.fetch_art = lambda folder, *rest, **named: calls.append(folder) or ""
        try:
            self.launcher.ensure_art()
        finally:
            serve.fetch_art = original
        self.assertEqual(calls, [])

    def test_the_state_has_what_the_page_needs(self):
        state = json.loads(self.ask("GET", "/api/state", {"X-Leonida-Token": self.token})[1])
        self.assertEqual([p["id"] for p in state["presets"]], ["low", "medium", "high"])
        self.assertIn(state["pc"]["suggest"]["id"], ("low", "medium", "high"))
        self.assertTrue(state["saves"]["root"].startswith(self.tmp.name))
        self.assertEqual((state["saves"]["containers"], state["saves"]["checkpoints"]), ([], []))

    def test_the_logo_is_served(self):
        status, data = self.ask("GET", "/docs/banana/logo.svg")
        self.assertEqual(status, 200)
        self.assertIn(b"BTA", data)


class PageTests(unittest.TestCase):
    def test_the_pages_sample_presets_are_the_launchers(self):
        page = (ROOT / "launcher" / "index.html").read_text(encoding="utf-8")
        sample = page.split("/*PRESETS*/", 1)[1].split("/*END*/", 1)[0]
        self.assertEqual(json.loads(sample), json.loads(json.dumps(serve.core.PRESETS)))

    def test_nothing_is_loaded_from_elsewhere(self):
        page = (ROOT / "launcher" / "index.html").read_text(encoding="utf-8")
        self.assertNotRegex(page, r"(src|href)=\"https?:|url\((?!#)|@import")


FAKE_PLAY = """import sys
print("@@stage shaders Checking the shaders")
print("@@shaders 1200")
print("@@pipelines 5 4000")
print("args " + "|".join(sys.argv[1:]))
print("@@stage starting Starting the game")
"""


@unittest.skipUnless(os.name == "nt", "starts and stops processes the Windows way (CREATE_NO_WINDOW, taskkill)")
class StartTests(unittest.TestCase):
    """PLAY with a stand-in for bta_play.py in a temporary checkout: what it is given, and what happens to the saves."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.data = os.path.join(self.tmp.name, "data")
        Path(self.tmp.name, "bta_play.py").write_text(FAKE_PLAY, encoding="utf-8")
        Path(self.tmp.name, serve.core.EXPECTED_EXE).write_bytes(b"")
        saves = serve.core._saves_module()
        vdir = Path(saves.saves_root(self.data), "user", "config", saves.container_dir_name("SLOT"), "v1")
        vdir.mkdir(parents=True)
        (vdir / "0").write_bytes(b"made up")
        (vdir / "manifest").write_bytes(saves.build_manifest("SLOT", "SLOT", ["Save Game Data"]))
        self.settings = os.path.join(self.tmp.name, "launcher.json")
        Path(self.settings).write_text(json.dumps({"game_dir": self.tmp.name, "data_dir": self.data, "resolution": "1440"}),
                                       encoding="utf-8")
        for patch in (mock.patch.object(serve.core, "WINDOWS", True), mock.patch.object(serve.core, "game_running", lambda: False)):
            patch.start()
            self.addCleanup(patch.stop)

    def launcher(self, can_run=True):
        return serve.Launcher(settings_path=self.settings, can_run=can_run, repo=self.tmp.name)

    def run_to_the_end(self, launcher):
        launcher.process.wait(timeout=30)
        for _ in range(100):
            if launcher.kind == "" and launcher.log[-1].startswith("Exited"):
                return "\n".join(launcher.log)
            time.sleep(0.05)
        self.fail("the job did not end: " + "\n".join(launcher.log))

    def backups(self):
        folder = os.path.join(self.data, "save-backups")
        return os.listdir(folder) if os.path.isdir(folder) else []

    @unittest.skipUnless(os.name == "nt", "PLAY's Windows path")
    def test_continue(self):
        launcher = self.launcher()
        self.assertEqual(launcher.play(), "")
        log = self.run_to_the_end(launcher)
        self.assertIn("|--play-args=-Resolution '1440'", log)
        self.assertNotIn("@@", log)
        self.assertEqual(self.backups(), [])

    def test_the_runtimes_colours_are_left_out_and_a_fault_shows(self):
        launcher = self.launcher()
        code = r"import sys; print('\x1b[33m WARN\x1b[0m here'); sys.exit(3)"
        self.assertEqual(launcher.start("build", [sys.executable, "-c", code]), "")
        self.assertIn("\n WARN here\n", self.run_to_the_end(launcher))
        self.assertEqual(launcher.job_state, "Exited with code 3")

    def test_a_stop_is_not_shown_as_a_fault(self):
        launcher = self.launcher()
        self.assertEqual(launcher.start("build", [sys.executable, "-c", "import time; time.sleep(60)"]), "")
        self.assertEqual(launcher.stop(), "")
        launcher.process.wait(timeout=30)
        for _ in range(100):
            if launcher.job_state == "Ready":
                break
            time.sleep(0.05)
        self.assertEqual((launcher.job_state, launcher.log[-1]), ("Ready", "Stopped."))

    @unittest.skipUnless(os.name == "nt", "PLAY's Windows path")
    def test_a_new_game_keeps_the_old_story_as_a_zip(self):
        launcher = self.launcher()
        self.assertEqual(launcher.play("new"), "")
        self.assertIn("--new-game", self.run_to_the_end(launcher))
        self.assertEqual([n.split("-", 2)[2] for n in self.backups()], ["before-new.zip"])

    def test_not_started(self):
        launcher = self.launcher()
        self.assertIn("not in the library", launcher.play("checkpoint", "../../elsewhere"))
        self.assertIn("not a place", launcher.play("nowhere"))
        self.assertIsNone(launcher.process)
        self.assertEqual(self.backups(), [])

    def test_a_preview_touches_nothing(self):
        launcher = self.launcher(can_run=False)
        before = {str(p): p.stat().st_mtime_ns for p in Path(self.tmp.name).rglob("*")}
        for message in (launcher.play("new"), launcher.save_action("backup-all", None), launcher.tool("f1_aside"),
                        launcher.open_folder("saves")):
            self.assertTrue(message)
        self.assertEqual({str(p): p.stat().st_mtime_ns for p in Path(self.tmp.name).rglob("*")}, before)

    def test_f1_choices_are_set_aside_not_deleted(self):
        path = Path(serve.core.f1_file(self.tmp.name))
        path.parent.mkdir()
        path.write_text("LEONIDA_FRAME_GEN=4\n", encoding="utf-8")
        launcher = self.launcher()
        self.assertEqual(launcher.state()["f1"], ["frame generation"])
        launcher.tool("f1_aside")
        self.assertEqual(launcher.state()["f1"], [])
        kept = list(path.parent.glob("leonida-settings.txt.aside-*"))
        self.assertEqual([k.read_text(encoding="utf-8") for k in kept], ["LEONIDA_FRAME_GEN=4\n"])


if __name__ == "__main__":
    unittest.main()
