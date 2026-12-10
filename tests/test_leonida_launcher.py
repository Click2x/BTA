"""tools/leonida_launcher.py: settings, the command line and the mod list (no display, no game data).

    python -I tests/test_leonida_launcher.py -v
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import leonida_launcher as launcher  # noqa: E402


def settings(**changes):
    value = dict(launcher.DEFAULTS, game_dir="D:/Games/GTA")
    value.update(changes)
    return value


class SettingsTests(unittest.TestCase):
    def test_round_trip_and_line_endings(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "sub", "launcher.json")
            launcher.save_settings(settings(dlss=False, resolution="1080", data_dir="E:/d"), path)
            with open(path, "rb") as f:
                raw = f.read()
            self.assertNotIn(b"\r", raw)
            self.assertTrue(raw.endswith(b"}\n"))
            loaded = launcher.load_settings(path)
            self.assertFalse(loaded["dlss"])
            self.assertEqual((loaded["resolution"], loaded["data_dir"]), ("1080", "E:/d"))

    def test_missing_or_broken_file_gives_defaults(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(launcher.load_settings(os.path.join(tmp, "none.json")), launcher.DEFAULTS)
            bad = os.path.join(tmp, "bad.json")
            Path(bad).write_text("{not json", encoding="utf-8")
            self.assertEqual(launcher.load_settings(bad), launcher.DEFAULTS)

    def test_wrong_types_and_unknown_keys_are_dropped(self):
        got = launcher.normalise({"dlss": "yes", "resolution": "999", "game_dir": 5, "extra": 1, "log": True})
        self.assertEqual(got["dlss"], True)
        self.assertEqual(got["resolution"], "")
        self.assertEqual(got["game_dir"], "")
        self.assertTrue(got["log"])
        self.assertNotIn("extra", got)
        self.assertEqual(launcher.normalise([1]), launcher.DEFAULTS)

    def test_game_folder_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertFalse(launcher.game_exe_present(tmp))
            Path(tmp, launcher.EXPECTED_EXE).write_bytes(b"")
            self.assertTrue(launcher.game_exe_present(tmp))
            self.assertFalse(launcher.game_exe_present(""))


class CommandTests(unittest.TestCase):
    def test_default_windows_command(self):
        command = launcher.play_command(settings(), repo="R", windows=True)
        self.assertEqual(command[:6], ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                                       os.path.join("R", "scripts", "play-d3d12.ps1")])
        self.assertEqual(command[6:], ["-Game", "D:/Games/GTA"])

    def test_every_option_maps_to_its_switch(self):
        command = launcher.play_command(
            settings(data_dir="E:/d", dlss=False, ray_tracing=True, real_gpu_time=True, smooth_motion=True, precompile=False,
                     series_x=True, quality=True, resolution="1440", capture=True, log=True),
            repo="R", windows=True)
        self.assertEqual(command[6:], ["-Game", "D:/Games/GTA", "-Data", "E:/d", "-NoDlss", "-RayTracing", "-RealGpuTime",
                                       "-SmoothMotion", "-NoPrecompile", "-SeriesX", "-Quality",
                                       "-Resolution", "1440", "-Capture", "-Log"])

    def test_the_newer_switches(self):
        got = launcher.switch_args(settings(series_s=True, series_x=True, dlss_mode="balanced", frame_gen=3,
                                            resolution="1080", aspect="21:9", present_scale="stretch",
                                            adapter="5070"))
        # Series S wins over Series X, and -Resolution is left out with a DLSS mode, as the script asks
        self.assertEqual(got, ["-SeriesS", "-Dlss", "balanced", "-FrameGen", "3", "-Aspect", "21:9",
                               "-PresentScale", "stretch", "-Adapter", "5070"])
        self.assertEqual(launcher.switch_args(settings(dlss=False, dlss_mode="quality", resolution="1080")),
                         ["-NoDlss", "-Resolution", "1080"])
        self.assertEqual(launcher.switch_args(settings(present_scale="stretch")), [])   # only with -Aspect

    def test_frame_generation_default_and_off(self):
        # 0, what every settings file written before -1 existed holds, is the script's own choice (2x where it runs)
        self.assertEqual(launcher.switch_args(settings(frame_gen=0)), [])
        self.assertEqual(launcher.switch_args(settings(frame_gen=-1)), ["-NoFrameGen"])
        self.assertEqual(launcher.normalise({"frame_gen": -1})["frame_gen"], -1)
        self.assertEqual(launcher.normalise({"frame_gen": -2})["frame_gen"], 0)

    def test_the_newer_settings_are_checked(self):
        got = launcher.normalise({"frame_gen": False, "dlss_mode": "max", "aspect": "21:9; calc", "adapter": 'a"b',
                                  "present_scale": "fill", "series_s": True, "series_x": True})
        self.assertEqual((got["frame_gen"], got["dlss_mode"], got["aspect"], got["adapter"], got["present_scale"]),
                         (0, "", "", "", ""))
        self.assertEqual((got["series_s"], got["series_x"]), (True, False))
        kept = launcher.normalise({"frame_gen": 4, "dlss_mode": "ultra", "aspect": " auto ", "adapter": "#1"})
        self.assertEqual((kept["frame_gen"], kept["dlss_mode"], kept["aspect"], kept["adapter"]),
                         (4, "ultra", "auto", "#1"))

    def test_switches_exist_in_the_script(self):
        text = (ROOT / "scripts" / "play-d3d12.ps1").read_text(encoding="utf-8")
        every = settings(dlss=False, ray_tracing=True, real_gpu_time=True, smooth_motion=True, precompile=False, series_x=True,
                         quality=True, resolution="720", capture=True, log=True, aspect="32:9",
                         present_scale="fit", adapter="#1", frame_gen=2)
        newer = settings(series_s=True, dlss_mode="quality", frame_gen=-1)
        for arg in launcher.switch_args(every) + launcher.switch_args(newer):
            if arg.startswith("-") and arg[1:].isalpha():
                self.assertIn("$" + arg[1:], text, arg)
        self.assertIn("$Game", text)
        self.assertIn("$Data", text)

    def test_linux_command(self):
        command = launcher.play_command(settings(game_dir="/g", series_x=True, dlss=False), repo="/r",
                                        windows=False)
        self.assertEqual(command, ["sh", os.path.join("/r", "scripts", "play-linux.sh"),
                                   os.path.join("/g", launcher.EXPECTED_EXE), "--series-x"])

    def test_no_game_folder_is_refused(self):
        with self.assertRaises(ValueError):
            launcher.play_command(settings(game_dir="  "), windows=True)

    def test_tools(self):
        for name, script in launcher.FETCH.items():
            command = launcher.tool_command(name, repo=str(ROOT), windows=True)
            self.assertEqual(command[:2], ["cmd", "/c"])
            self.assertTrue((ROOT / "d3d12" / script).is_file(), script)
        self.assertTrue(launcher.tool_command("build", repo="R", windows=True)[-1].endswith("build-nvidia.ps1"))
        with self.assertRaises(ValueError):
            launcher.tool_command("build", windows=False)
        with self.assertRaises(ValueError):
            launcher.tool_command("nope", windows=True)

    def test_state_follows_the_scripts_messages(self):
        state = "Starting"
        for line, want in (("Series S, 720p. F1 in the game: settings.\n", "Starting"),
                           ("Precompiling shaders (minutes) ...\n", "Preparing shaders"),
                           ("  1000 shaders\n", "Preparing shaders"),
                           ("log: x.log\n", "Running")):
            state = launcher.state_for_line(state, line)
            self.assertEqual(state, want, line)
        self.assertEqual(launcher.state_for_line("Starting", "  @@stage pipelines Preparing the shaders\n"), "Preparing the shaders")
        self.assertEqual(launcher.state_for_line("x", "@@stage starting Starting the game\n"), "Running")
        self.assertEqual(launcher.state_for_line("Starting", "Building the layer (a few minutes) ...\n"),
                         "Building the runtime")


class PresetTests(unittest.TestCase):
    def with_preset(self, name):
        return dict(settings(), **next(p["set"] for p in launcher.PRESETS if p["id"] == name))

    def test_what_each_preset_runs(self):
        self.assertEqual(launcher.switch_args(self.with_preset("low")), ["-SeriesS"])
        self.assertEqual(launcher.switch_args(self.with_preset("medium")), ["-SeriesX"])   # the script's own default
        self.assertEqual(launcher.switch_args(self.with_preset("high")), ["-SeriesX", "-Resolution", "1440"])
        for preset in launcher.PRESETS:
            chosen = self.with_preset(preset["id"])
            self.assertEqual(launcher.normalise(chosen), chosen)        # every value is one the settings file takes
            self.assertEqual((chosen["dlss_mode"], chosen["frame_gen"]), ("", 0))   # no -Dlss mode; the script's own 2x

    def test_the_default_start_is_unchanged(self):
        self.assertEqual(launcher.switch_args(dict(launcher.DEFAULTS)), [])

    def test_suggested_by_card_and_memory(self):
        def pick(name, gb, ram):
            return launcher.suggest_preset([{"name": name, "memory_gb": gb}], ram)
        self.assertEqual(pick("NVIDIA GeForce RTX 3090", 24.0, 63.7)["id"], "medium")
        self.assertEqual(pick("NVIDIA GeForce RTX 4060 Ti", 15.99, 31.2)["id"], "medium")
        self.assertEqual(pick("NVIDIA GeForce RTX 4070", 11.99, 31.2)["id"], "medium")
        self.assertEqual(pick("NVIDIA GeForce RTX 3090", 24.0, 23.5)["id"], "medium")
        small = pick("AMD Radeon RX 7600", 7.98, 31.2)
        self.assertEqual(small["id"], "low")
        self.assertTrue(small["warn"])
        self.assertFalse(pick("NVIDIA GeForce RTX 3090", 24.0, 63.7)["warn"])
        self.assertEqual(launcher.suggest_preset([], 64.0)["id"], "low")
        self.assertEqual(launcher.suggest_preset([{"name": "x", "memory_gb": None}], None)["id"], "low")
        two = [{"name": "Intel UHD", "memory_gb": 0.1}, {"name": "RTX 4090", "memory_gb": 24.0}]
        self.assertEqual(launcher.suggest_preset(two, 64.0)["id"], "medium")
        self.assertEqual(launcher.suggest_preset(two, 64.0, adapter="uhd")["id"], "low")

    def test_whose_files(self):
        kind = lambda name: launcher.card_kind([{"name": name, "memory_gb": 8}])
        self.assertEqual([kind(n) for n in ("NVIDIA GeForce RTX 3090", "NVIDIA GeForce RTX 2060 SUPER", "NVIDIA GeForce RTX 5070",
                                            "NVIDIA GeForce GTX 1080", "AMD Radeon RX 7900 XTX")],
                         ["rtx-old", "rtx-old", "rtx", "other", "other"])
        self.assertEqual(launcher.card_kind([]), "")

    def test_this_pc_can_be_read(self):
        self.assertIsInstance(launcher.graphics_cards(), list)
        if launcher.WINDOWS:
            self.assertGreater(launcher.memory_gb(), 1)


class F1Tests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def test_f1_choices(self):
        self.assertEqual(launcher.f1_choices(self.tmp.name), [])
        path = Path(launcher.f1_file(self.tmp.name))
        path.parent.mkdir()
        path.write_text("# Saved by the F1 menu = here\nLEONIDA_UPSCALE=\nLEONIDA_FPS_CAP=0\nLEONIDA_FRAME_GEN=2\n"
                        "LEONIDA_FSR_FRAMEGEN=0\n", encoding="utf-8")
        self.assertEqual(launcher.f1_choices(self.tmp.name), ["upscaling", "frame generation"])


class StartTests(unittest.TestCase):
    def command(self, *args, **changes):
        return launcher.start_command(settings(**changes), *args, repo="R", windows=True)

    def test_the_three_starts(self):
        plain = self.command()
        self.assertEqual(plain[:7], [sys.executable, "-I", "-X", "utf8", "-u", os.path.join("R", "bta_play.py"), "--game"])
        self.assertEqual(plain[7:], ["D:/Games/GTA", "--series-x"])
        self.assertEqual(self.command("new")[-1], "--new-game")
        self.assertEqual(self.command("checkpoint", "safe house-2026")[-1], "--checkpoint=safe house-2026")
        for bad in (("elsewhere",), ("checkpoint",), ("new", "a name")):
            with self.assertRaises(ValueError):
                self.command(*bad)
        with self.assertRaises(ValueError):
            self.command(game_dir="")

    def test_options_reach_the_script_once(self):
        got = self.command(series_s=True, log=True, data_dir="E:/d", resolution="1440", frame_gen=-1, adapter="RTX 3090")
        self.assertEqual(got[8:], ["--log", "--data", "E:/d",
                                   "--play-args=-NoFrameGen -Resolution '1440' -Adapter 'RTX 3090'"])
        self.assertEqual(launcher.ps_text(["-Adapter", "a'b", "-Log"]), "-Adapter 'a''b' -Log")

    def test_the_options_bta_play_takes(self):
        text = (ROOT / "bta_play.py").read_text(encoding="utf-8")
        for option in ("--game", "--series-x", "--log", "--data", "--no-build", "--play-args", "--new-game", "--checkpoint"):
            self.assertIn(f'"{option}"', text)

    def test_linux_continues_only(self):
        self.assertEqual(launcher.start_command(settings(game_dir="/g"), repo="/r", windows=False)[0], "sh")
        with self.assertRaises(ValueError):
            launcher.start_command(settings(game_dir="/g"), "new", repo="/r", windows=False)


class FolderTests(unittest.TestCase):
    def test_the_games_own_folder_is_bananas(self):
        with mock.patch.object(launcher, "local_data_dir", lambda: "L"):
            own = settings(data_dir="")
            self.assertEqual(launcher.game_data_dir(own, windows=True), os.path.join("L", "BananaTheftAuto", "data"))
            self.assertEqual(launcher.data_root(own, windows=True), os.path.join("L", "Leonida", "d3d12"))
            self.assertEqual(launcher.logs_dir(), os.path.join("L", "BananaTheftAuto", "logs"))
            self.assertEqual(launcher.game_data_dir(own, windows=False), os.path.join("L", "leonida", "data"))
        self.assertEqual(launcher.game_data_dir(settings(data_dir="E:/d"), windows=True), os.path.join("E:/d", "data"))

    def test_they_are_the_start_scripts(self):
        text = (ROOT / "scripts" / "play-d3d12.ps1").read_text(encoding="utf-8")
        self.assertIn('Join-Path $env:LOCALAPPDATA "BananaTheftAuto\\data"', text)
        self.assertIn('Join-Path $env:LOCALAPPDATA "Leonida\\d3d12"', text)

    def test_the_menus_game_folder(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "settings.json")
            self.assertEqual(launcher.menu_game_dir(path), "")
            Path(path).write_text(json.dumps({"game": tmp}), encoding="utf-8")
            self.assertEqual(launcher.menu_game_dir(path), "")       # no game in it
            Path(tmp, launcher.EXPECTED_EXE).write_bytes(b"")
            self.assertEqual(launcher.menu_game_dir(path), tmp)


class ModsAndPicturesTests(unittest.TestCase):
    def test_list_and_toggle_mods(self):
        with tempfile.TemporaryDirectory() as tmp:
            mod = Path(tmp, "alpha")
            mod.mkdir()
            manifest = mod / "mod.json"
            manifest.write_text(json.dumps({"name": "Alpha", "archetype_swaps": [{"from": "a_b", "to": "c_d"}]}),
                                encoding="utf-8")
            Path(tmp, "broken").mkdir()
            Path(tmp, "broken", "mod.json").write_text("{", encoding="utf-8")
            Path(tmp, "notamod").mkdir()
            rows, errors = launcher.list_mods(tmp)
            self.assertEqual([(r["folder"], r["name"], r["enabled"], r["swaps"]) for r in rows],
                             [("alpha", "Alpha", True, 1)])
            self.assertEqual(len(errors), 1)
            launcher.set_mod_enabled(rows[0]["path"], False)
            self.assertFalse(json.loads(manifest.read_text(encoding="utf-8"))["enabled"])
            self.assertNotIn(b"\r", manifest.read_bytes())
            self.assertFalse(launcher.list_mods(tmp)[0][0]["enabled"])
            self.assertEqual(launcher.list_mods(os.path.join(tmp, "missing")), ([], []))

    def test_newest_picture(self):
        with tempfile.TemporaryDirectory() as tmp:
            old, new = Path(tmp, "a", "old.png"), Path(tmp, "b", "new.png")
            old.parent.mkdir()
            new.parent.mkdir()
            old.write_bytes(b"x")
            new.write_bytes(b"x")
            Path(tmp, "note.txt").write_bytes(b"x")
            os.utime(old, (1000, 1000))
            os.utime(new, (2000, 2000))
            self.assertEqual(launcher.newest_picture([tmp]), str(new))
            self.assertIsNone(launcher.newest_picture([os.path.join(tmp, "none")]))


if __name__ == "__main__":
    unittest.main()
