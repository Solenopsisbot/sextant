"""Dig a shaft through a disposable survival world's floor and land on its bedrock base."""
import time

from test_mining import control, run_world, wait_for


def check_shaft(ctl, command, sextant, wait, x, y, z):
    command(f"fill {x-1} {y-5} {z-1} {x+1} {y+2} {z+1} bedrock")
    command(f"fill {x} {y-4} {z} {x} {y+2} {z} air")
    command(f"fill {x} {y-2} {z} {x} {y-1} {z} dirt")
    command(f"tp @s {x+.77} {y} {z+.26}")
    def floor(offset):
        return ctl(f"block {x} {y+offset} {z}")["block"]
    def standing(offset):
        player = ctl("state")["player"]
        return player["block_pos"] == [x, y+offset, z] and player["on_ground"]
    wait(lambda: standing(0) and floor(-1) == "minecraft:dirt", "shaft setup")
    sextant("set allowPlace false")
    sextant("set allowDownward false")
    sextant(f"goto {x} {y-4} {z}")
    time.sleep(1)
    assert standing(0) and floor(-1) == "minecraft:dirt"
    sextant("set allowBreak false")
    sextant("set allowDownward true")
    time.sleep(1)
    assert floor(-1) == "minecraft:dirt"
    sextant("set allowBreakAnyway dirt")
    sextant("set maxFallHeightNoWater 2")
    sextant(f"goto {x} {y-1} {z}")
    wait(lambda: standing(-1), "first shaft landing")
    sextant(f"goto {x} {y-4} {z}")
    time.sleep(1)
    assert standing(-1) and floor(-2) == "minecraft:dirt"
    command(f"setblock {x} {y-5} {z} magma_block")
    sextant("set maxFallHeightNoWater 3")
    time.sleep(1)
    assert standing(-1) and floor(-2) == "minecraft:dirt"
    command(f"setblock {x} {y-5} {z} bedrock")
    sextant(f"goto {x} {y-4} {z}")
    wait(lambda: standing(-4), "three-block drop onto bedrock")
    assert floor(-1) == floor(-2) == "minecraft:air"
    assert floor(-5) == "minecraft:bedrock"


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)
    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        assert control(host_path or path, "command " + line).get("success"), line
    def chat(line):
        assert ctl("chat #" + line).get("ok"), line
    def wait(test, label):
        wait_for(game, test, label)
    wait_for(game, lambda: ctl("state").get("player"), "World loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    command("gamemode survival @s")
    check_shaft(ctl, command, chat, wait, x, y + 40, z)
    if host_path:
        chat("stop")
        check_shaft(ctl, command, lambda line: command("execute as SextantGuest at @s run sextant " + line),
                    wait, x, y + 52, z)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantShaft")
    print("Verified downward excavation, fall limits and landing on the shaft floor.")
