"""Check mining and block navigation when a nearby vein contains an inaccessible ore."""
import time

from test_mining import control, run_world, wait_for


def check_vein(ctl, command, sextant, wait, x, y, z):
    def at(dx):
        return ctl("state")["player"]["block_pos"] == [x + dx, y, z]

    def centered(dx, dz):
        px, py, pz = ctl("state")["player"]["position"]
        return abs(px - (x + dx + .5)) <= .05 and abs(pz - (z + dz + .5)) <= .05 and abs(py - y) <= .05

    def ore(dx):
        return ctl(f"block {x + dx} {y - 1} {z}")["block"]

    command(f"fill {x - 8} {y - 2} {z - 3} {x + 7} {y - 1} {z + 3} bedrock")
    command(f"fill {x + 2} {y} {z - 1} {x + 3} {y} {z + 1} bedrock")
    for dx in (3, 4, -6):
        command(f"setblock {x + dx} {y - 1} {z} diamond_ore")
    command("item replace entity @s hotbar.2 with diamond_pickaxe")
    command(f"tp @s {x + .5} {y} {z + .5}")
    wait(lambda: at(0) and ore(3) == ore(4) == ore(-6) == "minecraft:diamond_ore", "ore fixture")
    before = ctl("inventory")["counts"].get("minecraft:diamond", 0)
    sextant("set allowPlace false")
    sextant("set blacklistClosestOnFailure false")
    sextant(f"mine {before+1} minecraft:diamond_ore minecraft:lapis_ore")
    time.sleep(1.2)
    assert ore(4) == ore(-6) == "minecraft:diamond_ore"
    sextant("set blacklistClosestOnFailure true")
    sextant(f"mine {before+1} minecraft:diamond_ore minecraft:lapis_ore")
    wait(lambda: ore(4) == "minecraft:air" and ctl("inventory")["counts"].get("minecraft:diamond", 0) > before,
         "harvest the reachable member of the vein")
    assert ore(3) == ore(-6) == "minecraft:diamond_ore"
    command(f"tp @s {x + .5} {y} {z + .5}")
    command(f"setblock {x + 4} {y - 1} {z} diamond_ore")
    wait(lambda: at(0) and ore(4) == "minecraft:diamond_ore", "restored vein")
    sextant("goto minecraft:diamond_ore")
    wait(lambda: centered(-6, 0), "go to the separate vein")
    assert ore(3) == ore(4) == ore(-6) == "minecraft:diamond_ore"
    # A new job can use a previously rejected position after its cover is removed.
    command(f"setblock {x + 3} {y} {z} air")
    command(f"tp @s {x + .5} {y} {z + .5}")
    wait(lambda: at(0), "returned to start")
    next_diamond = ctl("inventory")["counts"].get("minecraft:diamond", 0) + 1
    sextant(f"mine {next_diamond} minecraft:diamond_ore minecraft:lapis_ore")
    wait(lambda: ore(3) == "minecraft:air", "mine newly exposed nearest ore")
    # The ore top is two blocks above the floor. A side stance can reach it.
    command(f"setblock {x-5} {y} {z+2} bedrock")
    command(f"setblock {x-5} {y+1} {z+2} emerald_ore")
    command(f"tp @s {x+.5} {y} {z+.5}")
    sextant("set allowBreak false")
    sextant("set allowBreakAnyway emerald_ore")
    next_emerald = ctl("inventory")["counts"].get("minecraft:emerald", 0) + 1
    sextant(f"mine {next_emerald} emerald_ore")
    wait(lambda: ctl(f"block {x-5} {y+1} {z+2}")["block"] == "minecraft:air",
         "mine from a side stance when the top is unreachable")
    sextant("set allowBreak true")

    # Running out of nodes retains the goal. A manual skip chooses a new vein.
    command(f"setblock {x-5} {y-1} {z} redstone_ore")
    command(f"setblock {x+6} {y-1} {z-2} redstone_ore")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: at(0), "start for manual skip")
    sextant("set maxSearchNodes 1")
    sextant("goto minecraft:redstone_ore")
    time.sleep(.6)
    assert at(0), "one search node cannot reach either vein"
    sextant("set maxSearchNodes 100000")
    wait(lambda: ctl("state")["player"]["position"][0] < x, "original target retained")
    sextant("blacklist")
    wait(lambda: centered(6, -2), "manual vein skip")
    sextant(f"goto {x} {y} {z}")
    wait(lambda: centered(0, 0), "start for block-type filter")
    sextant("goto redstone_ore")
    wait(lambda: ctl("state")["player"]["position"][0] < x, "approaching the nearest redstone again")
    sextant("blacklist add minecraft:redstone_ore")
    time.sleep(1.2)
    assert not at(-5), "adding the block type must interrupt the current target"
    sextant("blacklist remove redstone_ore")
    wait(lambda: at(-5), "resume after removing the block type")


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
        wait_for(game, condition, label, 12)

    wait_for(game, lambda: ctl("state").get("player"), "World loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    command("gamemode survival @s")
    check_vein(ctl, command, chat, wait, x, y + 40, z)
    if host_path:
        chat("stop")
        check_vein(ctl, command, lambda line: command("execute as SextantGuest at @s run sextant " + line),
                   wait, x, y + 64, z)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantVeins")
    print("Verified ore fallback, connected-vein exclusion, and a fresh mining job.")
