"""Harvest bounded fields and saved waypoints in a disposable Sunrise world."""

from test_mining import control, run_world, wait_for


def check_field(ctl, command, dispatch, wait, origin, waypoint="orchard"):
    x, y, z = origin

    def bed(dx):
        command(f"setblock {x+dx} {y-1} {z} soul_sand")
        command(f"setblock {x+dx} {y} {z} nether_wart[age=3]")

    def mature(dx):
        return ctl(f"block {x+dx} {y} {z}")["state"] == "minecraft:nether_wart[age=3]"

    def move(dx):
        command(f"tp @s {x+dx+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x+dx, y, z], "arrival")

    command("gamemode survival @s")
    command(f"fill {x-2} {y-1} {z-2} {x+15} {y-1} {z+2} stone")
    command(f"setblock {x} {y+2} {z} barrier")
    command(f"fill {x-2} {y} {z-2} {x+15} {y+3} {z+2} air")
    move(0)
    bed(-2)
    bed(1)
    bed(2)
    bed(4)
    wait(lambda: all(mature(dx) for dx in (-2, 1, 2, 4)), "ripe starting plots")
    dispatch("farm 2")
    wait(lambda: not mature(2), "crop at radius boundary harvested")
    # Three harvests distinguish a radius of two from a quota of two.
    wait(lambda: not mature(-2) and not mature(1), "remaining crops inside the original radius")
    assert mature(4)
    dispatch("stop")

    move(10)
    dispatch("wp save user orchard")
    dispatch("wp info orchard")
    expected = f"Sextant waypoint orchard is at {x+10} {y} {z}."
    wait(lambda: expected in ctl("messages 10")["chat"], "saved waypoint location")
    move(0)
    bed(11)
    bed(14)
    wait(lambda: mature(11) and mature(14), "ripe waypoint plots")
    dispatch("farm 2 " + waypoint)
    wait(lambda: not mature(11), "crop beside the saved waypoint harvested")
    assert mature(4) and mature(14)
    dispatch("stop")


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

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    command("gamerule random_tick_speed 0")
    x, y, z = ctl("state")["player"]["block_pos"]
    def chat(line):
        assert ctl("chat #" + line).get("ok")

    check_field(ctl, command, chat, wait, (x, y + 30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line.replace("wp ", "waypoint "))
        check_field(ctl, command, server, wait, (x, y + 45, z), "user/orchard")


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantFarmRange")
    print("Verified farm boundaries and waypoint-directed harvests.")
