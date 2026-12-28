//! Two starts on one pane at the same moment, as a double click on the empty-pane picker sends
//! them: the first agent keeps the pane and the second start is refused.

use crate::common;

const TOKEN: &str = "double-start-test-token";

#[tokio::test(flavor = "multi_thread")]
async fn a_second_start_on_a_pane_still_starting_is_refused_and_the_first_agent_stays() {
    let dir = std::env::temp_dir().join(format!("wheel-double-start-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "tmp", "cwd": dir, "focus": "p2",
            "root": {"node": "pane", "id": "p2", "kind": "empty"},
        }],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    let claude_home = dir.join("agent-home");
    std::fs::create_dir_all(&claude_home).unwrap();
    state
        .setting_set(
            "agent.claude.home",
            claude_home.to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    state
        .setting_set(
            "agent.claude.command",
            env!("CARGO_BIN_EXE_wheel-fake-agent"),
            None,
            true,
        )
        .unwrap();
    common::restore(&state, state_file).await;

    // The starts run where a daemon's tasks do, so the agent they start ends with them.
    let daemon = state.clone();
    common::on_daemon(async move {
        let state = daemon;
        let start = || {
            state.pane_start(
                "s1",
                Some("p2".into()),
                wheel_proto::StartKind::Agent,
                Default::default(),
            )
        };
        // The fake agent leaves `initialize` unanswered while this file exists, so the first start
        // still holds its claim on the pane when the second arrives.
        let hold = claude_home.join("hold-start");
        std::fs::write(&hold, "").unwrap();
        let first = start();
        tokio::pin!(first);
        let refused = tokio::select! {
            biased;
            done = &mut first => panic!("the held first start finished: {done:?}"),
            second = start() => second.expect_err("a second start should be refused"),
        };
        std::fs::remove_file(&hold).unwrap();
        let started = first.await.expect("the first start");
        assert!(
            refused.contains("pane p2 is already starting an agent"),
            "{refused}"
        );
        // The pane holds the agent the winning start made, which never ended.
        let root = serde_json::to_value(&state.listing().spaces[0].root).unwrap();
        assert_eq!(root["agent"], started.agent.unwrap().as_str(), "{root}");
        // The refused start left no claim behind: once the first start is done, a start on the pane runs.
        start().await.unwrap();
    })
    .await;
    state.stop_agents();
    common::remove(&dir);
}
