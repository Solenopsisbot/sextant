"""Recheck exposed ore during an active survival mining job."""
from test_mining import control, run_world, wait_for


def check_exposure(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 35
    west, east = x - 7, x + 9

    def block(px, py):
        return ctl(f"block {px} {py} {z}")["block"].removeprefix("minecraft:")

    command("gamemode survival @s")
    command(f"fill {west-2} {y-2} {z-2} {east+2} {y-1} {z+2} bedrock")
    command(f"setblock {x} {y+3} {z} barrier")
    command(f"fill {west-2} {y} {z-2} {east+2} {y+3} {z+2} air")
    command(f"setblock {west} {y-1} {z} diamond_block")
    command(f"setblock {east} {y-1} {z} emerald_block")
    command("item replace entity @s hotbar.3 with diamond_pickaxe")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z]
         and block(west, y - 1) == "diamond_block", "load the mining platform")

    send("set allowOnlyExposedOres true")
    send("mine diamond_block emerald_block")
    wait(lambda: ctl("state")["player"]["position"][0] < x - .5, "approach the closer exposed ore")
    send("pause")
    command(f"setblock {west} {y} {z} stone")
    wait(lambda: block(west, y) == "stone", "seal the selected ore")
    send("resume")
    wait(lambda: block(east, y - 1) == "air", "switch to the still-exposed ore")
    assert block(west, y - 1) == "diamond_block" and block(west, y) == "stone"

    # Distance two includes the air above and beside the cap. At one, every face is solid.
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "return to the center")
    send("set allowOnlyExposedOresDistance 2")
    wait(lambda: ctl("state")["player"]["position"][0] < x - .5, "select the covered ore at distance two")
    wait(lambda: block(west, y - 1) == "air", "harvest the newly eligible ore")
    send("stop")
    print("Retargeted when ore was sealed, then harvested it at exposure distance two.", flush=True)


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
    check_exposure(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantOreExposure")
