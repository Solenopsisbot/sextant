"""Exercise mining through chat in a disposable world using a Sextant-enabled Sunrise client."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time


def control(path, line):
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(8)
        connection.connect(str(path))
        connection.sendall((line + "\n").encode())
        return json.loads(connection.makefile("rb").readline())


def wait_for(game, condition, description, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if game.poll() is not None:
            raise RuntimeError(f"Sunrise exited with status {game.returncode}")
        try:
            if condition():
                return
        except (FileNotFoundError, ConnectionRefusedError):
            pass
        time.sleep(0.1)
    raise TimeoutError(description)


def verify(game, path):
    def ctl(line):
        return control(path, line)

    def command(line):
        result = ctl("command " + line)
        if not result.get("success"):
            raise RuntimeError(f"{line} failed: {result}")

    def chat(line):
        result = ctl("chat #" + line)
        if not result.get("ok"):
            raise RuntimeError(f"#{line} failed: {result}")

    def block(dx, dy):
        return ctl(f"block {x + dx} {y + dy} {z}")["block"]

    wait_for(game, lambda: ctl("state").get("player"), "The test world did not open", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 40
    command("gamemode survival @s")
    command(f"fill {x} {y - 2} {z} {x + 4} {y - 1} {z} stone")
    command(f"fill {x + 2} {y} {z} {x + 2} {y + 1} {z} diamond_ore")
    command(f"tp @s {x + .5} {y} {z + .5}")
    command("item replace entity @s hotbar.3 with iron_pickaxe")
    command("item replace entity @s hotbar.4 with golden_pickaxe")
    command("item replace entity @s hotbar.7 with diamond_pickaxe[damage=1551]")
    ctl("select 1")
    chat("set itemSaver true")
    chat(f"goto {x + 2} {y} {z}")

    def harvested():
        inventory = ctl("inventory")
        return (inventory["selected"] == 4 and inventory["counts"].get("minecraft:diamond", 0) > 0
                and all(block(2, dy) == "minecraft:air" for dy in (0, 1)))

    wait_for(game, harvested, "The ore wall did not yield a diamond using the iron pickaxe")
    command("item replace entity @s hotbar.6 with iron_sword")
    command(f"setblock {x + 3} {y - 1} {z} cobweb")
    ctl("select 7")
    chat("set useSwordToMine false")
    chat("mine 1 cobweb")
    wait_for(game, lambda: ctl("inventory")["selected"] != 7, "The prohibited sword remained selected")
    if block(3, -1) != "minecraft:cobweb":
        raise AssertionError("The protected sword check lost its target")
    chat("set useSwordToMine true")
    wait_for(game, lambda: block(3, -1) == "minecraft:air" and ctl("inventory")["selected"] == 7,
             "Mining did not resume with the sword from a supported stance")

    command(f"setblock {x + 4} {y - 1} {z} emerald_ore")
    chat("set itemSaver false")
    chat("mine 1 emerald_ore")
    wait_for(game, lambda: block(4, -1) == "minecraft:air" and ctl("inventory")["selected"] == 8
             and ctl("inventory")["counts"].get("minecraft:emerald", 0) > 0,
             "Disabling itemSaver did not make the worn diamond pickaxe available")


@contextmanager
def game_session(client, resources, arguments):
    with tempfile.TemporaryDirectory(prefix="sextant-survival-") as temporary:
        root = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith("SEXTANT_")}
        for key in ("SUNRISE_HOME", "SUNRISE_LAUNCHER_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR"):
            folder = root / key
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        env.update(SUNRISE_NO_AUDIO="1", SUNRISE_LAUNCHER_NO_SELF_UPDATE="1", SUNRISE_TEST_LOOPBACK="1")
        env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (str(client.parent), env.get("LD_LIBRARY_PATH"))))
        game_dir = root / "game"
        game_dir.mkdir()
        ctl_path = root / "ctl.sock"
        with (root / "game.log").open("w+") as log:
            game = subprocess.Popen([str(client), *arguments, "--render-distance", "2", "--control-socket", str(ctl_path),
                                     "--game-dir", str(game_dir), "--resources", str(resources)],
                                    cwd=game_dir, env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                yield game, ctl_path
            except Exception:
                log.seek(0)
                print("".join(log.readlines()[-20:]), end="")
                raise
            finally:
                game.terminate()
                try:
                    game.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    game.kill()
                    game.wait()


def run_world(verify_case, description, world, verify_lan=None):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--client", type=Path, required=True, help="Sunrise executable with the combined mod loaded")
    parser.add_argument("--resources", type=Path, required=True, help="prepared Sunrise 26.3 resources")
    if verify_lan:
        parser.add_argument("--lan", action="store_true", help="run the crossing as a guest on an integrated server")
    args = parser.parse_args()
    client = args.client.resolve(strict=True)
    resources = args.resources.resolve(strict=True)
    with game_session(client, resources, ["--world", world, "--creative", "--test-terrain", "--seed", "87"]) as (game, path):
        if verify_lan and args.lan:
            verify_lan(client, resources, game, path)
        else:
            verify_case(game, path)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantMining")
    print("Verified ore drops, hotbar choice, durability protection and cobweb mining.")
