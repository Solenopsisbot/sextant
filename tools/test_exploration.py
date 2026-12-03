"""Explore a filtered frontier, including a previously seen column that has since unloaded."""
import json

from test_mining import control, run_world, wait_for


def check_exploration(ctl, command, send, wait, root, origin, owner):
    x, y, z = origin
    y = max(y, 270)  # Keep the fixture above terrain on randomly seeded dedicated servers.
    x, z = x // 16 * 16 + 8, z // 16 * 16 + 8
    old, start, target = x + 32, x + 512, x + 1024

    def move(tx):
        command(f"tp @s {tx+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"][::2] == [tx, z] and
             ctl(f"block {tx} {y} {z}")["loaded"], "teleport and load terrain")

    def seen(tx):
        for path in root.rglob(f"r.{tx//512}.{z//512}.json"):
            if owner == "client" and path.parent.name != "client":
                continue
            if owner == "server" and not path.parent.name.startswith("player-"):
                continue
            rows = json.loads(path.read_bytes()).get("seen_rows", [])
            if rows and rows[(z//16) % 32] & (1 << ((tx//16) % 32)):
                return True
        return False

    command("gamemode creative @s")
    move(x)
    command(f"setblock {x} {y-1} {z} stone")
    move(x)
    # Discover a column the player never stood in.
    wait(lambda: seen(old), "passive observation of a neighboring column")
    move(start)
    def platform_ready():
        if all(ctl(f"block {tx} {y-1} {z}").get("block") == "minecraft:stone"
               for tx in (start, start+22)):
            return True
        # A dedicated server can still be streaming the far end after teleport.
        if ctl(f"block {start+22} {y} {z}")["loaded"]:
            command(f"fill {start-7} {y-1} {z-1} {start+22} {y-1} {z+1} stone")
        return False

    wait(platform_ready, "build the approach platform")
    move(start)
    wait(lambda: not ctl(f"block {old} {y} {z}")["loaded"], "old column unload")
    send("reloadall")
    assert not seen(target)
    points = root / "frontier.json"
    points.write_text(json.dumps([{"x": tx//16, "z": z//16} for tx in (old, target)]))
    send("set exploreChunkSetMinimumSize 1")
    send(f"explorefilter {points} invert")
    send(f"explore {old} {z}")
    wait(lambda: ctl("state")["player"]["block_pos"][0] >= start + 3,
         "walk east toward the unseen column")
    # Bring the remaining target into view without crossing the whole map.
    move(target)
    wait(lambda: any("Exploration finished" in m for m in ctl("messages 12")["chat"]),
         "exhaust the filtered frontier")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command " + line)
        assert result.get("success"), (line, result)

    def send(line):
        if host_path:
            command("execute as SextantGuest at @s run sextant " + line)
        else:
            assert ctl("chat #" + line).get("ok"), line

    def wait(condition, description):
        wait_for(game, condition, description, 60)

    wait_for(game, lambda: ctl("state").get("player"), "load world", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_exploration(ctl, command, send, wait, (host_path or path).parent / "game",
                      (x + 480, y + 24, z), "server" if host_path else "client")


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantExplore")
    print("Verified passive coverage, reload, frontier choice and filtered completion.")
