use super::*;

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn client_stopping(&self, _host: &mut dyn ClientHost, _event: &mut mod_api::ClientStoppingEvent) {
        landmarks::forget(None);
        explore_filters().lock().unwrap().remove(&None);
    }

    fn client_setup(&self, host: &mut dyn mod_api::ClientSetupContext, _event: &mut mod_api::ClientSetupEvent) {
        goal_display::resolve_beams(host.render_assets());
    }

    fn client_resources_reloaded(&self, host: &dyn mod_api::ClientReloadHost, _event: &mut mod_api::ClientResourcesReloadedEvent) {
        goal_display::resolve_beams(host.render_assets());
    }

    fn register_render_pipelines(
        &self, _context: &mod_api::RegistrationContext, event: &mut mod_api::RegisterRenderPipelinesEvent<'_>,
    ) {
        goal_display::register_beam(event);
    }

    fn submit_custom_geometry(
        &self, host: &dyn ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>,
    ) {
        goal_display::draw(host, event.view, event.draw);
        path_display::draw(event.draw);
    }

    fn client_tick_pre(&self, _host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        ensure_control_server();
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
        *client_player_state().lock().expect("Sextant client player state poisoned") = ServerPlayerState::default();
        waypoints::reset_client_death();
        clipboard::forget(None);
        landmarks::forget(None);
        explore_filters().lock().unwrap().remove(&None);
        selections::clear(None);
    }

    fn right_click_block(
        &self,
        host: HostSide<'_>,
        event: &mut mod_api::RightClickBlockEvent<'_>,
    ) -> Flow {
        if matches!(host, HostSide::Client(_)) {
            waypoints::bed_click(host, event.click);
        }
        Flow::Continue
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        if let HostSide::Client(client) = host {
            tick_client_player(client, event);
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
            engine.lock().expect("Sextant navigation state poisoned").replan();
        }
        bridge::release_sneak(host);
        bridge::ATTEMPT.set(None);
        CLIENT_NAVIGATION_JUMP.set(false);
        follow::listen(false);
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
