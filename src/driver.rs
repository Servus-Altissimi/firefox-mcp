use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};

use crate::{Bidi, Error, value};

const PAGE_JS: &str = include_str!("page.js");
pub const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REFS: usize = 20_000;
const PROMPT_POLL: Duration = Duration::from_millis(50);

/// Short handles for browsing contexts (`t3`) and elements (`e41`).
#[derive(Default)]
struct Handles {
    tabs: Vec<String>,
    current: Option<String>,
    by_shared: HashMap<String, u64>,
    elements: HashMap<u64, (String, String)>,
    order: VecDeque<u64>,
    next: u64,
}

impl Handles {
    fn tab(&mut self, context: &str) -> String {
        let n = match self.tabs.iter().position(|c| c == context) {
            Some(n) => n,
            None => {
                self.tabs.push(context.to_string());
                self.tabs.len() - 1
            }
        };
        format!("t{}", n + 1)
    }

    fn context(&self, handle: &str) -> Option<String> {
        let n: usize = handle.strip_prefix('t')?.parse().ok()?;
        self.tabs.get(n.checked_sub(1)?).cloned()
    }

    fn element(&mut self, context: &str, shared: &str) -> String {
        if let Some(n) = self.by_shared.get(shared) {
            return format!("e{n}");
        }
        self.next += 1;
        let n = self.next;
        if self.order.len() == MAX_REFS
            && let Some(old) = self.order.pop_front()
            && let Some((_, shared)) = self.elements.remove(&old)
        {
            self.by_shared.remove(&shared);
        }
        self.by_shared.insert(shared.to_string(), n);
        self.elements.insert(n, (context.to_string(), shared.to_string()));
        self.order.push_back(n);
        format!("e{n}")
    }

    fn resolve(&self, handle: &str) -> Option<(String, String)> {
        let n: u64 = handle.strip_prefix('e')?.parse().ok()?;
        self.elements.get(&n).cloned()
    }
}

/// An element: the tab it lives in and its BiDi shared id.
#[derive(Debug, Clone)]
pub struct Element {
    pub handle: String,
    pub context: String,
    pub shared: String,
}

impl Element {
    pub fn arg(&self) -> Value {
        json!({"sharedId": self.shared})
    }
}

/// Everything the tools share: the BiDi seam and the handle tables.
pub struct Driver<B> {
    bidi: Arc<B>,
    handles: Arc<Mutex<Handles>>,
}

impl<B> Clone for Driver<B> {
    fn clone(&self) -> Self {
        Self { bidi: Arc::clone(&self.bidi), handles: Arc::clone(&self.handles) }
    }
}

impl<B: Bidi> Driver<B> {
    pub fn new(bidi: B) -> Self {
        Self { bidi: Arc::new(bidi), handles: Arc::default() }
    }

    pub fn bidi(&self) -> &B {
        &self.bidi
    }

