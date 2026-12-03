"""Cross suspended gaps in survival using Sextant's parkour movement."""
import time

from test_mining import control, run_world, wait_for


def check_course(ctl, command, sextant, wait, x, y, z):
    def at(dx, dy, dz):
        p = ctl("state")["player"]
        return p["block_pos"] == [x+dx, y+dy, z+dz] and p["on_ground"]

    def goal(dx, dy, dz):
        sextant(f"goto {x+dx} {y+dy} {z+dz}")

    def land(dx, dy, dz):
        wait(lambda: at(dx, dy, dz), f"landing at offset {dx}, {dy}, {dz}")

    # Each landing gives the player exactly one block of footing.
    for dx, dy, dz in [(0, 0, 0), (4, 0, 0), (4, 1, -3), (1, 1, -3)]:
        command(f"setblock {x+dx} {y+dy-1} {z+dz} bedrock")
    command(f"tp @s {x+.2} {y} {z+.8} 90 0")
    land(0, 0, 0)
    sextant("set allowBreak false")
    sextant("set allowPlace false")
    sextant("set allowParkour true")
    sextant("set allowSprint false")
    goal(4, 0, 0)
    time.sleep(.8)
    assert at(0, 0, 0), "The three-block gap requires sprint"
    command(f"setblock {x+2} {y+3} {z} bedrock")
    sextant("set allowSprint true")
    goal(4, 0, 0)
    time.sleep(.8)
    assert at(0, 0, 0), "There is too little clearance at the apex"
    sextant("stop")
    command(f"setblock {x+2} {y+3} {z} air")
    command("effect give @s hunger 8 255 true")
    wait(lambda: ctl("state")["player"]["food"] <= 6, "player too hungry to sprint")
    goal(4, 0, 0)
    time.sleep(.8)
    assert at(0, 0, 0), "The sprint jump needs enough food"
    command("effect clear @s minecraft:hunger")
    command("effect give @s saturation 1 20 true")
    wait(lambda: ctl("state")["player"]["food"] > 6, "sprint available again")
    land(4, 0, 0)
    sextant("set allowParkourAscend false")
    goal(4, 1, -3)
    time.sleep(.8)
    assert at(4, 0, 0), "Raised parkour is disabled"
    sextant("set allowParkourAscend true")
    goal(4, 1, -3)
    land(4, 1, -3)
    sextant("set allowSprint false")
    goal(1, 1, -3)
    land(1, 1, -3)
    for dx in range(1, 4):
        assert ctl(f"block {x+dx} {y-1} {z}")["block"] == "minecraft:air"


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
        try:
            wait_for(game, condition, label, 14)
        except TimeoutError as error:
            raise AssertionError((label, ctl("state")["player"]["position"])) from error

    wait_for(game, lambda: ctl("state").get("player"), "World loading", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    command("gamemode survival @s")
    check_course(ctl, command, chat, wait, x, y + 40, z)
    if host_path:
        chat("stop")
        check_course(ctl, command, lambda line: command("execute as SextantGuest at @s run sextant " + line),
                     wait, x, y + 52, z)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantParkour")
    print("Verified sprint, raised and walking jumps across suspended gaps.")
