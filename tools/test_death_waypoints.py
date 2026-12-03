"""Exercise death recording, immediate respawn, and waypoint selection in a disposable world."""
import json
import time

from test_mining import control, run_world, wait_for


def death_entries(files):
    result = {}
    for file in files:
        for key, pos in json.loads(file.read_bytes()).items():
            if key.startswith("death/"):
                result[key] = [pos[axis] for axis in "xyz"]
    return result


def check_deaths(ctl, command, send, wait, files, origin, *, messages=True):
    x, ground, z = origin
    y = ground + 16

    def entries():
        return death_entries(files())

    def at(dx):
        return (ctl("state").get("player") or {}).get("block_pos") == [x+dx, y, z]

    def move(dx):
        command(f"tp @s {x+dx+.5} {y} {z+.5}")
        wait(lambda: at(dx), "teleport")

    command(f"fill {x-2} {y-1} {z-2} {x+9} {y-1} {z+2} stone")
    command(f"fill {x-2} {y} {z-2} {x+9} {y+2} {z+2} air")
    command("gamemode survival @s")
    move(0)
    command("kill @s")
    wait(lambda: ctl("state").get("screen") == "dead", "death screen")
    wait(lambda: list(entries().values()) == [[x, y, z]], "first death before respawn")
    ctl("respawn")
    wait(lambda: ctl("state").get("screen") == "playing", "respawn")
    move(5)
    send("wp goal death")
    time.sleep(.65)
    assert at(5), "waypoint goal moved the player before path"
    send("path")
    wait(lambda: at(0), "path back to the first death")

    send("stop")
    time.sleep(.2)
    command("gamerule immediate_respawn true")
    move(5)
    command("kill @s")
    wait(lambda: [x+5, y, z] in entries().values(), "immediate respawn waypoint")
    recorded = entries()
    assert len(recorded) == 2, recorded
    move(3)
    send("wp goal death")
    if messages:
        def choices_visible():
            recent = ctl("messages 10")
            rendered = str(recent["chat"])
            styled = json.dumps(recent["styled"])
            return all(key in rendered and (" goal " + key.replace("/", " ", 1)) in styled
                       for key in recorded)
        wait(choices_visible, "death choices with selectable commands")
    assert at(3)
    key = next(key for key, pos in recorded.items() if pos == [x+5, y, z])
    send("wp go " + key.replace("/", " ", 1))
    wait(lambda: at(5), "go to selected death")

    send("stop")
    send("set doDeathWaypoints false")
    time.sleep(.3)
    move(7)
    command("kill @s")
    wait(lambda: not at(7) and ctl("state").get("screen") == "playing", "disabled immediate respawn")
    assert entries() == recorded, entries()

    overworld = list(files())
    send("set doDeathWaypoints true")
    command("execute in minecraft:the_nether run tp @s 3.5 165 6.5")
    def in_nether(pos=None):
        state = ctl("state")
        player = state.get("player")
        return state.get("dimension") == "minecraft:the_nether" and player and (
            pos is None or player["block_pos"] == pos)

    wait(lambda: in_nether() and ctl("block 3 159 6").get("loaded"), "arrived in the Nether")
    command("execute in minecraft:the_nether run fill 2 159 5 4 159 7 stone")
    command("execute in minecraft:the_nether run tp @s 3.5 160 6.5")
    wait(lambda: in_nether([3, 160, 6]), "nether death position")
    command("kill @s")
    wait(lambda: ctl("state").get("dimension") == "minecraft:overworld", "respawned in the Overworld")
    wait(lambda: [3, 160, 6] in entries().values(), "Nether death recorded")
    assert death_entries(overworld) == recorded, "Nether death was filed in the Overworld"
    new = set(entries()) - set(recorded)
    assert len(new) == 1
    if messages:
        send("wp info " + new.pop())
        wait(lambda: "Sextant has no matching waypoints." in ctl("messages 5")["chat"],
             "Nether death is outside Overworld waypoints")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        if line.startswith("fill ") and line.endswith(" air") and result.get("chat") == ["No blocks were filled"]:
            return
        assert result.get("success"), (line, result)

    def chat(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(condition, label):
        wait_for(game, condition, label, 25)

    wait_for(game, lambda: ctl("state").get("player"), "world loading", 120)
    check_deaths(ctl, command, chat, wait, lambda: (path.parent/"game").rglob("client.json"),
                 ctl("state")["player"]["block_pos"])


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantDeaths")
    print("Verified normal and immediate deaths, setting control, selection, and return navigation.")
