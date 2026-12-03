"""Copy and paste a survival selection with an anchor outside its bounds."""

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
    print("Verified selection copy, paste, source isolation, block states and inventory.")
