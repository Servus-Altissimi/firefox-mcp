//! Drives the real server through an in-process client with a scripted BiDi seam. No browser.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use firefox::{Bidi, Error, Event, Info, Server};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
};
use serde_json::{Value, json};

// Every advertised tool must have a test below; the registration test checks this list.
const TESTED: [&str; 18] = [
    "click",
    "dialog",
    "eval",
    "fill",
    "find",
    "logs",
    "mouse",
    "navigate",
    "press",
    "read",
    "screenshot",
    "scroll",
    "snapshot",
    "status",
    "tabs",
    "type",
    "upload",
    "wait",
];
// These return text or images, so they have no output schema.
const UNSTRUCTURED: [&str; 3] = ["read", "screenshot", "snapshot"];

#[derive(Clone)]
enum Reply {
    Ok(Value),
    Err(Error),
    /// Never answers, like Firefox holding input.performActions while a dialog is open.
    Hang,
}

type Route = (&'static str, &'static str, Reply);
/// A command method, and the event to push when it arrives.
type Trigger = (&'static str, &'static str, Value);

/// Answers with the first route whose method matches and whose needle occurs in the params,
/// records every command, and errors on one it has no route for.
#[derive(Clone, Default)]
struct Fake {
    routes: Arc<Mutex<Vec<Route>>>,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    events: Arc<Mutex<Vec<Event>>>,
    /// Pushed when a command with this method arrives.
    trigger: Arc<Mutex<Option<Trigger>>>,
    info: Option<Result<Info, Error>>,
}

impl Fake {
    fn new() -> Self {
        let info = Info {
            mode: "attached".into(),
            endpoint: "ws://127.0.0.1:9222".into(),
            browser: "157.0".into(),
            headless: false,
            profile: None,
            profile_name: None,
        };
        Self { info: Some(Ok(info)), ..Self::default() }
    }

    fn on(self, method: &'static str, needle: &'static str, reply: Reply) -> Self {
        self.routes.lock().unwrap().push((method, needle, reply));
        self
    }

    /// Answers `script.callFunction` for the page.js function `name` with `value`.
    fn script(self, name: &'static str, value: Value) -> Self {
        let needle = Box::leak(format!("return {name}(...args)").into_boxed_str());
        self.on("script.callFunction", needle, Reply::Ok(json!({"type": "success", "result": value})))
    }

    fn event(self, method: &str, params: Value) -> Self {
        let mut events = self.events.lock().unwrap();
        let seq = events.len() as u64 + 1;
        events.push(Event { seq, method: method.into(), params });
        drop(events);
        self
    }

    fn seen(&self) -> Vec<(String, Value)> {
        self.seen.lock().unwrap().clone()
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        self.seen().into_iter().filter(|(m, _)| m == method).map(|(_, p)| p).collect()
    }
}

