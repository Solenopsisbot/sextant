"""Exercise build order, grouped layers, restocking, and layer skipping in a survival world."""
import json
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_layers(ctl, command, send, wait, instance, origin):
    x, y, z = origin
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    cells = [(0, 1, "bricks"), (1, 2, "air"), (1, 0, "air")]
    (folder / "layers.json").write_text(json.dumps({"blocks": [
        {"block": block, "offset": {"x": dx, "y": dy, "z": 0}}
        for dx, dy, block in cells
    ]}))
    ox = x + 2

    def block(dx, dy):
        return ctl(f"block {ox+dx} {y+dy} {z}")["block"].removeprefix("minecraft:")

    def set_block(dx, dy, value):
        command(f"setblock {ox+dx} {y+dy} {z} {value}")
        wait(lambda: block(dx, dy) == value, "fixture block update")

    def build():
        send(f"build layers.json {ox} {y} {z}")

    command("gamemode survival @s")
    command(f"setblock {x+5} {y+3} {z+1} barrier")
    command(f"fill {x-2} {y} {z-2} {x+5} {y+3} {z+1} air")
    command(f"fill {x-2} {y-1} {z-2} {x+5} {y-1} {z+1} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    if ctl("inventory")["counts"]:
        command("clear @s")
    set_block(0, 0, "stone")
    set_block(1, 0, "dirt")
    set_block(1, 2, "dirt")
    send("set buildInLayers true")
    send("set layerOrder true")
    send("set layerHeight 2")
    build()
    wait(lambda: block(1, 2) == "air", "complete available work in upper band")
    assert block(1, 0) == "dirt" and block(0, 1) == "air"
    command("item replace entity @s hotbar.3 with bricks")
    wait(lambda: block(0, 1) == "bricks" and block(1, 0) == "air", "restock then advance")

    set_block(0, 1, "air")
    set_block(1, 2, "dirt")
    set_block(1, 0, "dirt")
    send("set startAtLayer 1")
    build()
    wait(lambda: block(1, 0) == "air", "start at the second band")
    assert block(1, 2) == "dirt" and block(0, 1) == "air"

    set_block(1, 0, "dirt")
    send("set startAtLayer 0")
    build()
    wait(lambda: block(1, 2) == "air", "second upper pass")
    assert block(1, 0) == "dirt"
    send("set skipFailedLayers true")
    wait(lambda: block(1, 0) == "air", "skip the remaining unstocked layer")
    assert block(0, 1) == "air"

    # The first unsupported cell becomes placeable only after its neighbor is built.
    set_block(0, 0, "air")
    set_block(2, 1, "stone")
    command("item replace entity @s hotbar.3 with bricks 2")
    send(f"sel pos1 {ox} {y+1} {z}")
    send(f"sel pos2 {ox+1} {y+1} {z}")
    send("sel set bricks")
    wait(lambda: block(0, 1) == block(1, 1) == "bricks", "revisit the newly supported cell")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        assert result.get("success"), (line, result)

    def send(line):
        if host_path:
            command("execute as SextantGuest at @s run sextant " + line)
        else:
            assert ctl("chat #" + line).get("ok")

    def wait(test, label):
        wait_for(game, test, label, 45)

    wait_for(game, lambda: ctl("state").get("player"), "load world", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_layers(ctl, command, send, wait, (host_path or path).parent / "game", (x, y+36, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBuildLayers")
    print("Verified grouped construction, restocking, start layer, and failed-layer recovery.")
