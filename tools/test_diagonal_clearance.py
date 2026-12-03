"""Walk a raised diagonal corner with and without walls in both flank columns."""
from test_mining import control, run_world, wait_for


def check_corner(ctl, command, send, wait):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 36
    low = [x, y, z]
    high = [x + 1, y + 1, z + 1]
    command("gamemode survival @s")
    command(f"fill {x-1} {y-1} {z} {x} {y-1} {z} bedrock")
    command(f"fill {x-1} {y-1} {z+1} {x-1} {y-1} {z+3} bedrock")
    command(f"fill {x} {y-1} {z+3} {x+1} {y-1} {z+3} bedrock")
    command(f"setblock {x+1} {y-1} {z+2} bedrock")
    command(f"setblock {x+1} {y} {z+1} bedrock")
    command(f"tp @s {x+.5} {y} {z+.5}")

    def grounded_at(pos):
        player = ctl("state")["player"]
        return player["on_ground"] and player["block_pos"] == pos

    wait(lambda: grounded_at(low), "stand on the lower ledge")
    for setting in ("allowPlace false", "allowBreak false", "allowParkour false",
                    "allowDiagonalAscend true", "allowDiagonalDescend true"):
        send("set " + setting)

    def flanks(block):
        for dx, dz in ((1, 0), (0, 1)):
            command(f"fill {x+dx} {y} {z+dz} {x+dx} {y+4} {z+dz} {block}")
        wait(lambda: all(ctl(f"block {x+dx} {y+1} {z+dz}")["block"] == "minecraft:" + block
                         for dx, dz in ((1, 0), (0, 1))), "flank updates")

    def cross(goal, detour):
        send("goto " + " ".join(map(str, goal)))
        if detour:
            wait(lambda: ctl("state")["player"]["block_pos"][2] >= z+2, "walk around the walls")
        wait(lambda: grounded_at(goal), "land at " + str(goal))
        send("stop")

    flanks("bedrock")
    cross(high, True)
    cross(low, True)
    flanks("air")
    # Leave just the two corner-touching supports. Both directions now require the diagonal.
    command(f"fill {x-1} {y-1} {z} {x-1} {y-1} {z+3} air")
    command(f"fill {x} {y-1} {z+2} {x+1} {y-1} {z+3} air")
    wait(lambda: ctl(f"block {x-1} {y-1} {z}")["block"] == "minecraft:air", "remove detour")
    cross(high, False)
    cross(low, False)
    print("Reached both ledges by detouring around blocked flanks, then by open diagonal.", flush=True)


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        result = control(host_path or path, "command " + line.replace("@s", "SextantGuest" if host_path else "@s"))
        assert result["success"], (line, result)

    def send(line):
        assert ctl("chat #" + line)["ok"], line

    def wait(condition, label):
        wait_for(game, condition, label, 40)

    wait(lambda: ctl("state").get("player"), "load player")
    check_corner(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantDiagonalCorner")
