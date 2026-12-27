#[test]
fn swarm_spawn_effort_prefers_explicit_then_config_pin_then_inherit() {
    use super::super::resolve_swarm_spawn_effort;

    // Explicit spawn argument wins over the config pin (#1165).
    assert_eq!(
        resolve_swarm_spawn_effort(Some("low"), Some("medium")),
        Some("low".to_string())
    );
    // A missing or blank spawn argument falls back to `agents.swarm_effort`.
    assert_eq!(
        resolve_swarm_spawn_effort(None, Some("medium")),
        Some("medium".to_string())
    );
    assert_eq!(
        resolve_swarm_spawn_effort(Some("  "), Some(" medium ")),
        Some("medium".to_string())
    );
    // With neither, workers default to low effort.
    assert_eq!(
        resolve_swarm_spawn_effort(None, None),
        Some("low".to_string())
    );
    assert_eq!(
        resolve_swarm_spawn_effort(Some(""), Some("")),
        Some("low".to_string())
    );
}

#[test]
fn per_call_auto_spawn_mode_defers_to_configured_mode() {
    use super::super::resolve_swarm_spawn_mode;
    use crate::config::SwarmSpawnMode::{Auto, Headless, Inline, Visible};

    // A model passing `auto` must not override an inline config with a
    // visible-terminal attempt (workers opened outside VS Code).
    assert_eq!(resolve_swarm_spawn_mode(Some(Auto), Inline, false), Inline);
    assert_eq!(
        resolve_swarm_spawn_mode(Some(Auto), Headless, false),
        Headless
    );
    assert_eq!(resolve_swarm_spawn_mode(None, Inline, false), Inline);
    // A configured `auto` keeps its visible-then-headless behavior.
    assert_eq!(resolve_swarm_spawn_mode(Some(Auto), Auto, false), Auto);
    assert_eq!(resolve_swarm_spawn_mode(None, Auto, false), Auto);
    // Explicit concrete modes still win over config.
    assert_eq!(
        resolve_swarm_spawn_mode(Some(Visible), Inline, false),
        Visible
    );
    assert_eq!(
        resolve_swarm_spawn_mode(Some(Headless), Visible, false),
        Headless
    );
    assert_eq!(
        resolve_swarm_spawn_mode(Some(Inline), Visible, false),
        Inline
    );
}

#[test]
fn herdr_tries_a_visible_tab_unless_worker_mode_is_explicit() {
    use super::super::resolve_swarm_spawn_mode;
    use crate::config::SwarmSpawnMode::{Auto, Headless, Inline, Visible};
    for request in [None, Some(Auto)] {
        assert_eq!(resolve_swarm_spawn_mode(request, Inline, true), Auto);
        assert_eq!(resolve_swarm_spawn_mode(request, Headless, true), Headless);
        assert_eq!(resolve_swarm_spawn_mode(request, Visible, true), Visible);
    }
    for mode in [Headless, Inline, Visible] {
        assert_eq!(resolve_swarm_spawn_mode(Some(mode), Inline, true), mode);
    }
}
