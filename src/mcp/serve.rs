use crate::mcp::state::{McpState, Shared};
use crate::mcp::tools::interactive_tools;
use harness_core::Tool;
use harness_mcp::McpServer;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// All tools the server exposes (wrappers added in Task M3).
pub fn all_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    let mut v = interactive_tools(shared);
    v.extend(crate::mcp::wrap::wrapper_tools());
    v
}

pub async fn run(snap_dir: PathBuf) -> anyhow::Result<()> {
    let shared: Shared = Arc::new(Mutex::new(McpState::new(snap_dir)));
    let mut world = harness_context::default_world(std::env::current_dir()?);
    McpServer::new("testtui-mcp", env!("CARGO_PKG_VERSION"))
        .with_tools(all_tools(&shared))
        .serve_stdio(&mut world)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> (McpServer, Shared) {
        let shared: Shared = Arc::new(Mutex::new(McpState::new(std::env::temp_dir().join("testtui-mcp-test"))));
        let s = McpServer::new("testtui-mcp", "test").with_tools(all_tools(&shared));
        (s, shared)
    }

    #[tokio::test]
    async fn initialize_and_list() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let init = s.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, &mut world).await;
        assert_eq!(init.result.unwrap()["serverInfo"]["name"], "testtui-mcp");

        let list = s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &mut world).await;
        let names: Vec<String> = list.result.unwrap()["tools"].as_array().unwrap()
            .iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert!(names.contains(&"spawn".to_string()));
        assert!(names.contains(&"read_screen".to_string()));
        assert!(names.contains(&"stop".to_string()));
    }

    #[tokio::test]
    async fn spawn_then_read_screen() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let spawn = s.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"spawn","arguments":{"cmd":["sh","-c","printf READY>"],"size":[20,3]}}}"#, &mut world).await;
        assert!(spawn.error.is_none(), "{:?}", spawn.error);
        let text = spawn.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("READY"), "spawn screen: {text}");

        let read = s.handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_screen","arguments":{}}}"#, &mut world).await;
        let text2 = read.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text2.contains("READY"), "read screen: {text2}");
    }

    #[tokio::test]
    async fn drive_flow_send_and_wait() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        // a fixture that echoes what you type after a prompt
        s.handle_line(r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"spawn","arguments":{"cmd":["sh","-c","printf 'NAME> '; read n; printf 'HELLO %s' \"$n\""],"size":[30,3]}}}"#, &mut world).await;
        s.handle_line(r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"wait_for","arguments":{"text":"NAME"}}}"#, &mut world).await;
        s.handle_line(r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"send_text","arguments":{"text":"bob\n"}}}"#, &mut world).await;
        let w = s.handle_line(r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"wait_for","arguments":{"text":"HELLO"}}}"#, &mut world).await;
        let text = w.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("HELLO bob"), "final screen: {text}");
    }

    #[tokio::test]
    async fn run_test_inline_yaml_passes() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let req = r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"run_test","arguments":{"yaml":"name: t\ncmd: [sh, -c, \"printf ready\"]\nsteps:\n  - wait_for: \"ready\"\n  - expect_exit: 0\n"}}}"#;
        let resp = s.handle_line(req, &mut world).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
        let text = resp.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("Passed"), "run_test result: {text}");
    }

    #[tokio::test]
    async fn tools_list_includes_wrappers() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let list = s.handle_line(r#"{"jsonrpc":"2.0","id":21,"method":"tools/list"}"#, &mut world).await;
        let names: Vec<String> = list.result.unwrap()["tools"].as_array().unwrap()
            .iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for n in ["run_test", "gen", "explore"] {
            assert!(names.contains(&n.to_string()), "missing {n}");
        }
    }
}
