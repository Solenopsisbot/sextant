"""Discover visible ore, remember it behind cover, and optionally mine a touching diagonal."""
from test_mining import control, run_world, wait_for


def check_sight(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 38

    def block(dx, dz=0):
        return ctl(f"block {x+dx} {y-1} {z+dz}")["block"].removeprefix("minecraft:")

    def center():
        command(f"tp @s {x+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "return to center")

    command("gamemode survival @s")
    command(f"fill {x-10} {y-2} {z-4} {x+12} {y-1} {z+4} bedrock")
    command(f"setblock {x} {y+3} {z} barrier")
    command(f"fill {x-10} {y} {z-4} {x+12} {y+3} {z+4} air")
    command(f"setblock {x-4} {y-1} {z} diamond_block")
    command(f"setblock {x+8} {y-1} {z} emerald_block")
    wall = f"fill {x-2} {y} {z-2} {x-2} {y+2} {z+2}"
    command(wall + " stone")
    command("item replace entity @s hotbar.3 with diamond_pickaxe")
    center()
    wait(lambda: block(-4) == "diamond_block" and block(8) == "emerald_block", "load ores")
    send("set legitMine true")
    send("mine diamond_block emerald_block")
    wait(lambda: ctl("state")["player"]["position"][0] > x+1.5, "approach visible ore first")
    assert block(-4) == "diamond_block", "the miner went behind the wall for a nearer ore"
    # Both targets now have cover. The miner already saw the one to the east.
    command(f"setblock {x+8} {y} {z} stone")
    wait(lambda: block(8) == "air", "harvest a remembered target behind a new cover")
    assert block(-4) == "diamond_block"
    command(wall + " air")
    wait(lambda: block(-4) == "air", "discover the nearer ore once the wall is gone")
    send("stop")

    # A sealed block one step diagonally from the visible one cannot be seen from any stance.
    anchor, hidden = 6, 5
    def seed_anchor():
        command(f"setblock {x+anchor} {y-1} {z} gold_block")
    center()
    command(f"setblock {x+hidden} {y-1} {z+1} gold_block")
    command(f"setblock {x+hidden} {y} {z+1} stone")
    seed_anchor()
    wait(lambda: block(anchor) == block(hidden, 1) == "gold_block", "load diagonal vein")
    send("mine gold_block")
    wait(lambda: block(anchor) == "air", "harvest the visible vein member")
    assert block(hidden, 1) == "gold_block"
    send("stop")
    center()
    seed_anchor()
    send("set legitMineIncludeDiagonals true")
    send("mine gold_block")
    wait(lambda: block(hidden, 1) == block(anchor) == "air", "harvest the sealed diagonal as well")
    send("stop")
    print("Verified sight through an opening, memory behind cover, and optional diagonal ore.", flush=True)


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
    check_sight(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantOreSight")
