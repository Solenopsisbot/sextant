"""Fly around a wall to a stored Nether goal using survival Elytra physics."""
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
    send("pause")
    send("resume")
    command("tp @s 4.5 83 0.5 180 0")
    wait(lambda: player()["block_pos"][0] == 4 and not player()["on_ground"], "leave the platform")
    send("elytra launch")
    wait(lambda: player()["fall_flying"], "begin gliding")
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
    print("Verified manual and automatic takeoff, flight past a wall, rocket use and arrival at the goal.")
