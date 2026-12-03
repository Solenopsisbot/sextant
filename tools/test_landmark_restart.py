"""Find a deeply buried landmark after restarting, then remove it and verify the deletion persists."""
import argparse
from pathlib import Path
import re
import tempfile
import time

from test_mining import control, game_session, wait_for


def check(client, resources):
    with tempfile.TemporaryDirectory(prefix="sextant-landmark-restart-") as scratch:
        instance = Path(scratch) / "game"
        observed = None
        for phase, world in enumerate(("Harbor", "Quarry", "Harbor", "Harbor")):
            args = ["--world", world, "--name", "SextantTest", "--seed", "87", "--creative", "--test-terrain"]
            with game_session(client, resources, args, instance=instance) as (game, path):
                def ctl(line):
                    return control(path, line)

                def command(line):
                    result = ctl("command " + line)
                    assert result.get("success"), (line, result)

                def wait(test, label, timeout=45):
                    wait_for(game, test, label, timeout)

                def move(pos):
                    x, y, z = pos
                    command(f"tp @s {x+.5} {y} {z+.5}")
                    wait(lambda: ctl("state")["player"]["block_pos"][::2] == [x,z]
                         and ctl(f"block {x} {y} {z}").get("loaded"), "teleport into loaded column")

                def find():
                    assert ctl("chat #find beacon").get("ok")

                def recent():
                    return ctl("messages 12")["chat"]

                wait(lambda: ctl("state").get("player"), "world loaded", 120)
                if phase == 0:
                    home = ctl("state")["player"]["block_pos"]
                    x, base, z = home
                    site = (x+480, base+24, z)
                    x, y, z = site
                    move(site)
                    command(f"setblock {x} {y-1} {z} stone")
                    move(site)
                    # The entire column is far below the near-player scan and find's immediate refresh.
                    command(f"fill {x} -62 {z} {x} -22 {z} beacon")
                    def deep_result():
                        find()
                        time.sleep(.25)
                        for line in recent():
                            match = re.search(rf"minecraft:beacon at {x} (-?\d+) {z}(?:$|\s)", line)
                            if match and -62 <= int(match[1]) <= -22:
                                return line
                    def remember():
                        nonlocal observed
                        observed = deep_result()
                        return observed
                    wait(remember, "passive survey below player", 100)
                    move(home)
                    wait(lambda: not ctl(f"block {x} -62 {z}")["loaded"], "surveyed region unloaded")
                else:
                    x, y, z = site
                    assert not ctl(f"block {x} -62 {z}")["loaded"]
                    find()
                    if phase == 2:
                        # The process can list a previously observed coordinate with its source chunk absent.
                        wait(lambda: observed in recent(), "restored observation in the original save")
                        command("execute in minecraft:the_nether run tp @s 1.5 140 1.5")
                        wait(lambda: ctl("state").get("dimension") == "minecraft:the_nether", "Nether entry")
                        find()
                        wait(lambda: "No matching landmarks observed here." in recent(), "dimension isolation")
                        hx, hy, hz = home
                        command(f"execute in minecraft:overworld run tp @s {hx+.5} {hy} {hz+.5}")
                        wait(lambda: ctl("state").get("dimension") == "minecraft:overworld", "Overworld return")
                        find()
                        wait(lambda: observed in recent() and any(line.startswith("minecraft:beacon at ")
                             for line in ctl("messages 1")["chat"]), "original dimension restored")
                        move(site)
                        command(f"fill {x} -62 {z} {x} -22 {z} stone")
                        wait(lambda: ctl(f"block {x} -62 {z}")["block"]=="minecraft:stone", "column replaced")
                        find()
                        wait(lambda: "No matching landmarks observed here." in recent(), "stale records removed")
                        move(home)
                    else:
                        wait(lambda: "No matching landmarks observed here." in recent(),
                             "separate world" if phase==1 else "deletion survived restart")
                ctl("quit")
                game.wait(timeout=30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", required=True, type=Path)
    parser.add_argument("--resources", required=True, type=Path)
    args = parser.parse_args()
    check(args.client.resolve(strict=True), args.resources.resolve(strict=True))
    print("Verified full-height discovery, restart lookup, world isolation and durable deletion.")
