"""Retarget a running survival mining job across exact negative Y levels."""
from test_mining import control, run_world, wait_for


def check_heights(ctl, command, send, wait):
    x, _, z = ctl("state")["player"]["block_pos"]
    y = -25
    # Use mineral blocks to distinguish the three targets from natural world generation.
    low = (x-8, y-1, z)
    middle = (x+6, y, z)
    high = (x+1, y+1, z+1)

    def block(pos):
        return ctl("block " + " ".join(map(str, pos)))["block"].removeprefix("minecraft:")

    command("gamemode survival @s")
    command(f"fill {x-12} {y-2} {z-2} {x+10} {y-1} {z+2} bedrock")
    # Seed one non-air cell so clearing this volume also succeeds on void test terrain.
    command(f"setblock {x} {y+4} {z} barrier")
    command(f"fill {x-12} {y} {z-2} {x+10} {y+4} {z+2} air")
    command(f"setblock {x+1} {y} {z+1} bedrock")
    for pos, name in [(low, "diamond_block"), (middle, "emerald_block"), (high, "diamond_block")]:
        command("setblock " + " ".join(map(str, pos)) + " " + name)
    command("item replace entity @s hotbar.3 with diamond_pickaxe")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z] and block(middle) == "emerald_block",
         "underground test chamber")

    send(f"set maxYLevelWhileMining {y-1}")
    send("mine diamond_block emerald_block")
    wait(lambda: ctl("state")["player"]["position"][0] < x-.5, "head for the lower target")
    send("pause")
    send(f"set minYLevelWhileMining {y+64}")
    send(f"set maxYLevelWhileMining {y}")
    send("resume")
    wait(lambda: block(middle) == "air", "retarget and harvest at Y=-25")
    assert block(low) == block(high) == "diamond_block"
    send(f"set minYLevelWhileMining {y+63}")
    send(f"set maxYLevelWhileMining {y-1}")
    wait(lambda: block(low) == "air", "harvest the previously excluded Y=-26 target")
    assert block(high) == "diamond_block"
    send(f"set minYLevelWhileMining {y+65}")
    send(f"set maxYLevelWhileMining {y+1}")
    wait(lambda: block(high) == "air", "harvest the Y=-24 target")
    send("stop")
    print("Harvested at -25, -26 and -24 in order after changing the bounds of one active mining job.", flush=True)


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
    check_heights(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantMiningHeights")
