"""Collect loose ore drops, switch a running mining job, and recover after a drop disappears."""
from test_mining import control, run_world, wait_for


def check_drops(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 35

    def count(item):
        return ctl("inventory")["counts"].get("minecraft:" + item, 0)

    def spawn(dx, dz, item, amount, tag):
        command(f'summon item {x+dx+.5} {y+.1} {z+dz+.5} '
                f'{{Item:{{id:"minecraft:{item}",count:{amount}}},Tags:["{tag}"],PickupDelay:0s}}')

    def center():
        command(f"tp @s {x+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "return to the platform")

    def ore():
        return ctl(f"block {x-14} {y-1} {z}")["block"]

    command("gamemode survival @s")
    command(f"fill {x-25} {y-2} {z-3} {x+13} {y-1} {z+5} bedrock")
    command(f"setblock {x-14} {y-1} {z} redstone_ore")
    command("item replace entity @s hotbar.4 with diamond_pickaxe")
    center()
    before = count("redstone")
    spawn(4, 0, "redstone", 5, "loose_dust")
    send("set mineScanDroppedItems false")
    send(f"mine {before+5} redstone_ore")
    wait(lambda: ctl("state")["player"]["position"][0] < x - .3, "approach ore with drop scanning off")
    send("pause")
    send("set mineScanDroppedItems true")
    send("resume")
    wait(lambda: count("redstone") >= before + 5, "switch destinations and collect loose dust")
    assert ore() == "minecraft:redstone_ore", "a sufficient loose stack should leave the ore intact"

    center()
    emeralds = count("emerald_block")
    spawn(7, 0, "gold_block", 1, "vanishing_stack")
    spawn(-22, 0, "emerald_block", 1, "secondary_stack")
    send("mine gold_block emerald_block")
    wait(lambda: ctl("state")["player"]["position"][0] > x + 1.5, "pursue nearer gold stack")
    send("pause")
    command("kill @e[type=item,tag=vanishing_stack]")
    send("resume")
    wait(lambda: count("emerald_block") > emeralds, "recover by collecting a secondary target drop")
    send("stop")
    print("Collected loose dust before mining and retargeted after an item entity disappeared.", flush=True)


def check_server_stacks(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 8
    command(f"fill {x-6} {y-1} {z-2} {x+10} {y-1} {z+2} bedrock")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "server pickup platform")

    def spawn(dx, item, name, delay, tag):
        command(f'summon item {x+dx+.5} {y+.1} {z+.5} '
                f'{{Item:{{id:"minecraft:{item}",count:1,components:{{"minecraft:item_name":"{name}"}}}},'
                f'PickupDelay:{delay}s,Tags:["{tag}"]}}')

    spawn(-3, "dirt", "Diamond", 0, "diamond_decoy")
    spawn(-4, "diamond", "Diamond", 32767, "uncollectible_diamond")
    spawn(7, "diamond", "Dirt", 0, "collectible_diamond")
    before = ctl("inventory")["counts"].get("minecraft:diamond", 0)
    send("set mineScanDroppedItems true")
    send(f"mine {before+1} diamond_ore")
    wait(lambda: abs(ctl("state")["player"]["position"][0] - (x + .5)) > .9,
         "start toward the collectible diamond")
    assert ctl("state")["player"]["position"][0] > x + .5, "the server pursued a decoy"
    wait(lambda: ctl("inventory")["counts"].get("minecraft:diamond", 0) == before + 1,
         "collect the renamed diamond by stack identity")
    for tag in ("diamond_decoy", "uncollectible_diamond"):
        command("execute if entity @e[tag=" + tag + "]")
    send("stop")
    print("Server matched stack IDs and skipped the uncollectible stack.", flush=True)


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
    check_drops(ctl, command, send, wait)
    if host_path:
        check_server_stacks(ctl, command, lambda line: command("execute as SextantGuest at @s run sextant " + line), wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantMineDrops")
