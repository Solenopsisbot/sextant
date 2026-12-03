"""Record daytime bed interactions and return over a bottom slab without breaking either block."""
import json
import time

from test_mining import control, run_world, wait_for


def check_beds(ctl, command, send, wait, files, origin, settled=lambda: True):
    x, base, z = origin
    y = base + 24

    def block(dx):
        return ctl(f"block {x+dx} {y} {z}")["block"]

    def move(dx):
        command(f"tp @s {x+dx+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x+dx, y, z], "teleport")

    def bed(dx, color):
        for offset, part in enumerate(("foot", "head")):
            command(f"setblock {x+dx+offset} {y} {z} {color}_bed[facing=east,part={part}] strict")

    def click(dx):
        # Aim and press the actual use mapping, allowing the normal prediction and server action.
        result = ctl(f"look-at block {x+dx} {y} {z} up")
        assert result.get("ok"), result
        result = ctl("mouse right click")
        assert result.get("ok"), result
        time.sleep(.35)

    def saved():
        return {key: [pos[n] for n in "xyz"] for file in files()
                for key, pos in json.loads(file.read_bytes()).items() if key.startswith("bed/")}

    command("time set day")
    command(f"fill {x-1} {y-1} {z} {x+10} {y-1} {z} stone")
    bed(4, "red")
    bed(8, "blue")
    command(f"setblock {x+2} {y} {z} smooth_stone_slab[type=bottom]")
    command("gamemode survival @s")
    move(3)
    wait(lambda: block(4) == "minecraft:red_bed", "red bed")
    click(2)
    assert not saved(), "An ordinary slab was recorded as a bed"
    click(4)
    wait(lambda: list(saved().values()) == [[x+5, y, z]], "record head when clicking foot")
    move(6)
    click(5)
    assert list(saved().values()) == [[x+5, y, z]], saved()

    send("set doBedWaypoints false")
    time.sleep(.3)
    move(7)
    click(8)
    assert len(saved()) == 1
    move(0)
    # The only floor between the player and the bed crosses the slab.
    send("wp go bed")

    def arrived():
        px, py, pz = ctl("state")["player"]["position"]
        return abs(px-x-5.5) < .06 and abs(pz-z-.5) < .06 and abs(py-y-.5625) < .03

    wait(lambda: arrived() and settled(), "return to the bed surface")
    assert [block(dx) for dx in (2,4,5)] == ["minecraft:smooth_stone_slab", "minecraft:red_bed", "minecraft:red_bed"]
    send("set doBedWaypoints true")
    time.sleep(.3)
    move(7)
    click(8)
    wait(lambda: len(saved()) == 2, "second distinct bed")
    send("wp list bed")
    wait(lambda: all(key in str(ctl("messages 10")["chat"]) for key in saved()), "bed list")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        assert result.get("success"), (line, result)

    def chat(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(condition, label):
        wait_for(game, condition, label, 25)

    wait_for(game, lambda: ctl("state").get("player"), "world loading", 120)
    origin = ctl("state")["player"]["block_pos"]
    check_beds(ctl, command, chat, wait, lambda: (path.parent/"game").rglob("client.json"), origin)
    if host_path:
        x, y, z = origin
        head = [x+5, y+24, z]
        key = f"{head[0]}_{head[1]}_{head[2]}"
        command("execute as SextantGuest at @s run sextant waypoint go bed " + key)
        wait(lambda: ctl("state")["player"]["block_pos"] == head, "integrated-server waypoint return")


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBeds")
    print("Verified bed interaction, deduplication, opt-out and return over a bottom slab.")
