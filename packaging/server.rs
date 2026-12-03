use super::*;

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn server_stopping(&self, _host: &mut dyn ServerHost, _event: &mut mod_api::ServerStoppingEvent) {
        landmarks::stop_server();
    }

    fn server_tick(&self, host: &mut dyn ServerHost, _event: &mut ServerTickEvent<'_>) {
        ensure_control_server(host);
    }

    fn player_logged_out(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedOutEvent<'_>,
    ) {
        clipboard::forget(Some(event.player));
        landmarks::forget(Some(event.player));
        explore_filters().lock().unwrap().remove(&Some(event.player));
        selections::clear(Some(event.player));
    }

    fn player_died(&self, host: &mut dyn ServerHost, event: &mut mod_api::PlayerDiedEvent<'_>) {
        waypoints::server_death(host, event.player);
    }

    fn right_click_block(
        &self,
        host: HostSide<'_>,
        event: &mut mod_api::RightClickBlockEvent<'_>,
    ) -> Flow {
        if matches!(host, HostSide::Server(_)) {
            waypoints::bed_click(host, event.click);
        }
        Flow::Continue
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        if let HostSide::Server(server) = host {
            tick_server_player(server, event);
        }
    }

    fn server_chat(&self, _host: &mut dyn ServerHost, event: &mut mod_api::ServerChatEvent<'_>) -> Flow {
        let input = chat_input(event.raw_text, &live_settings());
        match input {
            ChatInput::Message => Flow::Continue,
            ChatInput::Command(request) => {
                enqueue_server_request(event.player, request.kind);
                Flow::Cancel
            }
            ChatInput::Invalid => {
                event.replies.push(localized_text("sextant.command.invalid", Vec::new()));
                Flow::Cancel
            }
        }
    }

    fn register_commands(&self, host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        settings_file::bind(host);
        register_server_commands(event);
    }
}
