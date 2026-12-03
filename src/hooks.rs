use super::*;

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn client_stopping(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut mod_api::ClientStoppingEvent,
    ) {
        landmarks::forget(None);
        explore_filters().lock().unwrap().remove(&None);
    }

    fn server_stopping(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut mod_api::ServerStoppingEvent,
    ) {
        landmarks::stop_server();
    }

    fn client_setup(
        &self,
        host: &mut dyn mod_api::ClientSetupContext,
        _event: &mut mod_api::ClientSetupEvent,
    ) {
        goal_display::resolve_beams(host.render_assets());
    }

    fn client_resources_reloaded(
        &self,
        host: &dyn mod_api::ClientReloadHost,
        _event: &mut mod_api::ClientResourcesReloadedEvent,
    ) {
        goal_display::resolve_beams(host.render_assets());
    }

    fn register_render_pipelines(
        &self,
        _context: &mod_api::RegistrationContext,
        event: &mut mod_api::RegisterRenderPipelinesEvent<'_>,
    ) {
        goal_display::register_beam(event);
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut mod_api::SubmitCustomGeometryEvent<'_>,
    ) {
        overlay::draw(host, event.view, event.draw);
    }

    fn client_tick_pre(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        ensure_control_server(host);
    }

    fn server_tick(&self, host: &mut dyn ServerHost, _event: &mut ServerTickEvent<'_>) {
        ensure_control_server(host);
    }

    fn screen_init_post(
        &self,
        host: &dyn ClientHost,
        event: &mut mod_api::ScreenInitPostEvent<'_>,
    ) {
        if event.screen.id == "dead" {
            waypoints::death_screen(host);
        }
    }

    fn client_player_clone(
        &self,
        host: &mut dyn ClientHost,
        event: &mut mod_api::ClientPlayerCloneEvent,
    ) {
        waypoints::client_clone(host, event.died);
    }

    fn client_player_logging_out(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut mod_api::ClientPlayerLoggingOutEvent,
    ) {
        *client_player_state()
            .lock()
            .expect("Sextant client player state poisoned") = ServerPlayerState::default();
        waypoints::reset_client_death();
        clipboard::forget(None);
        landmarks::forget(None);
        explore_filters().lock().unwrap().remove(&None);
        selections::clear(None);
    }

    fn player_logged_out(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedOutEvent<'_>,
    ) {
        clipboard::forget(Some(event.player));
        landmarks::forget(Some(event.player));
        explore_filters()
            .lock()
            .unwrap()
            .remove(&Some(event.player));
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
        waypoints::bed_click(host, event.click);
        Flow::Continue
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        match host {
            HostSide::Client(client) => tick_client_player(client, event),
            HostSide::Server(server) => tick_server_player(server, event),
        }
    }

    fn movement_input_update(
        &self,
        _host: &dyn ClientHost,
        event: &mut mod_api::MovementInputUpdateEvent<'_>,
    ) {
        event.input.key_presses.jump |= CLIENT_NAVIGATION_JUMP.get();
        event.input.key_presses.sneak |= bridge::sneaking();
    }

    fn entity_tick_listened(
        &self,
        side: HostSide<'_>,
        event: &mut mod_api::EntityTickListenedEvent,
    ) {
        if matches!(side, HostSide::Client(_)) && follow::listening() {
            event.listened = true;
        }
    }

    fn entity_tick_pre(&self, side: HostSide<'_>, event: &mut mod_api::EntityTickPreEvent<'_>) {
        if let HostSide::Client(client) = side {
            follow::observe(client, event.entities, event.kinds);
        }
    }

    fn client_level_unload(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut mod_api::ClientLevelUnloadEvent<'_>,
    ) {
        if let Some(engine) = CLIENT_NAVIGATION.get() {
            engine
                .lock()
                .expect("Sextant navigation state poisoned")
                .replan();
        }
        bridge::release_sneak(host);
        bridge::ATTEMPT.set(None);
        CLIENT_NAVIGATION_JUMP.set(false);
        follow::listen(false);
    }

    fn register_client_commands(
        &self,
        host: &mut dyn ClientHost,
        event: &mut RegisterClientCommandsEvent<'_>,
    ) {
        settings_file::bind(host);
        register_client_commands(event);
    }

    fn command(&self, host: &mut dyn ClientHost, event: &mut CommandEvent<'_>) -> Flow {
        submit_client_input(host, parse_client_command(event.command))
    }

    fn client_chat(&self, host: &mut dyn ClientHost, event: &mut ClientChatEvent<'_>) -> Flow {
        handle_client_chat(host, event.message)
    }

    fn register_commands(&self, host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        settings_file::bind(host);
        register_server_commands(event);
    }
}
