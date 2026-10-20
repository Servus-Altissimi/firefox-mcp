//! Against a real headless Firefox. Run with `cargo test --test live -- --ignored`.

use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

use firefox::{Broker, Server, launch::Config};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
};
use serde_json::{Value, json};

struct Browser {
    child: Child,
    profile: PathBuf,
    url: String,
}

impl Browser {
    fn start(name: &str) -> Self {
        let profile = std::env::temp_dir().join(format!("firefox-mcp-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).unwrap();
        // Drop kills and waits on it.
        #[allow(clippy::zombie_processes)]
        let child = Command::new("firefox")
            .arg("--profile")
            .arg(&profile)
            .args(["--headless", "--no-remote", "--remote-debugging-port", "0", "about:blank"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("firefox on PATH");
        let port_file = profile.join("WebDriverBiDiServer.json");
        for _ in 0..300 {
            if let Ok(text) = std::fs::read_to_string(&port_file)
                && let Ok(port) = serde_json::from_str::<Value>(&text)
            {
                let url = format!("ws://{}:{}", port["ws_host"].as_str().unwrap(), port["ws_port"]);
                return Self { child, profile, url };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("firefox did not start");
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

async fn connect(browser: &Browser) -> RunningService<RoleClient, ()> {
    let config = Config::for_url(browser.url.clone());
    let server = Server::new(Broker::new(config, env!("CARGO_BIN_EXE_firefox-mcp").into()));
    let (server_io, client_io) = tokio::io::duplex(1 << 22);
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_io).await {
            let _ = running.waiting().await;
        }
    });
    ().serve(client_io).await.unwrap()
}

async fn call(client: &RunningService<RoleClient, ()>, name: &'static str, args: Value) -> CallToolResult {
    let params = CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone());
    client.call_tool(params).await.unwrap()
}

fn text(result: &CallToolResult) -> String {
    result.content.iter().filter_map(|c| c.as_text().map(|t| t.text.clone())).collect::<Vec<_>>().join("\n")
}

async fn ok(client: &RunningService<RoleClient, ()>, name: &'static str, args: Value) -> CallToolResult {
    let result = call(client, name, args.clone()).await;
    assert_ne!(result.is_error, Some(true), "{name} {args}: {}", text(&result));
    result
}

fn data(result: &CallToolResult) -> Value {
    result.structured_content.clone().unwrap_or_default()
}

/// The ref on the snapshot line containing `needle`.
fn ref_of(snapshot: &str, needle: &str) -> String {
    let line = snapshot.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle} not in\n{snapshot}"));
    line.split_whitespace().next().unwrap().to_string()
}

fn fixture() -> String {
    format!("file://{}/tests/fixtures/page.html", env!("CARGO_MANIFEST_DIR"))
}

#[tokio::test]
#[ignore = "launches Firefox"]
async fn drives_a_page() {
    let browser = Browser::start("drive");
    let client = connect(&browser).await;

    let status = data(&ok(&client, "status", json!({})).await);
    assert_eq!(status["connected"], true, "{status}");
    assert_eq!(status["browser"]["mode"], "attached");

    let nav = data(&ok(&client, "navigate", json!({"url": fixture()})).await);
    assert_eq!(nav["title"], "Fixture");

    let snap = text(&ok(&client, "snapshot", json!({})).await);
    println!("{snap}");
    assert!(snap.contains("heading \"Fixture page\" level=1"), "{snap}");
    assert!(snap.contains("offscreen"), "{snap}");
    // A named image is kept; a nameless, decorative one is dropped.
    assert!(snap.contains("img \"Logo\""), "{snap}");
    assert!(!snap.contains(" img\n"), "{snap}");
    // A run of identical non-interactive lines collapses to one.
    assert!(snap.contains("note \"dup\" (x5)"), "{snap}");

    // Trusted click.
    let go = ref_of(&snap, "button \"Go\"");
    ok(&client, "click", json!({"ref": go})).await;
    let title = data(&ok(&client, "eval", json!({"expression": "document.title"})).await);
    assert_eq!(title["result"], "clicked true");

    // Off-screen element gets scrolled to.
    let bottom = ref_of(&snap, "Bottom link");
    ok(&client, "click", json!({"ref": bottom})).await;
    let hash = data(&ok(&client, "eval", json!({"expression": "location.hash"})).await);
    assert_eq!(hash["result"], "#top");

    // Typing unicode, then clearing.
    let name = ref_of(&snap, "textbox \"Name\"");
    let typed = data(&ok(&client, "type", json!({"ref": name, "text": "héllo 🦊"})).await);
    assert_eq!(typed["value"], "héllo 🦊");
    let typed = data(&ok(&client, "type", json!({"ref": name, "text": "Ada", "clear": true})).await);
    assert_eq!(typed["value"], "Ada");

    // Fill: text, password masked, select by label, checkbox, and one bad field that does not stop the rest.
    let secret = ref_of(&snap, "textbox \"Secret\"");
    let color = ref_of(&snap, "combobox \"Color\"");
    let agree = ref_of(&snap, "checkbox \"Agree\"");
    let filled = data(
        &ok(
            &client,
            "fill",
            json!({"fields": [
                {"ref": name, "value": "Grace"},
                {"ref": secret, "value": "hunter2"},
                {"ref": color, "value": "green"},
                {"ref": agree, "checked": true},
                {"ref": go, "value": "x"},
            ]}),
        )
        .await,
    );
    println!("{filled}");
    assert_eq!(filled["failed"], 1);
    assert_eq!(filled["fields"][0]["value"], "Grace");
    assert_eq!(filled["fields"][1]["value"], "[7 hidden chars]");
    assert_eq!(filled["fields"][2]["value"], "Green");
    assert_eq!(filled["fields"][3]["value"], "true");
    let state = data(
        &ok(
            &client,
            "eval",
            json!({"expression": "[document.getElementById('name').value, color.value, agree.checked]"}),
        )
        .await,
    );
    assert_eq!(state["result"], json!(["Grace", "g", true]));

    // Press chords.
    ok(&client, "press", json!({"ref": name, "keys": ["Control+a", "Backspace", "x", "Shift+y"]})).await;
    let value = data(&ok(&client, "eval", json!({"function": "(el) => el.value", "refs": [name]})).await);
    assert_eq!(value["result"], "xY");

    // Find by text, role and css.
    let found = data(&ok(&client, "find", json!({"text": "jump link"})).await);
    assert!(found["matches"][0]["line"].as_str().unwrap().starts_with("link"), "{found}");
    let found = data(&ok(&client, "find", json!({"role": "button", "name": "Later"})).await);
    assert_eq!(found["matches"].as_array().unwrap().len(), 1, "{found}");
    let found = data(&ok(&client, "find", json!({"css": "#file"})).await);
    let file = found["matches"][0]["ref"].as_str().unwrap().to_string();

    // Upload.
    let path = format!("{}/tests/fixtures/page.html", env!("CARGO_MANIFEST_DIR"));
    ok(&client, "upload", json!({"ref": file, "paths": [path]})).await;
    let names = data(
        &ok(&client, "eval", json!({"expression": "[...document.getElementById('file').files].map(f => f.name)"}))
            .await,
    );
    assert_eq!(names["result"], json!(["page.html"]));

    // Wait for something added later.
    let later = ref_of(&snap, "button \"Later\"");
    ok(&client, "click", json!({"ref": later})).await;
    let waited = data(&ok(&client, "wait", json!({"selector": "#late"})).await);
    assert!(waited["ref"].as_str().unwrap().starts_with('e'));
    let timeout = call(&client, "wait", json!({"text": "never there", "timeout_ms": 300})).await;
    assert_eq!(timeout.is_error, Some(true));

    // Shadow DOM: css find pierces nested open shadow roots, and the ref types (the pickup-selector case).
    let deep = data(&ok(&client, "find", json!({"css": "#deep"})).await);
    let deep_ref = deep["matches"][0]["ref"].as_str().expect("deep shadow input found").to_string();
    let deep_typed = data(&ok(&client, "type", json!({"ref": deep_ref, "text": "zed"})).await);
    assert_eq!(deep_typed["value"], "zed", "{deep_typed}");
    let deep_btn = data(&ok(&client, "find", json!({"css": ".deep-go"})).await);
    assert_eq!(deep_btn["matches"].as_array().unwrap().len(), 1, "{deep_btn}");

    // Covered click fails loudly, force goes through.
    let cover = ref_of(&snap, "Show overlay");
    ok(&client, "click", json!({"ref": cover})).await;
    let covered = call(&client, "click", json!({"ref": go})).await;
    assert_eq!(covered.is_error, Some(true));
    assert!(text(&covered).contains("covered by"), "{}", text(&covered));

    // Type still reaches a field under the full-screen overlay: it is focused by script, not clicked.
    let covered_type = data(&ok(&client, "type", json!({"ref": name, "text": "under", "clear": true})).await);
    assert_eq!(covered_type["value"], "under", "{covered_type}");

    // Dialog.
    ok(&client, "eval", json!({"expression": "document.getElementById('modal').style.display = 'none'"})).await;
    let ask = ref_of(&snap, "button \"Ask\"");
    let clicked = data(&ok(&client, "click", json!({"ref": ask})).await);
    assert!(clicked["dialog"].as_str().unwrap().contains("prompt dialog"), "{clicked}");
    let dialogs = data(&ok(&client, "dialog", json!({})).await);
    assert_eq!(dialogs["dialogs"][0]["message"], "Your name?", "{dialogs}");
    ok(&client, "dialog", json!({"action": "accept", "text": "Linus"})).await;
    let title = data(&ok(&client, "eval", json!({"expression": "document.title"})).await);
    assert_eq!(title["result"], "answer Linus");

    // Logs.
    let logs = data(&ok(&client, "logs", json!({"kind": "console"})).await);
    let all = logs["entries"].to_string();
    assert!(all.contains("fixture loaded 42"), "{logs}");
    let errors = data(&ok(&client, "logs", json!({"errors_only": true})).await);
    assert!(errors["entries"].to_string().contains("fixture error"), "{errors}");

    // Screenshots.
    let shot = ok(&client, "screenshot", json!({})).await;
    assert!(shot.content.iter().any(|c| c.as_image().is_some()));
    let shot = ok(&client, "screenshot", json!({"ref": go, "format": "jpeg"})).await;
    assert!(shot.content.iter().any(|c| c.as_image().is_some_and(|i| i.mime_type == "image/jpeg")));

    // Read, paged.
    let read = text(&ok(&client, "read", json!({"max_chars": 20})).await);
    assert!(read.contains("(more: pass offset=20)"), "{read}");

    // Mouse wheel scrolls.
    ok(&client, "eval", json!({"expression": "scrollTo(0, 0)"})).await;
    ok(&client, "mouse", json!({"action": "wheel", "dy": 400})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let y = data(&ok(&client, "eval", json!({"expression": "scrollY"})).await);
    assert!(y["result"].as_f64().unwrap() > 0.0, "{y}");

    // Scroll to the bottom: the tall page stops growing, so it reports settled with its height.
    ok(&client, "eval", json!({"expression": "scrollTo(0, 0)"})).await;
    let scrolled = data(&ok(&client, "scroll", json!({"pause_ms": 60})).await);
    assert_eq!(scrolled["settled"], true, "{scrolled}");
    assert!(scrolled["height"].as_i64().unwrap() >= 3000, "{scrolled}");

    // Tabs.
    let opened = data(&ok(&client, "tabs", json!({"action": "open", "url": "about:blank"})).await);
    let new_tab = opened["tab"]["tab"].as_str().unwrap().to_string();
    let listed = data(&ok(&client, "tabs", json!({})).await);
    assert_eq!(listed["tabs"].as_array().unwrap().len(), 2, "{listed}");
    let closed = data(&ok(&client, "tabs", json!({"action": "close", "tabs": [new_tab]})).await);
    assert_eq!(closed["closed"][0]["url"], "about:blank");
    let last = call(&client, "tabs", json!({"action": "close", "tabs": ["t1"]})).await;
    assert_eq!(last.is_error, Some(true));
}

#[tokio::test]
#[ignore = "launches Firefox"]
async fn session_survives_server_restart() {
    let browser = Browser::start("restart");
    let first = connect(&browser).await;
    ok(&first, "navigate", json!({"url": fixture()})).await;
    first.cancel().await.unwrap();
    // A second server reuses the broker's session instead of hitting "Maximum number of active sessions".
    let second = connect(&browser).await;
    let tabs = data(&ok(&second, "tabs", json!({})).await);
    assert!(tabs["tabs"][0]["url"].as_str().unwrap().ends_with("page.html"), "{tabs}");
}