impl Bidi for Fake {
    async fn send(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, Error> {
        self.seen.lock().unwrap().push((method.into(), params.clone()));
        let trigger = self.trigger.lock().unwrap().clone();
        if let Some((on, event, event_params)) = trigger
            && on == method
        {
            let mut events = self.events.lock().unwrap();
            let seq = events.len() as u64 + 1;
            events.push(Event { seq, method: event.into(), params: event_params });
        }
        let text = params.to_string();
        let reply = self
            .routes
            .lock()
            .unwrap()
            .iter()
            .find(|(m, needle, _)| *m == method && text.contains(needle))
            .map(|(_, _, reply)| reply.clone());
        match reply {
            Some(Reply::Ok(value)) => Ok(value),
            Some(Reply::Err(e)) => Err(e),
            Some(Reply::Hang) => std::future::pending().await,
            None => Err(Error::Remote { error: "fake".into(), message: format!("no route for {method} {text:.120}") }),
        }
    }

    async fn info(&self) -> Result<Info, Error> {
        self.info.clone().unwrap_or(Err(Error::Closed))
    }

    fn events(&self, since: u64) -> Vec<Event> {
        self.events.lock().unwrap().iter().filter(|e| e.seq > since).cloned().collect()
    }
}

/// Plain JSON as a BiDi RemoteValue.
fn rv(value: Value) -> Value {
    match value {
        Value::Null => json!({"type": "null"}),
        Value::Bool(b) => json!({"type": "boolean", "value": b}),
        Value::Number(n) => json!({"type": "number", "value": n}),
        Value::String(s) => json!({"type": "string", "value": s}),
        Value::Array(items) => json!({"type": "array", "value": items.into_iter().map(rv).collect::<Vec<_>>()}),
        Value::Object(object) => {
            json!({"type": "object", "value": object.into_iter().map(|(k, v)| json!([k, rv(v)])).collect::<Vec<_>>()})
        }
    }
}

fn node(shared: &str) -> Value {
    json!({"type": "node", "sharedId": shared, "value": {"nodeType": 1}})
}

fn tree(contexts: &[(&str, &str, &str)]) -> Reply {
    let contexts: Vec<Value> = contexts
        .iter()
        .map(|(id, url, window)| json!({"context": id, "url": url, "clientWindow": window, "children": []}))
        .collect();
    Reply::Ok(json!({ "contexts": contexts }))
}

fn metrics(title: &str) -> Value {
    rv(json!({"url": "https://a.test/", "title": title, "ready": "complete", "visible": true,
        "width": 1200, "height": 900, "viewport": [1200, 800], "dpr": 1}))
}

/// One tab "ctx-1" showing https://a.test/.
fn page() -> Fake {
    Fake::new()
        .on("browsingContext.getTree", "", tree(&[("ctx-1", "https://a.test/", "w1")]))
        .script("metrics", metrics("A"))
}

async fn connect(fake: &Fake) -> RunningService<RoleClient, ()> {
    let (server_io, client_io) = tokio::io::duplex(1 << 20);
    let server = Server::new(fake.clone());
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_io).await {
            let _ = running.waiting().await;
        }
    });
    ().serve(client_io).await.expect("client connects")
}

async fn call(client: &RunningService<RoleClient, ()>, name: &'static str, args: Value) -> CallToolResult {
    let params = CallToolRequestParams::new(name).with_arguments(args.as_object().expect("object args").clone());
    client.call_tool(params).await.expect("tool call answers")
}

fn text(result: &CallToolResult) -> String {
    result.content.iter().filter_map(|c| c.as_text().map(|t| t.text.clone())).collect::<Vec<_>>().join("\n")
}

fn data(result: &CallToolResult) -> Value {
    assert_ne!(result.is_error, Some(true), "{}", text(result));
    result.structured_content.clone().expect("structured content")
}

fn failed(result: &CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true), "expected an error, got {:?}", result.structured_content);
    text(result)
}

/// A fake whose `find` with css returns two elements, giving refs e1 and e2 in ctx-1.
fn with_refs(fake: Fake) -> Fake {
    fake.script("findCss", json!({"type": "array", "value": [node("s1"), node("s2")]}))
        .script("describe", rv(json!(["textbox \"Name\"", "button \"Go\""])))
}

async fn seed_refs(client: &RunningService<RoleClient, ()>) {
    let found = data(&call(client, "find", json!({"css": "input, button"})).await);
    assert_eq!(found["matches"][1]["ref"], "e2");
}

#[tokio::test]
async fn registration() {
    let client = connect(&Fake::new()).await;
    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(names, TESTED);
    for tool in &tools {
        let annotations = tool.annotations.as_ref().unwrap_or_else(|| panic!("{} has no annotations", tool.name));
        assert!(annotations.read_only_hint.is_some(), "{}", tool.name);
        assert_eq!(tool.output_schema.is_none(), UNSTRUCTURED.contains(&tool.name.as_ref()), "{}", tool.name);
        let schema = serde_json::to_value(&tool.input_schema).unwrap();
        if schema["properties"].as_object().is_some_and(|p| !p.is_empty()) {
            assert_eq!(schema["additionalProperties"], false, "{} accepts unknown fields", tool.name);
        }
    }
}

#[tokio::test]
async fn status_reports_browser() {
    let fake =
        Fake::new().on("browsingContext.getTree", "", tree(&[("a", "about:blank", "w"), ("b", "about:blank", "w")]));
    let client = connect(&fake).await;
    let status = data(&call(&client, "status", json!({})).await);
    assert_eq!(status["connected"], true);
    assert_eq!(status["tabs"], 2);
    assert_eq!(status["browser"]["browser"], "157.0");
}

