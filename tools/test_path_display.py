"""Check the client route overlay from captured frames of a paused, reproducible route."""
import subprocess
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_display(ctl, command, send, wait, folder):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 25
    command(f"fill {x-2} {y-1} {z-2} {x+2} {y-1} {z+30} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "platform arrival")
    send("set renderGoal false")
    send("set colorCurrentPath 255,0,255")
    send("set pathRenderLineWidthPixels 9")
    assert ctl("look 0 10")["ok"]
    send(f"goto {x} {y} {z+28}")
    wait(lambda: ctl("state")["player"]["position"][2] > z+1.0, "starting the route")
    send("pause")

    def settle():
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick+4, "apply the display change")

    def mask(label, cyan=False):
        settle()
        file = Path(folder) / (label + ".png")
        ctl(f"screenshot {file}")
        wait(lambda: file.exists() and file.read_bytes().endswith(b"IEND\xaeB`\x82"), "capture frame")
        # Exclude chat, hotbar and screen edges, and isolate the selected path color.
        raw = subprocess.check_output(["magick", str(file), "-gravity", "center", "-crop",
                                       "50%x70%+0+0", "+repage", "-alpha", "off", "-depth", "8", "rgb:-"])
        red, green, blue = raw[::3], raw[1::3], raw[2::3]
        if cyan:
            red, green = green, red
        return bytes(r > 175 and g < 85 and b > 175 for r, g, b in zip(red, green, blue))

    def pixels(label):
        return sum(mask(label))

    outlined = pixels("outlined")
    send("set renderPathAsLine true")
    line = pixels("line")
    assert outlined > line > 100, (outlined, line)
    send("set renderPath false")
    hidden = pixels("hidden")
    assert hidden < line // 10, (hidden, line)
    send("set renderPath true")
    before = ctl("state")["player"]["block_pos"]
    wall = before[2] + 2
    command(f"fill {x-2} {y} {wall} {x+2} {y+3} {wall} stone")
    through = pixels("through")
    send("set renderPathIgnoreDepth false")
    occluded = pixels("occluded")
    assert through > 100 and occluded < through // 2, (through, occluded)
    send("set renderPathIgnoreDepth true")
    send("stop")
    stopped = pixels("stopped")
    assert stopped < through // 10, (stopped, through)
    print(f"Route pixels: outline {outlined}, line {line}, hidden {hidden}, "
          f"through walls {through}, depth tested {occluded}, stopped {stopped}.")
    # The player stays on the near side of the wall. Preview a goal without starting the route.
    send("set renderPath false")
    send("set colorGoalBox 255,0,255")
    send("set colorInvertedGoalBox 0,255,255")
    send("set renderGoal true")
    send("set renderGoalAnimated false")
    send(f"goal {x} {y} {z+10}")
    box = mask("goal-box")
    assert sum(box) > 100, sum(box)
    send("set renderGoalIgnoreDepth false")
    assert pixels("goal-occluded") < sum(box) // 10
    send("set renderGoalIgnoreDepth true")
    send("set renderGoalAnimated true")
    assert any(mask(f"goal-animated-{i}") != box for i in range(3))
    send("invert")
    send("pause")
    expected = f"Sextant goal !({x} {y} {z+10})"
    wait(lambda: expected in ctl("messages 10")["chat"], "formatted inverted goal coordinates")
    assert sum(mask("goal-inverted", cyan=True)) > 100
    send("stop")
    send("set renderGoalAnimated false")
    send(f"goal {x} {z+10}")
    column = mask("goal-column")
    assert sum(column) > sum(box)
    send("set renderGoalXZBeacon true")
    beam = mask("goal-beam")
    assert sum(beam) > 100 and beam != column, (sum(beam), sum(column))
    send("set renderGoal false")
    assert pixels("goal-hidden") < sum(beam) // 10
    send("set renderGoal true")
    send(f"goal {y}")
    send("set yLevelBoxSize 8")
    level = mask("goal-level")
    assert sum(level) > 100 and level != column
    send("set yLevelBoxSize 14")
    assert mask("goal-level-wide") != level
    send("goal clear")
    assert pixels("goal-cleared") < sum(level) // 10
    # Pick a spot close to two highways but on neither, so the goal remains active.
    command(f"fill -4 {y-1} -4 16 {y-1} 16 stone")
    command(f"tp @s 2.5 {y} 6.5")
    wait(lambda: ctl("state")["player"]["block_pos"] == [2, y, 6], "highway platform arrival")
    assert ctl("look 0 12")["ok"]
    send(f"set axisHeight {y}")
    send("axis")
    send("pause")
    highways = pixels("goal-highways")
    assert highways > 100, highways
    send("stop")
    assert pixels("goal-highways-cleared") < highways // 10
    print(f"Goal pixels: block {sum(box)}, column {sum(column)}, beacon {sum(beam)}, height {sum(level)}.")



def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        response = control(host_path or path, "command " + line.replace("@s", "SextantGuest" if host_path else "@s"))
        assert response["success"], (line, response)

    def send(line):
        assert ctl("chat #" + line)["ok"]

    def wait(test, label):
        wait_for(game, test, label, 120)

    wait(lambda: ctl("state").get("player"), "world loading")
    check_display(ctl, command, send, wait, path.parent)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantPathDisplay")
