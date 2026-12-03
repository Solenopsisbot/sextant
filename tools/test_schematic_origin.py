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

    check_selected_build(ctl, command, dispatch, wait, folder, origin)

    check_map_art(command, dispatch, expect, folder, origin)


def check_map_art(command, dispatch, expect, folder, origin):
    x, y, z = origin
    # Negative local heights and an air-only column define the high-corner anchor.
    columns = [
        (-2, 0, ["birch_planks", "glass", "minecraft:cave_air"]),
        (-1, 0, ["white_wool", "air", "blue_concrete"]),
        (0, 0, ["air", "minecraft:void_air", "air", "air"]),
        (-2, 1, ["red_wool", "void_air"]),
    ]
    cells = [
        {"offset": {"x": dx, "y": layer-3, "z": dz}, "block": block}
        for dx, dz, column in columns for layer, block in enumerate(column)
    ]
    (folder / "art.json").write_text(json.dumps({"blocks": cells}))
    command(f"tp @s {x+.5} {y} {z+1.5}")
    command(f"fill {x+1} {y} {z-2} {x+3} {y+3} {z-2} dirt")
    command(f"fill {x+1} {y} {z-1} {x+1} {y+1} {z-1} dirt")
    for i, block in enumerate(("glass", "blue_concrete", "red_wool", "dirt", "white_wool", "birch_planks")):
        command(f"item replace entity @s hotbar.{i} with {block} 12")
    dispatch("set mapArtMode true")
    dispatch("set schematicOrientationY true")
    dispatch("set buildOnlySelection true")
    dispatch(f"sel pos1 {x+1} {y} {z-2}")
    dispatch(f"sel pos2 {x+3} {y+1} {z-1}")
    build = f"build art.json {x+3} {y+3} {z-2}"
    dispatch(build)
    expect([((1,0,-2), "dirt"), ((1,1,-2), "glass"), ((1,2,-2), "dirt"),
            ((2,0,-2), "dirt"), ((2,1,-2), "dirt"), ((2,2,-2), "dirt"),
            ((3,0,-2), "dirt"), ((1,0,-1), "red_wool"), ((1,1,-1), "air")],
           "selection clips the full schematic surface")
    dispatch("set buildOnlySelection false")
    dispatch(build)
    expect([((1,2,-2), "air"), ((1,3,-2), "dirt"), ((2,2,-2), "blue_concrete"),
            ((2,1,-2), "dirt"), ((3,3,-2), "dirt")], "map-art surface and overhead air")
    dispatch("set schematicOrientationY false")
    dispatch("sel clear")
    dispatch(f"sel pos1 {x+1} {y} {z-2}")
    dispatch(f"sel pos2 {x+1} {y+1} {z-2}")
    dispatch(f"sel copy {x+1} {y} {z-2}")
    dispatch(f"sel paste {x+5} {y} {z-2}")
    expect([((5,0,-2), "dirt"), ((5,1,-2), "glass")], "multi-layer clipboard in map-art mode")
    dispatch("sel clear")
    dispatch("set mapArtMode false")
    dispatch(f"build art.json {x+3} {y+3} {z-2}")
    expect([((1,0,-2), "birch_planks"), ((2,0,-2), "white_wool"), ((2,1,-2), "air"),
            ((3,0,-2), "air"), ((3,3,-2), "air")], "full schematic after map-art mode is disabled")