#[tokio::test]
async fn status_unreachable() {
    let fake = Fake { info: Some(Err(Error::Connect("refused".into()))), ..Fake::new() };
    let client = connect(&fake).await;
    let status = data(&call(&client, "status", json!({})).await);
    assert_eq!(status["connected"], false);
    assert!(status["error"].as_str().unwrap().contains("refused"));
}

#[tokio::test]
async fn tabs_list() {
    let fake = Fake::new()
        .on(
            "browsingContext.getTree",
            "",
            tree(&[("ctx-1", "https://a.test/", "w1"), ("ctx-2", "https://b.test/", "w2")]),
        )
        .script("metrics", metrics("Page"));
    let client = connect(&fake).await;
    let tabs = data(&call(&client, "tabs", json!({})).await);
    let tabs = tabs["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0]["tab"], "t1");
    assert_eq!(tabs[1]["tab"], "t2");
    assert_eq!(tabs[1]["window"], 2);
    assert_eq!(tabs[1]["url"], "https://b.test/");
    assert_eq!(tabs[0]["current"], true);
}

#[tokio::test]
async fn starts_on_visible_tab() {
    let hidden = rv(json!({"title": "A", "visible": false}));
    let shown = rv(json!({"title": "B", "visible": true}));
    let fake = Fake::new()
        .on(
            "browsingContext.getTree",
            "",
            tree(&[("ctx-1", "https://a.test/", "w"), ("ctx-2", "https://b.test/", "w")]),
        )
        .on("script.callFunction", "ctx-1", Reply::Ok(json!({"type": "success", "result": hidden})))
        .on("script.callFunction", "ctx-2", Reply::Ok(json!({"type": "success", "result": shown})))
        .on("script.evaluate", "", Reply::Ok(json!({"type": "success", "result": rv(json!(1))})));
    let client = connect(&fake).await;
    data(&call(&client, "eval", json!({"expression": "1"})).await);
    assert_eq!(fake.sent("script.evaluate")[0]["target"]["context"], "ctx-2");
}

#[tokio::test]
async fn tabs_close_echoes_url() {
    let fake = Fake::new()
        .on(
            "browsingContext.getTree",
            "",
            tree(&[("ctx-1", "https://a.test/", "w"), ("ctx-2", "https://b.test/", "w")]),
        )
        .script("metrics", metrics("Page"))
        .on("browsingContext.close", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    data(&call(&client, "tabs", json!({})).await);
    let closed = data(&call(&client, "tabs", json!({"action": "close", "tabs": ["t2"]})).await);
    assert_eq!(closed["closed"][0]["url"], "https://b.test/");
    assert_eq!(fake.sent("browsingContext.close"), [json!({"context": "ctx-2"})]);
}

#[tokio::test]
async fn tabs_close_keeps_last() {
    let fake = page();
    let client = connect(&fake).await;
    data(&call(&client, "tabs", json!({})).await);
    assert!(failed(&call(&client, "tabs", json!({"action": "close", "tabs": ["t1"]})).await).contains("quit Firefox"));
    assert!(failed(&call(&client, "tabs", json!({"action": "close", "tabs": ["t9"]})).await).contains("unknown tab"));
    assert!(fake.sent("browsingContext.close").is_empty());
}

#[tokio::test]
async fn navigate_waits() {
    let fake = page().on("browsingContext.navigate", "", Reply::Ok(json!({"url": "https://a.test/"})));
    let client = connect(&fake).await;
    let tab = data(&call(&client, "navigate", json!({"url": "https://a.test/", "wait": "interactive"})).await);
    assert_eq!(tab["title"], "A");
    assert_eq!(
        fake.sent("browsingContext.navigate"),
        [json!({"context": "ctx-1", "url": "https://a.test/", "wait": "interactive"})]
    );
}

#[tokio::test]
async fn navigate_rejects_scheme() {
    let fake = page();
    let client = connect(&fake).await;
    assert!(
        failed(&call(&client, "navigate", json!({"url": "javascript:alert(1)"})).await).contains("must start with")
    );
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn snapshot_outline() {
    let outline = json!({"type": "object", "value": [
        ["els", {"type": "array", "value": [node("s1"), node("s2")]}],
        ["rows", rv(json!([[0, "heading \"Hi\" level=1"], [1, "button \"Go\""]]))],
        ["total", rv(json!(5))],
    ]});
    let fake = page().script("snapshot", outline);
    let client = connect(&fake).await;
    let snap = text(&call(&client, "snapshot", json!({"max_nodes": 5000})).await);
    assert!(snap.starts_with("t1 https://a.test/ \"A\"\n"), "{snap}");
    assert!(snap.contains("\ne1 heading \"Hi\" level=1\n  e2 button \"Go\"\n"), "{snap}");
    assert!(snap.contains("showing 2 of 5"), "{snap}");
    let call_args = fake.sent("script.callFunction").last().unwrap()["arguments"].clone();
    assert_eq!(call_args[1], json!({"type": "number", "value": 1000}));
}

#[tokio::test]
async fn find_by_css() {
    let fake = with_refs(page());
    let client = connect(&fake).await;
    let found = data(&call(&client, "find", json!({"css": "input", "max": 999})).await);
    assert_eq!(found["matches"][0], json!({"ref": "e1", "line": "textbox \"Name\""}));
    // css runs through the shadow-piercing findCss page function, not locateNodes, with max clamped to 200.
    let css = fake
        .sent("script.callFunction")
        .into_iter()
        .find(|p| p["functionDeclaration"].as_str().unwrap_or_default().contains("return findCss(...args)"))
        .expect("findCss was called");
    assert_eq!(css["arguments"][0], json!({"type": "string", "value": "input"}));
    assert_eq!(css["arguments"][1], json!({"type": "number", "value": 200}));
    assert!(fake.sent("browsingContext.locateNodes").is_empty());
}

#[tokio::test]
async fn find_needs_one_locator() {
    let fake = page();
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "find", json!({"css": "a", "text": "b"})).await).contains("exactly one"));
    assert!(failed(&call(&client, "find", json!({"name": "Go"})).await).contains("exactly one"));
    assert!(failed(&call(&client, "find", json!({"css": "a", "name": "Go"})).await).contains("only works together"));
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn click_refuses_covered() {
    let fake = with_refs(page()).script("aim", rv(json!({"x": 10, "y": 20, "covered": "div \"Cookie banner\""})));
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let error = failed(&call(&client, "click", json!({"ref": "e2"})).await);
    assert!(error.contains("covered by `div \"Cookie banner\"`"), "{error}");
    assert!(fake.sent("input.performActions").is_empty());
}

#[tokio::test]
async fn click_explains_stale_ref() {
    let gone =
        Error::Remote { error: "no such node".into(), message: "The node with the reference s2 is not known".into() };
    let fake = with_refs(page()).on("script.callFunction", "return aim(...args)", Reply::Err(gone));
    let client = connect(&fake).await;
    seed_refs(&client).await;
    assert!(failed(&call(&client, "click", json!({"ref": "e2"})).await).contains("take a new snapshot"));
}

#[tokio::test]
async fn snapshot_explains_privileged_page() {
    let denied = Error::Remote {
        error: "unsupported operation".into(),
        message: "System access is required. Start Firefox with \"-remote-allow-system-access\" to enable it.".into(),
    };
    let fake = Fake::new().on("browsingContext.getTree", "", tree(&[("ctx-1", "about:home", "w")])).on(
        "script.callFunction",
        "",
        Reply::Err(denied),
    );
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "snapshot", json!({"tab": null})).await).contains("privileged browser page"));
}

