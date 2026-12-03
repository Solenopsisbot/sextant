"""Build a named Sponge v3 schematic in a disposable Sunrise world."""

import gzip
import json
from pathlib import Path
import struct

from test_mining import control, run_world, wait_for


def marker():
    def tag(kind, name, payload):
        name = name.encode()
        return bytes([kind]) + struct.pack(">H", len(name)) + name + payload

    def compound(name, tags):
        return tag(10, name, b"".join(tags) + b"\0")

    def integer(name, value):
        return tag(3, name, struct.pack(">i", value))

    # X advances first. The front row has a two-high pillar, the back has one block.
    data = bytes([128, 1, 0, 5, 7, 7, 0, 0, 0])
    blocks = compound("Blocks", [
        compound("Palette", [integer("air", 0), integer("cobblestone", 128), integer("bricks", 7), integer("oak_log[axis=x]", 5)]),
        tag(7, "Data", struct.pack(">i", len(data)) + data),
    ])
    return gzip.compress(compound("", [compound("Schematic", [
        integer("Version", 3), integer("DataVersion", 3955),
        *(tag(2, key, struct.pack(">H", 2)) for key in ("Width", "Length", "Height")),
        tag(11, "Offset", struct.pack(">iiii", 3, -1, 0, 1)), blocks,
    ])]), mtime=0)


def build_marker(ctl, command, dispatch, wait, instance, origin):
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    (folder / "marker.schem").write_bytes(marker())
    x, y, z = origin
    command("gamemode survival @s")
    command(f"setblock {x+6} {y+4} {z+3} barrier")
    command(f"fill {x-1} {y} {z-1} {x+6} {y+4} {z+3} air")
    command(f"fill {x-1} {y-1} {z-1} {x+6} {y-1} {z+3} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    command("item replace entity @s hotbar.7 with oak_log 2")
    command(f"setblock {x+1} {y} {z+1} stone")
    command("item replace entity @s hotbar.3 with cobblestone 4")
    command("item replace entity @s hotbar.5 with bricks 4")
    command(f"setblock {x+3} {y} {z} gold_block")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "test platform arrival")
    dispatch("set buildIgnoreBlocks gold_block")
    dispatch("build marker.schem ~3 ~ ~-1")
    expected = [
        (2, 0, 0, "cobblestone"),
        (3, 0, 1, "bricks"),
        (2, 1, 0, "bricks"),
        (2, 0, 1, "oak_log[axis=x]"),
        (3, 0, 0, "gold_block"),
    ]

    def complete():
        return all(ctl(f"block {x+dx} {y+dy} {z+dz}")["state"] == "minecraft:" + state
                   for dx, dy, dz, state in expected)

    try:
        wait(complete, "schematic blocks, signed offset, air and relative origin")
    except TimeoutError as error:
        observed = [ctl(f"block {x+dx} {y+dy} {z+dz}")["state"] for dx, dy, dz, _ in expected]
        raise AssertionError((observed, ctl("state")["player"]["block_pos"], ctl("inventory")["counts"])) from error
    wait(lambda: all(ctl("inventory")["counts"].get("minecraft:" + item) == count
                     for item, count in [("cobblestone", 3), ("bricks", 2), ("oak_log", 1)]),
         "survival material consumption")

    def at(dx, dy, dz):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def change(dx, dy, dz, block):
        command(f"setblock {x+dx} {y+dy} {z+dz} {block}")
        wait(lambda: at(dx, dy, dz) == block, "world update for " + block)

    build = f"build marker.schem {x+3} {y} {z-1}"
    command("item replace entity @s hotbar.0 with iron_pickaxe")
    dispatch("set buildIgnoreBlocks []")
    dispatch("set allowPlace false")
    change(3, 0, 1, "dirt")
    dispatch(build)
    wait(lambda: at(3, 0, 0) == "air", "clear the gold obstruction in schematic air")
    assert at(3, 0, 1) == "dirt"

    # Preserve an occupied bricks cell, but still refill the missing upper brick.
    dispatch("set allowPlace true")
    dispatch("set buildIgnoreExisting true")
    change(2, 1, 0, "air")
    dispatch(build)
    wait(lambda: at(2, 1, 0) == "bricks", "fill an empty cell with buildIgnoreExisting")
    assert at(3, 0, 1) == "dirt"

    # A skipped schematic material may be left missing or occupied. A request
    # mapped to air must be cleared even when the existing block is on the ignore list.
    dispatch("set buildIgnoreExisting false")
    dispatch("set buildSkipBlocks bricks,air")
    dispatch("set okIfAir cobblestone")
    dispatch("set buildIgnoreBlocks cobblestone")
    change(2, 1, 0, "air")
    change(3, 0, 0, "gold_block")
    dispatch(build)
    wait(lambda: at(2, 0, 0) == "air", "clear the schematic material mapped to air")
    assert at(3, 0, 0) == "gold_block" and at(3, 0, 1) == "dirt"

    command("item replace entity @s hotbar.5 with bricks 2")
    dispatch("set buildSkipBlocks air")
    dispatch("set okIfAir []")
    dispatch(build)
    wait(lambda: at(3, 0, 1) == at(2, 1, 0) == "bricks" and at(2, 0, 0) == "cobblestone",
         "replace the occupied cell and finish remaining placements")
    assert at(3, 0, 0) == "gold_block"
    for setting in ("okIfAir", "buildSkipBlocks", "buildIgnoreBlocks"):
        dispatch("set " + setting + " []")

    # A water cell in a stone basin is left alone. Protect a dirt block in
    # explicit schematic air and use the last placement as the completion signal.
    change(4, -2, 0, "stone")
    change(4, -1, 0, "water")
    change(5, 0, 0, "dirt")
    bank = {"blocks": [
        {"offset": {"x": 0, "y": 0, "z": 0}, "block": "bricks"},
        {"offset": {"x": 1, "y": 1, "z": 0}, "block": "air"},
        {"offset": {"x": 1, "y": 1, "z": 1}, "block": "cobblestone"},
    ]}
    (folder / "bank.json").write_text(json.dumps(bank))
    dispatch("set okIfWater true")
    dispatch("set blocksToDisallowBreaking dirt")
    dispatch(f"build bank.json {x+4} {y-1} {z}")
    wait(lambda: at(5, 0, 1) == "cobblestone", "finish alongside water and a protected block")
    assert at(4, -1, 0) == "water" and at(5, 0, 0) == "dirt"
    dispatch("set blocksToDisallowBreaking []")
    dispatch("set okIfWater false")
    command("item replace entity @s hotbar.5 with bricks 1")
    dispatch(f"build bank.json {x+4} {y-1} {z}")
    wait(lambda: at(4, -1, 0) == "bricks" and at(5, 0, 0) == "air",
         "displace the water source and clear the formerly protected dirt")


