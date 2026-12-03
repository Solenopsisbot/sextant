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
    print("Verified flight past a wall, rocket consumption, touchdown and arrival at the goal.")
