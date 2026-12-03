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
    send("set colorCurrentPath 255,0,255")
    send("set pathRenderLineWidthPixels 9")
    assert ctl("look 0 10")["ok"]
    send(f"goto {x} {y} {z+28}")
    wait(lambda: ctl("state")["player"]["position"][2] > z+1.0, "starting the route")
    send("pause")

    def settle():
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick+4, "apply the display change")

    def pixels(label):
        settle()
        file = Path(folder) / (label + ".png")
        ctl(f"screenshot {file}")
        wait(lambda: file.exists() and file.read_bytes().endswith(b"IEND\xaeB`\x82"), "capture frame")
        # Exclude chat, hotbar and screen edges, and isolate the selected path color.
        raw = subprocess.check_output(["magick", str(file), "-gravity", "center", "-crop",
                                       "50%x70%+0+0", "+repage", "-alpha", "off", "-depth", "8", "rgb:-"])
        return sum(r > 175 and g < 85 and b > 175 for r, g, b in zip(raw[::3], raw[1::3], raw[2::3]))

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
