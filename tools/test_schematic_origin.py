"""Build classic numeric and sparse schematics with configurable filenames and origins."""

import gzip
import json
from pathlib import Path
import struct

from test_mining import control, run_world, wait_for


def classic(high_id=False):
    def tag(kind, key, payload):
        key = key.encode()
        return bytes([kind]) + struct.pack(">H", len(key)) + key + payload

    def string(text):
        return struct.pack(">H", len(text)) + text.encode()

    def array(key, data):
        return tag(7, key, struct.pack(">i", len(data)) + bytes(data))

    body = tag(8, "Materials", string("Alpha"))
    for key in ("Width", "Height", "Length"):
        body += tag(2, key, struct.pack(">h", 2))
    for key, val in (("WEOffsetX", 1), ("WEOffsetY", 0), ("WEOffsetZ", -2)):
        body += tag(3, key, struct.pack(">i", val))
    # The legacy registry stores plank species, wool color and concrete color as metadata.
    body += array("Blocks", [5, 35, 45, 44, 0, 0, 35, 17])
    body += array("Data", [2, 14, 0, 11, 0, 0, 14, 4])
    body += array("AddBlocks", [0x11 if high_id else 0x10, 0x01, 0, 0])
    body += tag(10, "SchematicaMapping", tag(2, "minecraft:planks", struct.pack(">h", 261))
                + tag(2, "minecraft:concrete", struct.pack(">h", 300)) + b"\0")
    return gzip.compress(tag(10, "Schematic", body + b"\0"), mtime=0)


def check_origin(ctl, command, dispatch, wait, instance, origin):
    x, y, z = origin
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    (folder / "marker.schematic").write_bytes(classic())
    (folder / "broken.schematic").write_bytes(classic(high_id=True))
    sparse = {"blocks": [
        {"offset": {"x": -2, "y": 2, "z": 5}, "block": "birch_planks"},
        {"offset": {"x": -1, "y": 2, "z": 5}, "block": "blue_concrete"},
        {"offset": {"x": -2, "y": 2, "z": 6}, "block": "bricks"},
        {"offset": {"x": -2, "y": 3, "z": 6}, "block": "red_wool"},
    ]}
    (folder / "marker.json").write_text(json.dumps(sparse))

    def at(dx, dy, dz):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def expect(cells, label):
        try:
            wait(lambda: all(at(*coord) == block for coord, block in cells), label)
        except (AssertionError, TimeoutError):
            print(label, [(coord, at(*coord)) for coord, _ in cells],
                  ctl("messages 8")["chat"], ctl("inventory")["counts"], flush=True)
            raise

    command("gamemode survival @s")
    command(f"fill {x-2} {y-1} {z-2} {x+12} {y-1} {z+3} stone")
    command(f"setblock {x} {y+3} {z} barrier")
    command(f"fill {x-2} {y} {z-2} {x+12} {y+3} {z+3} air")
    command(f"tp @s {x+.5} {y} {z+.5}")
    for index, item in enumerate(("birch_planks", "red_wool", "bricks", "blue_concrete", "oak_log")):
        command(f"item replace entity @s hotbar.{index+2} with {item} 10")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z], "builder arrival")
    dispatch(f"build marker {x+2} {y} {z+2}")
    expect([((3,0,0),"birch_planks"), ((4,0,0),"red_wool"), ((3,0,1),"bricks"),
            ((4,0,1),"blue_concrete"), ((3,1,1),"red_wool"), ((4,1,1),"oak_log")],
           "numeric palette, metadata and classic offset")
    assert ctl(f"block {x+4} {y+1} {z+1}")["state"] == "minecraft:oak_log[axis=x]"
    dispatch("set schematicFallbackExtension json")
    for axis in "XYZ":
        dispatch("set schematicOrientation" + axis + " true")
    dispatch(f"build marker {x+7} {y+1} {z+1}")
    expect([((6,0,0),"birch_planks"), ((7,0,0),"blue_concrete"),
            ((6,0,1),"bricks"), ((6,1,1),"red_wool")], "high-corner origin on all axes")
    assert at(7,1,1) == "air"
    for axis in "XYZ":
        dispatch("set schematicOrientation" + axis + " false")
    # An explicitly named classic file still loads while .json is the fallback.
    dispatch(f"build broken.schematic {x+8} {y} {z+2}")
    wait(lambda: any("unsupported classic block 291:14" in line
                     for line in ctl("messages 12")["chat"]), "classic decoding error")
    assert at(9,0,0) == "air", "a malformed file partially edited the world"
    dispatch(f"build marker.schematic {x+9} {y} {z+2}")
    expect([((10,0,0),"birch_planks"), ((11,0,0),"red_wool"),
            ((10,0,1),"bricks"), ((11,0,1),"blue_concrete"), ((10,1,1),"red_wool"), ((11,1,1),"oak_log")],
           "explicit classic filename")
    dispatch("set schematicFallbackExtension schematic")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = line.replace("@s", "SextantGuest")
        response = control(host_path or path, "command " + line)
        assert response.get("success"), (line, response)

    def chat(line):
        assert ctl("chat #" + line).get("ok")

    def wait(condition, label):
        wait_for(game, condition, label)

    wait_for(game, lambda: ctl("state").get("player"), "world load", 120)
    x, y, z = ctl("state")["player"]["block_pos"]
    check_origin(ctl, command, chat, wait, path.parent/"game", (x,y+30,z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_origin(ctl, command, server, wait, host_path.parent/"game", (x,y+45,z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSchematicOrigins")
    print("Verified classic blocks, fallback extensions and schematic origins.")