#[tokio::test]
async fn click_ref_with_modifiers() {
    let fake = with_refs(page()).script("aim", rv(json!({"x": 10, "y": 20}))).on(
        "input.performActions",
        "",
        Reply::Ok(json!({})),
    );
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let clicked = data(&call(&client, "click", json!({"ref": "e2", "count": 2, "modifiers": ["control"]})).await);
    assert_eq!((clicked["x"].clone(), clicked["y"].clone()), (json!(10), json!(20)));
    let actions = &fake.sent("input.performActions")[0]["actions"];
    let pointer = actions[0]["actions"].as_array().unwrap();
    assert_eq!(pointer[1], json!({"type": "pointerMove", "x": 10, "y": 20, "origin": "viewport"}));
    assert_eq!(pointer.iter().filter(|a| a["type"] == "pointerDown").count(), 2);
    assert_eq!(actions[1]["actions"][0], json!({"type": "keyDown", "value": "\u{E009}"}));
}

#[tokio::test]
async fn click_point_checks_args() {
    let fake = page();
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "click", json!({"x": 5})).await).contains("both x and y"));
    assert!(failed(&call(&client, "click", json!({"x": 5, "y": 5, "count": 4})).await).contains("count"));
    assert!(failed(&call(&client, "click", json!({"ref": "e7"})).await).contains("unknown element"));
    assert!(fake.sent("input.performActions").is_empty());
}