def check_selected_build(ctl, command, dispatch, wait, folder, origin):
    x, y, z = origin

    def write(name, cells):
        blueprint = {"blocks": [
            {"offset":{"x":dx, "y":dy, "z":dz}, "block":block}
            for dx,dy,dz,block in cells
        ]}
        (folder / name).write_text(json.dumps(blueprint))

    def at(dx, dy=0, dz=-1):
        return ctl(f"block {x+dx} {y+dy} {z+dz}")["block"].removeprefix("minecraft:")

    def ticks(n):
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick+n, "builder ticks")

    colors = ["yellow_concrete","air","cyan_terracotta","cyan_terracotta","pink_concrete","cyan_terracotta"]
    cells = [(i-7,-2,3,block) for i,block in enumerate(colors)]
    cells.extend([(-7,-1,3,"pink_concrete"), (-7,-2,2,"pink_concrete")])
    write("selected.json", cells)
    write("waiting.json", [(0,0,0,"lime_concrete")])
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x,y,z], "selection platform")
    command(f"setblock {x+2} {y} {z-1} dirt")
    command(f"setblock {x+3} {y} {z-1} dirt")
    if ctl("inventory")["counts"]:
        command("clear @s")
    command("item replace entity @s hotbar.7 with diamond_shovel")
    dispatch("sel clear")
    dispatch(f"build waiting.json {x} {y} {z-2}")
    ticks(5)
    dispatch("set buildOnlySelection true")
    dispatch("set schematicOrientationX true")
    dispatch(f"sel pos1 {x+2} {y} {z-1}")
    build = f"build selected.json {x+6} {y+2} {z-4}"
    dispatch(build)
    wait(lambda: any("both corners of a selection before building" in line
                     for line in ctl("messages 16")["chat"]), "incomplete selection diagnostic")
    command("item replace entity @s hotbar.8 with lime_concrete")
    ticks(8)
    assert at(0,0,-2) == "air" and at(1) == "air" and at(2) == "dirt"

    # Close the reversed first cuboid, then add a disjoint and an overlapping one.
    dispatch(f"sel pos2 {x+1} {y} {z-1}")
    for dx in (5,1):
        dispatch(f"sel pos1 {x+dx} {y} {z-1}")
        dispatch(f"sel pos2 {x+dx} {y} {z-1}")
    dispatch(build)
    dispatch("sel clear")
    command("item replace entity @s hotbar.2 with yellow_concrete 3")
    command("item replace entity @s hotbar.3 with pink_concrete 5")
    command("item replace entity @s hotbar.4 with cyan_terracotta 5")
    selected = ["yellow_concrete","air","dirt","air","pink_concrete","air"]
    wait(lambda: [at(i) for i in range(1,7)] == selected, "world-space selection snapshot")
    assert at(1,1) == "air" and at(1,0,-2) == "air"
    counts = ctl("inventory")["counts"]
    assert counts.get("minecraft:yellow_concrete") == 2 and counts.get("minecraft:cyan_terracotta") == 5, counts

    # Clipboard pastes keep their independent anchor, even after clearing the selection.
    dispatch(f"sel pos1 {x+1} {y} {z-1}")
    dispatch(f"sel pos2 {x+1} {y} {z-1}")
    dispatch(f"sel copy {x+1} {y} {z-1}")
    dispatch("sel clear")
    dispatch(f"sel paste {x+3} {y} {z+2}")
    wait(lambda: at(3,0,2) == "yellow_concrete", "unrestricted clipboard paste")

    # A region can span many chunks without sharing any world Y with this build.
    dispatch(f"sel pos1 {x+6000} {y+20} {z+6000}")
    dispatch(f"sel pos2 {x-6000} {y+9} {z-6000}")
    dispatch(f"build waiting.json {x} {y} {z-2}")
    ticks(15)
    assert at(0,0,-2) == "air" and ctl("inventory")["counts"].get("minecraft:lime_concrete") == 1

    # Disabling the mask restores the full, still high-anchored blueprint.
    dispatch("set buildOnlySelection false")
    dispatch(build)
    wait(lambda: [at(i) for i in range(1,7)] == colors and at(1,1) == at(1,0,-2) == "pink_concrete",
         "full build after disabling the selection mask")
    dispatch("set schematicOrientationX false")
    dispatch("sel clear")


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
    print("Verified classic blocks, fallback extensions, schematic origins, selection-limited builds and map-art columns.")
