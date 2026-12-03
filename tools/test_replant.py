"""Check farm replanting and survival seed consumption in disposable Sunrise worlds."""

from test_mining import control, run_world, wait_for


def check_planting(ctl, command, dispatch, wait, origin):
    x, y, z = origin

    def state(dx):
        return ctl(f"block {x+dx} {y} {z}")["state"].removeprefix("minecraft:")

    def count(item):
        return ctl("inventory")["counts"].get("minecraft:" + item, 0)

    def ripe(dx, crop, age):
        command(f"setblock {x+dx} {y} {z} {crop}[age={age}]")
        wait(lambda: state(dx) == f"{crop}[age={age}]", f"ripe {crop}")

    command("gamemode survival @s")
    command(f"fill {x-3} {y-1} {z-1} {x+5} {y-1} {z+1} stone")
    command(f"setblock {x} {y+2} {z} barrier")
    command(f"fill {x-3} {y} {z-1} {x+5} {y+3} {z+1} air")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "arrival")
    command(f"setblock {x+2} {y-1} {z} farmland[moisture=7]")
    command(f"setblock {x-2} {y-1} {z} soul_sand")
    command("item replace entity @s hotbar.6 with wheat_seeds 5")
    command("item replace entity @s inventory.26 with nether_wart 5")
    ripe(2, "wheat", 7)
    dispatch("farm wheat 1")
    wait(lambda: state(2) == "wheat[age=0]", "replant wheat after the last counted harvest")
    wait(lambda: count("wheat_seeds") == 4, "one wheat seed consumed")

    # Even with wart available in the backpack, its default is harvest only.
    dispatch("set allowInventory true")
    ripe(-2, "nether_wart", 3)
    dispatch("farm nether_wart 1")
    wait(lambda: state(-2) == "air", "default wart harvest")
    assert count("nether_wart") == 5

    dispatch("set replantNetherWart true")
    ripe(-2, "nether_wart", 3)
    dispatch("farm nether_wart 1")
    wait(lambda: state(-2) == "nether_wart[age=0]", "wart replanted from stored supply")
    wait(lambda: count("nether_wart") == 4, "one wart consumed")

    dispatch("set replantCrops false")
    ripe(-2, "nether_wart", 3)
    ripe(2, "wheat", 7)
    dispatch("farm all 2")
    wait(lambda: state(2) == state(-2) == "air", "harvest both crops with planting disabled")
    assert count("nether_wart") == count("wheat_seeds") == 4
    dispatch("set replantNetherWart false")
    dispatch("set replantCrops true")
    dispatch("set allowInventory false")

    # Reach the top of the bare farmland in the same route layer as the stone path.
    # A normal harvest drop can land beyond pickup reach from the path.
    dispatch(f"goto {x+2} {y} {z}")
    def on_soil():
        px, py, pz = ctl("state")["player"]["position"]
        return abs(px-(x+2.5)) < .15 and abs(py-(y-.0625)) < .01 and abs(pz-(z+.5)) < .15
    wait(on_soil, "walk onto the farmland to collect seeds")
    assert "farmland" in ctl(f"block {x+2} {y-1} {z}")["state"]
    dispatch(f"goto {x+1} {y} {z}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x+1,y,z], "return to the path")

    # Harvest with an empty inventory. The planting item must come from this crop.
    command("clear @s")
    command("gamerule block_drops true")
    ripe(2, "carrots", 7)
    dispatch("farm carrot 1")
    wait(lambda: state(2) == "carrots[age=0]", "replant using a freshly harvested carrot")
    command("gamerule block_drops false")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        response = control(host_path or path, "command " + line)
        assert response.get("success"), (line, response)

    def wait(condition, label):
        wait_for(game, condition, label)

    def chat(line):
        assert ctl("chat #" + line).get("ok")

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    command("gamerule random_tick_speed 0")
    command("gamerule block_drops false")
    x, y, z = ctl("state")["player"]["block_pos"]
    check_planting(ctl, command, chat, wait, (x, y + 30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_planting(ctl, command, server, wait, (x, y + 45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantPlanting")
    print("Verified farm replant controls and seed consumption.")
