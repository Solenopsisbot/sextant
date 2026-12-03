"""Build a named Sponge v3 schematic in a disposable Sunrise world."""

import gzip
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
    command(f"fill {x-1} {y-1} {z-1} {x+6} {y-1} {z+3} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    command("item replace entity @s hotbar.7 with oak_log 2")
    command(f"setblock {x+1} {y} {z+1} stone")
    command("item replace entity @s hotbar.3 with cobblestone 4")
    command("item replace entity @s hotbar.5 with bricks 4")
    command(f"setblock {x+3} {y} {z} gold_block")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "test platform arrival")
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

    wait(complete, "schematic blocks, signed offset, air and relative origin")
    wait(lambda: all(ctl("inventory")["counts"].get("minecraft:" + item) == count
                     for item, count in [("cobblestone", 3), ("bricks", 2), ("oak_log", 1)]),
         "survival material consumption")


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
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        build_marker(ctl, command, server, wait, host_path.parent / "game", (x, y+45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSchematic")
    print("Verified named Sponge v3 placement, relative origin, air preservation and inventory.")
