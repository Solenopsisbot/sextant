"""Exercise rectangular schematic and clipboard transforms through Sunrise in survival."""

import json
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_transforms(ctl, command, dispatch, wait, instance, origin, client_input=True):
    x, y, z = origin
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    cells = [(-2,3,"oak_log[axis=x]"), (0,3,"white_glazed_terracotta"),
             (-1,4,"red_concrete"), (0,4,"air"), (-2,4,"blue_concrete")]
    (folder / "turn.json").write_text(json.dumps({"blocks": [
        {"offset":{"x":dx,"y":0,"z":dz}, "block":name} for dx,dz,name in cells]}))

    def state(dx, dz):
        return ctl(f"block {x+dx} {y} {z+dz}")["state"].removeprefix("minecraft:")

    command("gamemode survival @s")
    command(f"fill {x-2} {y-1} {z-2} {x+10} {y-1} {z+5} stone")
    command(f"setblock {x+10} {y+3} {z+5} barrier")
    command(f"fill {x-2} {y} {z-2} {x+10} {y+3} {z+5} air")
    command(f"tp @s {x+.5} {y} {z-.5}")
    if ctl("inventory")["counts"]:
        command("clear @s")
    for slot, item in enumerate(("oak_log 6","red_concrete 3","blue_concrete 6","diamond_shovel","white_glazed_terracotta")):
        command(f"item replace entity @s hotbar.{slot} with {item}")
    command(f"setblock {x} {y} {z} dirt")
    command(f"setblock {x+1} {y} {z+3} stone")
    dispatch("set buildSchematicMirror FRONT_BACK")
    dispatch("set buildSchematicRotation CLOCKWISE_90")
    build = f"build turn.json {x+2} {y} {z-3}"
    dispatch("set buildOnlySelection true")
    dispatch(f"sel pos1 {x} {y} {z}")
    dispatch(f"sel pos2 {x} {y} {z}")
    dispatch(build)
    wait(lambda: state(1,2) == "oak_log[axis=z]", "rotated source selection and horizontal log")
    assert (state(0,0), state(0,1), state(0,2)) == ("dirt", "air", "air")
    dispatch("set buildOnlySelection false")
    dispatch("sel clear")
    dispatch(build)
    wait(lambda: (state(0,0),state(0,1),state(0,2)) == ("air","red_concrete","blue_concrete"),
         "mirror before clockwise rotation including schematic air")
    assert state(1,0) == "white_glazed_terracotta[facing=east]"
    assert ctl("inventory")["counts"].get("minecraft:oak_log") == 5

    # The source selection uses the high corner of the original 3x2 footprint.
    # The output high corner stays fixed when rotation changes the footprint to 2x3.
    command(f"setblock {x+3} {y} {z+5} stone")
    dispatch("set schematicOrientationX true")
    dispatch("set schematicOrientationZ true")
    dispatch("set buildOnlySelection true")
    dispatch(f"sel pos1 {x+1} {y} {z+3}")
    dispatch(f"sel pos2 {x+1} {y} {z+3}")
    dispatch(f"build turn.json {x+3} {y} {z+4}")
    wait(lambda: state(3,4) == "oak_log[axis=z]", "high corner of the rotated footprint")
    dispatch("set schematicOrientationX false")
    dispatch("set schematicOrientationZ false")
    dispatch("set buildOnlySelection false")
    dispatch("sel clear")

    dispatch(f"sel pos1 {x} {y} {z+2}")
    dispatch(f"sel pos2 {x+1} {y} {z+2}")
    dispatch(f"sel copy {x} {y} {z+2}")
    dispatch("set buildSchematicRotation COUNTERCLOCKWISE_90")
    dispatch("set buildSchematicMirror LEFT_RIGHT")
    command(f"setblock {x+4} {y} {z} stone")
    dispatch(f"sel paste {x+5} {y} {z}")
    wait(lambda: state(5,0) == "oak_log[axis=x]" and state(5,1) == "blue_concrete",
         "rectangular clipboard quarter turn")
    dispatch("set buildSchematicRotation CLOCKWISE_180")
    command(f"setblock {x+7} {y} {z+5} stone")
    dispatch(f"sel paste {x+7} {y} {z+4}")
    wait(lambda: state(7,4) == "oak_log[axis=z]" and state(8,4) == "blue_concrete",
         "half turn about clipboard bounds")
    dispatch("set buildSchematicRotation NONE")
    dispatch("set buildSchematicMirror NONE")
    command(f"setblock {x+8} {y} {z+1} stone")
    dispatch(f"sel paste {x+7} {y} {z}")
    wait(lambda: state(7,0) == "blue_concrete" and state(8,0) == "oak_log[axis=z]",
         "original clipboard after resetting transforms")
    dispatch("sel clear")

    check_placement_inputs(ctl, command, dispatch, wait, folder, (x,y,z+10), client_input)


