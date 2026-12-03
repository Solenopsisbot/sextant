"""Replace selected block states in disposable survival worlds."""

from test_mining import control, run_world, wait_for


def check_replace(ctl, command, dispatch, wait, origin):
    x, y, z = origin

    def at(dx):
        return ctl(f"block {x+dx} {y} {z-2}")["state"].removeprefix("minecraft:")

    def put(dx, state):
        command(f"setblock {x+dx} {y} {z-2} {state}")

    def message(text):
        wait(lambda: any(text in line for line in ctl("messages 12")["chat"]), text)

    command("gamemode survival @s")
    command(f"fill {x-2} {y-1} {z-4} {x+10} {y-1} {z+2} stone")
    command(f"setblock {x} {y+2} {z} barrier")
    command(f"fill {x-2} {y} {z-4} {x+10} {y+2} {z+2} air")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "platform arrival")
    if ctl("inventory")["counts"]:
        command("clear @s")
    for slot, item in enumerate(("diamond_shovel", "diamond_axe", "diamond_pickaxe", "shears")):
        command(f"item replace entity @s hotbar.{slot} with {item}")
    for dx, block in enumerate(("dirt", "spruce_log[axis=z]", "oak_stairs[facing=east,half=top]",
                                "oak_stairs[facing=west]", "dirt", "red_wool", "dirt",
                                "oak_stairs[facing=east,half=bottom]")):
        put(dx, block)
    wait(lambda: at(7).startswith("oak_stairs[facing=east"), "source block states")
    dispatch("sel clear")
    for lo, hi in ((0,3), (5,8)):
        dispatch(f"sel pos1 {x+lo} {y} {z-2}")
        dispatch(f"sel pos2 {x+hi} {y} {z-2}")
    dispatch("sel r dirt oak_stairs[facing=sideways] bricks")
    message("Unknown block or invalid block properties: oak_stairs[facing=sideways]")
    dispatch("sel replace dirt spruce_log oak_stairs[facing=east] red_wool bricks")
    # The builder waits for bricks before breaking anything. While it waits the
    # first target becomes a protected nonmatch. Its neighbor keeps its log axis.
    tick = ctl("state")["time"]["day_time"]
    wait(lambda: ctl("state")["time"]["day_time"] >= tick + 12, "missing material")
    assert at(0) == "dirt" and at(1) == "spruce_log[axis=z]"
    put(0, "gold_block")
    wait(lambda: at(0) == "gold_block", "replacement by another player")
    command("item replace entity @s hotbar.5 with bricks 9")
    expected = {0:"gold_block", 1:"bricks", 2:"bricks", 4:"dirt", 5:"bricks", 6:"bricks", 7:"bricks", 8:"air"}
    def matches():
        return all(at(dx) == block for dx, block in expected.items())
    try:
        wait(matches, "conditional replacements")
    except (TimeoutError, AssertionError):
        print([at(i) for i in range(9)], ctl("messages 12")["chat"], ctl("inventory")["counts"], flush=True)
        raise
    assert at(3).startswith("oak_stairs[facing=west")
    wait(lambda: ctl("inventory")["counts"].get("minecraft:bricks") == 4, "materials used")

    # Clear only bricks. Leave the unrelated dirt in the gap and all other states.
    dispatch("sel r bricks air")
    wait(lambda: all(at(i) == "air" for i in (1,2,5,6,7)), "targeted clearing")
    assert at(0) == "gold_block" and at(4) == "dirt" and at(3).startswith("oak_stairs[facing=west")
    # Selecting air allows placement in empty cells, including a previously untouched one.
    dispatch(f"sel pos1 {x+8} {y} {z-2}")
    dispatch(f"sel pos2 {x+8} {y} {z-2}")
    dispatch("set blocksToDisallowBreaking gold_block")
    command("item replace entity @s hotbar.5 with birch_planks 7")
    dispatch("sel r air gold_block birch_planks")
    wait(lambda: all(at(i) == "birch_planks" for i in (1,2,5,6,7,8)), "matching air and protected gold")
    assert at(0) == "gold_block" and at(4) == "dirt"
    wait(lambda: ctl("inventory")["counts"].get("minecraft:birch_planks") == 1, "overlap counted once")
    command("item replace entity @s hotbar.6 with oak_log 2")
    dispatch("sel replace oak_stairs oak_log[axis=x]")
    wait(lambda: at(3) == "oak_log[axis=x]", "requested destination state")
    assert at(4) == "dirt"
    dispatch("set blocksToDisallowBreaking []")
    dispatch("sel clear")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        response = control(host_path or path, "command " + line)
        assert response.get("success"), (line, response)

    def chat(line):
        assert ctl("chat #" + line).get("ok")

    def wait(condition, label):
        wait_for(game, condition, label)

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_replace(ctl, command, chat, wait, (x, y+30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_replace(ctl, command, server, wait, (x, y+45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantReplace")
    print("Verified conditional survival replacements, partial block states, air and inventory.")
