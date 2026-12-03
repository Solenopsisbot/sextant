"""Compare route action markers with the blocks a survival player clears, places, and enters."""
from test_mining import control, run_world, wait_for
from test_path_display import capture_frame, tint_mask


def check_actions(ctl, command, send, wait, folder):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 36
    command("gamemode survival @s")
    command(f"setblock {x+3} {y+3} {z+9} barrier")
    command(f"fill {x-3} {y-4} {z-1} {x+3} {y+3} {z+9} air")
    command(f"fill {x} {y-1} {z} {x} {y-1} {z+8} bedrock")
    command("item replace entity @s hotbar.0 with diamond_pickaxe")
    command("item replace entity @s hotbar.1 with cobblestone 4")

    def start():
        command(f"tp @s {x+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z], "arrive at takeoff")
        assert ctl("look 0 10")["ok"]

    def plan():
        send(f"goto {x} {y} {z+8}")
        wait(lambda: ctl("state")["player"]["position"][2] > z+0.8, "route started")
        send("pause")

    def pixels(label, color):
        return sum(tint_mask(capture_frame(ctl,wait,folder,label),color))

    def block(dy,dz):
        return ctl(f"block {x} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def finish():
        send("resume")
        wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z+8], "destination reached")
        send("stop")

    start()
    # Keep the translucent chat background out of the world-color measurements.
    assert ctl("key f1 tap")["ok"]
    for name, val in [("renderPath","false"),("renderGoal","false"),("renderSelection","false"),
                      ("allowPlace","false"),("pathRenderLineWidthPixels","6"),
                      ("colorBlocksToBreak","255,0,255"),("colorBlocksToPlace","0,255,255"),
                      ("colorBlocksToWalkInto","255,255,0")]:
        send(f"set {name} {val}")
    command(f"fill {x} {y} {z+6} {x} {y+1} {z+6} stone")
    wait(lambda: block(0,6) == block(1,6) == "stone", "loaded two-block wall")
    plan()
    both = pixels("actions-wall", "magenta")
    assert both > 150, both
    command(f"setblock {x} {y+1} {z+6} air")
    wait(lambda: block(1,6) == "air", "head obstruction cleared")
    foot = pixels("actions-foot", "magenta")
    assert 100 < foot < both, (foot,both)
    send("set renderSelectionBoxes false")
    assert pixels("actions-hidden","magenta") < foot//10
    send("set renderSelectionBoxes true")
    command(f"setblock {x} {y+1} {z+6} stone")
    finish()
    assert block(0,6) == block(1,6) == "air"
    assert pixels("actions-finished","magenta") < foot//10

    start()
    send("set allowBreak false")
    send("set allowPlace true")
    command(f"setblock {x} {y-1} {z+6} air")
    wait(lambda: block(-1,6) == "air", "loaded missing bridge support")
    plan()
    place = pixels("actions-bridge","cyan")
    assert place > 100, place
    command(f"fill {x-2} {y} {z+4} {x+2} {y+3} {z+4} stone")
    send("set renderSelectionBoxesIgnoreDepth false")
    assert pixels("actions-occluded","cyan") < place//5
    send("set renderSelectionBoxesIgnoreDepth true")
    assert pixels("actions-through","cyan") > 100
    command(f"fill {x-2} {y} {z+4} {x+2} {y+3} {z+4} air")
    finish()
    assert block(-1,6) == "cobblestone"

    # Fill a one-block-deep channel with source blocks so its current cannot move a paused player.
    start()
    send("set allowPlace false")
    send("set allowWater true")
    for dx in (-1,1):
        command(f"fill {x+dx} {y} {z-1} {x+dx} {y} {z+9} stone")
    for dz in (-1,9):
        command(f"setblock {x} {y} {z+dz} stone")
    command(f"fill {x} {y} {z} {x} {y} {z+8} water")
    wait(lambda: block(0,8) == "water", "loaded channel")
    plan()
    wet = pixels("actions-water","yellow")
    assert wet > 100, wet
    finish()
    assert block(0,8) == "water"
    assert pixels("actions-water-finished","yellow") < wet//10
    print(f"Route action pixels: two-block wall {both}, foot only {foot}, bridge support {place}, water {wet}.")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path,line)

    def command(line):
        result = control(host_path or path, "command " + line.replace("@s","SextantGuest" if host_path else "@s"))
        assert result["success"], (line,result)

    def send(line):
        assert ctl("chat #" + line)["ok"]

    def wait(test,label):
        wait_for(game,test,label,90)

    wait(lambda: ctl("state").get("player"), "world loading")
    check_actions(ctl,command,send,wait,path.parent)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantRouteActions")
