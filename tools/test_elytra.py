"""Fly to a Nether goal, exchange worn wings and land early when no spare is usable."""
from test_mining import control, run_world, wait_for


def check_flight(ctl, command, send, wait):
    def player():
        return ctl("state")["player"]

    def rockets():
        return ctl("inventory")["counts"].get("minecraft:firework_rocket", 0)

    # Keep Nether mobs out of the runway during setup and flight.
    command("difficulty peaceful")
    command("execute in minecraft:the_nether run tp @s 0.5 91 0.5")
    wait(lambda: ctl("state").get("dimension") == "minecraft:the_nether", "reach the Nether")
    command("forceload add -16 -16 95 15")
    for x in range(-12, 93, 12):
        command(f"fill {x} 69 -15 {x + 11} 98 15 air")
        command(f"fill {x} 68 -15 {x + 11} 68 15 stone")
    command("fill -2 82 -2 2 82 2 stone")
    command("fill 29 69 -2 32 98 2 stone")
    command("tp @s 0.5 83 0.5 180 0")
    command("gamemode survival @s")
    command("item replace entity @s armor.chest with elytra")
    command("item replace entity @s hotbar.2 with firework_rocket 24")
    wait(lambda: player()["on_ground"] and player()["block_pos"] == [0, 83, 0], "stand on the platform")
    wait(lambda: rockets() == 24, "receive the rockets")

    # A dedicated server can acknowledge fill before the client has received
    # all of the changed chunks. Check the runway from the flying player's view.
    def runway_ready():
        wall = ctl("block 29 79 0")
        return wall["loaded"] and wall["block"] == "minecraft:stone" and not ctl("blocks 4 72 -6 28 83 6")["blocks"]

    wait(runway_ready, "receive the cleared runway and obstacle")
    send("goal 70 69 0")
    send("elytra")
    send("elytra reset")
    # A full hotbar forces a backpack replacement to restore the temporary slot.
    for slot in range(9):
        if slot != 2:
            command(f"item replace entity @s hotbar.{slot} with cobblestone {slot + 1}")
    command("item replace entity @s inventory.0 with elytra[damage=17]")
    command("item replace entity @s armor.chest with elytra[damage=427]")

    def equipment():
        inv = ctl("inventory")
        chest = next(piece for piece in inv["armor"] if piece["part"] == "chest")
        return chest, inv["main"][0], inv["hotbar"]

    def wait_ticks(n):
        now = ctl("simulation")["game_time"]
        wait(lambda: ctl("simulation")["game_time"] >= now + n, "advance the equipment check")

    wait(lambda: equipment()[0].get("damage") == 427 and equipment()[1].get("damage") == 17,
         "receive both pairs of wings")
    wait_ticks(10)
    chest, spare, hotbar = equipment()
    assert (chest["damage"], spare["damage"]) == (427, 17)
    send("set elytraAutoSwap false")
    command("item replace entity @s armor.chest with elytra[damage=428]")
    wait(lambda: equipment()[0].get("damage") == 428, "wear wings below the reserve")
    wait_ticks(10)
    assert equipment()[0]["damage"] == 428
    send("set elytraAutoSwap true")
    wait(lambda: equipment()[0].get("damage") == 17 and equipment()[1].get("damage") == 428,
         "equip the spare and return the worn wings to the backpack")
    assert equipment()[2] == hotbar
    command("execute if items entity @s armor.chest elytra[damage=17] if items entity @s inventory.0 elytra[damage=428] run setblock 0 81 0 gold_block")
    wait(lambda: ctl("block 0 81 0")["block"] == "minecraft:gold_block", "confirm the server accepted the swap")
    # Raise the reserve only after deploying, to exchange a second pair mid-flight.
    command("item replace entity @s hotbar.7 with elytra")
    wait(lambda: equipment()[2][7]["item"] == "minecraft:elytra", "receive the hotbar spare")
    send("pause")
    send("resume")
    command("tp @s 4.5 83 0.5 180 0")
    wait(lambda: player()["block_pos"][0] == 4 and not player()["on_ground"], "leave the platform")
    send("elytra launch")
    wait(lambda: player()["fall_flying"], "begin gliding")
    send("set elytraMinimumDurability 420")
    wait(lambda: equipment()[2][7].get("damage", 0) >= 17 and player()["fall_flying"],
         "replace the worn pair during flight")
    send("set elytraMinimumDurability 5")
    wait(lambda: player()["position"][0] > 24 and rockets() < 24, "turn east and use a rocket")
    wait(lambda: player()["position"][0] > 34 and player()["fall_flying"], "fly past the wall")

    def arrived():
        state = player()
        return state["block_pos"] == [70, 69, 0] and state["on_ground"] and not state["fall_flying"]

    wait(arrived, "land and reach the original goal on foot")
    send("stop")

    # Start a second flight on an enclosed platform. Opening the east wall
    # creates the only launch lip; the player must walk to it unaided.
    command("fill -6 82 -3 5 82 3 stone")
    command("fill -6 83 -3 -6 87 3 stone")
    command("fill -6 83 -3 5 87 -3 stone")
    command("fill -6 83 3 5 87 3 stone")
    command("fill 5 83 -3 5 87 3 stone")
    command("tp @s -3.5 83 0.5 180 0")
    wait(lambda: player()["on_ground"] and player()["block_pos"] == [-4, 83, 0], "stand inside the launch platform")
    send("set allowBreak false")
    send("set allowPlace false")
    send("goal 70 69 0")
    send("elytra")
    before = rockets()

    def stay_on_platform():
        tick = ctl("simulation")["game_time"]
        wait(lambda: ctl("simulation")["game_time"] >= tick + 35, "wait on the launch platform")
        assert player()["block_pos"] == [-4, 83, 0] and rockets() == before

    send("set elytraAutoJump true")
    stay_on_platform()
    send("set elytraAutoJump false")
    command("fill 5 83 -1 5 87 1 air")
    stay_on_platform()
    send("set allowJump false")
    send("set elytraAutoJump true")
    stay_on_platform()
    send("pause")
    send("set allowJump true")
    stay_on_platform()
    send("resume")
    wait(lambda: player()["fall_flying"] and player()["position"][0] > 5, "walk to the opening and automatically deploy")
    wait(lambda: rockets() < before, "boost after automatic takeoff")
    wait(arrived, "land after automatic launch and finish the stored goal")
    send("stop")

    # With no serviceable spare, manual flight seeks nearby ground immediately.
    send("set elytraAutoJump false")
    command("item replace entity @s armor.chest with elytra[damage=428]")
    command("item replace entity @s hotbar.7 with stone")
    command("tp @s 0.5 83 0.5 0 0")
    wait(lambda: player()["on_ground"] and player()["block_pos"] == [0, 83, 0], "return to platform")
    before = rockets()
    send("goal 70 69 0")
    send("elytra")
    command("tp @s 9.5 80 0.5 0 0")
    wait(lambda: player()["block_pos"][0] == 9 and not player()["on_ground"], "leave the ledge")
    send("elytra launch")
    wait(lambda: player()["fall_flying"], "launch on worn wings")
    wait(lambda: player()["on_ground"], "land with worn wings")
    assert player()["position"][0] < 30 and rockets() == before
    wait(arrived, "finish the original goal on foot after an early landing")
    send("stop")


def verify(game, path, host_path=None):
    def ctl(line):
        return control(path, line)

    def command(line):
        if host_path:
            line = "execute as SextantGuest at @s run " + line
        result = control(host_path or path, "command " + line)
        if not result.get("success"):
            assert line.endswith(" air") and "No blocks were filled" in str(result["chat"]), (line, result)

    def send(line):
        assert ctl("chat #" + line).get("ok"), line

    def wait(check, label):
        try:
            wait_for(game, check, label, 45)
        except TimeoutError:
            print(label, ctl("state")["player"], ctl("inventory")["counts"], ctl("messages 5")["chat"])
            raise

    wait(lambda: ctl("state").get("player"), "load the world")
    check_flight(ctl, command, send, wait)


if __name__ == "__main__":
    run_world(verify, __doc__, "SextantFlight")
    print("Verified automatic and manual flight, wing swaps, an early landing and arrival on foot.")
