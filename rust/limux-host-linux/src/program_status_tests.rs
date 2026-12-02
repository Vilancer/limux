use super::*;
use crate::agent_activity::{AgentEvent, AgentPhase};

/// A program that reports its status (OSC 7501) shows in the agent sidebar,
/// and the shell's prompt coming back (OSC 133) ends it, but leaves a result
/// until a clear; a prompt or a clear in a terminal whose agent only hooks
/// report on changes nothing.
#[test]
#[ignore = "requires a graphical display and Ghostty resources"]
fn program_status_reports_drive_the_agent_sidebar() {
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"] {
        let path = temp.path().join(key);
        std::fs::create_dir_all(&path).unwrap();
        std::env::set_var(key, path);
    }
    let config = temp.path().join("XDG_CONFIG_HOME/ghostty");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config"),
        "command = direct:/bin/sh\nshell-integration = none\n",
    )
    .unwrap();
    let socket = temp.path().join("limux.sock");
    std::env::set_var("LIMUX_SOCKET", &socket);
    std::env::set_var("LIMUX_SOCKET_PATH", &socket);
    std::env::set_var("LIMUX_EAGER_RESTORE", "0");

    crate::prepare_ghostty_runtime();
    adw::init().unwrap();
    crate::terminal::init_ghostty();
    let app = adw::Application::builder()
        .application_id("dev.limux.ProgramStatusTest")
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    build_window(&app);
    let state = CONTROL_STATE.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let workspace = state.borrow().active_workspace().unwrap().id.clone();

    let context = glib::MainContext::default();
    let pump_until = |what: &str, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    };
    let request = |command: &dyn Fn(
        std::sync::mpsc::Sender<Result<serde_json::Value, BridgeError>>,
    ) -> ControlCommand| {
        let (reply, rx) = std::sync::mpsc::channel();
        handle_control_command(&state, command(reply));
        let mut result = None;
        pump_until("no reply", &mut || {
            result = rx.try_recv().ok();
            result.is_some()
        });
        result.unwrap()
    };
    let created = request(&|reply| ControlCommand::CreatePane {
        request: crate::control_bridge::CreatePaneRequest {
            target: WorkspaceTarget::Handle(workspace.clone()),
            source_pane_id: None,
            source_surface_id: None,
            direction: BridgePaneCreateDirection::Right,
            pane_type: PaneCreateType::Terminal,
            command: None,
            url: None,
        },
        reply,
    })
    .unwrap();
    let surface = created["surface_id"].as_str().unwrap().to_string();
    let tab_id = surface.split_once(':').unwrap().1.to_string();
    let pane_id: u32 = surface.split_once(':').unwrap().0.parse().unwrap();
    let pane = pane::pane_widget_for_workspace(&workspace, pane_id).unwrap();
    let runs = Cell::new(0);
    // Run one line in the shell, then a marker, so its output has been read.
    let run = |line: &str| {
        runs.set(runs.get() + 1);
        let marker = temp.path().join(format!("ran-{}", runs.get()));
        let text = format!("{line}; : > '{}'", marker.display());
        request(&|reply| ControlCommand::SendText {
            target: WorkspaceTarget::Handle(workspace.clone()),
            surface_hint: Some(surface.clone()),
            text: text.clone(),
            reply,
        })
        .unwrap();
        request(&|reply| ControlCommand::SendKey {
            target: WorkspaceTarget::Handle(workspace.clone()),
            surface_hint: Some(surface.clone()),
            key: "Enter".to_string(),
            reply,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.exists() {
            if Instant::now() > deadline {
                let (_, handle) = pane::terminal_handle_for_surface(&pane, Some(&surface)).unwrap();
                panic!("timed out: {line}\nscreen:\n{:?}", handle.read_text(true));
            }
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // Ghostty reports the action on its own thread's next wakeup, and the
        // host applies it from an idle callback.
        let settle = Instant::now() + Duration::from_millis(300);
        pump_until("settle", &mut || Instant::now() >= settle);
    };
    let activity = || {
        let s = state.borrow();
        let entry = s.agent_activity.get(&tab_id).cloned();
        let counts = agent_activity_ui::workspace_activity_counts(&s, &workspace);
        (entry, counts.working, counts.waiting)
    };

    // An agent its hooks report on: a shell prompt (as after a subshell)
    // must not end it, nor must a terminal reset's clear.
    assert!(state.borrow_mut().agent_activity.apply(AgentEvent {
        tab_id: tab_id.clone(),
        agent: "claude".into(),
        phase: Some(AgentPhase::Working),
        session_id: Some("s".into()),
        at_ms: crate::agent_activity::now_ms(),
        detail: None,
        subagent: false,
        background: None,
        source: crate::agent_activity::ActivitySource::Hook,
    }));
    run(r"printf '\033]133;A\007'");
    run(r"printf '\033]7501;state=clear\033\\'");
    let (entry, _, _) = activity();
    assert_eq!(entry.map(|entry| entry.agent), Some("claude".to_string()));

    // A program reports: it shows, by its app name and title.
    run(r"printf '\033]7501;state=working:app=demo:id=job:title=YnVpbGRpbmc=\033\\'");
    let (entry, working, waiting) = activity();
    let entry = entry.expect("the report shows");
    assert_eq!(
        (
            entry.agent.as_str(),
            entry.phase,
            entry.session_id.as_deref()
        ),
        ("demo", AgentPhase::Working, Some("job"))
    );
    assert_eq!(entry.detail.as_deref(), Some("building"));
    assert_eq!((working, waiting), (1, 0));

    // It asks for permission: the sidebar shows what it asks, not its title.
    run(
        r"printf '\033]7501;state=blocked:kind=permission:app=demo:id=job:title=ZGVwbG95:msg=RGVsZXRlIDMgZmlsZXM/\033\\'",
    );
    let (entry, working, waiting) = activity();
    let entry = entry.unwrap();
    assert_eq!(entry.phase, AgentPhase::NeedsApproval);
    assert_eq!(entry.detail.as_deref(), Some("Delete 3 files?"));
    assert_eq!((working, waiting), (0, 1));

    // Ten seconds of silence and a key do not answer it: only a report does.
    let pending = state.borrow().agent_activity.get(&tab_id).unwrap().at_ms;
    let later = pending + crate::agent_activity::QUIET_AFTER_MS * 2;
    {
        let mut s = state.borrow_mut();
        assert!(!s.agent_activity.answered(&tab_id, pending + 1));
        assert!(!s
            .agent_activity
            .settle_quiet(later, |_| Some(later), |_, _| true));
    }
    assert_eq!(activity().2, 1);

    // The shell's prompt comes back: the program ended.
    run(r"printf '\033]133;A\007'");
    let (entry, working, waiting) = activity();
    assert_eq!(entry, None);
    assert_eq!((working, waiting), (0, 0));

    // A program that finished stays listed past the prompt, until a clear.
    run(r"printf '\033]7501;state=done:app=demo:id=job:title=c3luY2Vk\033\\'");
    run(r"printf '\033]133;A\007'");
    let (entry, _, _) = activity();
    let entry = entry.expect("a result stays past the prompt");
    assert_eq!(
        (entry.phase, entry.detail.as_deref()),
        (AgentPhase::Idle, Some("synced"))
    );
    run(r"printf '\033]7501;state=clear:id=job\033\\'");
    assert_eq!(activity().0, None);

    let window = state.borrow().window.clone();
    window.close();
}