#[tokio::test(start_paused = true)]
async fn click_reports_dialog() {
    let fake = page().on("input.performActions", "", Reply::Hang);
    *fake.trigger.lock().unwrap() = Some((
        "input.performActions",
        "browsingContext.userPromptOpened",
        json!({"context": "ctx-1", "type": "confirm"}),
    ));
    let client = connect(&fake).await;
    let clicked = data(&call(&client, "click", json!({"x": 1, "y": 1})).await);
    assert!(clicked["dialog"].as_str().unwrap().contains("confirm dialog in t1"), "{clicked}");
}

#[tokio::test]
async fn type_into_ref() {
    let fake = with_refs(page()).script("aim", rv(json!({"x": 1, "y": 1}))).script("value", rv(json!("hé"))).on(
        "input.performActions",
        "",
        Reply::Ok(json!({})),
    );
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let typed = data(&call(&client, "type", json!({"ref": "e1", "text": "hé", "clear": true})).await);
    assert_eq!(typed["value"], "hé");
    let sent = fake.sent("input.performActions");
    assert_eq!(sent.len(), 2, "a focus click, then the keys");
    let keys: Vec<&str> = sent[1]["actions"][0]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["type"] == "keyDown")
        .map(|a| a["value"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["\u{E009}", "a", "\u{E003}", "h", "é"]);
}

#[tokio::test]
async fn type_focuses_covered_field_by_script() {
    let fake = with_refs(page())
        .script("aim", rv(json!({"x": 1, "y": 1, "covered": "div \"overlay\""})))
        .script("value", rv(json!("hi")))
        .on("script.callFunction", "el.focus()", Reply::Ok(json!({"type": "success", "result": rv(Value::Null)})))
        .on("input.performActions", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let typed = data(&call(&client, "type", json!({"ref": "e1", "text": "hi"})).await);
    assert_eq!(typed["value"], "hi");
    // A covered field is focused by script, so only the key presses go through performActions, no focus click.
    assert_eq!(fake.sent("input.performActions").len(), 1, "no focus click on a covered field");
    assert!(fake.seen().iter().any(|(m, p)| m == "script.callFunction" && p.to_string().contains("el.focus()")));
}

#[tokio::test]
async fn press_validates_first() {
    let fake = page().on("input.performActions", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "press", json!({"keys": ["Enter", "Hyper+x"]})).await).contains("Hyper"));
    assert!(fake.sent("input.performActions").is_empty());
    let pressed = data(&call(&client, "press", json!({"keys": ["Shift+Tab"]})).await);
    assert_eq!(pressed["keys"], 1);
    let actions = &fake.sent("input.performActions")[0]["actions"][0]["actions"];
    assert_eq!(actions[3], json!({"type": "keyUp", "value": "\u{E008}"}));
}

