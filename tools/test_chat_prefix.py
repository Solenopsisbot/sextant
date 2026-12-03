"""Exercise custom chat prefixes and distinguish commands from messages in a real world."""
from test_mining import control, run_world, wait_for


def check_prefix(ctl, command, wait, observer=None):
    x, y, z = ctl("state")["player"]["block_pos"]
    y += 32
    command(f"fill {x-1} {y-1} {z-1} {x+7} {y-1} {z+1} stone")
    command(f"tp @s {x+.5} {y} {z+.5}")

    def at(dx):
        return ctl("state")["player"]["block_pos"] == [x+dx, y, z]

    def chat(line):
        assert ctl("chat " + line)["ok"], line

    def ticks():
        t = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= t+5, "apply command")

    def seen(client, text):
        return any(text in line for line in client("messages 30")["chat"])

    def ordinary(line):
        chat(line)
        wait(lambda: seen(observer or ctl, line), "deliver ordinary chat " + line)

    def go(prefix, dx):
        line = f"{prefix}goto {x+dx} {y} {z}"
        chat(line)
        wait(lambda: at(dx), "reach destination using " + repr(prefix))
        if observer:
            assert not seen(observer, line), line

    wait(lambda: at(0), "reach chat fixture")
    chat('#set prefix "bot⇒ "')
    ticks()
    ordinary("#goto 10 64 -4")
    go("bot⇒ ", 3)
    chat("bot⇒ goto")
    wait(lambda: seen(ctl, "Invalid Sextant command."), "receive private command error")
    if observer:
        assert not seen(observer, "Invalid Sextant command.")
        assert not seen(observer, "bot⇒ goto")
    chat("bot⇒ set chatControl false")
    ticks()
    ordinary(f"goto {x+5} {y} {z}")
    assert at(3)
    chat("bot⇒ set chatControlAnyway true")
    ticks()
    go("", 6)
    chat("bot⇒ set prefixControl false")
    ticks()
    ordinary("bot⇒ stop")
    chat("set reset prefixControl")
    ticks()
    chat("bot⇒ set reset prefix")
    ticks()
    go("#", 0)
    ordinary("the walk is finished")
    print("Verified prefix changes, reset, bare commands, and ordinary chat delivery.", flush=True)


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        result = control(host_path or path, "command " + line.replace("@s", "SextantGuest" if host_path else "@s"))
        assert result["success"], (line, result)

    def wait(test, label):
        wait_for(game, test, label, 30)

    wait(lambda: ctl("state").get("player"), "load player")
    check_prefix(ctl, command, wait, (lambda line: control(host_path, line)) if host_path else None)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantChatPrefix")