    pub async fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        self.send_for(method, params, TIMEOUT).await
    }

    pub async fn send_for(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        self.bidi.send(method, params, timeout).await.map_err(|e| explain(&e))
    }

    pub fn tab_handle(&self, context: &str) -> String {
        self.handles.lock().unwrap().tab(context)
    }

    pub fn set_current(&self, context: &str) {
        self.handles.lock().unwrap().current = Some(context.to_string());
    }

    /// The context for `tab`, or the current tab: the last one used, else the first visible one.
    pub async fn tab(&self, tab: Option<&str>) -> Result<String, String> {
        if let Some(handle) = tab {
            let context = self.lookup(handle)?;
            self.set_current(&context);
            return Ok(context);
        }
        let current = self.handles.lock().unwrap().current.clone();
        let tree = self.send("browsingContext.getTree", json!({"maxDepth": 0})).await?;
        let contexts: Vec<String> = tree["contexts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["context"].as_str().map(String::from))
            .collect();
        if let Some(current) = current
            && contexts.contains(&current)
        {
            return Ok(current);
        }
        let mut chosen = None;
        for context in &contexts {
            if let Ok(metrics) = self.run_json(context, "metrics", vec![]).await
                && metrics["visible"] == true
            {
                chosen = Some(context.clone());
                break;
            }
        }
        let context = chosen.or_else(|| contexts.first().cloned()).ok_or("Firefox has no open tab")?;
        self.tab_handle(&context);
        self.set_current(&context);
        Ok(context)
    }

    /// The context behind a tab handle, without making it current.
    pub fn lookup(&self, handle: &str) -> Result<String, String> {
        let context = self.handles.lock().unwrap().context(handle);
        context.ok_or_else(|| format!("unknown tab {handle:?}; call tabs to list them"))
    }

    pub fn element(&self, handle: &str) -> Result<Element, String> {
        let found = self.handles.lock().unwrap().resolve(handle);
        let (context, shared) =
            found.ok_or_else(|| format!("unknown element {handle:?}; refs come from snapshot, find or eval"))?;
        Ok(Element { handle: handle.to_string(), context, shared })
    }

    pub fn element_handle(&self, context: &str, node: &Value) -> Option<String> {
        let shared = node["sharedId"].as_str()?;
        Some(self.handles.lock().unwrap().element(context, shared))
    }

    /// Calls one function from page.js with raw BiDi arguments and returns the RemoteValue.
    pub async fn run(&self, context: &str, function: &str, args: Vec<Value>) -> Result<Value, String> {
        self.call(context, &format!("function(...args) {{\n{PAGE_JS}\nreturn {function}(...args);\n}}"), args, TIMEOUT)
            .await
    }

    /// Calls a function declaration in the page, awaiting promises.
    pub async fn call(
        &self,
        context: &str,
        declaration: &str,
        args: Vec<Value>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let params = json!({
            "functionDeclaration": declaration,
            "arguments": args,
            "target": {"context": context},
            "awaitPromise": true,
            "userActivation": true,
        });
        let reply = self.send_for("script.callFunction", params, timeout).await?;
        result(reply)
    }

    /// Like `run`, but as plain JSON with nodes turned into element refs.
    pub async fn run_json(&self, context: &str, function: &str, args: Vec<Value>) -> Result<Value, String> {
        let remote = self.run(context, function, args).await?;
        Ok(self.json(context, &remote))
    }

    pub fn json(&self, context: &str, remote: &Value) -> Value {
        value::to_json(remote, &mut |node| match self.element_handle(context, node) {
            Some(handle) => json!(handle),
            None => json!("[node]"),
        })
    }

    /// Runs input actions. Returns a note when they opened a dialog: Firefox then holds the command
    /// open until the dialog closes, so waiting for it would hang.
    pub async fn perform(&self, context: &str, actions: Vec<Value>) -> Result<Option<String>, String> {
        let since = self.bidi.events(0).last().map_or(0, |e| e.seq);
        let send = self.send("input.performActions", json!({"context": context, "actions": actions}));
        tokio::pin!(send);
        loop {
            tokio::select! {
                done = &mut send => return done.map(|_| None),
                _ = tokio::time::sleep(PROMPT_POLL) => {
                    let opened = self.bidi.events(since).into_iter().find(|e| e.method == "browsingContext.userPromptOpened");
                    if let Some(event) = opened {
                        let tab = self.tab_handle(event.params["context"].as_str().unwrap_or_default());
                        let kind = event.params["type"].as_str().unwrap_or("dialog");
                        return Ok(Some(format!("this opened a {kind} dialog in {tab}; it blocks the page until handled with dialog")));
                    }
                }
            }
        }
    }
}

/// The value of a script result, or the page's exception as an error.
pub fn result(reply: Value) -> Result<Value, String> {
    if reply["type"] == "exception" {
        let text = reply["exceptionDetails"]["text"].as_str().unwrap_or("script threw");
        return Err(format!("page script threw: {text}"));
    }
    Ok(reply["result"].clone())
}

/// One clear sentence per WebDriver error the tools commonly hit.
fn explain(error: &Error) -> String {
    match error.code() {
        Some("no such node") => "the element is gone (the page changed or removed it); take a new snapshot".into(),
        Some("no such frame") => "that tab or frame no longer exists; call tabs".into(),
        Some("no such alert") => "no dialog is open there".into(),
        Some("unexpected alert open") => "a dialog is open and blocks the page; handle it with dialog".into(),
        Some("unsupported operation") if error.to_string().contains("System access is required") => {
            "this is a privileged browser page (about:home, about:newtab and the like) that scripts cannot touch; \
             navigate to a website first"
                .into()
        }
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_stable() {
        let mut handles = Handles::default();
        assert_eq!(handles.tab("ctx-a"), "t1");
        assert_eq!(handles.tab("ctx-b"), "t2");
        assert_eq!(handles.tab("ctx-a"), "t1");
        assert_eq!(handles.context("t2").as_deref(), Some("ctx-b"));
        assert_eq!(handles.context("t0"), None);
        assert_eq!(handles.context("x1"), None);
        assert_eq!(handles.element("ctx-a", "s1"), "e1");
        assert_eq!(handles.element("ctx-a", "s2"), "e2");
        assert_eq!(handles.element("ctx-a", "s1"), "e1");
        assert_eq!(handles.resolve("e2"), Some(("ctx-a".into(), "s2".into())));
        assert_eq!(handles.resolve("e9"), None);
    }

    #[test]
    fn evicts_oldest_ref() {
        let mut handles = Handles::default();
        for n in 0..=MAX_REFS {
            handles.element("c", &format!("s{n}"));
        }
        assert_eq!(handles.resolve("e1"), None);
        assert!(handles.resolve(&format!("e{}", MAX_REFS + 1)).is_some());
        assert_eq!(handles.elements.len(), MAX_REFS);
    }
}
