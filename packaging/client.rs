use super::*;

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn client_tick_pre(&self, _host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        ensure_control_server();
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        if let HostSide::Client(client) = host {
            tick_client_player(client, event);
        }
    }

    fn register_client_commands(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut RegisterClientCommandsEvent<'_>,
    ) {
        register_client_commands(event);
    }

    fn command(&self, host: &mut dyn ClientHost, event: &mut CommandEvent<'_>) -> Flow {
        submit_client_input(host, parse_client_command(event.command))
    }

    fn client_chat(&self, host: &mut dyn ClientHost, event: &mut ClientChatEvent<'_>) -> Flow {
        submit_client_input(host, parse_chat_request(event.message))
    }
}
