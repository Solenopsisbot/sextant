"""Save a waypoint in two disposable worlds and navigate to each after a full restart."""
import argparse
import json
from pathlib import Path
import tempfile

from test_mining import control, game_session, wait_for


def check(client, resources):
    with tempfile.TemporaryDirectory(prefix="sextant-waypoints-") as scratch:
        instance = Path(scratch) / "game"
        markers = {}
        for world in ("Harbor", "Quarry", "Harbor", "Quarry"):
            args = ["--world", world, "--seed", "87", "--name", "SextantTest", "--creative", "--test-terrain"]
            with game_session(client, resources, args, instance=instance) as (game, path):
                def ctl(line):
                    return control(path, line)

                def command(line):
                    result = ctl("command " + line)
                    assert result.get("success"), (line, result)

                def chat(line):
                    assert ctl("chat #" + line).get("ok"), line

                def at(pos):
                    return ctl("state")["player"]["block_pos"] == list(pos)

                def move(pos):
                    x, y, z = pos
                    command(f"tp @s {x + .5} {y} {z + .5}")
                    wait_for(game, lambda: at(pos), "teleport")

                wait_for(game, lambda: ctl("state").get("player"), "world loading", 120)
                if world not in markers:
                    x, y, z = ctl("state")["player"]["block_pos"]
                    pos = (x + 5 * len(markers), y + 12, z)
                    x, y, z = pos
                    command(f"fill {x-1} {y-1} {z-1} {x+6} {y-1} {z+1} stone")
                    move(pos)
                    chat("wp save user dock")

                    def saved():
                        for file in instance.rglob("client.json"):
                            data = json.loads(file.read_bytes())
                            if data.get("user/dock") == dict(zip("xyz", pos)) and file not in [e[1] for e in markers.values()]:
                                return file

                    wait_for(game, saved, "waypoint written for " + world)
                    markers[world] = pos, saved()
                    if world == "Harbor":
                        other = (3, 160, 6)
                        command("execute in minecraft:the_nether run tp @s 3.5 160 6.5")
                        wait_for(game, lambda: ctl("state")["player"]["block_pos"][::2] == [3, 6],
                                 "nether arrival")
                        command("fill 2 159 5 4 159 7 stone")
                        move(other)
                        chat("wp save user dock")
                        wait_for(game, lambda: any(json.loads(f.read_bytes()).get("user/dock") == dict(zip("xyz", other))
                                                  for f in instance.rglob("client.json")), "nether waypoint")
                        assert json.loads(markers[world][1].read_bytes())["user/dock"] == dict(zip("xyz", pos))
                        command(f"execute in minecraft:overworld run tp @s {x+.5} {y} {z+.5}")
                        wait_for(game, lambda: at(pos), "overworld arrival")
                else:
                    pos, file = markers[world]
                    move((pos[0]+4, pos[1], pos[2]))
                    chat("wp info user dock")
                    expected = f"Sextant waypoint user/dock is at {pos[0]} {pos[1]} {pos[2]}."
                    wait_for(game, lambda: expected in ctl("messages 10")["chat"], "formatted waypoint coordinates")
                    chat("goto user/dock")
                    wait_for(game, lambda: at(pos), "return to this world's saved dock")
                    chat("wp clear user")
                    wait_for(game, lambda: "user/dock" not in json.loads(file.read_bytes()), "durable clear")
                ctl("quit")
                game.wait(timeout=30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", required=True, type=Path)
    parser.add_argument("--resources", required=True, type=Path)
    args = parser.parse_args()
    check(args.client.resolve(strict=True), args.resources.resolve(strict=True))
    print("Verified waypoint saves, restarts, world isolation, navigation, and deletion.")
