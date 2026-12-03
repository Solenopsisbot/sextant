"""Refresh loaded chunks beyond the passive survey and reload saved regions without restarting."""
import json
import time

from test_mining import control, run_world, wait_for


def check_cache(ctl, command, send, wait, root, origin, owner):
    x, y, z = origin
    x = x // 16 * 16 + 8
    z = z // 16 * 16 + 8
    px, pz = x+32, z
    pos = dict(x=px, y=y, z=pz)

    def move(tx):
        command(f"tp @s {tx+.5} {y} {z+.5}")
        wait(lambda: ctl("state")["player"]["block_pos"][0] == tx and
             ctl(f"block {tx} {y} {z}")["loaded"], "load fixture")

    def messages():
        return ctl("messages 1")["chat"]

    def query_until(text):
        def shown():
            send("find beacon")
            time.sleep(.2)
            return text in messages()
        wait(shown, text)

    def file_containing_position():
        for path in root.rglob(f"r.{px//512}.{pz//512}.json"):
            if (owner == "client" and path.parent.name != "client") or (owner == "server" and not path.parent.name.startswith("player-")):
                continue
            data = json.loads(path.read_bytes())
            if pos in data.get("minecraft:beacon",[]):
                return path

    command("gamemode creative @s")
    move(x)
    command(f"fill {x-1} {y-1} {z-1} {x+1} {y-1} {z+1} stone")
    move(x)
    wait(lambda: ctl(f"block {px} {y} {pz}")["loaded"], "distant but loaded column")
    command(f"setblock {px} {y} {pz} beacon")
    wait(lambda: ctl(f"block {px} {y} {pz}")["block"] == "minecraft:beacon", "outside passive survey")
    query_until("No matching landmarks observed here.")
    send("repack")
    reply = f"minecraft:beacon at {px} {y} {pz}"
    query_until(reply)
    send("saveall")
    wait(lambda: "Saved landmark regions." in messages(), "explicit flush")
    file = file_containing_position()
    assert file, (owner, pos)
    move(x+400)
    wait(lambda: not ctl(f"block {px} {y} {pz}")["loaded"], "unload recorded coordinate")
    saved = file.read_bytes()
    data = json.loads(saved)
    data["minecraft:beacon"].remove(pos)
    file.write_text(json.dumps(data))
    # A disk edit only takes effect once this scope reloads its regions.
    query_until(reply)
    send("reloadall")
    wait(lambda: "Reloaded landmark regions." in messages(), "explicit reload")
    query_until("No matching landmarks observed here.")
    file.write_bytes(saved)
    send("reloadall")
    wait(lambda: "Reloaded landmark regions." in messages(), "reload restored record")
    query_until(reply)


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        result = control(host_path or path, "command "+line)
        assert result.get("success"), (line,result)

    def send(line):
        assert ctl("chat #"+line).get("ok"), line

    def wait(test, label):
        wait_for(game, test, label,45)

    wait_for(game, lambda: ctl("state").get("player"), "world loading",120)
    x,y,z = ctl("state")["player"]["block_pos"]
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant "+line)
        check_cache(ctl,command,server,wait,host_path.parent/"game",(x+480,y+24,z),"server")
    else:
        check_cache(ctl,command,send,wait,path.parent/"game",(x+480,y+24,z),"client")


if __name__=="__main__":
    run_world(verify,__doc__,"SextantRepack")
    print("Verified repack, explicit save, and live region reload.")
