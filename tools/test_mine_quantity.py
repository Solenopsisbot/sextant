"""Check counted mining against carried items and actual survival drops."""
import time

from test_mining import control, run_world, wait_for


def check_quantity(ctl, command, sextant, wait, x, y, z):
    def count(item):
        return ctl("inventory")["counts"].get("minecraft:" + item, 0)

    def ore(dx, block="redstone_ore"):
        return ctl(f"block {x+dx} {y-1} {z}")["block"] == "minecraft:" + block

    command(f"fill {x-1} {y-2} {z-1} {x+11} {y-1} {z+1} bedrock")
    for dx in (1, 5, 9):
        command(f"setblock {x+dx} {y-1} {z} redstone_ore")
    command(f"tp @s {x+.5} {y} {z+.5}")
    command("item replace entity @s hotbar.2 with diamond_pickaxe")
    command("item replace entity @s inventory.20 with redstone 7")
    wait(lambda: count("redstone") >= 7 and ore(1) and ore(5) and ore(9), "quantity fixture")
    held = count("redstone")
    # Secondary targets can be mined, but only the first target sets the quota.
    command("item replace entity @s inventory.21 with emerald 32")
    wait(lambda: count("emerald") >= 32, "secondary inventory")
    sextant(f"mine {held} minecraft:redstone_ore")
    time.sleep(1.6)
    assert ore(1) and ore(5) and ore(9), "the player already carries the requested redstone"

    # One redstone ore drops at least four dust with the unenchanted pickaxe.
    sextant(f"mine minecraft:redstone_ore minecraft:emerald_ore {held+4}")
    wait(lambda: not ore(1) and count("redstone") >= held+4, "one ore supplies four dust")
    time.sleep(1.6)
    assert ore(5) and ore(9), "the quantity was met by the first drop"

    # A matching item supplied after the job starts also satisfies the total.
    command(f"setblock {x+5} {y-1} {z} bedrock")
    command(f"setblock {x+9} {y-1} {z} bedrock")
    held = count("redstone")
    sextant(f"mine {held+1} redstone_ore")
    time.sleep(.5)
    command("give @s redstone 1")
    wait(lambda: count("redstone") >= held+1, "external pickup")
    time.sleep(.4)
    command(f"setblock {x+5} {y-1} {z} redstone_ore")
    time.sleep(1.4)
    assert ore(5), "an already completed job restarted when a block appeared"


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        assert control(host_path or path, "command " + line).get("success"), line

    def chat(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(condition, label):
        wait_for(game, condition, label, 18)

    wait_for(game, lambda: ctl("state").get("player"), "World loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    command("gamemode survival @s")
    check_quantity(ctl, command, chat, wait, x, y+40, z)
    if host_path:
        chat("stop")
        check_quantity(ctl, command, lambda line: command("execute as SextantGuest at @s run sextant " + line),
                       wait, x, y+64, z)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantQuantity")
    print("Verified prefilled inventory, multi-item ore drops and mid-job pickups.")