#[tokio::test]
async fn mouse_wheel_at_centre() {
    let fake = page().on("input.performActions", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    let wheeled = data(&call(&client, "mouse", json!({"action": "wheel", "dy": 300})).await);
    assert_eq!((wheeled["x"].clone(), wheeled["y"].clone()), (json!(600), json!(400)));
    let scroll = &fake.sent("input.performActions")[0]["actions"][0]["actions"][0];
    assert_eq!(scroll["deltaY"], 300);
}

#[tokio::test]
async fn failed_drag_releases_button() {
    let tabs = tree(&[("ctx-1", "https://a.test/", "w"), ("ctx-2", "https://b.test/", "w")]);
    let fake = with_refs(Fake::new().on("browsingContext.getTree", "", tabs).script("metrics", metrics("Page")))
        .script("aim", rv(json!({"x": 5, "y": 5})))
        .on("input.performActions", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    data(&call(&client, "tabs", json!({})).await);
    seed_refs(&client).await;
    let args = json!({"action": "drag", "x": 1, "y": 1, "tab": "t2", "to_ref": "e1"});
    assert!(failed(&call(&client, "mouse", args).await).contains("same tab"));
    let sent = fake.sent("input.performActions");
    assert_eq!(sent.last().unwrap()["actions"][0]["actions"][0]["type"], "pointerUp");
}

#[tokio::test(start_paused = true)]
async fn scroll_settles_when_height_stops_growing() {
    let fake = page().script("scrollDown", rv(json!(3000)));
    let client = connect(&fake).await;
    // The height never grows, so the second pass sees no growth and settles.
    let scrolled = data(&call(&client, "scroll", json!({})).await);
    assert_eq!(scrolled["passes"], 2);
    assert_eq!(scrolled["settled"], true);
    assert_eq!(scrolled["height"], 3000);
    // max_passes caps a page that would keep growing; here one pass, not settled.
    let capped = data(&call(&client, "scroll", json!({"max_passes": 1})).await);
    assert_eq!(capped["passes"], 1);
    assert_eq!(capped["settled"], false);
}

#[tokio::test]
async fn fill_validates_all_first() {
    let fake = with_refs(page());
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let error = failed(
        &call(
            &client,
            "fill",
            json!({"fields": [{"ref": "e9", "value": "x"}, {"ref": "e1", "value": "x", "checked": true}]}),
        )
        .await,
    );
    assert!(error.contains("fields[0]: unknown element"), "{error}");
    assert!(error.contains("fields[1]: pass exactly one"), "{error}");
    assert!(fake.sent("input.performActions").is_empty());
}

#[tokio::test]
async fn fill_keeps_going() {
    let fake = with_refs(page()).on(
        "script.callFunction",
        "return info(...args)",
        Reply::Ok(json!({"type": "success", "result": rv(json!({"kind": "file"}))})),
    );
    let client = connect(&fake).await;
    seed_refs(&client).await;
    let filled = data(
        &call(&client, "fill", json!({"fields": [{"ref": "e1", "value": "a"}, {"ref": "e2", "value": "b"}]})).await,
    );
    assert_eq!(filled["failed"], 2);
    assert_eq!(filled["fields"][1]["error"], "a file input; use upload");
}

#[tokio::test]
async fn upload_checks_paths() {
    let fake =
        with_refs(page()).script("info", rv(json!({"kind": "file"}))).on("input.setFiles", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    seed_refs(&client).await;
    assert!(failed(&call(&client, "upload", json!({"ref": "e1", "paths": ["rel.txt"]})).await).contains("absolute"));
    assert!(
        failed(&call(&client, "upload", json!({"ref": "e1", "paths": ["/nonexistent/x"]})).await).contains("readable")
    );
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let uploaded = data(&call(&client, "upload", json!({"ref": "e1", "paths": [path]})).await);
    assert_eq!(uploaded["files"], json!(["Cargo.toml"]));
    assert_eq!(fake.sent("input.setFiles")[0]["files"], json!([path]));
}

#[tokio::test]
async fn screenshot_viewport() {
    let fake = page().on("browsingContext.captureScreenshot", "", Reply::Ok(json!({"data": "iVBORw0KGgo="})));
    let client = connect(&fake).await;
    let shot = call(&client, "screenshot", json!({})).await;
    assert_ne!(shot.is_error, Some(true), "{}", text(&shot));
    let image = shot.content.iter().find_map(|c| c.as_image()).expect("an image block");
    assert_eq!(image.mime_type, "image/png");
    assert_eq!(fake.sent("browsingContext.captureScreenshot")[0]["origin"], "viewport");
}

#[tokio::test]
async fn screenshot_refuses_huge() {
    let tall = rv(
        json!({"url": "u", "title": "t", "visible": true, "width": 1200, "height": 20000, "viewport": [1200, 800], "dpr": 1}),
    );
    let fake = Fake::new().on("browsingContext.getTree", "", tree(&[("ctx-1", "u", "w")])).script("metrics", tall);
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "screenshot", json!({"full_page": true})).await).contains("1200x20000"));
    assert!(
        failed(&call(&client, "screenshot", json!({"full_page": true, "ref": "e1"})).await).contains("at most one")
    );
    assert!(fake.sent("browsingContext.captureScreenshot").is_empty());
}

