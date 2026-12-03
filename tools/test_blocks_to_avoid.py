"""Verify live route changes around listed blocks and travel across a listed floor."""
from test_mining import control, run_world, wait_for


def check_avoid(ctl, command, send, wait, origin):
    x, y, z = origin
    barrier, goal = 8, 14
    command(f"fill {x-4} {y-1} {z-1} {x+4} {y-1} {z+goal+1} bedrock")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "stand on the test floor")
    for name in ("allowParkour", "allowPlace", "allowBreak"):
        send("set " + name + " false")

    def go(dz):
        send(f"goto {x} {y} {z+dz}")

    def cross(dz, detour):
        offsets = []

        def arrived():
            bx, by, bz = ctl("state")["player"]["block_pos"]
            if barrier <= bz-z <= barrier+2:
                offsets.append(abs(bx-x))
            return [bx, by, bz] == [x, y, z+dz]

        wait(arrived, "cross the barrier and reach the goal")
        assert offsets and all((d >= 3 if detour else d == 0) for d in offsets), (detour, offsets)
        send("stop")

    go(goal)
    wait(lambda: ctl("state")["player"]["position"][2] >= z+0.8, "plan the straight route")
    send("pause")
    assert ctl("state")["player"]["block_pos"][2] < z+barrier, "player reached the barrier before setup"
    command(f"fill {x-2} {y} {z+barrier} {x+2} {y} {z+barrier+2} tripwire")
    wait(lambda: ctl(f"block {x} {y} {z+barrier+1}")["block"] == "minecraft:tripwire", "place the tripwire")
    send("resume")
    cross(goal, True)

    # Changing the list permits the player to walk through the same intact wire.
    # Bedrock underfoot is listed throughout this crossing.
    send("set blocksToAvoid bedrock")
    go(0)
    cross(0, False)
    assert ctl(f"block {x} {y} {z+barrier+1}")["block"] == "minecraft:tripwire"

    command(f"fill {x-2} {y} {z+barrier} {x+2} {y} {z+barrier+2} air")
    command(f"fill {x-2} {y+1} {z+barrier} {x+2} {y+1} {z+barrier+2} tripwire")
    wait(lambda: ctl(f"block {x} {y+1} {z+barrier+1}")["block"] == "minecraft:tripwire", "place head-height wire")
    send("set blocksToAvoid bedrock,minecraft:tripwire")
    go(goal)
    cross(goal, True)

    command(f"tp @s {x+.5} {y} {z+barrier+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z+barrier], "start inside the excluded block")
    go(0)
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "leave the excluded block")
    send("stop")
    send("set reset blocksToAvoid")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        assert control(host_path or path, "command " + line).get("success"), line

    def send(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(condition, label):
        wait_for(game, condition, label, 55)

    wait(lambda: ctl("state").get("player"), "world loading")
    x, y, z = ctl("state")["player"]["block_pos"]
    check_avoid(ctl, command, send, wait, (x, y+28, z))
    if host_path:
        def server_send(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_avoid(ctl, command, server_send, wait, (x+12, y+30, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantAvoid")
    print("Verified live detours, crossed intact wire on a listed floor, and avoided head-height wire.")
