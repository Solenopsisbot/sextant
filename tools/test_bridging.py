"""Verify survival bridge planning and placement in a disposable Sextant-enabled client."""

import socket
import time

from test_mining import control, game_session, run_world, wait_for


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
        if not ctl("chat #" + line).get("ok"):
            raise RuntimeError(f"#{line} failed")

    wait_for(game, lambda: ctl("state").get("player"), "World did not open", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 40
    command("gamemode survival @s")
    command(f"fill {x} {y - 1} {z} {x + 1} {y - 1} {z} stone")
    command(f"fill {x + 5} {y - 1} {z} {x + 6} {y - 1} {z} stone")
    command(f"tp @s {x + .5} {y} {z + .5}")
    command("item replace entity @s hotbar.5 with dirt 2")
    command("item replace entity @s hotbar.6 with chest 5")

    def floor():
        return [ctl(f"block {x + i} {y - 1} {z}")["block"] for i in (2, 3, 4)]

    command("item replace entity @s hotbar.4 with cobblestone")
    chat("set allowPlace false")
    chat(f"goto {x + 6} {y} {z}")
    time.sleep(0.7)
    assert floor() == ["minecraft:air"] * 3
    command("item replace entity @s hotbar.4 with air")
    chat("set allowPlace true")
    time.sleep(1)
    assert floor() == ["minecraft:air"] * 3, "Two blocks cannot span this three-block gap"
    command("item replace entity @s hotbar.4 with cobblestone")
    wait_for(game, lambda: ctl("state")["player"]["block_pos"] == [x + 6, y, z],
             "The player did not cross after receiving the third block")
    assert sorted(floor()) == ["minecraft:cobblestone", "minecraft:dirt", "minecraft:dirt"]
    inventory = ctl("inventory")["counts"]
    assert inventory.get("minecraft:dirt", 0) == inventory.get("minecraft:cobblestone", 0) == 0
    assert inventory["minecraft:chest"] == 5

    # Turn north and change the accepted item list while the goal is active.
    x += 6
    command(f"setblock {x} {y - 1} {z} crafting_table")
    command(f"setblock {x} {y - 1} {z - 3} stone")
    command("item replace entity @s hotbar.3 with oak_planks 2")
    chat(f"goto {x} {y} {z - 3}")
    time.sleep(0.7)
    assert ctl(f"block {x} {y - 1} {z - 1}")["block"] == "minecraft:air"
    chat("set acceptableThrowawayItems oak_planks")
    wait_for(game, lambda: ctl("state")["player"]["block_pos"] == [x, y, z - 3],
             "The player did not cross using the updated material list")
    for dz in (1, 2):
        assert ctl(f"block {x} {y - 1} {z - dz}")["block"] == "minecraft:oak_planks"
    assert ctl("state")["player"]["on_ground"]
    if host_path:
        assert control(host_path, f"block {x} {y - 1} {z - 1}")["block"] == "minecraft:oak_planks"


def verify_lan(client, resources, host, host_path):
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
        verify(guest, path, host_path)
        assert control(host_path, "state")["player"]["block_pos"] == position


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBridging", verify_lan)
    print("Verified two bridge crossings, material budgets, and live settings changes.")