#[tokio::test]
async fn read_pages() {
    let fake = page().script("readText", rv(json!("héllo world")));
    let client = connect(&fake).await;
    let read = text(&call(&client, "read", json!({"offset": 1, "max_chars": 4})).await);
    assert!(read.contains("characters 1-5 of 11"), "{read}");
    assert!(read.contains("\n\néllo\n\n(more: pass offset=5)"), "{read}");
}

#[tokio::test]
async fn eval_turns_nodes_into_refs() {
    let fake = page().on(
        "script.evaluate",
        "",
        Reply::Ok(json!({"type": "success", "result": {"type": "array", "value": [node("n1"), rv(json!(2))]}})),
    );
    let client = connect(&fake).await;
    let result = data(&call(&client, "eval", json!({"expression": "[document.body, 2]"})).await);
    assert_eq!(result["result"], json!(["e1", 2]));
}

#[tokio::test]
async fn eval_reports_exception() {
    let thrown = json!({"type": "exception", "exceptionDetails": {"text": "TypeError: x is null"}});
    let fake = page().on("script.evaluate", "", Reply::Ok(thrown));
    let client = connect(&fake).await;
    assert!(failed(&call(&client, "eval", json!({"expression": "x.y"})).await).contains("TypeError: x is null"));
    assert!(
        failed(&call(&client, "eval", json!({"expression": "1", "function": "() => 1"})).await).contains("exactly one")
    );
}

#[tokio::test(start_paused = true)]
async fn wait_times_out() {
    let fake = page().script("probe", rv(json!(false)));
    let client = connect(&fake).await;
    let error = failed(&call(&client, "wait", json!({"selector": "#late", "timeout_ms": 1000})).await);
    assert!(error.contains("timed out after 1000 ms waiting for selector \"#late\" to be visible"), "{error}");
    assert!(failed(&call(&client, "wait", json!({"text": "x", "state": "hidden"})).await).contains("does not fit"));
}

#[tokio::test]
async fn wait_returns_ref() {
    let fake = page().script("probe", node("late"));
    let client = connect(&fake).await;
    let waited = data(&call(&client, "wait", json!({"selector": "#late"})).await);
    assert_eq!(waited["ref"], "e1");
}

#[tokio::test]
async fn logs_filter_and_page() {
    let fake = page()
        .event("log.entryAdded", json!({"type": "console", "level": "info", "text": "hello", "source": {"context": "ctx-1"}}))
        .event("network.responseCompleted", json!({"context": "ctx-1", "request": {"method": "GET", "url": "https://a.test/x"}, "response": {"status": 404, "mimeType": "text/html"}}))
        .event("log.entryAdded", json!({"type": "javascript", "level": "error", "text": "boom", "source": {"context": "ctx-1"}}));
    let client = connect(&fake).await;
    let logs = data(&call(&client, "logs", json!({"limit": 1})).await);
    assert_eq!(logs["entries"][0]["text"], "[info] hello");
    assert_eq!(logs["more"], true);
    let next = data(&call(&client, "logs", json!({"since": logs["next"]})).await);
    assert_eq!(next["entries"][0]["text"], "GET 404 https://a.test/x (text/html)");
    let errors = data(&call(&client, "logs", json!({"errors_only": true, "kind": "console"})).await);
    assert_eq!(errors["entries"].as_array().unwrap().len(), 1);
    assert_eq!(errors["entries"][0]["kind"], "javascript");
}

#[tokio::test]
async fn dialog_accepts_the_open_one() {
    let fake = page()
        .event("browsingContext.userPromptOpened", json!({"context": "ctx-1", "type": "prompt", "message": "Name?"}))
        .event("browsingContext.userPromptOpened", json!({"context": "ctx-9", "type": "alert", "message": "old"}))
        .event("browsingContext.userPromptClosed", json!({"context": "ctx-9"}))
        .on("browsingContext.handleUserPrompt", "", Reply::Ok(json!({})));
    let client = connect(&fake).await;
    let listed = data(&call(&client, "dialog", json!({})).await);
    assert_eq!(listed["dialogs"], json!([{"tab": "t1", "type": "prompt", "message": "Name?"}]));
    let handled = data(&call(&client, "dialog", json!({"action": "accept", "text": "Ada"})).await);
    assert_eq!(handled["accepted"], true);
    assert_eq!(
        fake.sent("browsingContext.handleUserPrompt"),
        [json!({"context": "ctx-1", "accept": true, "userText": "Ada"})]
    );
}
