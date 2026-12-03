"""Exercise rectangular schematic and clipboard transforms through Sunrise in survival."""

import json
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_transforms(ctl, command, dispatch, wait, instance, origin):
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
    for slot, item in enumerate(("oak_log 6","red_concrete 3","blue_concrete 6","diamond_shovel")):
        command(f"item replace entity @s hotbar.{slot} with {item}")
    command(f"setblock {x} {y} {z} dirt")
    command(f"setblock {x+1} {y} {z+3} stone")
    command(f"setblock {x+1} {y} {z} white_glazed_terracotta[facing=east]")
    wait(lambda: state(1,0) == "white_glazed_terracotta[facing=east]", "asymmetric fixture")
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
        check_transforms(ctl, command, server, wait, host_path.parent/"game", (x,y+45,z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantSchematicTransforms")
    print("Verified transformed schematic cells, states, selection and clipboard pastes.")
