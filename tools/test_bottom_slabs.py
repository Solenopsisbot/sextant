"""Check the bottom-slab setting on an isolated walkway."""
from test_mining import control, run_world, wait_for


def check_slabs(ctl, command, send, wait, origin):
    x, y, z = origin

    def go(dx):
        send(f"goto {x+dx} {y} {z}")

    def arrived(dx, height=0):
        px, py, pz = ctl("state")["player"]["position"]
        return abs(px-x-dx-.5) < .12 and abs(py-y-height) < .04 and abs(pz-z-.5) < .12

    # The only route crosses the top and double slabs, then the bottom slab,
    # then a bed. There is no adjacent floor to detour onto.
    command(f"fill {x} {y-1} {z} {x+8} {y-1} {z} stone")
    command(f"setblock {x+1} {y-1} {z} stone_slab[type=top]")
    command(f"setblock {x+2} {y-1} {z} stone_slab[type=double]")
    command(f"setblock {x+4} {y} {z} stone_slab[type=bottom]")
    for dx, part in [(6, "foot"), (7, "head")]:
        command(f"setblock {x+dx} {y} {z} red_bed[facing=east,part={part}]")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: arrived(0), "stand at the start")
    for setting in ("allowBreak", "allowPlace", "allowParkour"):
        send(f"set {setting} false")

    go(4)
    wait(lambda: arrived(4, .5), "stand on the bottom slab with default settings")
    send("set allowWalkOnBottomSlab false")
    go(0)
    wait(lambda: arrived(0), "leave the slab and cross top and double slabs")
    go(7)
    tick = ctl("state")["time"]["day_time"]
    wait(lambda: ctl("state")["time"]["day_time"] >= tick+35, "observe the blocked route")
    assert ctl("state")["player"]["block_pos"][0] < x+4

    # Keep the same goal. Enabling bottom slabs should refresh the active route.
    send("set allowWalkOnBottomSlab true")
    wait(lambda: arrived(7, .5625), "reach the bed across the slab")
    send("set allowWalkOnBottomSlab false")
    go(5)
    wait(lambda: arrived(5), "walk off the bed with bottom slabs disabled")
    go(7)
    wait(lambda: arrived(7, .5625), "walk onto the bed with bottom slabs disabled")
    assert ctl(f"block {x+4} {y} {z}")["state"] == "minecraft:stone_slab[type=bottom,waterlogged=false]"
    send("stop")
    send("set allowWalkOnBottomSlab true")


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
        wait_for(game, condition, label, 55)

    wait(lambda: ctl("state").get("player"), "load world")
    x, y, z = ctl("state")["player"]["block_pos"]
    check_slabs(ctl, command, chat, wait, (x, y+30, z))
    if host_path:
        def server_send(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_slabs(ctl, command, server_send, wait, (x, y+30, z+6))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSlabs")
    print("Verified bottom-slab routing, live settings, bed and full-height slab footing.")
