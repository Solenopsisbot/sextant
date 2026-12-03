"""Verify ordered building materials in a disposable survival world."""

import json
from pathlib import Path

from test_mining import control, run_world, wait_for


def check_materials(ctl, command, dispatch, wait, instance, origin):
    x, y, z = origin
    folder = Path(instance) / "schematics"
    folder.mkdir(exist_ok=True)
    blocks = [
        (0, 0, "stone"), (1, 0, "stone"), (2, 0, "stone"),
        (0, 1, "oak_log[axis=x]"), (1, 1, "granite"),
    ]
    (folder / "materials.json").write_text(json.dumps({"blocks": [
        {"offset": {"x": dx, "y": 0, "z": dz}, "block": name} for dx, dz, name in blocks
    ]}))
    command("gamemode survival @s")
    command(f"setblock {x+6} {y+3} {z+3} barrier")
    command(f"fill {x-1} {y} {z-2} {x+6} {y+3} {z+3} air")
    command(f"fill {x-1} {y-1} {z-2} {x+6} {y-1} {z+3} stone")
    command(f"setblock {x+1} {y} {z+1} stone")
    command(f"setblock {x+4} {y} {z} oak_log[axis=z]")
    command(f"setblock {x+3} {y} {z+1} dirt")
    if ctl("inventory")["counts"]:
        command("clear @s")
    for slot, item in [(0, "andesite 3"), (1, "stone 3"), (2, "granite"),
                       (5, "birch_log"), (7, "bricks")]:
        command(f"item replace entity @s hotbar.{slot} with {item}")
    command(f"tp @s {x+.5} {y} {z+.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x, y, z], "platform arrival")

    def state(dx, dz):
        return ctl(f"block {x+2+dx} {y} {z+dz}")["state"].removeprefix("minecraft:")

    dispatch("set buildSubstitutes stone->bricks,andesite,oak_log->birch_log,granite->quartz_block")
    dispatch("set buildValidSubstitutes stone->oak_log")
    build = f"build materials.json {x+2} {y} {z}"
    dispatch(build)
    try:
        wait(lambda: state(0, 1) == "birch_log[axis=x]", "substitute log placement and orientation")
    except TimeoutError as error:
        positions = [state(dx, dz) for dx, dz, _ in blocks]
        raise AssertionError((positions, ctl("state")["player"], ctl("looking-at"), ctl("inventory"))) from error
    assert [state(i, 0) for i in range(3)] == ["bricks", "andesite", "oak_log[axis=z]"]
    # Leave the last cell occupied while no listed material is in the inventory.
    tick = ctl("state")["time"]["day_time"]
    wait(lambda: ctl("state")["time"]["day_time"] >= tick + 25, "waiting build ticks")
    assert state(1, 1) == "dirt"
    command("item replace entity @s hotbar.6 with quartz_block")
    wait(lambda: state(1, 1) == "quartz_block", "resume the build after restocking")
    counts = ctl("inventory")["counts"]
    assert counts.get("minecraft:stone") == 3 and counts.get("minecraft:granite") == 1, counts
    assert counts.get("minecraft:andesite") == 2, counts

    # Removing the placement map allows the original material to be used again.
    # The independent acceptance map continues to preserve the existing log.
    dispatch("set buildSubstitutes {}")
    command(f"setblock {x+2} {y} {z} air")
    dispatch(build)
    wait(lambda: state(0, 0) == state(1, 0) == "stone", "original block material after reset")
    assert state(2, 0) == "oak_log[axis=z]"
    dispatch("stop")
    dispatch("set buildValidSubstitutes {}")

    # A horizontal log has no supporting face in this isolated cell.
    # Place the next material using a stack from main inventory.
    unsupported = {"blocks": [{"offset": {"x": 0, "y": 0, "z": 0}, "block": "oak_log[axis=x]"}]}
    (folder / "unsupported.json").write_text(json.dumps(unsupported))
    command("item replace entity @s hotbar.5 with birch_log")
    command("item replace entity @s inventory.26 with sandstone 2")
    dispatch("set allowInventory true")
    dispatch("set buildSubstitutes oak_log->birch_log,sandstone")
    dispatch(f"build unsupported.json {x+4} {y} {z-1}")
    wait(lambda: state(2, -1) == "sandstone", "fallback from an unsupported log to available sandstone")
    counts = ctl("inventory")["counts"]
    assert counts.get("minecraft:birch_log") == 1 and counts.get("minecraft:sandstone") == 1, counts
    dispatch("set buildSubstitutes {}")
    dispatch("set allowInventory false")

    # At this diagonal the center ray grazes the gold block before it
    # reaches the dirt. Aim at the visible part of the dirt to replace it.
    edge = {"blocks": [{"offset": {"x": 0, "y": 0, "z": 0}, "block": "bricks"}]}
    (folder / "edge.json").write_text(json.dumps(edge))
    command(f"setblock {x+3} {y} {z} gold_block")
    command(f"setblock {x+3} {y} {z+1} dirt")
    command("item replace entity @s hotbar.5 with bricks")
    command(f"tp @s {x+5.5} {y} {z-.5}")
    wait(lambda: ctl("state")["player"]["block_pos"] == [x+5, y, z-1], "diagonal approach")
    dispatch("set blocksToDisallowBreaking gold_block")
    dispatch(f"build edge.json {x+3} {y} {z+1}")
    wait(lambda: state(1, 1) == "bricks", "replace partially visible dirt")
    assert state(1, 0) == "gold_block"
    dispatch("set blocksToDisallowBreaking []")

    check_properties(ctl, command, dispatch, wait, folder, origin)


def check_properties(ctl, command, dispatch, wait, folder, origin):
    x, y, z = origin
    z += 2
    def state(dx, dz=0):
        return ctl(f"block {x+dx} {y} {z+dz}")["state"].removeprefix("minecraft:")

    def schematic(name, cells, base_z=z):
        (folder / name).write_text(json.dumps({"blocks": [
            {"offset": {"x":dx, "y":0, "z":dz}, "block":block} for dx, dz, block in cells
        ]}))
        return f"build {name} {x} {y} {base_z}"

    # Missing materials make a misclassified cell hold the job before its next marker.
    desired = ["oak_trapdoor[facing=east,half=top,open=true]", "white_glazed_terracotta[facing=east]",
               "oak_log[axis=x]", "red_concrete", "dispenser[facing=up]", "lime_concrete",
               "stone_slab[type=top]", "yellow_concrete"]
    existing = ["oak_trapdoor[facing=north,half=bottom,open=false]", "white_glazed_terracotta[facing=north]",
                "birch_log[axis=z]", "air", "dispenser[facing=north]", "air", "stone_slab[type=bottom]"]
    command(f"setblock {x+8} {y+3} {z+5} barrier")
    command(f"fill {x-1} {y} {z} {x+8} {y+3} {z+5} air")
    command(f"fill {x-1} {y-1} {z} {x+8} {y-1} {z+5} stone")
    for dx, block in enumerate(existing):
        if block != "air":
            command(f"setblock {x+dx} {y} {z} {block}")
    wait(lambda: state(0).startswith("oak_trapdoor[") and state(6).startswith("stone_slab["),
         "fixture block states")
    before = [state(i) for i in (0,1,2,4,6)]
    command("clear @s")
    for i, block in enumerate(("red_concrete", "lime_concrete", "yellow_concrete", "birch_log")):
        command(f"item replace entity @s hotbar.{i} with {block} 4")
    dispatch("set buildSubstitutes oak_log->birch_log")
    dispatch("set buildIgnoreDirection true")
    build = schematic("properties.json", [(dx,0,block) for dx,block in enumerate(desired)])
    dispatch(build)
    wait(lambda: state(3) == "red_concrete", "accept horizontal facing, trapdoor properties and substitute axis")

    def still_waiting(dx):
        tick = ctl("state")["time"]["day_time"]
        wait(lambda: ctl("state")["time"]["day_time"] >= tick+12, "waiting for a mismatched property")
        assert state(dx) == "air", (dx, state(dx), ctl("messages 8")["chat"])

    still_waiting(5)
    dispatch("set buildIgnoreProperties facing")
    wait(lambda: state(5) == "lime_concrete", "explicitly ignore six-way facing on the running build")
    still_waiting(7)
    dispatch("set buildIgnoreProperties facing,type")
    wait(lambda: state(7) == "yellow_concrete", "explicitly ignore slab type as well")
    assert [state(i) for i in (0,1,2,4,6)] == before
    assert ctl("inventory")["counts"].get("minecraft:birch_log") == 4

    # With an ignored axis, the floor can support a log even without a horizontal face.
    dispatch("set buildIgnoreDirection false")
    dispatch("set buildIgnoreProperties axis")
    isolated = schematic("relaxed-axis.json", [(0,1,"oak_log[axis=x]"), (2,1,"red_concrete")], z+3)
    # Use a fresh part of the platform with air on all four sides of the first cell.
    command(f"tp @s {x+2.5} {y} {z+3.5}")
    dispatch(isolated)
    wait(lambda: state(2,4) == "red_concrete", "place a substitute log on the available floor face")
    assert state(0,4) in ("birch_log[axis=y]", "birch_log[axis=x]")
    dispatch("set buildIgnoreProperties []")
    strict = schematic("exact-axis.json", [(2,0,"oak_log[axis=y]")])
    dispatch(strict)
    wait(lambda: state(2) == "birch_log[axis=y]", "restore exact axis comparison")
    dispatch("set buildSubstitutes {}")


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
    check_materials(ctl, command, chat, wait, path.parent / "game", (x, y+30, z))
    if host_path:
        def server(line):
            command("execute as SextantGuest at @s run sextant " + line)
        check_materials(ctl, command, server, wait, host_path.parent / "game", (x, y+45, z))


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantBuildMaterials")
    print("Verified substitution order, accepted blocks, restocking, material consumption and builder property matching.")
