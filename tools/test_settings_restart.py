"""Check Sextant settings on disk and in a fresh game process."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
from pathlib import Path
import socket
import tempfile
import urllib.error
import urllib.request

from test_mining import control, game_session, wait_for


def verify(client, resources):
    with tempfile.TemporaryDirectory(prefix="sextant-settings-") as temp:
        root = Path(temp)
        original = root / "first"
        isolated = root / "second"
        relative = Path("config/sextant/settings.json")
        override = root / "custom.json"

        @contextmanager
        def session(instance, world, custom=None):
            with socket.socket() as available:
                available.bind(("127.0.0.1", 0))
                port = available.getsockname()[1]
            env = {"SEXTANT_API": "1", "SEXTANT_API_PORT": str(port)}
            if custom:
                env["SEXTANT_SETTINGS_FILE"] = str(custom)
            args = ["--world", world, "--creative", "--test-terrain", "--seed", "87"]
            with game_session(client, resources, args, instance=instance, extra_env=env,
                              cwd=root) as (game, sock):
                def settings(body=None):
                    data = json.dumps(body).encode() if body is not None else None
                    with urllib.request.urlopen(f"http://127.0.0.1:{port}/settings", data, timeout=8) as result:
                        return json.load(result)["settings"]

                def chat(line):
                    assert control(sock, "chat " + line)["ok"]

                def wait(test, label):
                    wait_for(game, test, label, 120)

                wait(lambda: control(sock, "state").get("player"), "load player")
                def messages():
                    return control(sock, "messages 10")["chat"]

                yield settings, chat, wait, messages
                control(sock, "quit")
                game.wait(timeout=60)

        path = original / relative
        with session(original, "FirstWorld") as (settings, chat, wait, messages):
            assert settings()["prefix"] == "#"
            chat("#set prefix !!")
            wait(lambda: path.is_file() and json.loads(path.read_text())["prefix"] == "!!", "chat auto-save")
            base = settings()
            candidates = [{**base, "followRadius": n} for n in range(4, 12)]
            with ThreadPoolExecutor(max_workers=4) as workers:
                assert list(workers.map(settings, candidates)) == candidates
            expected = settings()
            assert expected in candidates and json.loads(path.read_text()) == expected
            expected["allowBreak"] = False
            assert settings(expected) == json.loads(path.read_text()) == expected
        with session(original, "AnotherWorld") as (settings, chat, wait, messages):
            assert settings() == expected
            chat("!!set allowPlace false")
            wait(lambda: not settings()["allowPlace"], "use restored prefix")
            saved = settings()
            # A bad manual edit must keep the running configuration.
            path.write_text("{")
            chat("!!reload")
            wait(lambda: any("Could not reload Sextant settings" in line for line in messages()),
                 "report invalid file")
            assert path.read_text() == "{" and settings() == saved
            chat("!!set save")
            wait(lambda: path.read_text() != "{", "save active values again")
            assert json.loads(path.read_text()) == saved

            changed = {**saved, "prefix": "new!"}
            path.write_text(json.dumps(changed))
            chat("!!reload")
            wait(lambda: settings() == changed, "reload valid manual edit")
            # Simulate an unwritable destination, including when run as root.
            parked = path.with_suffix(".old")
            path.rename(parked)
            path.mkdir()
            try:
                try:
                    settings(expected)
                except urllib.error.HTTPError as err:
                    assert err.code == 500 and json.load(err)["error"] == "settings_save_failed"
                else:
                    raise AssertionError("failed write acknowledged")
                assert settings() == changed
            finally:
                path.rmdir()
                parked.rename(path)
        with session(isolated, "FirstWorld") as (settings, chat, wait, messages):
            assert settings()["prefix"] == "#" and settings()["allowBreak"]
            assert not (isolated / relative).exists()
        override.write_text(json.dumps({"prefix": "custom!", "chatControl": False}))
        with session(original, "FirstWorld", override) as (settings, chat, wait, messages):
            assert settings()["prefix"] == "custom!" and not settings()["chatControl"]
            chat("custom!set reset prefix")
            wait(lambda: json.loads(override.read_text())["prefix"] == "#", "save to explicit override")
            assert json.loads(path.read_text()) == changed
        assert not (root / relative).exists()
        print("Verified automatic save, restart, reload, failed writes, instance isolation and explicit override.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", required=True, type=Path)
    parser.add_argument("--resources", required=True, type=Path)
    args = parser.parse_args()
    verify(args.client.resolve(strict=True), args.resources.resolve(strict=True))