def check_newly_loaded(game, path, ctl, command, chat, x, y, z):
    target = x + 192
    folder = path.parent / "game" / "schematics"
    (folder / "distant.json").write_text(json.dumps({"blocks": [
        {"offset": {"x": delta, "y": 0, "z": 0}, "block": "bricks"} for delta in (0, 1)
    ]}))
    # Bring the destination into view while the builder is still travelling.
    def travel(px):
        command(f"tp @s {px+.5} {y+1} {z+.5}")
        wait_for(game, lambda: ctl(f"block {px} {y} {z}")["loaded"], "chunk arrival")

    travel(target)
    command(f"fill {target-3} {y-1} {z-1} {target+3} {y-1} {z+1} stone")
    command(f"setblock {target} {y} {z} gold_block")
    travel(x)
    command(f"fill {x-1} {y-1} {z-1} {x+26} {y-1} {z+1} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait_for(game, lambda: not ctl(f"block {target} {y} {z}")["loaded"], "distant chunk unload")
    command("item replace entity @s hotbar.5 with bricks 2")
    chat("set buildIgnoreExisting true")
    chat(f"build distant.json {target} {y} {z}")
    wait_for(game, lambda: ctl("state")["player"]["block_pos"][0] > x, "approach an unloaded build")
    travel(target - 2)
    wait_for(game, lambda: ctl(f"block {target-2} {y-1} {z}")["block"] == "minecraft:stone",
             "reload the landing platform")
    command(f"tp @s {target-2+.5} {y} {z+.5}")
    wait_for(game, lambda: ctl(f"block {target+1} {y} {z}")["block"] == "minecraft:bricks",
             "finish the newly loaded build")
    assert ctl(f"block {target} {y} {z}")["block"] == "minecraft:gold_block"
    assert ctl("inventory")["counts"].get("minecraft:bricks") == 1


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        assert result.get("success"), (line, result)

    def chat(line):
        assert ctl("chat #" + line).get("ok")

    def wait(condition, label):
        wait_for(game, condition, label)

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    build_marker(ctl, command, chat, wait, path.parent / "game", (x, y+30, z))
    if not host_path:
        check_newly_loaded(game, path, ctl, command, chat, x, y+40, z)
    else:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        build_marker(ctl, command, server, wait, host_path.parent / "game", (x, y+45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSchematic")
    print("Verified named Sponge v3 placement, relative origin, selective clearing, occupied-cell replacement and inventory.")
