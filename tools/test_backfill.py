"""Exercise backfill on survival navigation and explicit tunnel jobs."""
from test_mining import control, run_world, wait_for


def check_backfill(ctl, command, send, wait, origin, tunnel=False, enabled=True):
    x, y, z = origin
    command("gamemode survival @s")
    command(f"fill {x-1} {y-1} {z-1} {x+1} {y+2} {z+9} bedrock")
    command(f"fill {x} {y} {z} {x} {y+1} {z+8} air")
    # A two-block wall, a pre-existing air gap, and another wall.
    for dz in (1, 2, 4):
        command(f"fill {x} {y} {z+dz} {x} {y+1} {z+dz} dirt")
    command("item replace entity @s hotbar.0 with iron_shovel")
    command("item replace entity @s hotbar.1 with cobblestone 12")
    command(f"tp @s {x+.5} {y} {z+.5} 0 0")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "enter the enclosed tunnel")
    send("set acceptableThrowawayItems cobblestone")
    if enabled:
        send("set backfill true")
    if tunnel:
        send("tunnel 2 1 8")
    else:
        send(f"goto {x} {y} {z+8}")
    wait(lambda: ctl("state")["player"]["block_pos"][2] >= z+7, "traverse the excavated tunnel")

    def block(dz, dy):
        return ctl(f"block {x} {y+dy} {z+dz}")["block"]

    actual = [[block(dz, dy) for dy in (0, 1)] for dz in range(5)]
    expected = [["minecraft:" + name] * 2 for name in (("air", "cobblestone", "cobblestone", "air", "cobblestone") if enabled else ("air",)*5)]
    assert actual == expected, (actual, expected)
    wait(lambda: ctl("inventory")["counts"].get("minecraft:cobblestone") == (6 if enabled else 12), "verify throwaway inventory consumption")
    send("stop")
    send("set backfill false")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        assert control(host_path or path, "command " + line).get("success"), line

    def wait(test, label):
        wait_for(game, test, label, 90)

    def send(line):
        assert ctl("chat #" + line).get("ok"), line

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_backfill(ctl, command, send, wait, (x-6, y+25, z), enabled=False)
    check_backfill(ctl, command, send, wait, (x, y+25, z))
    if host_path:
        def send_server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_backfill(ctl, command, send_server, wait, (x+6, y+25, z), tunnel=True)
    else:
        check_backfill(ctl, command, send, wait, (x+6, y+25, z), tunnel=True)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBackfill")
    print("Verified excavation backfill, untouched air and survival inventory consumption.")
