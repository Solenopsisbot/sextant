"""Verify landmark reporting, retention after unload, and named block navigation."""
import time

from test_mining import control, run_world, wait_for


def check_landmarks(ctl, command, send, wait, origin, container="chest", machine="furnace"):
    x, y, z = origin

    def block(dx):
        return ctl(f"block {x+dx} {y-1} {z}")

    def move(dx):
        command(f"tp @s {x+dx+.5} {y} {z+.5}")
        wait(lambda: block(dx).get("loaded") and ctl("state")["player"]["block_pos"][0] == x+dx,
             "load destination")

    def stand(dx):
        move(dx)
        command(f"fill {x+dx-24} {y-1} {z-1} {x+dx+24} {y-1} {z+1} stone")
        move(dx)
        wait(lambda: ctl("state")["player"]["block_pos"] == [x+dx, y, z], "stand on platform")

    def messages(n=4):
        return " ".join(ctl(f"messages {n}")["chat"])

    command("gamemode creative @s")
    # Build a continuous return route in loaded sections, then let the game unload the start.
    far = 192
    for dx in range(0, far + 1, 32):
        stand(dx)
    move(0)
    command(f"setblock {x+11} {y-1} {z} {machine}")
    command(f"setblock {x+5} {y-1} {z} {container}")
    wait(lambda: block(11)["block"] == f"minecraft:{machine}" and block(5)["block"] == f"minecraft:{container}",
         "visible landmarks")
    chest = f"minecraft:{container} at {x+5} {y-1} {z}"
    furnace = f"minecraft:{machine} at {x+11} {y-1} {z}"
    # The furnace lies outside the immediate lookup cube. Only the tick survey can record it.
    def both_observed():
        send(f"find {container} minecraft:{machine}")
        time.sleep(.25)
        lines = messages(10)
        return chest in lines and furnace in lines

    wait(both_observed, "two distinct block IDs including a passively observed furnace")
    time.sleep(.6)
    assert ctl("state")["player"]["block_pos"] == [x, y, z], "find moved the player"

    move(far)
    wait(lambda: not block(5)["loaded"], "landmark chunk unloaded")
    send("set chunkCaching false")
    send(f"find {container}")
    wait(lambda: "requires chunkCaching" in messages(1), "lookup disabled")
    send("set chunkCaching true")
    send(f"find minecraft:{container}")
    wait(lambda: chest in messages(4), "read last observed location after unload")

    send(f"goto {container}")
    wait(lambda: ctl("state")["player"]["position"][0] < x+far-.5,
         "walk toward unloaded chest")
    # A chest lid is shorter than a full block. On this platform the nearest level stance is east.
    wait(lambda: ctl("state")["player"]["block_pos"] == [x+6, y, z], "reach reloaded chest")
    assert block(5)["block"] == f"minecraft:{container}"
    command(f"setblock {x+5} {y-1} {z} stone")
    wait(lambda: block(5)["block"] == "minecraft:stone", "chest removed")
    send(f"find {container}")
    wait(lambda: "No matching landmarks" in messages(1), "invalidate stale coordinate")

    command(f"setblock {x+5} {y-1} {z} {container}")
    wait(lambda: block(5)["block"] == f"minecraft:{container}", "restore mining target")
    send(f"find {container}")
    wait(lambda: chest in messages(2), "record mining target")
    move(far)
    wait(lambda: not block(5)["loaded"], "mining target unloaded")
    send("set exploreForBlocks false")
    send(f"blacklist add {machine}")
    send(f"mine {machine} {container}")
    wait(lambda: ctl("state")["player"]["position"][0] < x+far-1,
         "mine approaches its second requested block using the cache")

    def mined():
        state = block(5)
        return (state["loaded"] and state["block"] == "minecraft:air"
                and abs(ctl("state")["player"]["position"][0] - (x+5)) < 7)

    wait(mined, "mine confirmed block after reload")
    send("stop")
    assert block(11)["block"] == f"minecraft:{machine}", "mined blacklisted landmark"
    send(f"blacklist remove {machine}")
    send("set exploreForBlocks true")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        assert result.get("success"), (line, result)

    def send(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(test, label):
        wait_for(game, test, label, 90)

    wait_for(game, lambda: ctl("state").get("player"), "world loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_landmarks(ctl, command, send, wait, (x+400, y+40, z))
    if host_path:
        def server_command(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_landmarks(ctl, command, server_command, wait, (x+1200, y+48, z), "trapped_chest", "observer")


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantLandmarks")
    print("Verified landmark lookup, unload, return navigation and cache-guided mining after unload.")
