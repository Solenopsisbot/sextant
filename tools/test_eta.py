"""Verify travel-time estimates on a segmented route in a disposable Sunrise world."""
import re

from test_mining import control, run_world, wait_for


def check_eta(ctl, command, send, wait, origin):
    x, y, z = origin
    command(f"fill {x-1} {y-1} {z-1} {x+1} {y-1} {z+38} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "arrive at test track")
    send(f"goto {x} {y} {z+36}")
    wait(lambda: ctl("state")["player"]["block_pos"][2] > z, "start walking")
    send("pause")
    send("eta")

    def reports_segment_and_goal():
        for line in ctl("messages 4")["chat"]:
            match = re.search(r"Estimated travel time is (\d+) s to the end of this segment and (\d+) s to the goal", line)
            if match and 0 < int(match[1]) < int(match[2]):
                return True
        return False

    wait(reports_segment_and_goal, "paused route reports travel times to segment and goal")
    send("resume")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z+36], "reach the final goal")
    # The player enters the destination block before movement to its center finishes.
    def reports_arrival():
        send("eta")
        return "Sextant has no planned route." in ctl("messages 1")["chat"]

    wait(reports_arrival, "clear the finished estimate")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        assert control(host_path or path, "command " + line).get("success"), line

    def send(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(test, label):
        wait_for(game, test, label, 60)

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_eta(ctl, command, send, wait, (x, y+32, z))
    if host_path:
        def send_server(line):
            command("execute as SextantGuest at @s run sextant " + line)

        check_eta(ctl, command, send_server, wait, (x+4, y+34, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantETA")
    print("Verified segment and goal travel times while paused and cleared estimates on arrival.")
