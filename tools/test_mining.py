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
        except (FileNotFoundError, ConnectionRefusedError, socket.timeout):
            pass
        time.sleep(0.1)
    raise TimeoutError(description)


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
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

    chat("stop")
    # Selection outlines inside a cell can miss a ray aimed at its center or outer faces.
    shelf = y + 24
    command(f"fill {x-2} {shelf-1} {z-2} {x+8} {shelf-1} {z+2} stone")
    command(f"tp @s {x+.5} {shelf} {z+.5}")
    for dx, small in [(3, "torch"), (6, "redstone_wire")]:
        command(f"setblock {x+dx} {shelf} {z} {small}")
        def on_shelf():
            return ctl(f"block {x+dx} {shelf} {z}")["block"]
        wait_for(game, lambda: on_shelf() == "minecraft:" + small, f"place {small}")
        chat("mine " + small)
        wait_for(game, lambda: on_shelf() == "minecraft:air", f"mine {small} using its outline")
        chat("stop")

    verify_backpack_wall(game, ctl, command, chat, x, y + 8, z)
    if host_path:
        chat("stop")

        def server_command(line):
            command("execute as SextantGuest at @s run sextant " + line)

        verify_backpack_wall(game, ctl, command, server_command, x, y + 16, z)


def verify_backpack_wall(game, ctl, command, chat, x, y, z):
    def ore(dy):
        return ctl(f"block {x + 2} {y + dy} {z}")["block"]

    command(f"fill {x} {y - 1} {z} {x + 4} {y - 1} {z} stone")
    command(f"fill {x + 2} {y} {z} {x + 2} {y + 1} {z} diamond_ore")
    command(f"tp @s {x + .5} {y} {z + .5}")
    for slot in range(9):
        command(f"item replace entity @s hotbar.{slot} with iron_pickaxe[damage=249]")
    command('item replace entity @s inventory.26 with iron_pickaxe[enchantments={"minecraft:efficiency":3}]')
    command("item replace entity @s inventory.25 with diamond_pickaxe")
    ctl("select 5")
    chat("set itemSaver true")
    chat("set allowInventory false")
    chat(f"goto {x + 2} {y} {z}")
    time.sleep(0.8)
    assert ore(0) == "minecraft:diamond_ore"
    chat("set autoTool false")
    chat("set allowInventory true")
    time.sleep(0.8)
    command('execute if items entity @s inventory.26 iron_pickaxe[enchantments={"minecraft:efficiency":3}]')
    assert ore(0) == "minecraft:diamond_ore"
    diamonds = ctl("inventory")["counts"].get("minecraft:diamond", 0)
    chat("set assumeExternalAutoTool true")
    chat("set autoTool true")
    time.sleep(0.8)
    command('execute if items entity @s inventory.26 iron_pickaxe[enchantments={"minecraft:efficiency":3}]')
    assert ore(0) == "minecraft:diamond_ore"
    chat("set assumeExternalAutoTool false")
    wait_for(game, lambda: ore(0) == ore(1) == "minecraft:air"
             and ctl("inventory")["counts"].get("minecraft:diamond", 0) > diamonds,
             "The backpack pickaxe did not harvest the ore wall")
    command("execute if items entity @s inventory.26 iron_pickaxe[damage=249]")
    command('execute if items entity @s hotbar.4 iron_pickaxe[enchantments={"minecraft:efficiency":3}]')
    command("execute if items entity @s inventory.25 diamond_pickaxe")


@contextmanager
def game_session(client, resources, arguments, *, instance=None, extra_env=None, cwd=None):
    with tempfile.TemporaryDirectory(prefix="sextant-survival-") as temporary:
        root = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith("SEXTANT_")}
        for key in ("SUNRISE_HOME", "SUNRISE_LAUNCHER_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR"):
            folder = root / key
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        env.update(extra_env or {})
        env.update(SUNRISE_NO_AUDIO="1", SUNRISE_LAUNCHER_NO_SELF_UPDATE="1", SUNRISE_TEST_LOOPBACK="1")
        env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (str(client.parent), env.get("LD_LIBRARY_PATH"))))
        game_dir = instance or root / "game"
        game_dir.mkdir(exist_ok=True)
        ctl_path = root / "ctl.sock"
        with (root / "game.log").open("w+") as log:
            game = subprocess.Popen([str(client), *arguments, "--render-distance", "2", "--control-socket", str(ctl_path),
                                     "--game-dir", str(game_dir), "--resources", str(resources)],
                                    cwd=cwd or game_dir, env=env, stdout=log, stderr=subprocess.STDOUT)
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


def verify_lan(client, resources, host, host_path, verify_case):
    wait_for(host, lambda: control(host_path, "state").get("player"), "The LAN host did not load", 120)
    with socket.socket() as available:
        available.bind(("127.0.0.1", 0))
        port = available.getsockname()[1]
    result = control(host_path, f"lan open {port} commands")
    if not result.get("ok"):
        raise RuntimeError(f"Opening the test world to LAN failed: {result}")
    with game_session(client, resources, ["--server", f"127.0.0.1:{port}", "--name", "SextantGuest"]) as (guest, path):
        wait_for(guest, lambda: control(path, "state").get("player"), "The guest did not join", 120)
        position = control(host_path, "state")["player"]["block_pos"]
        verify_case(guest, path, host_path)
        assert control(host_path, "state")["player"]["block_pos"] == position


def run_world(verify_case, description, world):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--client", type=Path, required=True, help="Sunrise executable with the combined mod loaded")
    parser.add_argument("--resources", type=Path, required=True, help="prepared Sunrise 26.3 resources")
    parser.add_argument("--lan", action="store_true", help="run the test as a guest on an integrated server")
    args = parser.parse_args()
    client = args.client.resolve(strict=True)
    resources = args.resources.resolve(strict=True)
    with game_session(client, resources, ["--world", world, "--creative", "--test-terrain", "--seed", "87"]) as (game, path):
        if args.lan:
            verify_lan(client, resources, game, path, verify_case)
        else:
            verify_case(game, path)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantMining")
    print("Verified survival drops, tool swaps, durability protection and cobweb mining.")
