# Sextant v2

Sextant is a clean-room Baritone-compatible automation mod for Sunrise 26.3.

The v2 branch is a fresh implementation for Sunrise. The preserved Horizon implementation is available on
the `v1` branch. Sextant targets client-only, integrated-server, and dedicated-server installations through
the Sunrise mod API.

## Design goals

- Baritone-compatible command names, settings, and task vocabulary.
- Deterministic, testable navigation and world-model code independent of the game hooks.
- Optional localhost or configured HTTP and WebSocket control endpoints.
- An explicit API key option for deployments that bind beyond loopback.
- Feature slices that can be validated against Sunrise's vanilla behavior.

The implementation is clean-room. It uses public behavior and documentation rather than Baritone source.

## Current slice

The first v2 slice contains the configuration contract, a standalone deterministic grid planner, a native
Sunrise entrypoint, and client/server `/sextant` command registration. Commands currently enqueue transport-
neutral requests. World observation, movement execution, and the control transports are delivered incrementally
on top of this core.

## Build

Run `cargo test` for the standalone core. Native packaging requires the Sunrise launcher and the exact build
pin in `sunrise-mod.toml`.
