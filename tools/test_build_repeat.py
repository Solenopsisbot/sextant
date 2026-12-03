"""Verify repetition counts, offset replacement masks, and stopping an unbounded build."""
import json
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_repeat(ctl, command, send, wait, instance, origin):
    x, y, z = origin
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    (folder / "tile.json").write_text(json.dumps({"blocks": [
        {"offset": {"x": 0, "y": 0, "z": 0}, "block": "bricks"}
    ]}))

    def at(dx, dy, dz):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def put(dx, dy, dz, value):
        if at(dx, dy, dz) != value:
            command(f"setblock {x+dx} {y+dy} {z+dz} {value}")
            wait(lambda: at(dx, dy, dz) == value, "place fixture block")

    def settle():
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick + 12, "advance game ticks")

    command("gamemode survival @s")
    command(f"setblock {x+6} {y+4} {z+2} barrier")
    command(f"fill {x-3} {y} {z-6} {x+6} {y+4} {z+2} air")
    command(f"fill {x-3} {y-1} {z-6} {x+6} {y-1} {z+2} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "platform arrival")
    if ctl("inventory")["counts"]:
        command("clear @s")
    for slot, item in enumerate(["diamond_shovel", "diamond_pickaxe", "bricks 32"]):
        command(f"item replace entity @s hotbar.{slot} with {item}")
    send("set allowJump false")
    send("set buildInLayers true")
    send("set buildRepeat 0,1,0")
    send("set buildRepeatCount 3")
    send(f"build tile.json {x-2} {y} {z}")
    wait(lambda: at(-2, 0, 0) == at(-2, 1, 0) == "bricks", "build to standing reach")
    settle()
    assert at(-2, 2, 0) == "air"
    send("set allowJump true")
    jumped = False

    def placed_in_jump():
        nonlocal jumped
        player = ctl("state")["player"]
        jumped |= not player["on_ground"] and player["position"][1] > y + 0.2
        return jumped and at(-2, 2, 0) == "bricks"

    wait(placed_in_jump, "jump to place on the freestanding column")
    settle()
    assert at(-2, 3, 0) == "air"

    send("set buildRepeat 0,0,-2")
    send(f"sel pos1 {x+1} {y} {z}")
    send(f"sel pos2 {x+2} {y} {z}")
    for sneaky in (True, False):
        for dz in (0, -2, -4):
            put(1, 0, dz, "dirt" if dz == 0 else "air")
            put(2, 0, dz, "air" if dz == 0 else "dirt")
        send("set buildRepeatSneaky " + str(sneaky).lower())
        send("sel replace dirt bricks")
        def pattern():
            first = (at(1, 0, 0), at(2, 0, 0))
            copies = [(at(1, 0, dz), at(2, 0, dz)) for dz in (-2, -4)]
            return first == ("bricks", "air") and copies == [
                ("bricks", "dirt") if sneaky else ("air", "bricks")
            ] * 2
        wait(pattern, "replayed match mask" if sneaky else "fresh matches at each copy")
        settle()
        assert at(1, 0, -6) == at(2, 0, -6) == "air"

    # Exhaust material during an unbounded repeat, then cancel before restocking.
    command("clear @s bricks")
    command("item replace entity @s hotbar.2 with bricks 2")
    send("set buildRepeat 1,0,0")
    send("set buildRepeatCount -1")
    send(f"build tile.json {x-1} {y} {z+2}")
    wait(lambda: at(-1, 0, 2) == at(0, 0, 2) == "bricks", "unbounded repeat consumes two bricks")
    send("stop")
    settle()
    command("item replace entity @s hotbar.2 with bricks 4")
    settle()
    assert at(1, 0, 2) == "air"

    # Only the isolated pad is in standing reach of the column. Its low roof
    # blocks takeoff without providing a horizontal placement face.
    send("set buildRepeat 0,0,0")
    send("set allowBreak false")
    put(0, 7, 0, "stone")
    put(0, 10, 0, "stone")
    put(3, 8, 0, "bricks")
    put(3, 9, 0, "bricks")
    command(f"tp @s {x+.5} {y+8} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y+8, z] and
         ctl("state")["player"]["on_ground"], "grounded beneath the low ceiling")
    send(f"build tile.json {x+3} {y+10} {z}")
    start = ctl("state")["time"]["day_time"]

    def waited_under_roof():
        state = ctl("state")
        assert abs(state["player"]["position"][1] - (y+8)) < 0.01
        return state["time"]["day_time"] >= start + 16

    wait(waited_under_roof, "hold the build while takeoff is obstructed")
    assert at(3, 10, 0) == "air"
    put(0, 10, 0, "air")
    wait(lambda: at(3, 10, 0) == "bricks", "resume jump placement after removing the ceiling")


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

    wait_for(game, lambda: ctl("state").get("player"), "world loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_repeat(ctl, command, send, wait, (host_path or path).parent / "game", (x, y+36, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBuildRepeat")
    print("Verified counted builds, repeated replacement masks, and cancellation in survival.")
