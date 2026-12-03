"""Search beyond the initial scan radius with block navigation and ordinary mining."""
import time

from test_mining import control, run_world, wait_for


def check_exploration(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 38

    def pos():
        return ctl("state")["player"]["block_pos"]

    def center():
        command(f"tp @s {x+.5} {y} {z+.5}")
        wait(lambda: pos() == [x, y, z], "start at center")

    def ring(radius, name):
        for dz in (-radius, radius):
            command(f"fill {x-radius} {y-1} {z+dz} {x+radius} {y-1} {z+dz} {name}")
        for dx in (-radius, radius):
            command(f"fill {x+dx} {y-1} {z-radius+1} {x+dx} {y-1} {z+radius-1} {name}")

    command("gamemode survival @s")
    command(f"fill {x-27} {y-2} {z-27} {x+27} {y-1} {z+27} bedrock")
    command("item replace entity @s hotbar.4 with diamond_pickaxe")
    center()

    send("goto gold_block")
    wait(lambda: max(abs(pos()[0]-x), abs(pos()[2]-z)) >= 3, "leave the origin on an empty block search")
    send("set exploreForBlocks false")
    time.sleep(.8)
    px, py, pz = pos()
    gx = px + (5 if px < x else -5)
    command(f"setblock {gx} {py-1} {pz} gold_block")
    time.sleep(1.0)
    assert pos() == [px, py, pz], "disabling exploration left the empty job running"
    send("goto gold_block")
    wait(lambda: pos() == [gx, py, pz], "a known target still works with exploration off")

    ring(23, "emerald_block")
    center()
    send("set exploreForBlocks true")
    send("goto emerald_block")
    wait(lambda: max(abs(pos()[0]-x), abs(pos()[2]-z)) == 23, "discover the distant emerald ring")
    px, py, pz = pos()
    assert ctl(f"block {px} {py-1} {pz}")["block"] == "minecraft:emerald_block"
    time.sleep(.7)
    assert pos() == [px, py, pz], "navigation continued after reaching the requested block"

    ring(21, "diamond_block")
    center()
    def diamonds():
        return ctl("inventory")["counts"].get("minecraft:diamond_block", 0)
    before = diamonds()
    send(f"mine {before+1} diamond_block")
    wait(lambda: diamonds() == before + 1, "discover and harvest a block beyond the initial scan")
    send("stop")
    print("Verified empty-search cancellation, distant block arrival, and counted mining after exploration.", flush=True)


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        result = control(host_path or path, "command " + line.replace("@s", "SextantGuest" if host_path else "@s"))
        assert result["success"], (line, result)

    def send(line):
        assert ctl("chat #" + line)["ok"]

    def wait(test, label):
        wait_for(game, test, label, 60)

    wait(lambda: ctl("state").get("player"), "load world")
    check_exploration(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBlockExploration")
