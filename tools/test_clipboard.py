"""Exercise selection transforms, filling, clearing and clipboard pasting in survival."""

from test_mining import control, run_world, wait_for


def check_clipboard(ctl, command, dispatch, wait, origin):
    x, y, z = origin

    def message(text):
        wait(lambda: any(text in line for line in ctl("messages 16")["chat"]), text)

    def state(dx, dz):
        return ctl(f"block {x+dx} {y} {z+dz}")["state"].removeprefix("minecraft:")

    command("gamemode survival @s")
    command(f"fill {x-3} {y-1} {z-4} {x+6} {y-1} {z+6} stone")
    command(f"setblock {x} {y+2} {z} barrier")
    command(f"fill {x-3} {y} {z-4} {x+6} {y+2} {z+6} air")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "platform arrival")
    if ctl("inventory")["counts"]:
        command("clear @s")
    for i, item in enumerate(("birch_planks", "bricks", "oak_log")):
        command(f"item replace entity @s hotbar.{i+2} with {item} 6")
    command(f"setblock {x+2} {y} {z-2} birch_planks")
    command(f"setblock {x+2} {y} {z-1} bricks")
    command(f"setblock {x+3} {y} {z-1} oak_log[axis=x]")
    wait(lambda: state(3, -1) == "oak_log[axis=x]", "source blocks visible")

    dispatch("sel paste")
    message("Copy a selection before pasting")
    dispatch("sel pos1 ~3 ~ ~-1")
    dispatch("sel pos2 ~2 ~ ~-2")
    dispatch("sel cp")
    message("Copied 4 blocks")
    # Both the selection and the source world may change after a copy.
    command(f"setblock {x+2} {y} {z-2} red_wool")
    dispatch("sel clear")
    dispatch("sel pos1 29000000 80 29000000")
    dispatch("sel pos2 29000001 80 29000000")
    dispatch("sel copy")
    message("Every source block must be loaded")

    # A failed copy preserves the earlier clipboard, including its air cells.
    command(f"setblock {x+3} {y} {z+1} dirt")
    dispatch("sel p ~ ~ ~3")
    try:
        wait(lambda: [state(2, 1), state(3, 1), state(2, 2), state(3, 2)] ==
             ["birch_planks", "air", "bricks", "oak_log[axis=x]"], "translated snapshot")
    except (AssertionError, TimeoutError):
        print(ctl("messages 16")["chat"], ctl("inventory")["counts"],
              [state(2, 1), state(3, 1), state(2, 2), state(3, 2)], flush=True)
        raise
    assert state(2, -2) == "red_wool"
    for item in ("birch_planks", "bricks", "oak_log"):
        assert ctl("inventory")["counts"][f"minecraft:{item}"] == 5
    # Paste the same copy again without a destination argument.
    command(f"tp @s {x-3+.5} {y} {z+5+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x-3, y, z+5], "second anchor")
    dispatch("sel paste")
    wait(lambda: state(0, 4) == "oak_log[axis=x]", "second paste")
    assert state(-1, 3) == "birch_planks" and state(-1, 4) == "bricks"
    dispatch("sel clear")

    check_regions(ctl, command, dispatch, wait, origin)


def check_regions(ctl, command, dispatch, wait, origin):
    x, y, z = origin
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z], "selection anchor")
    command(f"fill {x} {y} {z-2} {x+6} {y} {z-2} air")
    command(f"setblock {x+3} {y} {z-2} gold_block")
    command(f"setblock {x+3} {y} {z+3} quartz_block")
    command("item replace entity @s hotbar.5 with bricks 18")
    command("item replace entity @s hotbar.0 with diamond_pickaxe")

    def row(dz):
        return [ctl(f"block {x+dx} {y} {z+dz}")["block"].removeprefix("minecraft:")
                for dx in (0, 1, 2, 3, 6)]

    for line in ("sel p1 ~2 ~ ~-3", "sel p2 ~1 ~ ~-3",
                 "sel 1 ~5 ~ ~-3", "sel 2 ~6 ~ ~-3",
                 "sel expand oldest west 1", "sel contract newest east 1",
                 "sel shift all south 1", "sel p1 ~1 ~ ~-2", "sel p2 ~2 ~ ~-2",
                 "sel p1 ~50 ~ ~", "sel undo", "sel u", "sel p2 ~1 ~ ~-2", "sel get"):
        dispatch(line)
    bounds = [f"Selection from {x+a} {y} {z-2} to {x+b} {y} {z-2}." for a,b in [(0,2),(6,6),(1,1)]]
    def reported_bounds():
        chat = ctl("messages 16")["chat"]
        return [line for line in reversed(chat) if line in bounds][-3:]

    wait(lambda: reported_bounds() == bounds, "selected cuboids in creation order")
    dispatch("sel fill bricks")
    built = ["bricks","bricks","bricks","gold_block","bricks"]
    cleared = ["air","air","air","gold_block","air"]
    wait(lambda: row(-2) == built, "fill disjoint cuboids")
    dispatch(f"sel copy {x} {y} {z}")

    def copied_union():
        chat = ctl("messages 16")["chat"]
        return "Copied 4 blocks." in chat and bounds[-1] in chat and chat.index("Copied 4 blocks.") < chat.index(bounds[-1])

    wait(copied_union, "overlapping selection counted once")
    dispatch("sel ca")
    wait(lambda: row(-2) == cleared, "clear disjoint cuboids")
    dispatch(f"sel paste {x} {y} {z+5}")
    wait(lambda: row(3) == ["bricks","bricks","bricks","quartz_block","bricks"], "paste around gap")
    command(f"setblock {x} {y} {z-2} dirt")
    command(f"setblock {x+6} {y} {z-2} dirt")
    wait(lambda: row(-2)[0::4] == ["dirt", "dirt"], "both newly occupied cells visible")
    dispatch("cleararea selection")
    wait(lambda: row(-2) == cleared, "mine the two selected regions")
    dispatch("stop")
    dispatch("sel c")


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
    check_clipboard(ctl, command, chat, wait, (x, y+30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_clipboard(ctl, command, server, wait, (x, y+45, z))
        # The same integrated server has a filled guest clipboard and an empty host clipboard.
        result = control(host_path, "command execute as @s at @s run sextant sel paste")
        assert result.get("success"), result
        wait(lambda: any("Copy a selection before pasting" in line
                         for line in control(host_path, "messages 8")["chat"]), "per-player clipboard")


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantClipboard")
    print("Verified selection transforms, sparse copy and paste, fill, clear and inventory.")