def check_placement_inputs(ctl, command, dispatch, wait, folder, origin, client_input):
    x, y, z = origin
    # Each cell has a single item. A wrong placement cannot be repaired from another stack.
    command(f"fill {x-3} {y-1} {z-3} {x+9} {y-1} {z+4} stone")
    command(f"setblock {x+9} {y+4} {z+4} barrier")
    command(f"fill {x-3} {y} {z-3} {x+9} {y+4} {z+4} air")
    command(f"tp @s {x-1.5} {y} {z+.5}")
    command("clear @s")
    cells = [(0,0,"barrel[facing=up]"), (2,0,"oak_stairs[facing=west,half=top]"),
             (4,0,"stone_slab[type=top]"), (6,0,"oak_trapdoor[facing=north,half=top]"),
             (0,2,"observer[facing=east]"), (3,2,"anvil[facing=north]")]
    for i,(dx,dz,block) in enumerate(cells):
        command(f"item replace entity @s hotbar.{i} with {block.split('[')[0]}")
    for dx in (2,4,6):
        command(f"setblock {x+dx} {y} {z+1} stone")
    (folder / "inputs.json").write_text(json.dumps({"blocks": [
        {"offset":{"x":dx,"y":0,"z":dz},"block":block} for dx,dz,block in cells]}))
    dispatch(f"build inputs.json {x} {y} {z}")
    def states():
        return [ctl(f"block {x+dx} {y} {z+dz}")["state"].removeprefix("minecraft:") for dx,dz,_ in cells]
    expected = ["barrel[facing=up,open=false]",
                "oak_stairs[facing=west,half=top,shape=straight,waterlogged=false]",
                "stone_slab[type=top,waterlogged=false]",
                "oak_trapdoor[facing=north,half=top,open=false,powered=false,waterlogged=false]",
                "observer[facing=east,powered=false]", "anvil[facing=north]"]
    try:
        wait(lambda: states() == expected, "directional and upper-half survival placements")
    except (TimeoutError, AssertionError):
        print(states(), ctl("inventory")["counts"], ctl("state")["player"], ctl("looking-at"), flush=True)
        raise

    if client_input:
        # Only a floor face is available, so the client must wait until a top slab
        # becomes possible or the player relaxes the requested slab type.
        command("item replace entity @s hotbar.2 with stone_slab")
        command(f"tp @s {x+7.5} {y} {z+2.5}")
        slab = {"blocks":[{"offset":{"x":0,"y":0,"z":0},"block":"stone_slab[type=top]"}]}
        (folder / "single-slab.json").write_text(json.dumps(slab))
        dispatch(f"build single-slab.json {x+8} {y} {z+3}")
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick+15, "waiting for a top-slab face")
        assert ctl(f"block {x+8} {y} {z+3}")["block"] == "minecraft:air"
        assert ctl("inventory")["counts"].get("minecraft:stone_slab") == 1
        dispatch("set buildIgnoreProperties type")
        wait(lambda: ctl(f"block {x+8} {y} {z+3}")["state"] == "minecraft:stone_slab[type=bottom,waterlogged=false]",
             "ignored slab type permits placement on the floor")
        dispatch("set buildIgnoreProperties []")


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
    check_transforms(ctl, command, chat, wait, path.parent/"game", (x,y+30,z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_transforms(ctl, command, server, wait, host_path.parent/"game", (x,y+45,z), client_input=False)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSchematicTransforms")
    print("Verified transformed schematics, clipboard pastes, facing and upper-half placement.")
