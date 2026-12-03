"""Descend to the strip level, excavate, collect side-wall ore, and redirect a running job."""
from test_mining import control, run_world, wait_for


def check_strip(ctl, command, send, wait):
    x, _, z = ctl("state")["player"]["block_pos"]
    y = -24

    def cell(dx, dy, dz=0):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def count():
        return ctl("inventory")["counts"].get("minecraft:diamond_block", 0)

    command("gamemode survival @s")
    command(f"fill {x-2} {y-2} {z-2} {x+25} {y+3} {z+2} bedrock")
    command(f"fill {x} {y-1} {z} {x+24} {y+1} {z} dirt")
    command(f"fill {x} {y+1} {z} {x} {y+2} {z} air")
    command(f"setblock {x+3} {y} {z+1} diamond_block")
    command(f"setblock {x+15} {y-1} {z+1} diamond_block")
    command("item replace entity @s hotbar.3 with diamond_pickaxe")
    command("item replace entity @s hotbar.4 with diamond_shovel")
    command(f"tp @s {x+.5} {y+1} {z+.5} -90 0")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y+1, z]
         and cell(3, 0, 1) == cell(15, -1, 1) == "diamond_block", "load sealed galleries")
    initial = count()
    send("set exploreForBlocks false")
    send("set legitMine true")
    send(f"set legitMineYLevel {y}")
    send(f"mine {initial+2} diamond_block")
    wait(lambda: cell(0, 0) == "air", "dig down to the first strip level")
    wait(lambda: count() == initial+1 and cell(3, 0, 1) == "air",
         "excavate a strip and collect its exposed side-wall ore")
    assert cell(15, -1, 1) == "diamond_block"
    send(f"set legitMineYLevel {y-1}")
    wait(lambda: count() == initial+2 and cell(15, -1, 1) == "air",
         "redirect the same mining job to the lower gallery and collect its ore")
    assert cell(15, -1) == "air" and cell(20, -1) == "dirt"
    print("Collected two hidden side-wall ores after excavating strips at two configured heights.", flush=True)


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
    check_strip(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantStripMine")
