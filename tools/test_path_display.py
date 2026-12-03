"""Check the client route overlay from captured frames of a paused, reproducible route."""
import subprocess
from pathlib import Path

from test_mining import control, run_world, wait_for


def capture_frame(ctl, wait, folder, label):
    tick = ctl("state")["time"]["day_time"]
    wait(lambda: ctl("state")["time"]["day_time"] >= tick+4, "apply the display change")
    file = Path(folder) / (label + ".png")
    ctl(f"screenshot {file}")
    wait(lambda: file.exists() and file.read_bytes().endswith(b"IEND\xaeB`\x82"), "capture frame")
    return subprocess.check_output(["magick", str(file), "-gravity", "center", "-crop",
                                    "50%x70%+0+0", "+repage", "-alpha", "off", "-depth", "8", "rgb:-"])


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

    def frame(label):
        return capture_frame(ctl, wait, folder, label)

    def mask(label, cyan=False):
        return tint_mask(frame(label), "cyan" if cyan else "magenta")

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

    check_selection(ctl, command, send, wait, frame, y)


def tint_mask(raw, color):
    # Exclude natural grays by requiring both bright channels and a dark third one.
    r, g, b = raw[::3], raw[1::3], raw[2::3]
    high1, high2, low = {"magenta": (r, b, g), "cyan": (g, b, r), "yellow": (r, g, b)}[color]
    return bytes(a > 175 and b > 175 and c < 85 for a, b, c in zip(high1, high2, low))


def check_selection(ctl, command, send, wait, frame, y):
    command(f"fill -8 {y-1} -1 8 {y-1} 16 stone")
    command(f"fill -12 {y-7} 14 12 {y+10} 14 stone")
    command(f"setblock 5 {y+3} 11 barrier")
    command(f"fill -5 {y} 0 5 {y+3} 11 air")
    command(f"tp @s 0.5 {y} 0.5")
    wait(lambda: ctl("state")["player"]["block_pos"] == [0, y, 0], "selection viewpoint")
    assert ctl("look 0 6")["ok"]
    send("sel clear")
    send("set selectionOpacity 1")
    send("set selectionLineWidth 5")
    send("set colorSelection 255,0,255")
    send("set colorSelectionPos1 0,255,255")
    send("set colorSelectionPos2 255,255,0")
    # Select the higher, farther corner first, so sorting the handles would swap them.
    send(f"sel pos1 1 {y+1} 9")
    pending = tint_mask(frame("selection-pending"), "cyan")
    assert sum(pending) > 100, sum(pending)
    send(f"sel pos2 -1 {y} 6")
    selected = frame("selection-complete")
    box, first, second = (tint_mask(selected, c) for c in ("magenta", "cyan", "yellow"))
    assert min(map(sum, (box, first, second))) > 100
    assert sum(a and b for a,b in zip(first, pending)) > sum(pending) // 2
    send("set renderSelectionCorners false")
    edges = frame("selection-outline")
    assert sum(tint_mask(edges, "magenta")) >= sum(box)
    assert sum(tint_mask(edges, "yellow")) < sum(second) // 10
    send("set selectionLineWidth 2")
    narrow = tint_mask(frame("selection-thin"), "magenta")
    assert 100 < sum(narrow) < sum(box)
    send("set selectionOpacity 0.1")
    assert sum(tint_mask(frame("selection-faint"), "magenta")) < sum(narrow) // 10
    send("set selectionOpacity 1")
    send("set renderSelectionCorners true")
    send("sel shift oldest west 2")
    moved = tint_mask(frame("selection-shifted"), "cyan")
    assert sum(moved) > 100 and sum(a and b for a,b in zip(moved, first)) < sum(first) // 5
    command(f"fill -5 {y-1} 3 5 {y+4} 3 stone")
    send("set renderSelectionIgnoreDepth false")
    assert sum(tint_mask(frame("selection-occluded"), "magenta")) < sum(narrow) // 10
    send("set renderSelectionIgnoreDepth true")
    send(f"sel pos1 2 {y} 7")
    send(f"sel pos2 3 {y+1} 10")
    multiple = tint_mask(frame("selection-multiple"), "magenta")
    send("sel undo")
    undone = frame("selection-undo")
    assert sum(tint_mask(undone, "magenta")) < sum(multiple)
    assert sum(tint_mask(undone, "cyan")) > sum(moved)
    send("set renderSelection false")
    assert sum(tint_mask(frame("selection-hidden"), "magenta")) < sum(narrow) // 10
    send("set renderSelection true")
    send("sel clear")
    cleared = frame("selection-cleared")
    assert max(sum(tint_mask(cleared, c)) for c in ("magenta", "cyan", "yellow")) < 100
    print(f"Selection pixels: outline {sum(box)}, first corner {sum(first)}, second corner {sum(second)}.")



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
