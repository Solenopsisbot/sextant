"""Harvest sugar cane and cactus through two growth cycles in a disposable Sunrise world."""

from test_mining import control, run_world, wait_for


def check_columns(ctl, command, dispatch, wait, origin):
    x, y, z = origin

    def block(dx, dy, dz):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def put(dx, dy, dz, state):
        command(f"setblock {x+dx} {y+dy} {z+dz} {state}")

    def plant(dx, dz, crop, height):
        put(dx, -1, dz, "sand")
        if crop == "sugar_cane":
            put(dx, -1, dz+1, "water")
        for dy in range(height):
            put(dx, dy, dz, crop + "[age=15]")

    def move_to_center():
        command(f"tp @s {x+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z], "center of the field")

    command("gamemode survival @s")
    command(f"fill {x-4} {y-2} {z-4} {x+4} {y-1} {z+4} stone")
    put(0, 3, 0, "barrier")
    command(f"fill {x-4} {y} {z-4} {x+4} {y+4} {z+4} air")
    move_to_center()
    plant(-2, 0, "sugar_cane", 3)
    plant(2, 0, "cactus", 3)
    plant(0, -2, "cactus", 1)
    # Radius three contains the middle of this cane but excludes its top.
    plant(2, 2, "sugar_cane", 3)
    wait(lambda: block(2, 2, 2) == "sugar_cane" and block(2, 2, 0) == "cactus",
         "three-high plants")
    dispatch("farm 3")

    def harvested():
        return all(block(dx, dy, 0) == "air" for dx in (-2, 2) for dy in (1, 2))

    wait(harvested, "upper segments harvested")
    assert block(-2, 0, 0) == "sugar_cane" and block(2, 0, 0) == "cactus"
    assert block(0, 0, -2) == "cactus"
    assert all(block(2, dy, 2) == "sugar_cane" for dy in range(3))
    dispatch("stop")

    # Let vanilla regrow the two original bases. Both were planted at age 15.
    command("gamerule random_tick_speed 256")
    wait(lambda: block(-2, 1, 0) == "sugar_cane" and block(2, 1, 0) == "cactus",
         "both retained bases regrow")
    command("gamerule random_tick_speed 0")
    move_to_center()
    dispatch("farm range 3 sugar_cane")
    wait(lambda: block(-2, 1, 0) == "air", "specific cane harvest")
    assert block(-2, 0, 0) == "sugar_cane" and block(2, 1, 0) == "cactus"
    dispatch("stop")

    # With base preservation off, harvest a whole plant. The block deny list
    # still applies, even to the process's explicit target.
    dispatch("set replantCrops false")
    dispatch("set blocksToDisallowBreaking cactus")
    move_to_center()
    dispatch("farm 3")
    wait(lambda: block(-2, 0, 0) == "air", "harvest the cane base")
    assert block(2, 0, 0) == block(0, 0, -2) == "cactus"
    assert block(2, 0, 2) == "sugar_cane"
    dispatch("set blocksToDisallowBreaking []")
    wait(lambda: block(2, 0, 0) == block(0, 0, -2) == "air", "both unprotected cactus bases harvested")
    dispatch("stop")
    # A denied flower would drop if its cactus were cut anywhere below it.
    # Give the farmer a second, unprotected plant and verify which it harvests.
    put(0, 0, -2, "cactus")
    put(0, 1, -2, "cactus")
    put(0, 2, -2, "cactus_flower")
    put(2, 0, 0, "cactus")
    wait(lambda: block(0, 2, -2) == "cactus_flower" and block(2, 0, 0) == "cactus", "flowering cactus")
    dispatch("set blocksToDisallowBreaking cactus_flower")
    dispatch("farm cactus 1")
    wait(lambda: block(2, 0, 0) == "air", "uncapped cactus harvested")
    assert block(0, 2, -2) == "cactus_flower" and block(0, 0, -2) == "cactus"
    dispatch("set blocksToDisallowBreaking []")
    dispatch("farm cactus 1")
    wait(lambda: block(0, 0, -2) == block(0, 2, -2) == "air", "unprotected cactus and flower harvested")
    dispatch("stop")
    dispatch("set replantCrops true")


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
    x, y, z = ctl("state")["player"]["block_pos"]
    check_columns(ctl, command, chat, wait, (x, y+30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_columns(ctl, command, server, wait, (x, y+45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantColumnCrops")
    print("Verified column harvests, regrowth, bounded fields and protected bases.")
