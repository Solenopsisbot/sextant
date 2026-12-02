"""Exercise jump placement through client navigation, using a disposable survival world."""
import time

from test_mining import control, run_world, wait_for


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        if not result.get("success"):
            raise RuntimeError(f"{line} failed: {result}")

    def chat(line):
        assert ctl("chat #" + line).get("ok"), line

    wait_for(game, lambda: ctl("state").get("player"), "The test world did not open", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 40
    command("gamemode survival @s")
    command(f"setblock {x} {y - 1} {z} crafting_table")
    command(f"tp @s {x + .77} {y} {z + .26}")
    command("item replace entity @s hotbar.3 with dirt 3")
    wait_for(game, lambda: ctl("inventory")["counts"].get("minecraft:dirt") == 3, "Missing test blocks")

    def tower():
        return [ctl(f"block {x} {y + i} {z}")["block"] for i in range(3)]

    chat("set allowJump false")
    chat("set assumeStep true")
    chat(f"goto {x} {y + 3} {z}")
    time.sleep(0.7)
    assert tower() == ["minecraft:air"] * 3, "Stepping must not substitute for a pillar jump"
    chat("set allowPlace false")
    chat("set allowJump true")
    time.sleep(0.7)
    assert tower() == ["minecraft:air"] * 3
    command("item replace entity @s hotbar.3 with dirt 2")
    chat("set allowPlace true")
    time.sleep(0.8)
    assert tower() == ["minecraft:air"] * 3, "The goal needs three blocks"
    command(f"fill {x - 4} {y + 2} {z - 4} {x + 4} {y + 2} {z + 4} bedrock")
    command("item replace entity @s hotbar.3 with dirt 3")
    time.sleep(0.8)
    assert tower() == ["minecraft:air", "minecraft:air", "minecraft:bedrock"]
    assert ctl("inventory")["counts"]["minecraft:dirt"] == 3
    command(f"fill {x - 4} {y + 2} {z - 4} {x + 4} {y + 2} {z + 4} air")

    def reached():
        player = ctl("state")["player"]
        return player["block_pos"] == [x, y + 3, z] and player["on_ground"]

    wait_for(game, reached, "The player did not land on the completed pillar", 18)
    assert tower() == ["minecraft:dirt"] * 3
    assert ctl("inventory")["counts"].get("minecraft:dirt", 0) == 0
    for i in range(3):
        command(f"execute if block {x} {y + i} {z} dirt")

    # A rejected use must not complete a height goal when the player crosses it in midair.
    command("gamemode adventure @s")
    command("item replace entity @s hotbar.3 with dirt")
    chat(f"goto {y + 4}")
    wait_for(game, lambda: ctl("state")["player"]["position"][1] >= y + 4,
             "The test jump never crossed the requested height")
    time.sleep(0.6)
    assert ctl(f"block {x} {y + 3} {z}")["block"] == "minecraft:air"
    assert ctl("inventory")["counts"]["minecraft:dirt"] == 1
    command("gamemode survival @s")
    wait_for(game, lambda: ctl("state")["player"]["block_pos"] == [x, y + 4, z]
             and ctl("state")["player"]["on_ground"], "The pending height goal did not resume")
    command(f"execute if block {x} {y + 3} {z} dirt")
    assert ctl("inventory")["counts"].get("minecraft:dirt", 0) == 0


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantPillar")
    print("Verified survival jump placement, inventory consumption and landing on the pillar.")
